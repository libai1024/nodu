// SPDX-License-Identifier: MIT
//! Central [`Coordinator`] server, client session management, and RPC router (`service.cjs` parity).

mod arduino;
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{Map, Value, json};

use crate::config::CoordinatorConfig;
use crate::debug::{
    DebugLease, graceful_stop_openocd, is_valid_probe_selector, resolve_openocd_target,
    spawn_halting_openocd,
};
use crate::digest::{
    atomic_write_json, canonical_json, create_private_dir_all, file_hash, is_lower_hex, now_ms,
    read_json, sha256_hex, tree_hash, uuid_v4,
};
use crate::editors::EditorRegistry;
use crate::error::{CoordinatorError, RpcFailure};
use crate::gbk::handle_encode_text_rpc;
use crate::hardware_auth::{HardwareAuthorizer, HostToolBackend};
use crate::ipc::{
    AcceptedClient, BindOutcome, CoordinatorLifetimeLock, EndpointListener, ListenerWaker,
    StartupLock, endpoint_for_home, enforce_update_maintenance_sentinel, resolve_home_dir,
};
use crate::legacy::migrate_legacy_store;
use crate::linked_build::{
    ActiveLinkedBuildRequest, SharedBuildJob, canonical_input, collect_linked_inputs,
    launch_peer_application, refuse_linked_preparation,
};
use crate::observe::{
    CloseDisposition, ObserverHub, ObserverKind, TargetedEvent, is_observe_method, is_probe_method,
};
use crate::readiness::{UpdateBlocker, UpdateReadiness, UpdateReadinessCounts};
use crate::serial::{
    MonitorState, SerialMonitor, normalize_port_key, validate_serial_open_args,
    validate_serial_write_data,
};
use crate::sidecar::{SidecarEventSink, SidecarSupervisor};
use crate::toolkit::{
    ServiceIdentity, ToolkitMaintenanceLease, ToolkitOrigin, ToolkitRuntime,
    resolve_requested_project_toolkit, validate_selected_toolkit,
};
use crate::{CORE_VERSION, PROTOCOL_VERSION};

const MAX_CLIENT_LINE_BYTES: usize = 4 * 1024 * 1024;
const DEFAULT_SERIAL_LOG_LIMIT: usize = 64 * 1024 * 1024;
const MIN_SERIAL_LOG_LIMIT: u64 = 1_048_576;
const MAX_SERIAL_LOG_LIMIT: u64 = 1_073_741_824;
const CLEAN_EDITOR_WAIT: Duration = Duration::from_secs(2);

type ClientWriter = Arc<Mutex<Box<dyn Write + Send>>>;
#[cfg(test)]
type DispatchAdmissionHook = Arc<dyn Fn(&str) + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClientRole {
    Unauthenticated,
    Desktop,
    Agent,
    AuthorizedAgent,
}

#[derive(Clone)]
struct ClientRecord {
    id: String,
    app: String,
    role: ClientRole,
    writer: ClientWriter,
}

#[derive(Debug, Clone)]
struct ClientContext {
    id: String,
    app: String,
    role: ClientRole,
}

#[derive(Debug)]
struct ToolkitSwitchProgress {
    digest: String,
    completed: bool,
    outcome: Option<Result<(), RpcFailure>>,
}

struct DispatchResult {
    value: Value,
    pending_sessions: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum ReplyFlushPhase {
    #[default]
    Idle,
    Awaiting,
    Flushed,
}

#[derive(Debug, Default)]
struct DrainState {
    subsystems_stopped: bool,
    listener_released: bool,
    reply_flush: ReplyFlushPhase,
    lifetime_lock: Option<CoordinatorLifetimeLock>,
}

struct ReplyFlushGuard {
    inner: Arc<CoordinatorInner>,
}

impl Drop for ReplyFlushGuard {
    fn drop(&mut self) {
        let mut guard = self
            .inner
            .drain_state
            .lock()
            .expect("coordinator drain state poisoned");
        guard.reply_flush = ReplyFlushPhase::Flushed;
        self.inner.drain_cv.notify_all();
    }
}

struct InFlightDispatchGuard<'a> {
    state: &'a Mutex<CoordinatorState>,
}

impl Drop for InFlightDispatchGuard<'_> {
    fn drop(&mut self) {
        let mut guard = self.state.lock().expect("coordinator state poisoned");
        guard.in_flight_dispatches -= 1;
        guard.active_toolkit_calls -= 1;
    }
}

struct CoordinatorState {
    clients: HashMap<String, ClientRecord>,
    toolkit: ToolkitRuntime,
    toolkit_maintenance: Option<ToolkitMaintenanceLease>,
    toolkit_switch: Option<Arc<Mutex<ToolkitSwitchProgress>>>,
    active_toolkit_calls: usize,
    in_flight_dispatches: usize,
    editors: EditorRegistry,
    monitor: Option<SerialMonitor>,
    observers: ObserverHub,
    debug_lease: Option<DebugLease>,
    reservations: HashMap<PathBuf, String>,
    jobs: HashMap<String, Arc<SharedBuildJob>>,
    build_requests: HashMap<PathBuf, ActiveLinkedBuildRequest>,
    snapshot_origins: HashMap<String, String>,
    device_operations: HashMap<String, String>,
    active_devices: usize,
    active_device_writes: usize,
    active_serial_writes: usize,
    external_port_token: Option<String>,
    arduino: Option<(String, String, bool)>,
    draining: bool,
    active_device_owner: Option<String>,
    active_build_owner: Option<String>,
    active_build_project: Option<PathBuf>,
}

struct CoordinatorInner {
    root: PathBuf,
    lock_path: PathBuf,
    core_root: PathBuf,
    seed_resources: PathBuf,
    identity: ServiceIdentity,
    serial_log_limit: usize,
    debug_lease_ttl: Duration,
    waker: ListenerWaker,
    state: Mutex<CoordinatorState>,
    drain_state: Mutex<DrainState>,
    drain_cv: Condvar,
    toolkit_switch_cv: Condvar,
    monitor_gate: Mutex<()>,
    device_admission: Mutex<()>,
    linked_build_gate: Mutex<()>,
    sidecar: Arc<SidecarSupervisor>,
    hardware_auth: HardwareAuthorizer,
    #[cfg(test)]
    dispatch_admission_hook: Mutex<Option<DispatchAdmissionHook>>,
}

impl std::fmt::Debug for CoordinatorInner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CoordinatorInner")
            .field("root", &self.root)
            .field("identity", &self.identity)
            .finish_non_exhaustive()
    }
}

/// Handle to a running background [`Coordinator`] server started via [`Coordinator::start`].
#[derive(Debug)]
pub struct CoordinatorHandle {
    endpoint: String,
    waker: ListenerWaker,
    inner: Option<Arc<CoordinatorInner>>,
    accept_thread: Option<JoinHandle<()>>,
}

impl CoordinatorHandle {
    /// Local Unix domain socket path or Windows named pipe address on which the coordinator listens.
    #[must_use]
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// Inspects live update readiness without modifying leases, timers, or child processes.
    #[must_use]
    pub fn update_readiness(&self) -> Option<UpdateReadiness> {
        self.inner.as_ref().map(|inner| inner.update_readiness())
    }

    /// Triggers graceful shutdown, stops any active debug/sidecar child processes, and waits for
    /// the accept loop to finish.
    pub fn shutdown(mut self) {
        self.waker.wake();
        if let Some(inner) = self.inner.take() {
            inner.shutdown_subsystems();
        }
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for CoordinatorHandle {
    fn drop(&mut self) {
        // Non-blocking best-effort wake (`C-DTOR-BLOCK`).
        self.waker.wake();
    }
}

/// Single-instance local coordinator daemon shared across Nodu, DACIR, CLI, and MCP.
#[derive(Debug)]
pub struct Coordinator {
    config: CoordinatorConfig,
}

impl Coordinator {
    /// Creates a new coordinator configured by `config`.
    #[must_use]
    pub fn new(config: CoordinatorConfig) -> Self {
        Self { config }
    }

    /// Borrows the configuration with which this coordinator was constructed.
    pub fn config(&self) -> &CoordinatorConfig {
        &self.config
    }

    /// Consumes this [`Coordinator`] and serves on the current thread until idle shutdown.
    ///
    /// # Errors
    ///
    /// Returns [`CoordinatorError`] if initialization or socket binding fails.
    pub fn run(self) -> Result<(), CoordinatorError> {
        Self::serve(self.config)
    }

    /// Starts the coordinator in the background and returns a [`CoordinatorHandle`] once the IPC
    /// socket is bound and ready for client connections.
    ///
    /// Returns `Ok(None)` if another live coordinator already owns the endpoint.
    ///
    /// # Errors
    ///
    /// Returns [`CoordinatorError::ServiceUpdating`] if an active `update-maintenance.json`
    /// sentinel locks `home_dir`, or [`CoordinatorError`] if core/resource/toolkit digests cannot
    /// be computed or the IPC endpoint fails to bind for reasons other than an already-running owner.
    pub fn start(config: CoordinatorConfig) -> Result<Option<CoordinatorHandle>, CoordinatorError> {
        let root = match &config.home_dir {
            Some(dir) => dir.clone(),
            None => resolve_home_dir()?,
        };
        create_private_dir_all(&root)?;
        enforce_update_maintenance_sentinel(&root)?;
        let address = endpoint_for_home(&root)?;

        let Some(mut startup_lock) = StartupLock::try_acquire(&root)? else {
            return Ok(None);
        };
        let identity = ServiceIdentity::compute(&config)?;
        let Some(lifetime_lock) = CoordinatorLifetimeLock::try_acquire(&root)? else {
            startup_lock.release();
            return Ok(None);
        };
        let mut listener = match EndpointListener::bind(&address, &mut startup_lock)? {
            BindOutcome::Bound(l) => l,
            BindOutcome::AlreadyRunning => return Ok(None),
        };

        let idle_timeout = config.idle_timeout;
        let endpoint = listener.address().to_owned();
        let waker = listener.waker();
        let inner = Self::build_inner(config, root, identity, waker.clone(), lifetime_lock);

        Self::spawn_serial_flusher(&inner, waker.clone());
        Self::spawn_idle_watchdog(&inner, waker.clone(), idle_timeout);

        let accept_inner = Arc::clone(&inner);
        let accept_waker = waker.clone();
        let accept_thread = thread::spawn(move || {
            Self::accept_loop(&mut listener, &accept_inner, &accept_waker);
            drop(listener);
            accept_inner.on_listener_released();
        });

        Ok(Some(CoordinatorHandle {
            endpoint,
            waker,
            inner: Some(inner),
            accept_thread: Some(accept_thread),
        }))
    }

    /// Runs the coordinator on the current thread until idle auto-shutdown or another live owner is detected.
    ///
    /// # Errors
    ///
    /// Returns [`CoordinatorError`] if initialization or socket binding fails.
    pub fn serve(config: CoordinatorConfig) -> Result<(), CoordinatorError> {
        let Some(mut handle) = Self::start(config)? else {
            return Ok(());
        };
        if let Some(join) = handle.accept_thread.take() {
            let _ = join.join();
        }
        if let Some(inner) = handle.inner.take() {
            inner.shutdown_subsystems();
        }
        Ok(())
    }

    fn build_inner(
        config: CoordinatorConfig,
        root: PathBuf,
        identity: ServiceIdentity,
        waker: ListenerWaker,
        lifetime_lock: CoordinatorLifetimeLock,
    ) -> Arc<CoordinatorInner> {
        let lock_path = lifetime_lock.path().to_path_buf();
        let fonts_source = config.fonts.unwrap_or_else(|| {
            config
                .resources
                .parent()
                .unwrap_or_else(|| Path::new(""))
                .join("fonts")
        });
        let serial_log_limit = read_serial_log_limit(&root);
        let toolkit = ToolkitRuntime::new(config.toolkit, identity.toolkit.clone());
        let seed_resources = config.resources.clone();
        let sidecar = Arc::new(SidecarSupervisor::new(
            root.clone(),
            identity.clone(),
            config.binary,
            config.resources,
            fonts_source,
        ));
        Arc::new(CoordinatorInner {
            root,
            lock_path,
            core_root: config.core_root,
            seed_resources,
            identity,
            serial_log_limit,
            debug_lease_ttl: config.debug_lease_ttl,
            waker,
            state: Mutex::new(CoordinatorState {
                clients: HashMap::new(),
                toolkit,
                toolkit_maintenance: None,
                toolkit_switch: None,
                active_toolkit_calls: 0,
                in_flight_dispatches: 0,
                editors: EditorRegistry::default(),
                monitor: None,
                observers: ObserverHub::default(),
                debug_lease: None,
                reservations: HashMap::new(),
                jobs: HashMap::new(),
                build_requests: HashMap::new(),
                snapshot_origins: HashMap::new(),
                device_operations: HashMap::new(),
                active_devices: 0,
                active_device_writes: 0,
                active_serial_writes: 0,
                external_port_token: None,
                arduino: None,
                draining: false,
                active_device_owner: None,
                active_build_owner: None,
                active_build_project: None,
            }),
            drain_state: Mutex::new(DrainState {
                lifetime_lock: Some(lifetime_lock),
                ..DrainState::default()
            }),
            drain_cv: Condvar::new(),
            toolkit_switch_cv: Condvar::new(),
            monitor_gate: Mutex::new(()),
            device_admission: Mutex::new(()),
            linked_build_gate: Mutex::new(()),
            sidecar,
            hardware_auth: HardwareAuthorizer::default(),
            #[cfg(test)]
            dispatch_admission_hook: Mutex::new(None),
        })
    }

    fn spawn_serial_flusher(inner: &Arc<CoordinatorInner>, waker: ListenerWaker) {
        let weak = Arc::downgrade(inner);
        thread::spawn(move || {
            while !waker.is_shutting_down() {
                thread::sleep(Duration::from_secs(1));
                let Some(strong) = weak.upgrade() else {
                    break;
                };
                let mut guard = strong.state.lock().expect("coordinator state poisoned");
                if let Some(mon) = guard.monitor.as_mut() {
                    mon.flush_index(&strong.root);
                }
            }
        });
    }

    fn spawn_idle_watchdog(
        inner: &Arc<CoordinatorInner>,
        waker: ListenerWaker,
        idle_timeout: Duration,
    ) {
        let weak = Arc::downgrade(inner);
        let slice = Duration::from_millis(100).min(idle_timeout);
        thread::spawn(move || {
            loop {
                let mut slept = Duration::ZERO;
                while slept < idle_timeout {
                    if waker.is_shutting_down() {
                        return;
                    }
                    let step = slice.min(idle_timeout.saturating_sub(slept));
                    thread::sleep(step);
                    slept += step;
                }
                let Some(strong) = weak.upgrade() else {
                    return;
                };
                if strong.is_completely_idle() {
                    strong.sidecar.shutdown_quietly();
                    waker.wake();
                    return;
                }
            }
        });
    }

    fn accept_loop(
        listener: &mut EndpointListener,
        inner: &Arc<CoordinatorInner>,
        waker: &ListenerWaker,
    ) {
        while !waker.is_shutting_down() {
            match listener.accept() {
                Ok(Some(accepted)) => {
                    let peer_inner = Arc::clone(inner);
                    thread::spawn(move || {
                        peer_inner.serve_client(accepted);
                    });
                }
                Ok(None) => break,
                Err(_) => {
                    if waker.is_shutting_down() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(20));
                }
            }
        }
    }
}

fn read_serial_log_limit(root: &Path) -> usize {
    let Ok(settings) = read_json::<Value>(&root.join("settings.json")) else {
        return DEFAULT_SERIAL_LOG_LIMIT;
    };
    let Some(val) = settings.get("serialLogLimitBytes").and_then(Value::as_u64) else {
        return DEFAULT_SERIAL_LOG_LIMIT;
    };
    if (MIN_SERIAL_LOG_LIMIT..=MAX_SERIAL_LOG_LIMIT).contains(&val) {
        usize::try_from(val).unwrap_or(DEFAULT_SERIAL_LOG_LIMIT)
    } else {
        DEFAULT_SERIAL_LOG_LIMIT
    }
}

impl SidecarEventSink for CoordinatorInner {
    fn on_sidecar_event(&self, event: &str, mut data: Value) {
        let is_rtt_monitor = event.starts_with("monitor.")
            && data
                .get("port")
                .and_then(Value::as_str)
                .is_some_and(|p| p.starts_with("rtt:"));

        if event.starts_with("observe.") || is_rtt_monitor {
            let targeted = {
                let mut guard = self.state.lock().expect("coordinator state poisoned");
                guard.observers.route_sidecar_event(event, &data)
            };
            if let Some(t) = targeted {
                self.publish_to_ids(&t.event, &t.data, &t.recipients);
            }
            return;
        }

        if event.starts_with("monitor.") {
            let outbound = {
                let mut guard = self.state.lock().expect("coordinator state poisoned");
                let Some(mon) = guard.monitor.as_mut() else {
                    return;
                };
                if event == "monitor.data"
                    && let Some(b64) = data.get("data").and_then(Value::as_str)
                    && let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64)
                {
                    mon.receive_rx(&self.root, &bytes);
                }
                if event == "monitor.state"
                    && let Some(new_state_str) = data.get("state").and_then(Value::as_str)
                {
                    let next_state = MonitorState::from_wire(new_state_str);
                    if next_state == MonitorState::Open && mon.state.rotates_on_reopen() {
                        mon.rotate(&self.root);
                    }
                    mon.state = next_state;
                }
                let mut enriched = data.as_object().cloned().unwrap_or_default();
                enriched.insert("sessionId".to_owned(), json!(mon.id));
                enriched.insert("owner".to_owned(), json!(mon.owner_id));
                enriched.insert("endOffset".to_owned(), json!(mon.end_offset));
                Some((Value::Object(enriched), mon.subscribers.clone()))
            };
            if let Some((payload, subs)) = outbound {
                self.publish_to_ids(event, &payload, &subs);
            }
            return;
        }

        let (payload, recipients) = {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            if let Some(obj) = data.as_object_mut()
                && let Some(p_str) = obj.get("path").and_then(Value::as_str)
                && let Some(origin) = guard.snapshot_origins.get(p_str).cloned()
            {
                obj.insert("path".to_owned(), Value::String(origin));
            }

            if event.starts_with("build.") {
                let path_key = data.get("path").and_then(Value::as_str).map(PathBuf::from);
                let build_id = data
                    .get("buildId")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned);
                let matched_project = path_key
                    .filter(|p| guard.build_requests.contains_key(p))
                    .or_else(|| {
                        let bid = build_id.as_deref()?;
                        guard
                            .build_requests
                            .iter()
                            .find(|(_, req)| req.native_build_id.as_deref() == Some(bid))
                            .map(|(p, _)| p.clone())
                    });

                let mut log_append: Option<(PathBuf, String)> = None;
                let subs: BTreeSet<String> = if let Some(proj) = matched_project {
                    let req = guard
                        .build_requests
                        .get_mut(&proj)
                        .expect("matched_project exists");
                    if event == "build.started" {
                        req.native_build_id = build_id;
                        let log_file = self
                            .root
                            .join("build-logs")
                            .join(format!("{}.log", uuid_v4()));
                        req.log_path = Some(log_file);
                    }
                    if event == "build.output"
                        && let Some(log_p) = &req.log_path
                        && let Some(line) = data.get("line").and_then(Value::as_str)
                    {
                        log_append = Some((log_p.clone(), line.to_owned()));
                    }
                    req.subscribers.clone()
                } else {
                    guard
                        .clients
                        .values()
                        .filter(|c| c.app == "nodu")
                        .map(|c| c.id.clone())
                        .collect()
                };
                drop(guard);
                if let Some((log_path, line)) = log_append {
                    append_build_log_line(&log_path, &line);
                }
                (data, Some(subs))
            } else {
                (data, None)
            }
        };

        match recipients {
            Some(ids) => self.publish_to_ids(event, &payload, &ids),
            None => self.publish_all(event, &payload),
        }
    }

    fn on_sidecar_lost(&self) {
        let (closed_observers, monitor_disconnect) = {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            guard.external_port_token = None;
            let obs_events = guard.observers.drain_on_sidecar_lost();
            let mon_event = if let Some(mon) = guard.monitor.as_mut() {
                mon.state = MonitorState::Disconnected;
                mon.index_dirty = true;
                Some((
                    json!({
                        "state": "disconnected",
                        "port": mon.port,
                        "sessionId": mon.id,
                    }),
                    mon.subscribers.clone(),
                ))
            } else {
                None
            };
            (obs_events, mon_event)
        };
        for ev in closed_observers {
            self.publish_to_ids(&ev.event, &ev.data, &ev.recipients);
        }
        if let Some((payload, subs)) = monitor_disconnect {
            self.publish_to_ids("monitor.state", &payload, &subs);
        }
    }
}

fn append_build_log_line(log_path: &Path, line: &str) {
    if let Some(parent) = log_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    #[cfg(unix)]
    let open_res = {
        use std::os::unix::fs::OpenOptionsExt as _;
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(log_path)
    };
    #[cfg(not(unix))]
    let open_res = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path);
    if let Ok(mut f) = open_res {
        let _ = f.write_all(line.as_bytes());
        let _ = f.write_all(b"\n");
    }
}

impl CoordinatorInner {
    fn is_completely_idle(&self) -> bool {
        let guard = self.state.lock().expect("coordinator state poisoned");
        guard.clients.is_empty()
            && guard.in_flight_dispatches == 0
            && guard.active_toolkit_calls == 0
            && guard.jobs.is_empty()
            && guard.active_devices == 0
            && guard.debug_lease.is_none()
    }

    fn shutdown_subsystems(&self) {
        let active_debug_id = self
            .state
            .lock()
            .expect("coordinator state poisoned")
            .debug_lease
            .as_ref()
            .map(|l| l.id.clone());
        if let Some(lease_id) = active_debug_id {
            self.stop_debug(&lease_id, "服务关闭");
        }
        {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            if let Some(mon) = guard.monitor.as_mut() {
                mon.flush_index(&self.root);
            }
        }
        self.sidecar.close_for_toolkit();
        {
            let mut drain_guard = self
                .drain_state
                .lock()
                .expect("coordinator drain state poisoned");
            drain_guard.subsystems_stopped = true;
            if drain_guard.listener_released
                && let Some(mut lock) = drain_guard.lifetime_lock.take()
            {
                lock.release();
            }
            self.drain_cv.notify_all();
        }
    }

    fn on_listener_released(&self) {
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut guard = self
            .drain_state
            .lock()
            .expect("coordinator drain state poisoned");
        guard.listener_released = true;
        if guard.subsystems_stopped
            && let Some(mut lock) = guard.lifetime_lock.take()
        {
            lock.release();
        }
        self.drain_cv.notify_all();
        while guard.reply_flush == ReplyFlushPhase::Awaiting {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let (next_guard, _) = self
                .drain_cv
                .wait_timeout(guard, deadline.saturating_duration_since(now))
                .expect("coordinator drain state poisoned");
            guard = next_guard;
        }
    }

    fn update_readiness(&self) -> UpdateReadiness {
        let guard = self.state.lock().expect("coordinator state poisoned");
        self.evaluate_readiness_locked(&guard)
    }

    fn evaluate_readiness_locked(&self, state: &CoordinatorState) -> UpdateReadiness {
        let now = now_ms();
        let mut blockers = Vec::new();

        if state.debug_lease.is_some() {
            blockers.push(UpdateBlocker::DebugActive);
        }

        let has_device_write = state.active_device_writes > 0
            || !state.device_operations.is_empty()
            || state.active_serial_writes > 0
            || state.external_port_token.is_some();
        if has_device_write {
            blockers.push(UpdateBlocker::DeviceWriteActive);
        } else if state.active_devices > 0 {
            blockers.push(UpdateBlocker::DeviceOperationActive);
        }

        let toolkit_switching = state.toolkit_switch.is_some()
            || state
                .toolkit_maintenance
                .as_ref()
                .is_some_and(|m| m.expires_at > now);
        if toolkit_switching {
            blockers.push(UpdateBlocker::ToolkitSwitching);
        }

        let build_active = state.active_build_owner.is_some()
            || !state.jobs.is_empty()
            || !state.reservations.is_empty();
        if build_active {
            blockers.push(UpdateBlocker::BuildActive);
        }

        if blockers.is_empty()
            && (state.in_flight_dispatches > 0
                || state.active_toolkit_calls > 0
                || self.sidecar.has_inflight())
        {
            blockers.push(UpdateBlocker::SidecarBusy);
        }

        let active_device_operations = state
            .active_devices
            .max(state.device_operations.len())
            .saturating_add(state.active_serial_writes)
            .saturating_add(usize::from(state.external_port_token.is_some()));

        let serial_sessions = usize::from(state.monitor.as_ref().is_some_and(|m| {
            matches!(
                m.state,
                MonitorState::Open | MonitorState::Suspended | MonitorState::Lent
            ) && !m.subscribers.is_empty()
        }));

        UpdateReadiness::from_blockers(
            blockers,
            UpdateReadinessCounts {
                active_device_operations,
                connected_clients: state.clients.len(),
                observe_sessions: state.observers.len(),
                serial_sessions,
                editor_leases: state.editors.active_lease_count(now),
            },
        )
        .with_coordinator_identity(std::process::id(), self.lock_path.clone())
    }

    fn shutdown_if_idle_reply(&self) -> Value {
        json!({
            "accepted": true,
            "draining": true,
            "coordinatorPid": std::process::id(),
            "lockPath": self.lock_path,
        })
    }

    fn handle_shutdown_if_idle(
        self: &Arc<Self>,
        client_id: &str,
    ) -> Result<(Value, Option<ReplyFlushGuard>), RpcFailure> {
        let already_draining = {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            let Some(rec) = guard.clients.get(client_id) else {
                return Err(RpcFailure::new("handshakeRequired", "请先连接共同服务。"));
            };
            match rec.role {
                ClientRole::Unauthenticated => {
                    return Err(RpcFailure::new("handshakeRequired", "请先连接共同服务。"));
                }
                ClientRole::Agent => {
                    return Err(RpcFailure::new("forbidden", "Agent 仅可调用宿主硬件工具。"));
                }
                ClientRole::Desktop => {}
                ClientRole::AuthorizedAgent => {
                    return Err(RpcFailure::new("forbidden", "仅供桌面使用。"));
                }
            }
            if guard.draining {
                true
            } else {
                let readiness = self.evaluate_readiness_locked(&guard);
                if !readiness.is_ready()
                    || guard.in_flight_dispatches > 0
                    || guard.active_toolkit_calls > 0
                {
                    return Err(readiness.to_busy_failure());
                }
                guard.draining = true;
                false
            }
        };

        if already_draining {
            return Ok((self.shutdown_if_idle_reply(), None));
        }

        let flush_guard = {
            let mut drain_guard = self
                .drain_state
                .lock()
                .expect("coordinator drain state poisoned");
            drain_guard.reply_flush = ReplyFlushPhase::Awaiting;
            ReplyFlushGuard {
                inner: Arc::clone(self),
            }
        };

        self.shutdown_subsystems();
        self.waker.wake();

        {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut drain_guard = self
                .drain_state
                .lock()
                .expect("coordinator drain state poisoned");
            while !drain_guard.listener_released {
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                let (next_guard, _) = self
                    .drain_cv
                    .wait_timeout(drain_guard, deadline.saturating_duration_since(now))
                    .expect("coordinator drain state poisoned");
                drain_guard = next_guard;
            }
        }

        Ok((self.shutdown_if_idle_reply(), Some(flush_guard)))
    }

    fn serve_client(self: &Arc<Self>, mut accepted: AcceptedClient) {
        let client_id = uuid_v4();
        let writer = Arc::clone(&accepted.writer);
        {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            guard.clients.insert(
                client_id.clone(),
                ClientRecord {
                    id: client_id.clone(),
                    app: "dacir".to_owned(),
                    role: ClientRole::Unauthenticated,
                    writer: Arc::clone(&writer),
                },
            );
        }

        let mut line_buf = Vec::with_capacity(1024);
        loop {
            line_buf.clear();
            let read_res =
                read_bounded_line(&mut accepted.reader, &mut line_buf, MAX_CLIENT_LINE_BYTES);
            match read_res {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let Ok(line_str) = std::str::from_utf8(&line_buf) else {
                        continue;
                    };
                    let trimmed = line_str.trim_end_matches(['\r', '\n']);
                    if trimmed.is_empty() {
                        continue;
                    }
                    let Ok(parsed) = serde_json::from_str::<Value>(trimmed) else {
                        continue;
                    };
                    let req_id = parsed.get("id").cloned().unwrap_or(Value::Null);
                    let method = parsed
                        .get("method")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let args = parsed.get("args").cloned().unwrap_or_else(|| json!({}));

                    let inner_clone = Arc::clone(self);
                    let cid = client_id.clone();
                    let req_writer = Arc::clone(&writer);
                    thread::spawn(move || {
                        let outcome = inner_clone.dispatch_client_request(&cid, &method, &args);
                        match outcome {
                            Ok((dispatched, reply_flush_guard)) => {
                                write_json_line(
                                    &req_writer,
                                    &json!({
                                        "id": req_id,
                                        "result": dispatched.value,
                                    }),
                                );
                                drop(reply_flush_guard);
                                if !dispatched.pending_sessions.is_empty() {
                                    inner_clone
                                        .flush_pending_observers(&dispatched.pending_sessions);
                                }
                            }
                            Err(failure) => {
                                let mut err_obj = Map::new();
                                err_obj.insert("id".to_owned(), req_id);
                                err_obj.insert(
                                    "error".to_owned(),
                                    Value::String(failure.message().to_owned()),
                                );
                                err_obj.insert(
                                    "code".to_owned(),
                                    Value::String(failure.code().to_owned()),
                                );
                                if let Some(detail) = failure.detail() {
                                    err_obj.insert("detail".to_owned(), detail.clone());
                                }
                                write_json_line(&req_writer, &Value::Object(err_obj));
                            }
                        }
                    });
                }
            }
        }

        self.on_client_closed(&client_id);
    }

    fn on_client_closed(self: &Arc<Self>, client_id: &str) {
        let (debug_to_stop, draining) = {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            guard.clients.remove(client_id);
            if guard
                .toolkit_maintenance
                .as_ref()
                .is_some_and(|m| m.owner == client_id)
            {
                guard.toolkit_maintenance = None;
            }
            guard.editors.on_client_disconnect(client_id);
            let debug_id = guard
                .debug_lease
                .as_ref()
                .filter(|l| l.owner == client_id)
                .map(|l| l.id.clone());
            (debug_id, guard.draining)
        };
        self.hardware_auth.on_client_disconnect(client_id);

        if let Some(lease_id) = debug_to_stop {
            self.stop_debug(&lease_id, "桌面连接已关闭");
        }

        if draining {
            return;
        }

        // Serial monitor detach serialized through `monitor_gate` (`service.cjs:842`).
        {
            let _mon_guard = self.monitor_gate.lock().expect("monitor gate poisoned");
            let _ = self.detach_serial_subscriber(client_id);
        }

        // Observer / RTT session cleanup (`leaveObservers`, `service.cjs:809-815`).
        let sole_sessions = {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            guard.observers.detach_disconnected_client(client_id)
        };
        for (session, kind) in sole_sessions {
            let close_method = match kind {
                ObserverKind::Rtt => "rttClose",
                ObserverKind::Watch => "observeClose",
            };
            if let Ok(res) = self.call_sidecar(close_method, &json!({ "session": session }))
                && res.get("state").and_then(Value::as_str) == Some("closed")
            {
                self.state
                    .lock()
                    .expect("coordinator state poisoned")
                    .observers
                    .cleanup_empty_session(&session);
            }
        }
    }

    fn flush_pending_observers(&self, sessions: &[String]) {
        let mut to_publish: Vec<TargetedEvent> = Vec::new();
        {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            for session in sessions {
                to_publish.extend(guard.observers.flush_pending_session(session));
            }
        }
        for ev in to_publish {
            self.publish_to_ids(&ev.event, &ev.data, &ev.recipients);
        }
    }

    fn publish_all(&self, event: &str, data: &Value) {
        let writers: Vec<ClientWriter> = {
            let guard = self.state.lock().expect("coordinator state poisoned");
            guard
                .clients
                .values()
                .map(|c| Arc::clone(&c.writer))
                .collect()
        };
        let payload = json!({ "event": event, "data": data });
        for w in writers {
            write_json_line(&w, &payload);
        }
    }

    fn publish_to_ids(&self, event: &str, data: &Value, ids: &BTreeSet<String>) {
        if ids.is_empty() {
            return;
        }
        let writers: Vec<ClientWriter> = {
            let guard = self.state.lock().expect("coordinator state poisoned");
            ids.iter()
                .filter_map(|id| guard.clients.get(id).map(|c| Arc::clone(&c.writer)))
                .collect()
        };
        let payload = json!({ "event": event, "data": data });
        for w in writers {
            write_json_line(&w, &payload);
        }
    }

    fn dispatch_client_request(
        self: &Arc<Self>,
        client_id: &str,
        method: &str,
        args: &Value,
    ) -> Result<(DispatchResult, Option<ReplyFlushGuard>), RpcFailure> {
        if method == "hello" {
            {
                let guard = self.state.lock().expect("coordinator state poisoned");
                if !guard.clients.contains_key(client_id) {
                    return Err(RpcFailure::new("handshakeRequired", "请先连接共同服务。"));
                }
                if guard.draining {
                    return Err(RpcFailure::new(
                        "serviceShuttingDown",
                        "协调服务正在排空退出以应用更新，请稍后重新连接。",
                    ));
                }
            }
            let val = self.handle_hello(client_id, args)?;
            return Ok((
                DispatchResult {
                    value: val,
                    pending_sessions: Vec::new(),
                },
                None,
            ));
        }

        if method == "updateReadiness" {
            let readiness = {
                let guard = self.state.lock().expect("coordinator state poisoned");
                let Some(rec) = guard.clients.get(client_id) else {
                    return Err(RpcFailure::new("handshakeRequired", "请先连接共同服务。"));
                };
                match rec.role {
                    ClientRole::Unauthenticated => {
                        return Err(RpcFailure::new("handshakeRequired", "请先连接共同服务。"));
                    }
                    ClientRole::Agent => {
                        return Err(RpcFailure::new("forbidden", "Agent 仅可调用宿主硬件工具。"));
                    }
                    ClientRole::Desktop => {}
                    ClientRole::AuthorizedAgent => {
                        return Err(RpcFailure::new("forbidden", "仅供桌面使用。"));
                    }
                }
                self.evaluate_readiness_locked(&guard)
            };
            let val =
                serde_json::to_value(readiness).map_err(|e| RpcFailure::internal(e.to_string()))?;
            return Ok((
                DispatchResult {
                    value: val,
                    pending_sessions: Vec::new(),
                },
                None,
            ));
        }

        if method == "shutdownIfIdle" {
            return self
                .handle_shutdown_if_idle(client_id)
                .map(|(value, flush_guard)| {
                    (
                        DispatchResult {
                            value,
                            pending_sessions: Vec::new(),
                        },
                        flush_guard,
                    )
                });
        }

        let (ctx, _dispatch_guard) = {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            let Some(rec) = guard.clients.get(client_id) else {
                return Err(RpcFailure::new("handshakeRequired", "请先连接共同服务。"));
            };
            if rec.role == ClientRole::Unauthenticated {
                return Err(RpcFailure::new("handshakeRequired", "请先连接共同服务。"));
            }
            if rec.role == ClientRole::Agent && method != "agentCall" {
                return Err(RpcFailure::new("forbidden", "Agent 仅可调用宿主硬件工具。"));
            }
            if guard.draining {
                return Err(RpcFailure::new(
                    "serviceShuttingDown",
                    "协调服务正在排空退出以应用更新，请稍后重新连接。",
                ));
            }
            let ctx = ClientContext {
                id: rec.id.clone(),
                app: rec.app.clone(),
                role: rec.role,
            };
            guard.in_flight_dispatches += 1;
            guard.active_toolkit_calls += 1;
            (ctx, InFlightDispatchGuard { state: &self.state })
        };

        #[cfg(test)]
        {
            let hook = self
                .dispatch_admission_hook
                .lock()
                .expect("dispatch admission hook poisoned")
                .clone();
            if let Some(hook) = hook {
                hook(method);
            }
        }

        let serialize_monitor = matches!(
            method,
            "openMonitor"
                | "closeMonitor"
                | "resumeMonitor"
                | "takeMonitorControl"
                | "writeMonitor"
        );
        let _mon_guard = if serialize_monitor {
            Some(self.monitor_gate.lock().expect("monitor gate poisoned"))
        } else {
            None
        };

        self.handle_request(&ctx, method, args).map(|d| (d, None))
    }

    fn is_toolkit_idle_locked(&self, state: &CoordinatorState) -> bool {
        let now = now_ms();
        state.active_toolkit_calls <= 1
            && !self.sidecar.has_inflight()
            && state.jobs.is_empty()
            && state.reservations.is_empty()
            && state.active_devices == 0
            && state.debug_lease.is_none()
            && !state.editors.has_any_active_lease(now)
            && state
                .monitor
                .as_ref()
                .is_none_or(|m| m.state.is_idle_for_toolkit())
            && state.observers.is_empty()
    }

    fn call_sidecar(self: &Arc<Self>, method: &str, args: &Value) -> Result<Value, RpcFailure> {
        let toolkit_root = {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            if guard.draining {
                return Err(RpcFailure::new(
                    "serviceShuttingDown",
                    "协调服务正在排空退出以应用更新，请稍后重新连接。",
                ));
            }
            guard.toolkit.ensure_shared_toolkit(&self.root)?;
            guard.toolkit.current_toolkit.clone()
        };
        self.sidecar.rpc(&toolkit_root, self, method, args)
    }

    fn call_sidecar_serial_tx(
        self: &Arc<Self>,
        method: &str,
        args: &Value,
    ) -> Result<Value, RpcFailure> {
        struct SerialTxGuard<'a>(&'a Mutex<CoordinatorState>);
        impl Drop for SerialTxGuard<'_> {
            fn drop(&mut self) {
                self.0
                    .lock()
                    .expect("coordinator state poisoned")
                    .active_serial_writes -= 1;
            }
        }
        self.state
            .lock()
            .expect("coordinator state poisoned")
            .active_serial_writes += 1;
        let _tx_guard = SerialTxGuard(&self.state);
        self.call_sidecar(method, args)
    }

    fn is_draining(&self) -> bool {
        self.state
            .lock()
            .expect("coordinator state poisoned")
            .draining
    }

    fn handle_request(
        self: &Arc<Self>,
        ctx: &ClientContext,
        method: &str,
        args: &Value,
    ) -> Result<DispatchResult, RpcFailure> {
        if method == "hello" {
            if self.is_draining() {
                return Err(RpcFailure::new(
                    "serviceShuttingDown",
                    "协调服务正在排空退出以应用更新，请稍后重新连接。",
                ));
            }
            let val = self.handle_hello(&ctx.id, args)?;
            return Ok(DispatchResult {
                value: val,
                pending_sessions: Vec::new(),
            });
        }
        if ctx.role == ClientRole::Unauthenticated {
            return Err(RpcFailure::new("handshakeRequired", "请先连接共同服务。"));
        }
        if ctx.role == ClientRole::Agent && method != "agentCall" {
            return Err(RpcFailure::new("forbidden", "Agent 仅可调用宿主硬件工具。"));
        }

        if method == "updateReadiness" {
            if ctx.role != ClientRole::Desktop {
                return Err(RpcFailure::new("forbidden", "仅供桌面使用。"));
            }
            let val = serde_json::to_value(self.update_readiness())
                .map_err(|e| RpcFailure::internal(e.to_string()))?;
            return Ok(DispatchResult {
                value: val,
                pending_sessions: Vec::new(),
            });
        }

        if self.is_draining() {
            return Err(RpcFailure::new(
                "serviceShuttingDown",
                "协调服务正在排空退出以应用更新，请稍后重新连接。",
            ));
        }

        if method == "toolkitMaintenance" {
            let val = self.handle_toolkit_maintenance(ctx, args)?;
            return Ok(DispatchResult {
                value: val,
                pending_sessions: Vec::new(),
            });
        }
        if method == "toolkitMaintenanceRelease" {
            let val = self.handle_toolkit_maintenance_release(ctx, args)?;
            return Ok(DispatchResult {
                value: val,
                pending_sessions: Vec::new(),
            });
        }

        self.check_maintenance_and_switch(method, args)?;

        if matches!(
            method,
            "arduinoUpload" | "arduinoOperation" | "arduinoStopRestore"
        ) {
            return Ok(DispatchResult {
                value: self.arduino(ctx, method, args)?,
                pending_sessions: Vec::new(),
            });
        }
        if method == "debugAcquire" {
            let val = self.acquire_debug(ctx, args)?;
            return Ok(DispatchResult {
                value: val,
                pending_sessions: Vec::new(),
            });
        }
        if method == "debugHeartbeat" || method == "debugRelease" {
            let val = self.handle_debug_session_op(ctx, method, args)?;
            return Ok(DispatchResult {
                value: val,
                pending_sessions: Vec::new(),
            });
        }
        if method == "encodeText" {
            return Ok(DispatchResult {
                value: handle_encode_text_rpc(args)?,
                pending_sessions: Vec::new(),
            });
        }
        if method == "agentCall" {
            let adapter = Arc::new(ArcBackend(Arc::clone(self)));
            let val = self
                .hardware_auth
                .execute(&adapter, &ctx.id, &ctx.app, args)?;
            return Ok(DispatchResult {
                value: val,
                pending_sessions: Vec::new(),
            });
        }
        if method == "hardwareApprovals" {
            if ctx.role != ClientRole::Desktop {
                return Err(RpcFailure::new("forbidden", "仅供桌面使用。"));
            }
            return Ok(DispatchResult {
                value: self.hardware_auth.pending(),
                pending_sessions: Vec::new(),
            });
        }
        if method == "approveHardware" {
            let val = self
                .hardware_auth
                .approve(ctx.role == ClientRole::Desktop, args)?;
            return Ok(DispatchResult {
                value: val,
                pending_sessions: Vec::new(),
            });
        }

        self.handle_core_method(ctx, method, args)
    }

    fn handle_hello(&self, client_id: &str, args: &Value) -> Result<Value, RpcFailure> {
        let protocol = args.get("protocol").and_then(Value::as_u64);
        let req_core = args.get("coreDigest").and_then(Value::as_str);
        let req_bin = args.get("binary").and_then(Value::as_str);
        let req_res = args.get("resources").and_then(Value::as_str);
        let req_tk = args.get("toolkit").and_then(Value::as_str);

        let mismatch = || RpcFailure::new("versionMismatch", "联动组件或工具包版本不一致。");
        if protocol != Some(u64::from(PROTOCOL_VERSION))
            || req_core != Some(self.identity.core.as_str())
        {
            return Err(mismatch());
        }
        let (Some(bin_str), Some(res_str), Some(tk_str)) = (req_bin, req_res, req_tk) else {
            return Err(mismatch());
        };
        let bin_hash = file_hash(Path::new(bin_str)).map_err(|_| mismatch())?;
        let res_hash = tree_hash(Path::new(res_str)).map_err(|_| mismatch())?;
        let tk_hash = file_hash(&Path::new(tk_str).join("toolkit.json")).map_err(|_| mismatch())?;
        if bin_hash != self.identity.binary
            || res_hash != self.identity.resources
            || tk_hash != self.identity.toolkit
        {
            return Err(mismatch());
        }

        let role = match args.get("role").and_then(Value::as_str) {
            Some("agent") => ClientRole::Agent,
            _ => ClientRole::Desktop,
        };
        let app = args
            .get("app")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("dacir")
            .to_owned();

        {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            if guard.draining {
                return Err(RpcFailure::new(
                    "serviceShuttingDown",
                    "协调服务正在排空退出以应用更新，请稍后重新连接。",
                ));
            }
            if let Some(client) = guard.clients.get_mut(client_id) {
                client.role = role;
                client.app.clone_from(&app);
            }
        }

        if role == ClientRole::Desktop {
            if let Some(legacy) = args.get("legacyData").and_then(Value::as_str)
                && !legacy.is_empty()
            {
                migrate_legacy_store(Path::new(legacy), &self.root.join("native"));
            }
            if matches!(app.as_str(), "nodu" | "dacir")
                && let Some(launcher) = args.get("launcher").and_then(Value::as_str)
                && Path::new(launcher).is_absolute()
                && Path::new(launcher).exists()
                && let Some(launch_args) = args.get("launchArgs").and_then(Value::as_array)
                && launch_args
                    .iter()
                    .all(|v| v.as_str().is_some_and(|s| !s.contains('\0')))
            {
                let launcher_file = self.root.join("launchers").join(format!("{app}.json"));
                let _ = atomic_write_json(
                    &launcher_file,
                    &json!({
                        "executable": launcher,
                        "args": launch_args,
                    }),
                );
            }
        }

        Ok(json!({
            "protocol": PROTOCOL_VERSION,
            "coreVersion": CORE_VERSION,
            "capabilities": ["sharedBuild", "sharedSerial", "sharedObserve", "journal", "leases"],
        }))
    }

    fn handle_toolkit_maintenance(
        &self,
        ctx: &ClientContext,
        args: &Value,
    ) -> Result<Value, RpcFailure> {
        let digest = args.get("digest").and_then(Value::as_str).unwrap_or("");
        if ctx.role != ClientRole::Desktop || !is_lower_hex(digest, 64) {
            return Err(RpcFailure::new("toolkitAccess", "工具包维护参数无效。"));
        }
        let token = uuid_v4();
        {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            let now = now_ms();
            if guard
                .toolkit_maintenance
                .as_ref()
                .is_some_and(|m| m.expires_at <= now)
            {
                guard.toolkit_maintenance = None;
            }
            if guard.toolkit_maintenance.is_some()
                || guard.toolkit_switch.is_some()
                || !self.is_toolkit_idle_locked(&guard)
            {
                return Err(RpcFailure::new(
                    "toolkitBusy",
                    "工具包正在使用，请结束构建、串口和调试后重试。",
                ));
            }
            guard.toolkit_maintenance = Some(ToolkitMaintenanceLease {
                token: token.clone(),
                owner: ctx.id.clone(),
                expires_at: now + 60_000,
            });
        }
        self.sidecar.close_for_toolkit();
        self.state
            .lock()
            .expect("coordinator state poisoned")
            .toolkit
            .invalidate_ready();
        Ok(json!({ "token": token }))
    }

    fn handle_toolkit_maintenance_release(
        &self,
        ctx: &ClientContext,
        args: &Value,
    ) -> Result<Value, RpcFailure> {
        let req_token = args.get("token").and_then(Value::as_str);
        let mut guard = self.state.lock().expect("coordinator state poisoned");
        let valid = guard
            .toolkit_maintenance
            .as_ref()
            .is_some_and(|m| Some(m.token.as_str()) == req_token && m.owner == ctx.id);
        if !valid {
            return Err(RpcFailure::new("toolkitAccess", "工具包维护会话已改变。"));
        }
        guard.toolkit_maintenance = None;
        Ok(json!({ "released": true }))
    }

    fn check_maintenance_and_switch(&self, method: &str, args: &Value) -> Result<(), RpcFailure> {
        {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            let now = now_ms();
            if guard
                .toolkit_maintenance
                .as_ref()
                .is_some_and(|m| m.expires_at <= now)
            {
                guard.toolkit_maintenance = None;
            }
            if guard.toolkit_maintenance.is_some() {
                return Err(RpcFailure::new(
                    "toolkitBusy",
                    "工具包正在维护，请稍后重试。",
                ));
            }
        }

        let bypass_switch = matches!(
            method,
            "debugHeartbeat"
                | "debugRelease"
                | "editorPulse"
                | "editorClose"
                | "reserveEditors"
                | "editorProtection"
                | "assertEditorLease"
                | "releaseEditors"
                | "cancel"
        );
        if bypass_switch {
            return Ok(());
        }

        let has_path = args
            .get("path")
            .and_then(Value::as_str)
            .is_some_and(|p| !p.is_empty());
        if !has_path {
            let switching = self
                .state
                .lock()
                .expect("coordinator state poisoned")
                .toolkit_switch
                .is_some();
            if switching {
                return Err(RpcFailure::new("toolkitBusy", "工具包正在切换。"));
            }
            return Ok(());
        }

        self.ensure_project_toolkit(args)
    }

    fn ensure_project_toolkit(&self, args: &Value) -> Result<(), RpcFailure> {
        let Some((project, digest, origin)) =
            resolve_requested_project_toolkit(args, &self.identity.toolkit)?
        else {
            return Ok(());
        };

        let progress_arc = {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            if let Some(existing) = guard.toolkit_switch.clone() {
                let target_same = existing
                    .lock()
                    .expect("toolkit switch progress poisoned")
                    .digest
                    == digest;
                if !target_same {
                    return Err(RpcFailure::new("toolkitBusy", "另一工程正在切换工具包。"));
                }
                drop(guard);
                let mut sw_guard = existing.lock().expect("toolkit switch progress poisoned");
                while !sw_guard.completed {
                    sw_guard = self
                        .toolkit_switch_cv
                        .wait(sw_guard)
                        .expect("toolkit switch progress poisoned");
                }
                return sw_guard
                    .outcome
                    .clone()
                    .unwrap_or_else(|| Err(RpcFailure::internal("工具包切换未完成。")));
            }

            if digest == guard.toolkit.active_digest {
                return Ok(());
            }
            if guard.toolkit_maintenance.is_some() || !self.is_toolkit_idle_locked(&guard) {
                return Err(RpcFailure::new(
                    "toolkitBusy",
                    "请先结束构建、串口和调试，再切换工程工具包。",
                ));
            }
            let progress = Arc::new(Mutex::new(ToolkitSwitchProgress {
                digest: digest.clone(),
                completed: false,
                outcome: None,
            }));
            guard.toolkit_switch = Some(Arc::clone(&progress));
            progress
        };

        let switch_res = (|| -> Result<PathBuf, RpcFailure> {
            let selected_path = match origin {
                ToolkitOrigin::Builtin => {
                    let builtin_root = self
                        .state
                        .lock()
                        .expect("coordinator state poisoned")
                        .toolkit
                        .builtin_toolkit
                        .clone();
                    if file_hash(&builtin_root.join("toolkit.json")).map_err(RpcFailure::from)?
                        != digest
                    {
                        return Err(RpcFailure::new("toolkitDigest", "内置工具包的摘要已改变。"));
                    }
                    builtin_root
                }
                ToolkitOrigin::Selected => {
                    let selected = self.root.join("toolkits").join(&digest);
                    validate_selected_toolkit(&selected, &digest)?;
                    selected
                }
            };

            self.sidecar.close_for_toolkit();

            let mut guard = self.state.lock().expect("coordinator state poisoned");
            let old_root = guard.toolkit.current_toolkit.clone();
            let old_digest = guard.toolkit.active_digest.clone();
            guard.toolkit.current_toolkit = selected_path;
            guard.toolkit.active_digest.clone_from(&digest);
            guard.toolkit.invalidate_ready();
            if let Err(err) = guard.toolkit.ensure_shared_toolkit(&self.root) {
                guard.toolkit.current_toolkit = old_root;
                guard.toolkit.active_digest = old_digest;
                guard.toolkit.invalidate_ready();
                return Err(err);
            }
            Ok(guard.toolkit.current_toolkit.clone())
        })();

        let final_res = match &switch_res {
            Ok(_) => Ok(()),
            Err(e) => Err(e.clone()),
        };

        {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            guard.toolkit_switch = None;
        }
        {
            let mut sw_guard = progress_arc
                .lock()
                .expect("toolkit switch progress poisoned");
            sw_guard.completed = true;
            sw_guard.outcome = Some(final_res.clone());
            self.toolkit_switch_cv.notify_all();
        }

        let active_root = switch_res?;
        self.publish_all(
            "toolkit.changed",
            &json!({
                "path": project.to_string_lossy(),
                "digest": digest,
                "root": active_root.to_string_lossy(),
            }),
        );
        Ok(())
    }

    fn handle_core_method(
        self: &Arc<Self>,
        ctx: &ClientContext,
        method: &str,
        args: &Value,
    ) -> Result<DispatchResult, RpcFailure> {
        if method == "linkInbox" {
            return Ok(DispatchResult {
                value: self.handle_link_inbox(&ctx.app),
                pending_sessions: Vec::new(),
            });
        }
        if method == "linkOpen" {
            return Ok(DispatchResult {
                value: self.handle_link_open(args)?,
                pending_sessions: Vec::new(),
            });
        }
        if method == "linkAcknowledge" {
            return Ok(DispatchResult {
                value: self.handle_link_acknowledge(&ctx.app, args)?,
                pending_sessions: Vec::new(),
            });
        }
        if method == "linkResult" {
            return Ok(DispatchResult {
                value: self.handle_link_result(args)?,
                pending_sessions: Vec::new(),
            });
        }

        if matches!(
            method,
            "reserveEditors"
                | "releaseEditors"
                | "editorProtection"
                | "assertEditorLease"
                | "editorClose"
                | "editorPulse"
        ) {
            return Ok(DispatchResult {
                value: self.handle_editor_method(ctx, method, args)?,
                pending_sessions: Vec::new(),
            });
        }

        if method == "linkedBuild" || (method == "build" && has_studio_manifest(args.get("path"))) {
            return Ok(DispatchResult {
                value: self.handle_linked_build(ctx, args)?,
                pending_sessions: Vec::new(),
            });
        }

        if method == "cancel" {
            return Ok(DispatchResult {
                value: self.handle_cancel(ctx, args)?,
                pending_sessions: Vec::new(),
            });
        }

        if method == "openProject" && has_studio_manifest(args.get("path")) {
            return Ok(DispatchResult {
                value: self.handle_studio_open_project(args)?,
                pending_sessions: Vec::new(),
            });
        }

        let mut forwarded_args = args.clone();
        if method == "flash" && has_studio_manifest(args.get("path")) {
            forwarded_args = self.prepare_studio_flash(args)?;
        }

        if method == "buildResult" {
            return Ok(DispatchResult {
                value: self.handle_build_result(args)?,
                pending_sessions: Vec::new(),
            });
        }

        if matches!(
            method,
            "resumeMonitor"
                | "openMonitor"
                | "monitorStatus"
                | "takeMonitorControl"
                | "readSerial"
                | "writeMonitor"
                | "closeMonitor"
        ) {
            return Ok(DispatchResult {
                value: self.handle_serial_method(ctx, method, &forwarded_args)?,
                pending_sessions: Vec::new(),
            });
        }

        if method == "boardStatus" {
            return Ok(DispatchResult {
                value: self.handle_board_status(args)?,
                pending_sessions: Vec::new(),
            });
        }
        if method == "cancelOperation" {
            return Ok(DispatchResult {
                value: self.handle_cancel_operation(ctx, args)?,
                pending_sessions: Vec::new(),
            });
        }
        if method == "boardHistory" {
            return Ok(DispatchResult {
                value: self.handle_board_history(),
                pending_sessions: Vec::new(),
            });
        }

        if ctx.role == ClientRole::Agent {
            return Err(RpcFailure::new(
                "approvalRequired",
                "硬件操作需要桌面授权。",
            ));
        }

        if is_observe_method(method) {
            return self.handle_observe(ctx, method, &forwarded_args);
        }

        if matches!(
            method,
            "inspectBoard"
                | "flashImage"
                | "restoreImage"
                | "resetBoard"
                | "flash"
                | "restore"
                | "identify"
                | "reset"
        ) {
            return Ok(DispatchResult {
                value: self.handle_device_operation(ctx, method, &forwarded_args)?,
                pending_sessions: Vec::new(),
            });
        }

        if method == "configure" || method == "build" {
            return Ok(DispatchResult {
                value: self.handle_normal_build_or_configure(ctx, method, &forwarded_args)?,
                pending_sessions: Vec::new(),
            });
        }

        if method == "acquireExternalPort" {
            let _admission = self
                .device_admission
                .lock()
                .expect("device admission poisoned");
            if self
                .state
                .lock()
                .expect("coordinator state poisoned")
                .arduino
                .is_some()
            {
                return Err(RpcFailure::new("deviceBusy", "Arduino 上传尚未结束。"));
            }
            let value = self.call_sidecar(method, &forwarded_args)?;
            if let Some(token) = forwarded_args.get("token").and_then(Value::as_str) {
                self.state
                    .lock()
                    .expect("coordinator state poisoned")
                    .external_port_token = Some(token.to_owned());
            }
            return Ok(DispatchResult {
                value,
                pending_sessions: Vec::new(),
            });
        }

        if method == "releaseExternalPort" {
            let req_token = forwarded_args.get("token").and_then(Value::as_str);
            let res = self.call_sidecar(method, &forwarded_args);
            if res.is_ok() {
                let mut guard = self.state.lock().expect("coordinator state poisoned");
                if guard.external_port_token.as_deref() == req_token {
                    guard.external_port_token = None;
                }
            }
            return Ok(DispatchResult {
                value: res?,
                pending_sessions: Vec::new(),
            });
        }

        Ok(DispatchResult {
            value: self.call_sidecar(method, &forwarded_args)?,
            pending_sessions: Vec::new(),
        })
    }

    // -------------------------------------------------------------------------
    // Halting Debug (`acquireDebug`, `stopDebug`, `debugHeartbeat`, `debugRelease`)
    // -------------------------------------------------------------------------

    fn acquire_debug(
        self: &Arc<Self>,
        ctx: &ClientContext,
        args: &Value,
    ) -> Result<Value, RpcFailure> {
        if ctx.role != ClientRole::Desktop {
            return Err(RpcFailure::new("forbidden", "在线调试需要桌面会话。"));
        }
        let project = canonicalize_arg_path(args.get("path"))?;
        let lease_id = uuid_v4();
        let ttl_ms = u64::try_from(self.debug_lease_ttl.as_millis()).unwrap_or(20_000);

        {
            // Never admit a halting probe while another client is between the
            // device preflight and writing its durable operation intent.
            let _admission = self
                .device_admission
                .lock()
                .expect("device admission poisoned");
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            if guard.debug_lease.is_some()
                || guard.external_port_token.is_some()
                || guard.active_devices > 0
                || guard.active_build_owner.is_some()
                || !guard.jobs.is_empty()
            {
                return Err(RpcFailure::new(
                    "deviceBusy",
                    "设备或构建正在使用中，请等待当前操作完成。",
                ));
            }
            if !guard.observers.is_empty() {
                return Err(RpcFailure::new(
                    "observeBusy",
                    "请先关闭实时观测与 RTT，再开始在线调试。",
                ));
            }
            let now = now_ms();
            if guard.editors.active_lease(&project, now).is_some() {
                return Err(RpcFailure::new("editorBusy", "工程正在保存配置。"));
            }
            guard.editors.check_editors(&project)?;
            guard.debug_lease = Some(DebugLease {
                id: lease_id.clone(),
                owner: ctx.id.clone(),
                path: project.clone(),
                expires_at_ms: now + ttl_ms,
                stopping: false,
                tcl_port: None,
                child: None,
            });
        }

        let setup_res = self.run_debug_setup(&lease_id, &project, args);
        if let Err(err) = &setup_res {
            self.stop_debug(&lease_id, err.message());
        }
        setup_res
    }

    fn run_debug_setup(
        self: &Arc<Self>,
        lease_id: &str,
        project: &Path,
        args: &Value,
    ) -> Result<Value, RpcFailure> {
        let project_str = project.to_string_lossy().into_owned();
        let open_args = json!({ "path": project_str });
        let status = if project.join("studio.project.json").exists() {
            self.handle_studio_open_project(&open_args)?
        } else {
            self.call_sidecar("openProject", &open_args)?
        };

        if status.get("trusted").and_then(Value::as_bool) != Some(true) {
            return Err(RpcFailure::new("untrusted", "请先信任当前工程。"));
        }
        let current_build = status.get("currentBuild").filter(|v| !v.is_null());
        let build_stale = status
            .get("buildStale")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let Some(current_build_obj) = current_build else {
            return Err(RpcFailure::new("debugBuild", "请先保存并编译当前工程。"));
        };
        if build_stale {
            return Err(RpcFailure::new("debugBuild", "请先保存并编译当前工程。"));
        }

        let Some(target_cfg) =
            resolve_openocd_target(status.get("chip"), &self.seed_resources, project)
        else {
            return Err(RpcFailure::new(
                "debugUnsupported",
                "在线调试当前支持 STM32F103C8 和 STM32F407ZG。",
            ));
        };

        let probes = self.call_sidecar("listProbes", &json!({}))?;
        let probe_list = probes.as_array().cloned().unwrap_or_default();
        let req_probe = args
            .get("probe")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());
        let selected = if let Some(wanted) = req_probe {
            probe_list.iter().find(|p| {
                p.get("id").and_then(Value::as_str) == Some(wanted)
                    || p.get("serial").and_then(Value::as_str) == Some(wanted)
            })
        } else if probe_list.len() == 1 {
            probe_list.first()
        } else {
            None
        };
        let Some(selected_probe) = selected else {
            return Err(RpcFailure::new(
                "noProbe",
                "请选择已连接的唯一目标 ST-LINK。",
            ));
        };
        let selector = selected_probe
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .or_else(|| selected_probe.get("serial").and_then(Value::as_str))
            .unwrap_or("");
        if !is_valid_probe_selector(selector) {
            return Err(RpcFailure::new("badProbe", "ST-LINK 标识无效。"));
        }

        let identity = self.call_sidecar(
            "identify",
            &json!({
                "path": project_str,
                "method": "stlink",
                "probe": selector,
            }),
        )?;
        let mismatch_msg = identity
            .get("matches")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());
        let read_protected = identity
            .get("readProtected")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if mismatch_msg.is_some()
            || identity.get("matches").is_some_and(|v| {
                !v.is_null() && v != &Value::Bool(false) && v.as_str().is_none_or(|s| !s.is_empty())
            })
            || read_protected
        {
            return Err(RpcFailure::new(
                "wrongChip",
                mismatch_msg.unwrap_or("目标芯片启用了读保护。"),
            ));
        }

        self.check_debug_still_valid(lease_id)?;

        let toolkit_root = {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            guard.toolkit.ensure_shared_toolkit(&self.root)?;
            guard.toolkit.current_toolkit.clone()
        };

        let precheck_inner = Arc::clone(self);
        let precheck_id = lease_id.to_owned();
        let exit_inner = Arc::clone(self);
        let exit_id = lease_id.to_owned();

        let started = spawn_halting_openocd(
            &toolkit_root,
            selector,
            &target_cfg,
            move || precheck_inner.check_debug_still_valid(&precheck_id),
            move || exit_inner.stop_debug(&exit_id, "OpenOCD exited"),
        )?;

        {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            let valid = guard
                .debug_lease
                .as_ref()
                .is_some_and(|l| l.id == lease_id && !l.stopping);
            if !valid {
                drop(guard);
                graceful_stop_openocd(&started.child, Some(started.tcl_port));
                return Err(RpcFailure::new("cancelled", "调试连接已取消。"));
            }
            if let Some(lease) = guard.debug_lease.as_mut() {
                lease.tcl_port = Some(started.tcl_port);
                lease.child = Some(Arc::clone(&started.child));
            }
        }

        // Spawn heartbeat expiration monitor (`service.cjs:214`).
        let hb_weak = Arc::downgrade(self);
        let hb_id = lease_id.to_owned();
        let check_interval = Duration::from_millis(2_000)
            .min(self.debug_lease_ttl / 2)
            .max(Duration::from_millis(25));
        thread::spawn(move || {
            loop {
                thread::sleep(check_interval);
                let Some(strong) = hb_weak.upgrade() else {
                    return;
                };
                let expired = {
                    let guard = strong.state.lock().expect("coordinator state poisoned");
                    let Some(lease) = guard.debug_lease.as_ref() else {
                        return;
                    };
                    if lease.id != hb_id || lease.stopping {
                        return;
                    }
                    now_ms() >= lease.expires_at_ms
                };
                if expired {
                    strong.stop_debug(&hb_id, "调试心跳超时");
                    return;
                }
            }
        });

        let build_path = if project.join("studio.project.json").exists() {
            let proj_hash = sha256_hex(project_str.as_bytes());
            let proj_record: Value =
                read_json(&self.root.join("projects").join(format!("{proj_hash}.json")))
                    .map_err(RpcFailure::from)?;
            proj_record
                .get("snapshotPath")
                .and_then(Value::as_str)
                .unwrap_or(&project_str)
                .to_owned()
        } else {
            project_str
        };

        Ok(json!({
            "sessionId": lease_id,
            "receipt": current_build_obj.get("receipt"),
            "port": started.gdb_port,
            "identity": identity,
            "toolkit": toolkit_root.to_string_lossy(),
            "bundle": current_build_obj.get("bundle"),
            "buildPath": build_path,
        }))
    }

    fn check_debug_still_valid(&self, lease_id: &str) -> Result<(), RpcFailure> {
        let guard = self.state.lock().expect("coordinator state poisoned");
        let active = guard
            .debug_lease
            .as_ref()
            .is_some_and(|l| l.id == lease_id && !l.stopping);
        if !active {
            return Err(RpcFailure::new("cancelled", "调试连接已取消。"));
        }
        if !guard.observers.is_empty() {
            return Err(RpcFailure::new(
                "observeBusy",
                "请先关闭实时观测与 RTT，再开始在线调试。",
            ));
        }
        if guard.active_devices > 0 {
            return Err(RpcFailure::new(
                "deviceBusy",
                "设备或构建正在使用中，请等待当前操作完成。",
            ));
        }
        Ok(())
    }

    fn stop_debug(&self, lease_id: &str, reason: &str) {
        let taken = {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            let Some(lease) = guard.debug_lease.as_mut() else {
                return;
            };
            if lease.id != lease_id || lease.stopping {
                return;
            }
            lease.stopping = true;
            (lease.path.clone(), lease.tcl_port, lease.child.take())
        };
        let (path, tcl_port, child_opt) = taken;
        if let Some(child_arc) = child_opt {
            graceful_stop_openocd(&child_arc, tcl_port);
        }
        {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            if guard.debug_lease.as_ref().is_some_and(|l| l.id == lease_id) {
                guard.debug_lease = None;
            }
        }
        self.publish_all(
            "debug.closed",
            &json!({
                "path": path.to_string_lossy(),
                "sessionId": lease_id,
                "reason": reason,
            }),
        );
    }

    fn handle_debug_session_op(
        &self,
        ctx: &ClientContext,
        method: &str,
        args: &Value,
    ) -> Result<Value, RpcFailure> {
        let req_session = args.get("sessionId").and_then(Value::as_str);
        let ttl_ms = u64::try_from(self.debug_lease_ttl.as_millis()).unwrap_or(20_000);
        let lease_id = {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            let valid = guard.debug_lease.as_ref().is_some_and(|l| {
                Some(l.id.as_str()) == req_session && l.owner == ctx.id && !l.stopping
            });
            if !valid {
                return Err(RpcFailure::new(
                    "debugSession",
                    "调试会话已变化或属于另一窗口。",
                ));
            }
            let lease = guard.debug_lease.as_mut().expect("checked above");
            if method == "debugHeartbeat" {
                lease.expires_at_ms = now_ms() + ttl_ms;
                return Ok(json!({
                    "sessionId": lease.id,
                    "active": true,
                }));
            }
            lease.id.clone()
        };
        self.stop_debug(&lease_id, "用户结束调试");
        Ok(json!({ "released": true }))
    }

    // -------------------------------------------------------------------------
    // Editor Leases (`service.cjs:548-574`)
    // -------------------------------------------------------------------------

    fn handle_editor_method(
        &self,
        ctx: &ClientContext,
        method: &str,
        args: &Value,
    ) -> Result<Value, RpcFailure> {
        let project = canonicalize_arg_path(args.get("path"))?;
        let mut guard = self.state.lock().expect("coordinator state poisoned");
        match method {
            "reserveEditors" => {
                let busy = guard.reservations.contains_key(&project)
                    || guard.build_requests.contains_key(&project)
                    || guard.active_build_owner.is_some()
                    || guard
                        .debug_lease
                        .as_ref()
                        .is_some_and(|l| l.path == project);
                guard.editors.reserve_editors(&ctx.id, project, args, busy)
            }
            "releaseEditors" => Ok(guard.editors.release_editors(&ctx.id, &project, args)),
            "editorProtection" => guard.editors.editor_protection(&project, args, false),
            "assertEditorLease" => guard.editors.editor_protection(&project, args, true),
            "editorClose" => Ok(guard.editors.editor_close(&ctx.id, &project, args)),
            "editorPulse" => {
                let reserved = guard.reservations.contains_key(&project);
                guard
                    .editors
                    .editor_pulse(&ctx.id, &ctx.app, project, args, reserved)
            }
            _ => unreachable!("filtered editor methods"),
        }
    }

    fn wait_for_clean_editors(&self, project: &Path) -> Result<(), RpcFailure> {
        let deadline = Instant::now() + CLEAN_EDITOR_WAIT;
        loop {
            let check = self
                .state
                .lock()
                .expect("coordinator state poisoned")
                .editors
                .check_editors(project);
            match check {
                Ok(()) => return Ok(()),
                Err(err) => {
                    if Instant::now() >= deadline {
                        return Err(err);
                    }
                    thread::sleep(Duration::from_millis(50));
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // Cross-App Handoff (`linkInbox`, `linkOpen`, `linkAcknowledge`, `linkResult`)
    // -------------------------------------------------------------------------

    fn handle_link_inbox(&self, client_app: &str) -> Value {
        let folder = self.root.join("links");
        let Ok(entries) = fs::read_dir(&folder) else {
            return json!([]);
        };
        let now = now_ms();
        let mut list = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            if let Ok(rec) = read_json::<Value>(&path) {
                let target_ok = rec.get("target").and_then(Value::as_str) == Some(client_app);
                let state_ok = rec.get("state").and_then(Value::as_str) == Some("pending");
                let expires_ok = rec
                    .get("expires")
                    .and_then(Value::as_u64)
                    .is_some_and(|exp| exp > now);
                if target_ok && state_ok && expires_ok {
                    list.push(rec);
                }
            }
        }
        Value::Array(list)
    }

    fn handle_link_open(&self, args: &Value) -> Result<Value, RpcFailure> {
        let project = canonicalize_arg_path(args.get("path"))?;
        let target = args.get("target").and_then(Value::as_str).unwrap_or("");
        if !matches!(target, "nodu" | "dacir")
            || !project.join("nodu.json").exists()
            || !project.join("studio.project.json").exists()
        {
            return Err(RpcFailure::new("badLink", "只能交接已登记的联动工程。"));
        }

        let project_str = project.to_string_lossy().into_owned();
        let id = sha256_hex(format!("{project_str}{target}").as_bytes());
        let file = self.root.join("links").join(format!("{id}.json"));
        let now = now_ms();

        let existing = read_json::<Value>(&file).ok();
        let reuse = existing.as_ref().is_some_and(|rec| {
            rec.get("state").and_then(Value::as_str) == Some("pending")
                && rec
                    .get("expires")
                    .and_then(Value::as_u64)
                    .is_some_and(|exp| exp >= now)
        });
        let record = if let (true, Some(rec)) = (reuse, existing) {
            rec
        } else {
            let editor_client_id = {
                let guard = self.state.lock().expect("coordinator state poisoned");
                let peers: BTreeSet<String> = guard
                    .clients
                    .values()
                    .filter(|p| p.app == target && p.role == ClientRole::Desktop)
                    .map(|p| p.id.clone())
                    .collect();
                guard
                    .editors
                    .best_peer_editor_client_id(&peers, &project, now)
            };
            let mut rec_map = Map::new();
            rec_map.insert("id".to_owned(), json!(id));
            rec_map.insert("path".to_owned(), json!(project_str));
            rec_map.insert("target".to_owned(), json!(target));
            if let Some(ecid) = editor_client_id {
                rec_map.insert("editorClientId".to_owned(), json!(ecid));
            }
            rec_map.insert("state".to_owned(), json!("pending"));
            rec_map.insert("expires".to_owned(), json!(now + 120_000));
            let rec = Value::Object(rec_map);
            atomic_write_json(&file, &rec).map_err(RpcFailure::from)?;
            rec
        };

        self.publish_all("link.open", &record);

        let deadline = now_ms() + 12_000;
        let mut next_launch_ms = 0_u64;
        let mut attempts = 0_u32;

        loop {
            let latest: Value = read_json(&file).map_err(RpcFailure::from)?;
            match latest.get("state").and_then(Value::as_str) {
                Some("opened") => return Ok(latest),
                Some("rejected") => {
                    return Err(RpcFailure::new(
                        "appUnavailable",
                        "目标应用拒绝了工程交接，请查看对应应用的提示。",
                    ));
                }
                _ => {}
            }

            let cur_now = now_ms();
            if cur_now >= deadline {
                let mut rejected = latest.as_object().cloned().unwrap_or_default();
                rejected.insert("state".to_owned(), json!("rejected"));
                rejected.insert("error".to_owned(), json!("appNotReady"));
                let _ = atomic_write_json(&file, &Value::Object(rejected));
                return Err(RpcFailure::new(
                    "appUnavailable",
                    "目标应用尚未就绪，交接未完成；请检查应用后重新打开。",
                ));
            }

            let peer_ready = {
                let guard = self.state.lock().expect("coordinator state poisoned");
                guard.clients.values().any(|peer| {
                    peer.app == target
                        && peer.role == ClientRole::Desktop
                        && guard.editors.has_fresh_editor_for_owner(&peer.id, cur_now)
                })
            };

            if !peer_ready && cur_now >= next_launch_ms && attempts < 3 {
                let mut stripped = latest.as_object().cloned().unwrap_or_default();
                stripped.remove("editorClientId");
                let _ = atomic_write_json(&file, &Value::Object(stripped));
                if let Err(err) = launch_peer_application(&self.root, target) {
                    let mut rejected = latest.as_object().cloned().unwrap_or_default();
                    rejected.insert("state".to_owned(), json!("rejected"));
                    rejected.insert("error".to_owned(), json!(err.code()));
                    let _ = atomic_write_json(&file, &Value::Object(rejected));
                    return Err(err);
                }
                attempts += 1;
                next_launch_ms = now_ms() + if attempts == 1 { 3_000 } else { 4_000 };
            }

            thread::sleep(Duration::from_millis(100));
        }
    }

    fn handle_link_acknowledge(&self, client_app: &str, args: &Value) -> Result<Value, RpcFailure> {
        let id = args.get("id").and_then(Value::as_str).unwrap_or("");
        if !is_lower_hex(id, 64) {
            return Err(RpcFailure::new("badLink", "交接身份无效。"));
        }
        let file = self.root.join("links").join(format!("{id}.json"));
        let mut record: Value = read_json(&file).map_err(RpcFailure::from)?;
        if record.get("target").and_then(Value::as_str) != Some(client_app) {
            return Err(RpcFailure::new("badLink", "交接目标不匹配。"));
        }
        let accepted = args.get("accepted").and_then(Value::as_bool) == Some(true);
        if let Some(obj) = record.as_object_mut() {
            obj.insert(
                "state".to_owned(),
                json!(if accepted { "opened" } else { "rejected" }),
            );
        }
        atomic_write_json(&file, &record).map_err(RpcFailure::from)?;
        Ok(record)
    }

    fn handle_link_result(&self, args: &Value) -> Result<Value, RpcFailure> {
        let project = canonicalize_arg_path(args.get("path"))?;
        let project_str = project.to_string_lossy().into_owned();
        let file = self
            .root
            .join("results")
            .join(format!("{}.json", sha256_hex(project_str.as_bytes())));
        let Some(res_obj) = args.get("result").filter(|v| !v.is_null()) else {
            return Ok(read_json::<Value>(&file).unwrap_or(Value::Null));
        };
        let engine_id = res_obj
            .get("engineId")
            .and_then(Value::as_str)
            .unwrap_or("");
        let run_id = res_obj.get("runId").and_then(Value::as_str).unwrap_or("");
        let bin_sha = res_obj
            .get("binarySHA256")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !matches!(engine_id, "qemu" | "renode")
            || !is_lower_hex(run_id, 32)
            || !is_lower_hex(bin_sha, 64)
        {
            return Err(RpcFailure::new("badResult", "仿真结果身份无效。"));
        }
        let record = json!({
            "path": project_str,
            "runId": run_id,
            "engineId": engine_id,
            "elfSHA256": bin_sha,
            "status": res_obj.get("status"),
            "recordedAt": now_ms(),
        });
        atomic_write_json(&file, &record).map_err(RpcFailure::from)?;
        self.publish_all("link.result", &record);
        Ok(record)
    }

    // -------------------------------------------------------------------------
    // Linked Snapshot Build & Studio Project Status (`service.cjs:364-448, 589-600`)
    // -------------------------------------------------------------------------

    fn is_linked_build_stale(&self, project: &Path, result: &Value) -> bool {
        if result.get("stale").and_then(Value::as_bool) == Some(true) {
            return true;
        }
        let Ok(inp) = collect_linked_inputs(project, &self.core_root) else {
            return true;
        };
        if result.get("inputDigest").and_then(Value::as_str) != Some(&inp.digest) {
            return true;
        }
        self.state
            .lock()
            .expect("coordinator state poisoned")
            .editors
            .check_editors(project)
            .is_err()
    }

    fn handle_linked_build(
        self: &Arc<Self>,
        ctx: &ClientContext,
        args: &Value,
    ) -> Result<Value, RpcFailure> {
        let project = canonicalize_arg_path(args.get("path"))?;
        let project_str = project.to_string_lossy().into_owned();

        {
            let guard = self.state.lock().expect("coordinator state poisoned");
            if guard
                .debug_lease
                .as_ref()
                .is_some_and(|l| l.path == project)
            {
                return Err(RpcFailure::new("debugBusy", "请先结束当前工程的在线调试。"));
            }
        }

        self.wait_for_clean_editors(&project)?;

        {
            let guard = self.state.lock().expect("coordinator state poisoned");
            if guard.editors.active_lease(&project, now_ms()).is_some() {
                return Err(RpcFailure::new(
                    "editorBusy",
                    "工程正在受保护的编辑事务中，请稍后编译。",
                ));
            }
        }

        if let Some(studio_inputs) = args.get("studioInputs").and_then(Value::as_object) {
            for (name, expected_val) in studio_inputs {
                let Some(expected) = expected_val.as_str() else {
                    return Err(RpcFailure::new("badInput", "Studio 输入清单无效。"));
                };
                if name.contains("..")
                    || Path::new(name).is_absolute()
                    || !is_lower_hex(expected, 64)
                {
                    return Err(RpcFailure::new("badInput", "Studio 输入清单无效。"));
                }
                let file = project.join(name);
                let lstat = fs::symlink_metadata(&file).map_err(|_| {
                    RpcFailure::new("sourceChanged", "Studio 快照与当前工程不一致。")
                })?;
                let canon_file = fs::canonicalize(&file).map_err(|_| {
                    RpcFailure::new("sourceChanged", "Studio 快照与当前工程不一致。")
                })?;
                if lstat.file_type().is_symlink()
                    || !canon_file.starts_with(&project)
                    || canon_file == project
                {
                    return Err(RpcFailure::new(
                        "sourceChanged",
                        "Studio 快照与当前工程不一致。",
                    ));
                }
                let raw = fs::read(&file).map_err(|_| {
                    RpcFailure::new("sourceChanged", "Studio 快照与当前工程不一致。")
                })?;
                let canon_bytes = canonical_input(name, &raw)?;
                if sha256_hex(&canon_bytes) != expected {
                    return Err(RpcFailure::new(
                        "sourceChanged",
                        "Studio 快照与当前工程不一致。",
                    ));
                }
            }
        }

        if let Some(expected_digest) = args.get("expectedInputDigest").and_then(Value::as_str) {
            let opened = self.call_sidecar("openProject", &json!({ "path": project_str }))?;
            if opened.get("inputDigest").and_then(Value::as_str) != Some(expected_digest) {
                return Err(RpcFailure::new(
                    "keilInputsChanged",
                    "Keil 检查后工程输入已变化，请重新编译。",
                ));
            }
        }

        let input = collect_linked_inputs(&project, &self.core_root)?;
        let toolkit_path = self
            .state
            .lock()
            .expect("coordinator state poisoned")
            .toolkit
            .current_toolkit
            .clone();
        let toolkit_digest =
            file_hash(&toolkit_path.join("toolkit.json")).map_err(RpcFailure::from)?;
        let job_key =
            sha256_hex(format!("{project_str}{}{toolkit_digest}", input.digest).as_bytes());

        let shared_job = {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            if let Some(existing_job) = guard.jobs.get(&job_key).cloned() {
                if let Some(req) = guard.build_requests.get_mut(&project) {
                    req.subscribers.insert(ctx.id.clone());
                }
                drop(guard);
                return existing_job.wait();
            }
            if guard.reservations.contains_key(&project) {
                return Err(RpcFailure::new("buildBusy", "该工程正在准备另一构建。"));
            }
            let job = Arc::new(SharedBuildJob::default());
            guard.reservations.insert(project.clone(), uuid_v4());
            let mut subs = BTreeSet::new();
            subs.insert(ctx.id.clone());
            guard.build_requests.insert(
                project.clone(),
                ActiveLinkedBuildRequest {
                    owner: ctx.id.clone(),
                    subscribers: subs,
                    cancelled: false,
                    native_build_id: None,
                    log_path: None,
                },
            );
            guard.jobs.insert(job_key.clone(), Arc::clone(&job));
            job
        };

        let proj_hash = sha256_hex(project_str.as_bytes());
        let current_file = self.root.join("projects").join(format!("{proj_hash}.json"));
        let input_digest = input.digest.clone();

        let outcome = self.execute_linked_build_task(
            ctx,
            &project,
            &project_str,
            &proj_hash,
            &current_file,
            &input,
            &toolkit_digest,
            args,
        );

        if let Err(err) = &outcome {
            let _ = atomic_write_json(
                &current_file,
                &json!({
                    "ok": false,
                    "state": "failed",
                    "projectPath": project_str,
                    "inputDigest": input_digest,
                    "error": err.message(),
                }),
            );
        }

        {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            guard.reservations.remove(&project);
            guard.jobs.remove(&job_key);
            guard.build_requests.remove(&project);
        }

        shared_job.complete(outcome.clone());
        outcome
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "internal helper carrying pre-validated snapshot build identifiers"
    )]
    fn execute_linked_build_task(
        self: &Arc<Self>,
        ctx: &ClientContext,
        project: &Path,
        project_str: &str,
        proj_hash: &str,
        current_file: &Path,
        input: &crate::linked_build::LinkedInputs,
        toolkit_digest: &str,
        args: &Value,
    ) -> Result<Value, RpcFailure> {
        if current_file.exists()
            && let Ok(previous) = read_json::<Value>(current_file)
            && previous.get("ok").and_then(Value::as_bool) == Some(true)
            && let Some(prev_bid) = previous.get("buildId").and_then(Value::as_str)
        {
            let hist_file = self
                .root
                .join("build-history")
                .join(proj_hash)
                .join(format!("{prev_bid}.json"));
            let _ = atomic_write_json(&hist_file, &previous);
        }

        atomic_write_json(
            current_file,
            &json!({
                "ok": false,
                "state": "building",
                "inputDigest": input.digest,
                "projectPath": project_str,
            }),
        )
        .map_err(RpcFailure::from)?;

        let status = self.call_sidecar("openProject", &json!({ "path": project_str }))?;
        if status.get("trusted").and_then(Value::as_bool) != Some(true) {
            return Err(RpcFailure::new(
                "untrusted",
                "请在 Nodu 中确认信任工程后编译。",
            ));
        }

        let dir = self
            .root
            .join("workspaces")
            .join(&proj_hash[..24])
            .join(&toolkit_digest[..16])
            .join(&self.identity.core[..16])
            .join("project");
        fs::create_dir_all(&dir).map_err(|e| RpcFailure::internal(e.to_string()))?;

        let inputs_index_file = dir.join(".inputs.json");
        let previous_hashes: HashMap<String, String> =
            read_json(&inputs_index_file).unwrap_or_default();
        for old_name in previous_hashes.keys() {
            if !input.files.contains_key(old_name) {
                let _ = fs::remove_file(dir.join(old_name));
            }
        }
        for (name, data) in &input.files {
            if previous_hashes.get(name) != input.hashes.get(name) {
                let out_file = dir.join(name);
                if let Some(parent) = out_file.parent() {
                    fs::create_dir_all(parent).map_err(|e| RpcFailure::internal(e.to_string()))?;
                }
                fs::write(&out_file, data).map_err(|e| RpcFailure::internal(e.to_string()))?;
            }
        }
        atomic_write_json(&inputs_index_file, &input.hashes).map_err(RpcFailure::from)?;

        self.state
            .lock()
            .expect("coordinator state poisoned")
            .editors
            .check_editors(project)?;
        if collect_linked_inputs(project, &self.core_root)?.digest != input.digest {
            return Err(RpcFailure::new("sourceChanged", "创建快照时工程发生变化。"));
        }

        let dir_str = dir.to_string_lossy().into_owned();
        self.state
            .lock()
            .expect("coordinator state poisoned")
            .snapshot_origins
            .insert(dir_str.clone(), project_str.to_owned());

        self.call_sidecar("trustProject", &json!({ "path": dir_str }))?;

        // Serialized `buildQueue` critical section (`service.cjs:420-428`).
        let mut result = {
            let _build_guard = self
                .linked_build_gate
                .lock()
                .expect("linked build gate poisoned");

            let is_cancelled = self
                .state
                .lock()
                .expect("coordinator state poisoned")
                .build_requests
                .get(project)
                .is_some_and(|r| r.cancelled);
            if is_cancelled {
                return Err(RpcFailure::new("cancelled", "构建已取消。"));
            }

            if let Some(expected_digest) = args.get("expectedInputDigest").and_then(Value::as_str) {
                let latest = self.call_sidecar("openProject", &json!({ "path": project_str }))?;
                if latest.get("inputDigest").and_then(Value::as_str) != Some(expected_digest) {
                    return Err(RpcFailure::new(
                        "keilInputsChanged",
                        "等待编译期间工程输入已变化，请重新编译。",
                    ));
                }
            }

            {
                let mut guard = self.state.lock().expect("coordinator state poisoned");
                if guard.active_build_owner.is_some() {
                    return Err(RpcFailure::new("buildBusy", "另一构建正在执行，请重试。"));
                }
                guard.active_build_owner = Some(ctx.id.clone());
                guard.active_build_project = Some(project.to_path_buf());
            }

            let clean = args.get("clean").and_then(Value::as_bool) == Some(true);
            let build_res = self.call_sidecar("build", &json!({ "path": dir_str, "clean": clean }));

            {
                let mut guard = self.state.lock().expect("coordinator state poisoned");
                guard.active_build_owner = None;
                guard.active_build_project = None;
            }
            build_res?
        };

        let snapshot_prefix = format!("{dir_str}{}", std::path::MAIN_SEPARATOR);
        let project_prefix = format!("{project_str}{}", std::path::MAIN_SEPARATOR);
        if let Some(diags) = result.get_mut("diagnostics").and_then(Value::as_array_mut) {
            for diag in diags {
                if let Some(abs) = diag.get("absolute").and_then(Value::as_str) {
                    let rewritten = abs.replace(&snapshot_prefix, &project_prefix);
                    if let Some(obj) = diag.as_object_mut() {
                        obj.insert("absolute".to_owned(), Value::String(rewritten));
                    }
                }
            }
        }

        let recorded_log_path = self
            .state
            .lock()
            .expect("coordinator state poisoned")
            .build_requests
            .get(project)
            .and_then(|r| r.log_path.clone());
        if let Some(lp) = recorded_log_path
            && lp.exists()
            && let Ok(log_sha) = file_hash(&lp)
            && let Some(obj) = result.as_object_mut()
        {
            obj.insert("logPath".to_owned(), json!(lp.to_string_lossy()));
            obj.insert("logSHA256".to_owned(), json!(log_sha));
        }

        let editors_clean = self
            .state
            .lock()
            .expect("coordinator state poisoned")
            .editors
            .check_editors(project)
            .is_ok();
        let post_digest_matches = collect_linked_inputs(project, &self.core_root)
            .is_ok_and(|after| after.digest == input.digest);
        let already_stale = result
            .get("stale")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let is_stale = already_stale || !post_digest_matches || !editors_clean;

        if let Some(obj) = result.as_object_mut() {
            obj.insert("inputDigest".to_owned(), json!(input.digest));
            obj.insert("toolkitDigest".to_owned(), json!(toolkit_digest));
            obj.insert("projectPath".to_owned(), json!(project_str));
            obj.insert("snapshotPath".to_owned(), json!(dir_str));
            obj.insert("stale".to_owned(), json!(is_stale));
        }

        let build_ok = result.get("ok").and_then(Value::as_bool) == Some(true);
        let artifact_opt = result.get("artifact").filter(|v| !v.is_null()).cloned();
        if build_ok && let Some(artifact) = artifact_opt {
            let bundle = artifact
                .get("bundleSha256")
                .and_then(Value::as_str)
                .unwrap_or("");
            let origin = dir.join(".nodu").join("artifacts").join(bundle);
            let destination = self.root.join("artifacts").join(bundle);
            fs::create_dir_all(&destination).map_err(|e| RpcFailure::internal(e.to_string()))?;
            for name in [
                "firmware.elf",
                "firmware.bin",
                "firmware.hex",
                "firmware.map",
            ] {
                let data = fs::read(origin.join(name))
                    .map_err(|e| RpcFailure::internal(format!("读取构建产物失败：{e}")))?;
                let out = destination.join(name);
                if out.exists() {
                    let existing =
                        fs::read(&out).map_err(|e| RpcFailure::internal(e.to_string()))?;
                    if sha256_hex(&existing) != sha256_hex(&data) {
                        return Err(RpcFailure::new(
                            "artifactConflict",
                            "已登记产物内容被修改。",
                        ));
                    }
                }
                fs::write(&out, &data).map_err(|e| RpcFailure::internal(e.to_string()))?;
            }
            let art_json = destination.join("artifact.json");
            if !art_json.exists() {
                atomic_write_json(&art_json, &artifact).map_err(RpcFailure::from)?;
            }
            if let Some(build_id) = result.get("buildId").and_then(Value::as_str) {
                let manifest_out = self
                    .root
                    .join("build-manifests")
                    .join(proj_hash)
                    .join(format!("{build_id}.json"));
                atomic_write_json(&manifest_out, &artifact).map_err(RpcFailure::from)?;
            }
            if let Some(obj) = result.as_object_mut() {
                obj.insert(
                    "bundlePath".to_owned(),
                    json!(destination.to_string_lossy()),
                );
            }
            atomic_write_json(current_file, &result).map_err(RpcFailure::from)?;
        } else if !build_ok {
            atomic_write_json(current_file, &result).map_err(RpcFailure::from)?;
        }

        self.publish_all("link.build", &result);
        Ok(result)
    }

    fn handle_cancel(
        self: &Arc<Self>,
        ctx: &ClientContext,
        args: &Value,
    ) -> Result<Value, RpcFailure> {
        let queue = args.get("queue").and_then(Value::as_str).unwrap_or("");
        if queue == "build" {
            let requested_project = args
                .get("path")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .and_then(|p| fs::canonicalize(p).ok());
            let forward_to_sidecar = {
                let mut guard = self.state.lock().expect("coordinator state poisoned");
                for (proj, req) in &mut guard.build_requests {
                    if req.owner == ctx.id && requested_project.as_ref().is_none_or(|rp| rp == proj)
                    {
                        req.cancelled = true;
                    }
                }
                if let Some(rp) = &requested_project
                    && guard.active_build_project.as_ref() != Some(rp)
                {
                    return Ok(json!({ "cancelled": true }));
                }
                if let Some(owner) = &guard.active_build_owner
                    && owner != &ctx.id
                {
                    return Err(RpcFailure::new("notOwner", "该编译由另一应用发起。"));
                }
                guard.active_build_owner.as_deref() == Some(ctx.id.as_str())
            };
            return if forward_to_sidecar {
                self.call_sidecar("cancel", args)
            } else {
                Ok(json!({ "cancelled": true }))
            };
        }

        if queue == "device" {
            let forward_to_sidecar = {
                let guard = self.state.lock().expect("coordinator state poisoned");
                let owner = guard
                    .active_device_owner
                    .as_deref()
                    .or_else(|| guard.debug_lease.as_ref().map(|l| l.owner.as_str()));
                if let Some(o) = owner
                    && o != ctx.id
                {
                    return Err(RpcFailure::new("notOwner", "该设备操作由另一会话发起。"));
                }
                owner == Some(ctx.id.as_str())
            };
            return if forward_to_sidecar {
                self.call_sidecar("cancel", args)
            } else {
                Ok(json!({ "cancelled": true }))
            };
        }

        self.call_sidecar("cancel", args)
    }

    fn handle_studio_open_project(self: &Arc<Self>, args: &Value) -> Result<Value, RpcFailure> {
        let mut status = self.call_sidecar("openProject", args)?;
        if let Some(obj) = status.as_object_mut() {
            obj.insert("currentBuild".to_owned(), Value::Null);
            obj.insert("buildStale".to_owned(), Value::Bool(true));
        }
        let Ok(project) = canonicalize_arg_path(args.get("path")) else {
            return Ok(status);
        };
        let proj_str = project.to_string_lossy().into_owned();
        let proj_file = self
            .root
            .join("projects")
            .join(format!("{}.json", sha256_hex(proj_str.as_bytes())));
        if let Ok(last) = read_json::<Value>(&proj_file)
            && last.get("ok").and_then(Value::as_bool) == Some(true)
        {
            if let Some(snap) = last.get("snapshotPath").and_then(Value::as_str) {
                self.state
                    .lock()
                    .expect("coordinator state poisoned")
                    .snapshot_origins
                    .insert(snap.to_owned(), proj_str);
            }
            let stale = self.is_linked_build_stale(&project, &last);
            if let Some(obj) = status.as_object_mut() {
                obj.insert(
                    "currentBuild".to_owned(),
                    json!({
                        "bundle": last.get("artifact").and_then(|a| a.get("bundleSha256")),
                        "buildId": last.get("buildId"),
                    }),
                );
                obj.insert("buildStale".to_owned(), Value::Bool(stale));
            }
        }
        Ok(status)
    }

    fn prepare_studio_flash(&self, args: &Value) -> Result<Value, RpcFailure> {
        let project = canonicalize_arg_path(args.get("path"))?;
        self.state
            .lock()
            .expect("coordinator state poisoned")
            .editors
            .check_editors(&project)?;
        let proj_str = project.to_string_lossy().into_owned();
        let proj_file = self
            .root
            .join("projects")
            .join(format!("{}.json", sha256_hex(proj_str.as_bytes())));
        let last: Value = read_json(&proj_file).map_err(RpcFailure::from)?;
        let last_stale = last.get("stale").and_then(Value::as_bool).unwrap_or(false);
        let current_digest = collect_linked_inputs(&project, &self.core_root)?.digest;
        let last_digest = last.get("inputDigest").and_then(Value::as_str);
        let last_bundle = last
            .get("artifact")
            .and_then(|a| a.get("bundleSha256"))
            .and_then(Value::as_str);
        let req_bundle = args.get("bundle").and_then(Value::as_str);
        if last_stale
            || last_digest != Some(&current_digest)
            || req_bundle != last_bundle
            || req_bundle.is_none()
        {
            return Err(RpcFailure::new(
                "staleBuild",
                "源码或固件已变化，请重新编译。",
            ));
        }
        let snapshot_path = last
            .get("snapshotPath")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        self.state
            .lock()
            .expect("coordinator state poisoned")
            .snapshot_origins
            .insert(snapshot_path.clone(), proj_str);
        let mut updated = args.as_object().cloned().unwrap_or_default();
        updated.insert("path".to_owned(), Value::String(snapshot_path));
        Ok(Value::Object(updated))
    }

    fn handle_build_result(&self, args: &Value) -> Result<Value, RpcFailure> {
        let project = canonicalize_arg_path(args.get("path"))?;
        let proj_str = project.to_string_lossy().into_owned();
        let proj_file = self
            .root
            .join("projects")
            .join(format!("{}.json", sha256_hex(proj_str.as_bytes())));
        let mut result: Value = read_json(&proj_file).map_err(RpcFailure::from)?;
        let stale = self.is_linked_build_stale(&project, &result);
        if let Some(obj) = result.as_object_mut() {
            obj.insert("stale".to_owned(), Value::Bool(stale));
        }
        Ok(result)
    }

    // -------------------------------------------------------------------------
    // Shared Serial Monitor (`service.cjs:601-607, 633-651`)
    // -------------------------------------------------------------------------

    fn handle_serial_method(
        self: &Arc<Self>,
        ctx: &ClientContext,
        method: &str,
        args: &Value,
    ) -> Result<Value, RpcFailure> {
        match method {
            "monitorStatus" => {
                let guard = self.state.lock().expect("coordinator state poisoned");
                Ok(guard
                    .monitor
                    .as_ref()
                    .map_or_else(SerialMonitor::closed_status, |m| m.status_for(&ctx.id)))
            }
            "openMonitor" => self.handle_open_monitor(ctx, args),
            "resumeMonitor" => self.handle_resume_monitor(ctx, args),
            "takeMonitorControl" => {
                let confirm = args.get("confirm").and_then(Value::as_bool) == Some(true);
                let (status, subs) = {
                    let mut guard = self.state.lock().expect("coordinator state poisoned");
                    let Some(mon) = guard.monitor.as_mut() else {
                        return Err(RpcFailure::new("notSubscribed", "请先连接共享串口。"));
                    };
                    if !mon.subscribers.contains(&ctx.id) {
                        return Err(RpcFailure::new("notSubscribed", "请先连接共享串口。"));
                    }
                    if let Some(owner) = &mon.owner_id
                        && owner != &ctx.id
                        && !confirm
                    {
                        return Err(RpcFailure::new(
                            "handoverRequired",
                            "请明确确认接管串口发送。",
                        ));
                    }
                    mon.owner_id = Some(ctx.id.clone());
                    (mon.status_for(&ctx.id), mon.subscribers.clone())
                };
                self.publish_to_ids("monitor.owner", &json!({ "owner": ctx.id }), &subs);
                Ok(status)
            }
            "readSerial" => {
                let guard = self.state.lock().expect("coordinator state poisoned");
                let Some(mon) = guard.monitor.as_ref() else {
                    return Err(RpcFailure::new("sessionChanged", "串口会话已变化。"));
                };
                mon.read_cursor(&ctx.id, args)
            }
            "writeMonitor" => self.handle_write_monitor(ctx, args),
            "closeMonitor" => {
                self.detach_serial_subscriber(&ctx.id)?;
                Ok(json!({ "closed": true }))
            }
            _ => unreachable!("filtered serial methods"),
        }
    }

    fn handle_open_monitor(
        self: &Arc<Self>,
        ctx: &ClientContext,
        args: &Value,
    ) -> Result<Value, RpcFailure> {
        if self
            .state
            .lock()
            .expect("coordinator state poisoned")
            .arduino
            .is_some()
        {
            return Err(RpcFailure::new(
                "deviceBusy",
                "Arduino 上传期间不能打开新串口。",
            ));
        }
        let (port, baud) = validate_serial_open_args(args)?;
        let ports = self.call_sidecar("listPorts", &json!({}))?;
        let exists = ports.as_array().is_some_and(|arr| {
            arr.iter().any(|item| {
                item.get("path")
                    .and_then(Value::as_str)
                    .is_some_and(|p| normalize_port_key(p) == port)
            })
        });
        if !exists {
            return Err(RpcFailure::new("noPort", "请选择当前检测到的串口。"));
        }

        let mut forwarded = args.as_object().cloned().unwrap_or_default();
        forwarded.insert("port".to_owned(), Value::String(port.clone()));

        {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            if let Some(mon) = guard.monitor.as_mut()
                && !mon.subscribers.is_empty()
            {
                if mon.port != port || mon.baud != baud {
                    return Err(RpcFailure::new(
                        "portBusy",
                        "共享串口已连接到另一端口或波特率。",
                    ));
                }
                mon.subscribers.insert(ctx.id.clone());
                let mut status = mon
                    .status_for(&ctx.id)
                    .as_object()
                    .cloned()
                    .unwrap_or_default();
                status.insert("shared".to_owned(), Value::Bool(true));
                return Ok(Value::Object(status));
            }

            let proj_path = args
                .get("path")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .and_then(|p| fs::canonicalize(p).ok());
            guard.monitor = Some(SerialMonitor::new(
                &self.root,
                port,
                baud,
                proj_path,
                ctx.id.clone(),
                self.serial_log_limit,
            )?);
        }

        match self.call_sidecar("openMonitor", &Value::Object(forwarded)) {
            Ok(native_res) => {
                let mut guard = self.state.lock().expect("coordinator state poisoned");
                let mut merged = native_res.as_object().cloned().unwrap_or_default();
                if let Some(mon) = guard.monitor.as_mut() {
                    mon.state = MonitorState::Open;
                    if let Some(st_obj) = mon.status_for(&ctx.id).as_object() {
                        for (k, v) in st_obj {
                            merged.insert(k.clone(), v.clone());
                        }
                    }
                }
                Ok(Value::Object(merged))
            }
            Err(err) => {
                let mut guard = self.state.lock().expect("coordinator state poisoned");
                if let Some(mon) = guard.monitor.as_mut() {
                    mon.state = MonitorState::Error;
                }
                Err(err)
            }
        }
    }

    fn handle_resume_monitor(
        self: &Arc<Self>,
        ctx: &ClientContext,
        args: &Value,
    ) -> Result<Value, RpcFailure> {
        let confirm = args.get("confirm").and_then(Value::as_bool) == Some(true);
        let (prev_id, port, baud) = {
            let guard = self.state.lock().expect("coordinator state poisoned");
            let Some(mon) = guard.monitor.as_ref() else {
                return Err(RpcFailure::new(
                    "confirmationRequired",
                    "恢复 BOOT 设置并复位后再继续。",
                ));
            };
            if !confirm || !mon.subscribers.contains(&ctx.id) {
                return Err(RpcFailure::new(
                    "confirmationRequired",
                    "恢复 BOOT 设置并复位后再继续。",
                ));
            }
            (mon.id.clone(), mon.port.clone(), mon.baud)
        };
        self.call_sidecar("openMonitor", &json!({ "port": port, "baud": baud }))?;
        let mut guard = self.state.lock().expect("coordinator state poisoned");
        let Some(mon) = guard.monitor.as_mut() else {
            return Ok(SerialMonitor::closed_status());
        };
        if mon.id == prev_id {
            mon.rotate(&self.root);
        }
        mon.state = MonitorState::Open;
        Ok(mon.status_for(&ctx.id))
    }

    fn handle_write_monitor(
        self: &Arc<Self>,
        ctx: &ClientContext,
        args: &Value,
    ) -> Result<Value, RpcFailure> {
        let data = validate_serial_write_data(args)?;
        let tx_id = uuid_v4();
        let (session_id, rx_offset) = {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            let Some(mon) = guard.monitor.as_mut() else {
                return Err(RpcFailure::new(
                    "readOnly",
                    "当前应用仅监视串口，请先接管发送。",
                ));
            };
            if mon.owner_id.as_deref() != Some(ctx.id.as_str()) {
                return Err(RpcFailure::new(
                    "readOnly",
                    "当前应用仅监视串口，请先接管发送。",
                ));
            }
            let rx_off = mon.end_offset;
            let sess = mon.id.clone();
            mon.append_log(
                &self.root,
                &json!({
                    "direction": "tx-intent",
                    "txId": tx_id,
                    "data": data,
                    "rxOffset": rx_off,
                    "at": now_ms(),
                }),
                None,
            );
            (sess, rx_off)
        };

        match self.call_sidecar_serial_tx("writeMonitor", args) {
            Ok(res) => {
                {
                    let mut guard = self.state.lock().expect("coordinator state poisoned");
                    if let Some(mon) = guard.monitor.as_mut() {
                        mon.append_log(
                            &self.root,
                            &json!({
                                "direction": "tx-result",
                                "txId": tx_id,
                                "sent": res.get("sent"),
                                "at": now_ms(),
                            }),
                            None,
                        );
                    }
                }
                let mut merged = res.as_object().cloned().unwrap_or_default();
                merged.insert("txId".to_owned(), json!(tx_id));
                merged.insert("sessionId".to_owned(), json!(session_id));
                merged.insert("rxOffset".to_owned(), json!(rx_offset));
                Ok(Value::Object(merged))
            }
            Err(err) => {
                let mut guard = self.state.lock().expect("coordinator state poisoned");
                if let Some(mon) = guard.monitor.as_mut() {
                    mon.append_log(
                        &self.root,
                        &json!({
                            "direction": "tx-unknown",
                            "txId": tx_id,
                            "at": now_ms(),
                        }),
                        None,
                    );
                }
                Err(err)
            }
        }
    }

    fn detach_serial_subscriber(self: &Arc<Self>, client_id: &str) -> Result<(), RpcFailure> {
        let should_close_native = {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            let Some(mon) = guard.monitor.as_mut() else {
                return Ok(());
            };
            if !mon.subscribers.remove(client_id) {
                return Ok(());
            }
            if mon.owner_id.as_deref() == Some(client_id) {
                mon.owner_id = None;
            }
            mon.subscribers.is_empty()
        };

        if should_close_native {
            let close_res = self.call_sidecar("closeMonitor", &json!({}));
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            if let Some(mut mon) = guard.monitor.take() {
                if mon.subscribers.is_empty() {
                    mon.state = MonitorState::Closed;
                    mon.index_dirty = true;
                    mon.flush_index(&self.root);
                } else {
                    guard.monitor = Some(mon);
                }
            }
            close_res?;
        }
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Device Operations & Idempotent Operation Journal (`service.cjs:608-632, 654-686`)
    // -------------------------------------------------------------------------

    fn handle_board_status(&self, args: &Value) -> Result<Value, RpcFailure> {
        let op_id = args
            .get("operationId")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !is_lower_hex(op_id, 32) && arduino::valid_id(op_id) {
            let receipt = self
                .root
                .join("arduino-operations")
                .join(format!("{}.json", sha256_hex(op_id.as_bytes())));
            if receipt.is_file() {
                let mut record: Value = read_json(&receipt)?;
                record["kind"] = json!("arduinoUpload");
                return Ok(record);
            }
        }
        if !is_lower_hex(op_id, 32) {
            return Err(RpcFailure::new("badRequest", "操作身份无效。"));
        }
        let native_op = self
            .root
            .join("native")
            .join("stm32")
            .join("dacir-bridge")
            .join("operations")
            .join(op_id)
            .join("operation.json");
        let intent_op = self.root.join("intents").join(format!("{op_id}.json"));
        let mut record: Value = read_json(&native_op)
            .or_else(|_| read_json(&intent_op))
            .map_err(RpcFailure::from)?;
        self.normalize_operation_state(op_id, &mut record);
        Ok(record)
    }

    fn normalize_operation_state(&self, op_id: &str, record: &mut Value) {
        let state = record.get("state").and_then(Value::as_str);
        if matches!(state, Some("started" | "dispatching")) {
            let active = self
                .state
                .lock()
                .expect("coordinator state poisoned")
                .device_operations
                .contains_key(op_id);
            if let Some(obj) = record.as_object_mut() {
                obj.insert(
                    "state".to_owned(),
                    json!(if active { "running" } else { "unknown" }),
                );
            }
        }
    }

    fn handle_cancel_operation(
        self: &Arc<Self>,
        ctx: &ClientContext,
        args: &Value,
    ) -> Result<Value, RpcFailure> {
        let op_id = args
            .get("operationId")
            .and_then(Value::as_str)
            .unwrap_or("");
        let is_owner = self
            .state
            .lock()
            .expect("coordinator state poisoned")
            .device_operations
            .get(op_id)
            .is_some_and(|owner| owner == &ctx.id);
        if !is_owner {
            return Err(RpcFailure::new("notOwner", "只能停止本会话的操作。"));
        }
        self.call_sidecar("cancel", &json!({ "queue": "device" }))
    }

    fn handle_board_history(&self) -> Value {
        let mut records: HashMap<String, (u64, Value)> = HashMap::new();
        let intents_dir = self.root.join("intents");
        let native_ops_dir = self
            .root
            .join("native")
            .join("stm32")
            .join("dacir-bridge")
            .join("operations");

        for (folder, is_native) in [(intents_dir, false), (native_ops_dir, true)] {
            let Ok(entries) = fs::read_dir(&folder) else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                let id = if is_native {
                    name.clone()
                } else {
                    name.strip_suffix(".json").unwrap_or(&name).to_owned()
                };
                if !is_lower_hex(&id, 32) {
                    continue;
                }
                let file = if is_native {
                    folder.join(&id).join("operation.json")
                } else {
                    folder.join(&name)
                };
                let Ok(mut record) = read_json::<Value>(&file) else {
                    continue;
                };
                self.normalize_operation_state(&id, &mut record);
                let updated_ms = fs::metadata(&file)
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .and_then(|d| u64::try_from(d.as_millis()).ok())
                    .unwrap_or(0);
                if let Some(obj) = record.as_object_mut() {
                    obj.insert("updatedAt".to_owned(), json!(updated_ms));
                }
                records.insert(id, (updated_ms, record));
            }
        }

        if let Ok(entries) = fs::read_dir(self.root.join("arduino-operations")) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_none_or(|ext| ext != "json") {
                    continue;
                }
                let Ok(mut record) = read_json::<Value>(&path) else {
                    continue;
                };
                let Some(id) = record["operationId"].as_str().map(str::to_owned) else {
                    continue;
                };
                let updated = record["createdAt"].as_u64().unwrap_or(0);
                if let Some(obj) = record.as_object_mut() {
                    obj.remove("output");
                    obj.remove("signature");
                    obj.insert("updatedAt".into(), json!(updated));
                    obj.insert("kind".into(), json!("arduinoUpload"));
                }
                records.insert(format!("arduino:{id}"), (updated, record));
            }
        }
        let mut sorted: Vec<(u64, Value)> = records.into_values().collect();
        sorted.sort_by_key(|a| std::cmp::Reverse(a.0));
        Value::Array(sorted.into_iter().map(|(_, v)| v).collect())
    }

    fn handle_device_operation(
        self: &Arc<Self>,
        ctx: &ClientContext,
        method: &str,
        args: &Value,
    ) -> Result<Value, RpcFailure> {
        match self.prepare_device_operation(ctx, method, args)? {
            PreparedDeviceOp::AlreadyRecorded(existing) => Ok(existing),
            PreparedDeviceOp::Ready(prepared) => self.run_prepared_device_operation(&prepared),
        }
    }

    fn prepare_device_operation(
        self: &Arc<Self>,
        ctx: &ClientContext,
        method: &str,
        args: &Value,
    ) -> Result<PreparedDeviceOp, RpcFailure> {
        let _admission = self
            .device_admission
            .lock()
            .expect("device admission poisoned");
        {
            let guard = self.state.lock().expect("coordinator state poisoned");
            if guard.debug_lease.is_some() {
                return Err(RpcFailure::new(
                    "debugBusy",
                    "ST-LINK 正在在线调试，请先结束调试。",
                ));
            }
        }

        if method == "flashImage" {
            let valid_proj = args
                .get("projectPath")
                .and_then(Value::as_str)
                .is_some_and(|p| {
                    Path::new(p).is_absolute() && Path::new(p).join("nodu.json").exists()
                });
            if !valid_proj {
                return Err(RpcFailure::new(
                    "projectRequired",
                    "烧写映像需要联动工程目录 projectPath，以便检查 Flash 末尾保留区。",
                ));
            }
        }

        let device_project = args
            .get("projectPath")
            .or_else(|| args.get("path"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .and_then(|p| fs::canonicalize(p).ok());

        {
            let guard = self.state.lock().expect("coordinator state poisoned");
            if let Some(dp) = &device_project
                && guard.editors.active_lease(dp, now_ms()).is_some()
            {
                return Err(RpcFailure::new(
                    "editorBusy",
                    "工程正在保存配置，请稍后操作设备。",
                ));
            }
            if let Some(owner) = &guard.active_device_owner
                && owner != &ctx.id
            {
                return Err(RpcFailure::new("deviceBusy", "另一会话正在操作实体设备。"));
            }
        }

        let mut effective_args = args.clone();
        if matches!(method, "flash" | "restore") && effective_args.get("operationId").is_none() {
            effective_args["operationId"] = json!(uuid_v4().replace('-', ""));
        }
        let is_uart = effective_args.get("method").and_then(Value::as_str) == Some("uart");
        if is_uart {
            let Some(req_port) = effective_args.get("port").and_then(Value::as_str) else {
                return Err(RpcFailure::new("noPort", "请选择当前检测到的 ISP 串口。"));
            };
            let norm_port = normalize_port_key(req_port);
            let ports = self.call_sidecar("listPorts", &json!({}))?;
            let found = ports.as_array().is_some_and(|arr| {
                arr.iter().any(|item| {
                    item.get("path")
                        .and_then(Value::as_str)
                        .is_some_and(|p| normalize_port_key(p) == norm_port)
                })
            });
            if !found {
                return Err(RpcFailure::new("noPort", "请选择当前检测到的 ISP 串口。"));
            }
            if let Some(obj) = effective_args.as_object_mut() {
                obj.insert("port".to_owned(), Value::String(norm_port));
            }
        }

        if method != "inspectBoard"
            && let Some(proj_path_str) = effective_args.get("projectPath").and_then(Value::as_str)
            && !proj_path_str.is_empty()
        {
            let canon_proj =
                fs::canonicalize(proj_path_str).map_err(|e| RpcFailure::internal(e.to_string()))?;
            self.state
                .lock()
                .expect("coordinator state poisoned")
                .editors
                .check_editors(&canon_proj)?;
        }

        let op_id_opt = effective_args
            .get("operationId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let mut intent_record: Option<(PathBuf, Value)> = None;

        if let Some(op_id) = &op_id_opt {
            if !is_lower_hex(op_id, 32) {
                return Err(RpcFailure::new("badRequest", "操作身份无效。"));
            }
            let intent_file = self.root.join("intents").join(format!("{op_id}.json"));
            let sig_payload = canonical_json(&json!({
                "method": method,
                "args": effective_args,
            }));
            let signature = sha256_hex(
                serde_json::to_string(&sig_payload)
                    .unwrap_or_default()
                    .as_bytes(),
            );
            if intent_file.exists() {
                let prev: Value = read_json(&intent_file).map_err(RpcFailure::from)?;
                if prev.get("signature").and_then(Value::as_str) != Some(&signature) {
                    return Err(RpcFailure::new(
                        "operationConflict",
                        "操作身份已用于不同请求。",
                    ));
                }
                let status = self.handle_board_status(&json!({ "operationId": op_id }))?;
                return Ok(PreparedDeviceOp::AlreadyRecorded(status));
            }
            let intent = json!({
                "operationId": op_id,
                "planId": effective_args.get("planId"),
                "projectId": effective_args.get("projectId"),
                "buildId": effective_args.get("buildId"),
                "uid": effective_args.get("uid"),
                "kind": method,
                "state": "dispatching",
                "writeOutcome": "unknown", "verification": "unconfirmed", "monitor": "notRequested",
                "signature": signature,
                "createdAt": now_ms(),
            });
            atomic_write_json(&intent_file, &intent).map_err(RpcFailure::from)?;
            self.state
                .lock()
                .expect("coordinator state poisoned")
                .device_operations
                .insert(op_id.clone(), ctx.id.clone());
            intent_record = Some((intent_file, intent));
        }

        let is_write = is_device_write_method(method);
        {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            if guard.arduino.is_some() {
                return Err(RpcFailure::new("deviceBusy", "Arduino 上传尚未结束。"));
            }
            guard.active_devices += 1;
            if is_write {
                guard.active_device_writes += 1;
            }
            guard.active_device_owner = Some(ctx.id.clone());
        }

        Ok(PreparedDeviceOp::Ready(ReadyDeviceOp {
            method: method.to_owned(),
            is_write,
            effective_args,
            is_uart,
            op_id_opt,
            intent_record,
        }))
    }

    fn run_prepared_device_operation(
        self: &Arc<Self>,
        prepared: &ReadyDeviceOp,
    ) -> Result<Value, RpcFailure> {
        let exec_res = (|| -> Result<Value, RpcFailure> {
            if prepared.is_uart {
                let target_port = prepared
                    .effective_args
                    .get("port")
                    .and_then(Value::as_str)
                    .map(normalize_port_key)
                    .unwrap_or_default();
                let need_suspend = {
                    let guard = self.state.lock().expect("coordinator state poisoned");
                    guard.monitor.as_ref().is_some_and(|m| {
                        m.port == target_port && m.state != MonitorState::Suspended
                    })
                };
                if need_suspend {
                    self.call_sidecar("closeMonitor", &json!({}))?;
                    let suspended_ev = {
                        let mut guard = self.state.lock().expect("coordinator state poisoned");
                        guard.monitor.as_mut().map(|mon| {
                            mon.state = MonitorState::Suspended;
                            (
                                json!({
                                    "state": "suspended",
                                    "port": mon.port,
                                    "sessionId": mon.id,
                                }),
                                mon.subscribers.clone(),
                            )
                        })
                    };
                    if let Some((payload, subs)) = suspended_ev {
                        self.publish_to_ids("monitor.state", &payload, &subs);
                    }
                }
            }

            let mut result = self.call_sidecar(&prepared.method, &prepared.effective_args)?;
            if let Some((intent_file, base_intent)) = &prepared.intent_record {
                let mut merged = base_intent.as_object().cloned().unwrap_or_default();
                if let Some(res_obj) = result.as_object() {
                    for (k, v) in res_obj {
                        merged.insert(k.clone(), v.clone());
                    }
                }
                if matches!(prepared.method.as_str(), "flash" | "restore") {
                    let verified = result["readbackSha256"]
                        .as_str()
                        .is_some_and(|v| is_lower_hex(v, 64));
                    let operation = json!({
                        "operationId":base_intent["operationId"],"createdAt":base_intent["createdAt"],
                        "buildId":result.get("buildId").unwrap_or(&base_intent["buildId"]),
                        "writeOutcome":"toolSucceeded", "monitor":"notRequested",
                        "verification":if verified {"readbackMatched"} else {"unconfirmed"}
                    });
                    merged.insert("state".into(), json!("completed"));
                    merged.extend(operation.as_object().cloned().unwrap_or_default());
                    result["operation"] = operation;
                }
                atomic_write_json(intent_file, &Value::Object(merged))?;
            }
            Ok(result)
        })();

        if let Err(err) = &exec_res
            && let Some((intent_file, base_intent)) = &prepared.intent_record
        {
            let mut failed = base_intent.as_object().cloned().unwrap_or_default();
            failed.insert("state".to_owned(), json!("unknown"));
            failed.insert(
                "error".to_owned(),
                json!({
                    "message": err.message(),
                    "code": err.code(),
                }),
            );
            let _ = atomic_write_json(intent_file, &Value::Object(failed));
        }

        {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            guard.active_devices -= 1;
            if prepared.is_write {
                guard.active_device_writes -= 1;
            }
            if guard.active_devices == 0 {
                guard.active_device_owner = None;
            }
            if let Some(op_id) = &prepared.op_id_opt {
                guard.device_operations.remove(op_id);
            }
        }

        exec_res
    }

    // -------------------------------------------------------------------------
    // Non-Halting Observation & RTT (`service.cjs:710-815`)
    // -------------------------------------------------------------------------

    fn rewrite_linked_observation(&self, args: &Value) -> Result<Value, RpcFailure> {
        let Some(raw_path) = args.get("path").and_then(Value::as_str) else {
            return Ok(args.clone());
        };
        if !Path::new(raw_path).join("studio.project.json").exists() {
            return Ok(args.clone());
        }
        let project =
            fs::canonicalize(raw_path).map_err(|e| RpcFailure::internal(e.to_string()))?;
        let proj_str = project.to_string_lossy().into_owned();
        let proj_file = self
            .root
            .join("projects")
            .join(format!("{}.json", sha256_hex(proj_str.as_bytes())));
        let Ok(last) = read_json::<Value>(&proj_file) else {
            return Err(RpcFailure::new(
                "noBuild",
                "还没有成功编译的程序。先编译并下载，再观测。",
            ));
        };
        if last.get("ok").and_then(Value::as_bool) != Some(true)
            || self.is_linked_build_stale(&project, &last)
        {
            return Err(RpcFailure::new(
                "staleBuild",
                "源码或固件已变化，请重新编译并下载后再观测。",
            ));
        }
        let snap = last
            .get("snapshotPath")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        self.state
            .lock()
            .expect("coordinator state poisoned")
            .snapshot_origins
            .insert(snap.clone(), proj_str);
        let mut out = args.as_object().cloned().unwrap_or_default();
        out.insert("path".to_owned(), Value::String(snap));
        Ok(Value::Object(out))
    }

    fn client_rtt_status(self: &Arc<Self>, client_id: &str) -> Result<Value, RpcFailure> {
        let mut status = self.call_sidecar("rttStatus", &json!({}))?;
        let guard = self.state.lock().expect("coordinator state poisoned");
        if let Some(obj) = status.as_object_mut()
            && let Some(p) = obj.get("path").and_then(Value::as_str)
            && let Some(origin) = guard.snapshot_origins.get(p).cloned()
        {
            obj.insert("path".to_owned(), Value::String(origin));
        }
        Ok(guard.observers.filter_rtt_status(client_id, status))
    }

    fn handle_observe(
        self: &Arc<Self>,
        ctx: &ClientContext,
        method: &str,
        args: &Value,
    ) -> Result<DispatchResult, RpcFailure> {
        if is_probe_method(method) {
            let debug_active = self
                .state
                .lock()
                .expect("coordinator state poisoned")
                .debug_lease
                .is_some();
            if debug_active {
                return Err(RpcFailure::new(
                    "debugBusy",
                    "ST-LINK 正在在线调试（会停核），请先结束调试再观测。",
                ));
            }
        }

        if method == "listSymbols" {
            let forwarded = self.rewrite_linked_observation(args)?;
            return Ok(DispatchResult {
                value: self.call_sidecar(method, &forwarded)?,
                pending_sessions: Vec::new(),
            });
        }

        if method == "observeStatus" {
            let mut status = self.call_sidecar("observeStatus", &json!({}))?;
            let guard = self.state.lock().expect("coordinator state poisoned");
            if let Some(obj) = status.as_object_mut()
                && let Some(p) = obj.get("path").and_then(Value::as_str)
                && let Some(origin) = guard.snapshot_origins.get(p).cloned()
            {
                obj.insert("path".to_owned(), Value::String(origin));
            }
            return Ok(DispatchResult {
                value: status,
                pending_sessions: Vec::new(),
            });
        }

        if method == "rttStatus" {
            return Ok(DispatchResult {
                value: self.client_rtt_status(&ctx.id)?,
                pending_sessions: Vec::new(),
            });
        }

        if method == "observeUpdate" {
            let sess = args.get("session").and_then(Value::as_str).unwrap_or("");
            let subscribed = self
                .state
                .lock()
                .expect("coordinator state poisoned")
                .observers
                .is_subscribed(sess, &ctx.id);
            if !subscribed {
                return Err(RpcFailure::new("notSubscribed", "请先打开该观测会话。"));
            }
            let mut stripped = args.as_object().cloned().unwrap_or_default();
            stripped.remove("path");
            return Ok(DispatchResult {
                value: self.call_sidecar(method, &Value::Object(stripped))?,
                pending_sessions: Vec::new(),
            });
        }

        if method == "observeClose" || method == "rttClose" {
            let is_rtt = method == "rttClose";
            let req_sess = args.get("session").and_then(Value::as_str);
            let disposition = self
                .state
                .lock()
                .expect("coordinator state poisoned")
                .observers
                .begin_close(&ctx.id, is_rtt, req_sess);

            return match disposition {
                CloseDisposition::NotSubscribed => {
                    let val = if is_rtt {
                        self.client_rtt_status(&ctx.id)?
                    } else {
                        json!({
                            "session": req_sess,
                            "state": "closed",
                        })
                    };
                    Ok(DispatchResult {
                        value: val,
                        pending_sessions: Vec::new(),
                    })
                }
                CloseDisposition::UnsubscribedShared { session } => {
                    let val = if is_rtt {
                        let mut st = self
                            .client_rtt_status(&ctx.id)?
                            .as_object()
                            .cloned()
                            .unwrap_or_default();
                        st.insert("shared".to_owned(), Value::Bool(true));
                        Value::Object(st)
                    } else {
                        json!({
                            "session": session,
                            "state": "running",
                            "shared": true,
                        })
                    };
                    Ok(DispatchResult {
                        value: val,
                        pending_sessions: Vec::new(),
                    })
                }
                CloseDisposition::CloseNative { session } => {
                    let close_res = self.call_sidecar(method, &json!({ "session": session }));
                    let reported_closed = close_res
                        .as_ref()
                        .is_ok_and(|r| r.get("state").and_then(Value::as_str) == Some("closed"));
                    self.state
                        .lock()
                        .expect("coordinator state poisoned")
                        .observers
                        .finish_native_close(&session, &ctx.id, reported_closed);
                    Ok(DispatchResult {
                        value: close_res?,
                        pending_sessions: Vec::new(),
                    })
                }
            };
        }

        if method == "rttWrite" {
            let req_sess = args.get("session").and_then(Value::as_str);
            let found = self
                .state
                .lock()
                .expect("coordinator state poisoned")
                .observers
                .find_rtt_session(&ctx.id, req_sess);
            let Some(session) = found else {
                return Err(RpcFailure::new("notSubscribed", "请先打开 RTT。"));
            };
            let mut with_sess = args.as_object().cloned().unwrap_or_default();
            with_sess.insert("session".to_owned(), Value::String(session));
            return Ok(DispatchResult {
                value: self.call_sidecar_serial_tx(method, &Value::Object(with_sess))?,
                pending_sessions: Vec::new(),
            });
        }

        let forwarded = self.rewrite_linked_observation(args)?;
        let is_write = method == "writeSymbol";

        {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            guard
                .observers
                .check_open_conflicts(&ctx.id, method, args)?;
            if let Some(owner) = &guard.active_device_owner
                && owner != &ctx.id
            {
                return Err(RpcFailure::new("deviceBusy", "另一会话正在操作实体设备。"));
            }
            if guard.arduino.is_some() {
                return Err(RpcFailure::new("deviceBusy", "Arduino 上传尚未结束。"));
            }
            guard.active_devices += 1;
            if is_write {
                guard.active_device_writes += 1;
            }
            guard.active_device_owner = Some(ctx.id.clone());
        }

        let rpc_res = self.call_sidecar(method, &forwarded);

        let mut pending_sessions = Vec::new();
        let final_res = match rpc_res {
            Ok(mut result) => {
                if method == "observeOpen" || method == "rttOpen" {
                    let mut guard = self.state.lock().expect("coordinator state poisoned");
                    if let Some(sess) = result
                        .get("session")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned)
                    {
                        let port = result
                            .get("port")
                            .and_then(Value::as_str)
                            .map(ToOwned::to_owned);
                        let kind = if method == "rttOpen" {
                            ObserverKind::Rtt
                        } else {
                            ObserverKind::Watch
                        };
                        let (sub_count, created) =
                            guard.observers.register(&sess, kind, port, &ctx.id);
                        if created {
                            pending_sessions.push(sess);
                        }
                        if sub_count > 1
                            && let Some(obj) = result.as_object_mut()
                        {
                            obj.insert("shared".to_owned(), Value::Bool(true));
                        }
                    }
                    if method == "observeOpen"
                        && let Some(rtt_obj) = result.get("rtt").and_then(Value::as_object)
                        && let Some(rtt_sess) = rtt_obj.get("session").and_then(Value::as_str)
                    {
                        let rtt_port = rtt_obj
                            .get("port")
                            .and_then(Value::as_str)
                            .map(ToOwned::to_owned);
                        let (_, created) = guard.observers.register(
                            rtt_sess,
                            ObserverKind::Rtt,
                            rtt_port,
                            &ctx.id,
                        );
                        if created {
                            pending_sessions.push(rtt_sess.to_owned());
                        }
                    }
                    if let Some(obj) = result.as_object_mut()
                        && let Some(p) = obj.get("path").and_then(Value::as_str)
                        && let Some(origin) = guard.snapshot_origins.get(p).cloned()
                    {
                        obj.insert("path".to_owned(), Value::String(origin));
                    }
                }
                Ok(result)
            }
            Err(e) => Err(e),
        };

        {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            guard.active_devices -= 1;
            if is_write {
                guard.active_device_writes -= 1;
            }
            if guard.active_devices == 0 {
                guard.active_device_owner = None;
            }
        }

        Ok(DispatchResult {
            value: final_res?,
            pending_sessions,
        })
    }

    // -------------------------------------------------------------------------
    // Standard Project `configure` / `build` (`service.cjs:687-704`)
    // -------------------------------------------------------------------------

    fn handle_normal_build_or_configure(
        self: &Arc<Self>,
        ctx: &ClientContext,
        method: &str,
        args: &Value,
    ) -> Result<Value, RpcFailure> {
        let project = canonicalize_arg_path(args.get("path"))?;
        {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            if guard
                .debug_lease
                .as_ref()
                .is_some_and(|l| l.path == project)
            {
                return Err(RpcFailure::new("debugBusy", "请先结束当前工程的在线调试。"));
            }
            if guard.editors.active_lease(&project, now_ms()).is_some() {
                return Err(RpcFailure::new(
                    "editorBusy",
                    "工程正在保存配置，请稍后编译。",
                ));
            }
            if guard.active_build_owner.is_some() {
                return Err(RpcFailure::new(
                    "buildBusy",
                    "正在配置或编译工程，请稍后重试。",
                ));
            }
            guard.active_build_owner = Some(ctx.id.clone());
            guard.active_build_project = Some(project.clone());
        }

        let res = (|| -> Result<Value, RpcFailure> {
            let is_studio = project.join("studio.project.json").exists();
            if method == "configure"
                && is_studio
                && args.get("prepare").and_then(Value::as_bool) == Some(true)
            {
                let manifest: Value =
                    read_json(&project.join("nodu.json")).map_err(RpcFailure::from)?;
                refuse_linked_preparation(&manifest)?;
            }
            if method == "configure"
                && is_studio
                && args.get("invalidateCurrent").and_then(Value::as_bool) == Some(true)
            {
                let reserved = self
                    .state
                    .lock()
                    .expect("coordinator state poisoned")
                    .reservations
                    .contains_key(&project);
                if reserved {
                    return Err(RpcFailure::new("buildBusy", "该工程正在准备另一构建。"));
                }
                let proj_str = project.to_string_lossy().into_owned();
                let status = self.call_sidecar("openProject", &json!({ "path": proj_str }))?;
                if status.get("trusted").and_then(Value::as_bool) != Some(true) {
                    return Err(RpcFailure::new("untrusted", "请先信任工程再编译。"));
                }
                let proj_file = self
                    .root
                    .join("projects")
                    .join(format!("{}.json", sha256_hex(proj_str.as_bytes())));
                atomic_write_json(
                    &proj_file,
                    &json!({
                        "ok": false,
                        "state": "validating",
                        "projectPath": proj_str,
                    }),
                )
                .map_err(RpcFailure::from)?;
            }
            self.call_sidecar(method, args)
        })();

        {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            guard.active_build_owner = None;
            guard.active_build_project = None;
        }
        res
    }
}

struct ReadyDeviceOp {
    method: String,
    is_write: bool,
    effective_args: Value,
    is_uart: bool,
    op_id_opt: Option<String>,
    intent_record: Option<(PathBuf, Value)>,
}

const fn is_device_write_method(method: &str) -> bool {
    matches!(
        method.as_bytes(),
        b"flash" | b"flashImage" | b"restore" | b"restoreImage" | b"reset" | b"resetBoard"
    )
}

enum PreparedDeviceOp {
    AlreadyRecorded(Value),
    Ready(ReadyDeviceOp),
}

/// Thin `Arc` wrapper implementing [`HostToolBackend`] so `agentCall` has full `Arc<CoordinatorInner>` access.
struct ArcBackend(Arc<CoordinatorInner>);

impl HostToolBackend for ArcBackend {
    fn rpc(&self, method: &str, args: Value) -> Result<Value, RpcFailure> {
        self.0.call_sidecar(method, &args)
    }

    fn spawn_authorized_device_op(
        &self,
        client_id: &str,
        app: &str,
        method: &str,
        args: Value,
    ) -> Result<(), RpcFailure> {
        let ctx = ClientContext {
            id: client_id.to_owned(),
            app: app.to_owned(),
            role: ClientRole::AuthorizedAgent,
        };
        self.0.check_maintenance_and_switch(method, &args)?;
        if let PreparedDeviceOp::Ready(prepared) =
            self.0.prepare_device_operation(&ctx, method, &args)?
        {
            let inner = Arc::clone(&self.0);
            thread::spawn(move || {
                let _ = inner.run_prepared_device_operation(&prepared);
            });
        }
        Ok(())
    }

    fn handle_authorized(
        &self,
        client_id: &str,
        app: &str,
        method: &str,
        args: Value,
    ) -> Result<Value, RpcFailure> {
        let serialize_monitor = matches!(
            method,
            "openMonitor"
                | "closeMonitor"
                | "resumeMonitor"
                | "takeMonitorControl"
                | "writeMonitor"
        );
        let _mon_guard = if serialize_monitor {
            Some(self.0.monitor_gate.lock().expect("monitor gate poisoned"))
        } else {
            None
        };
        let ctx = ClientContext {
            id: client_id.to_owned(),
            app: app.to_owned(),
            role: ClientRole::AuthorizedAgent,
        };
        self.0.check_maintenance_and_switch(method, &args)?;
        let out = self.0.handle_core_method(&ctx, method, &args)?;
        if !out.pending_sessions.is_empty() {
            self.0.flush_pending_observers(&out.pending_sessions);
        }
        Ok(out.value)
    }

    fn check_editors(&self, project: &Path) -> Result<(), RpcFailure> {
        self.0
            .state
            .lock()
            .expect("coordinator state poisoned")
            .editors
            .check_editors(project)
    }

    fn linked_input_digest(&self, project: &Path) -> Result<String, RpcFailure> {
        Ok(collect_linked_inputs(project, &self.0.core_root)?.digest)
    }
}

fn has_studio_manifest(raw_path: Option<&Value>) -> bool {
    raw_path
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .is_some_and(|p| Path::new(p).join("studio.project.json").exists())
}

fn canonicalize_arg_path(raw: Option<&Value>) -> Result<PathBuf, RpcFailure> {
    let Some(s) = raw.and_then(Value::as_str).filter(|s| !s.is_empty()) else {
        return Err(RpcFailure::internal("工程路径无效。"));
    };
    fs::canonicalize(s).map_err(|e| RpcFailure::internal(format!("工程路径不存在：{e}")))
}

fn write_json_line(writer: &ClientWriter, payload: &Value) {
    let Ok(mut line) = serde_json::to_string(payload) else {
        return;
    };
    line.push('\n');
    if let Ok(mut guard) = writer.lock() {
        let _ = guard.write_all(line.as_bytes());
        let _ = guard.flush();
    }
}

fn read_bounded_line<R: std::io::BufRead>(
    reader: &mut R,
    out: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<usize> {
    let mut total = 0_usize;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(total);
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take_len = pos + 1;
            if total + take_len > max_bytes {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "client request line exceeds 4 MiB limit",
                ));
            }
            out.extend_from_slice(&available[..take_len]);
            reader.consume(take_len);
            return Ok(total + take_len);
        }
        let len = available.len();
        if total + len > max_bytes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "client request line exceeds 4 MiB limit",
            ));
        }
        out.extend_from_slice(available);
        reader.consume(len);
        total += len;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;

    use super::*;

    fn create_minimal_coordinator_fixture(temp: &Path) -> CoordinatorConfig {
        let home_dir = temp.join("home");
        let core_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../scope-extension/resources/embedded-core")
            .canonicalize()
            .expect("repo embedded-core exists");
        let resources_dir = temp.join("resources");
        let toolkit_dir = temp.join("toolkit");
        let binary_path = temp.join("fake-sidecar");

        fs::create_dir_all(&resources_dir).expect("create resources");
        fs::create_dir_all(&toolkit_dir).expect("create toolkit");
        fs::write(&binary_path, b"#!/bin/sh\nexit 0\n").expect("write fake binary");
        fs::write(
            toolkit_dir.join("toolkit.json"),
            br#"{"schema":1,"id":"nodu-stm32-toolkit","version":"test","files":[]}"#,
        )
        .expect("write toolkit.json");

        CoordinatorConfig::new(&core_dir, &binary_path, &toolkit_dir, &resources_dir)
            .with_home_dir(&home_dir)
    }

    #[test]
    fn admitted_dispatch_blocks_readiness_and_shutdown_atomically_before_subsystem_entry() {
        let temp = tempfile::tempdir().expect("tempdir");
        let cfg = create_minimal_coordinator_fixture(temp.path());
        let handle = Coordinator::start(cfg)
            .expect("start coordinator")
            .expect("bind coordinator");
        let inner = Arc::clone(handle.inner.as_ref().expect("coordinator inner"));

        // Register two authenticated desktop clients directly in `state.clients`.
        let sink: ClientWriter = Arc::new(Mutex::new(Box::new(std::io::sink())));
        {
            let mut guard = inner.state.lock().expect("state lock");
            guard.clients.insert(
                "worker".to_owned(),
                ClientRecord {
                    id: "worker".to_owned(),
                    app: "nodu".to_owned(),
                    role: ClientRole::Desktop,
                    writer: Arc::clone(&sink),
                },
            );
            guard.clients.insert(
                "updater".to_owned(),
                ClientRecord {
                    id: "updater".to_owned(),
                    app: "nodu".to_owned(),
                    role: ClientRole::Desktop,
                    writer: sink,
                },
            );
        }

        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        {
            let entered_hook = Arc::clone(&entered);
            let release_hook = Arc::clone(&release);
            *inner.dispatch_admission_hook.lock().expect("hook mutex") =
                Some(Arc::new(move |method| {
                    if method == "encodeText" {
                        entered_hook.wait();
                        release_hook.wait();
                    }
                }));
        }

        let worker_inner = Arc::clone(&inner);
        let worker_thread = thread::spawn(move || {
            worker_inner.dispatch_client_request(
                "worker",
                "encodeText",
                &json!({ "text": "hello", "encoding": "utf-8" }),
            )
        });

        // Wait until `encodeText` is admitted (`in_flight_dispatches == 1`) BEFORE `handle_request`.
        entered.wait();

        // Verify zero device/build/sidecar counters are active — ONLY `in_flight_dispatches` blocks!
        {
            let guard = inner.state.lock().expect("state lock");
            assert_eq!(guard.in_flight_dispatches, 1);
            assert_eq!(guard.active_devices, 0);
            assert!(guard.jobs.is_empty());
            assert!(!inner.sidecar.has_inflight());
        }

        let (readiness_res, _) = inner
            .dispatch_client_request("updater", "updateReadiness", &json!({}))
            .expect("updateReadiness succeeds");
        assert_eq!(readiness_res.value["ready"], false);
        assert_eq!(readiness_res.value["busy"], true);
        assert_eq!(readiness_res.value["blockers"], json!(["sidecar_busy"]));
        assert_eq!(readiness_res.value["coordinatorPid"], std::process::id());
        assert_eq!(readiness_res.value["lockPath"], json!(inner.lock_path));

        let shutdown_err = inner
            .dispatch_client_request("updater", "shutdownIfIdle", &json!({}))
            .map(|_| ())
            .expect_err("shutdownIfIdle must refuse while an admitted request is in flight");
        assert_eq!(shutdown_err.code(), "coordinatorBusy");
        assert_eq!(
            shutdown_err.detail().expect("busy detail")["blockers"],
            json!(["sidecar_busy"])
        );
        assert!(
            !inner.is_draining(),
            "refused shutdownIfIdle must not set draining"
        );

        // Release the paused request and verify it completes cleanly.
        release.wait();
        let (encoded, _) = worker_thread
            .join()
            .expect("join worker")
            .expect("encodeText succeeds");
        assert!(encoded.value.get("data").is_some());

        // Clear hook, drain via `shutdownIfIdle`, and verify subsequent requests fail at admission.
        *inner.dispatch_admission_hook.lock().expect("hook mutex") = None;
        let (drain_res, flush_guard) = inner
            .dispatch_client_request("updater", "shutdownIfIdle", &json!({}))
            .expect("shutdownIfIdle succeeds once in-flight dispatch finishes");
        drop(flush_guard);
        assert_eq!(drain_res.value["accepted"], true);
        assert_eq!(drain_res.value["draining"], true);
        assert_eq!(drain_res.value["coordinatorPid"], std::process::id());
        assert_eq!(drain_res.value["lockPath"], json!(inner.lock_path));

        let post_drain_err = inner
            .dispatch_client_request(
                "worker",
                "encodeText",
                &json!({ "text": "after", "encoding": "utf-8" }),
            )
            .map(|_| ())
            .expect_err("requests after draining = true must be rejected at admission");
        assert_eq!(post_drain_err.code(), "serviceShuttingDown");

        handle.shutdown();
    }
}
