// SPDX-License-Identifier: MIT
//! Request dispatch (FUNCTIONAL-DESIGN §10.2). Quick requests run on the
//! reader thread; builds and device operations each run on one worker at a
//! time, so a second build or download is refused instead of interleaving.
//! `cancel` reaches the running job through its queue's flag.

use std::fs;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde_json::{Value, json};

use crate::build::{self, Env};
use crate::catalog::Catalog;
use crate::diag::Rules;
use crate::flash::{self, Backups, Ctx, Image, Target};
use crate::locks;
use crate::monitor::Monitor;
use crate::observe::{self, Observer};
use crate::process;
use crate::project::{self, NewProject, Project, TrustStore};
use crate::proto::{Failure, Outcome, Output, arg_bool, arg_opt_str, arg_str};
use crate::stlink;
use crate::toolkit::{self, Toolkit};
use crate::uart;
use crate::util::{new_id, read_json, sha256_hex, write_atomic, write_json};
use crate::{components, manifest, reserve, size, upgrade};

const MAX_LINE: usize = 4 * 1024 * 1024;
const RESTORE_RESERVE_NOTICE: &str = "整片恢复会把备份中的内容写回整个 Flash，包括末尾保留区，保留区现有的数据会被备份里的内容替换。";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Queue {
    Build,
    Device,
}

struct BusyGuard<'a>(&'a AtomicBool);

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

struct ResumeGuard<'a> {
    observer: &'a Observer,
    active: bool,
}

impl Drop for ResumeGuard<'_> {
    fn drop(&mut self) {
        if self.active {
            self.observer.resume();
        }
    }
}

#[derive(Debug, Default)]
struct AdmissionState {
    draining: bool,
    in_flight_dispatches: usize,
}

struct BorrowedDispatchGuard<'a>(&'a Mutex<AdmissionState>);

impl Drop for BorrowedDispatchGuard<'_> {
    fn drop(&mut self) {
        self.0
            .lock()
            .expect("service admission state poisoned")
            .in_flight_dispatches -= 1;
    }
}

struct OwnedDispatchGuard(Arc<Inner>);

impl Drop for OwnedDispatchGuard {
    fn drop(&mut self) {
        self.0
            .admission
            .lock()
            .expect("service admission state poisoned")
            .in_flight_dispatches -= 1;
    }
}

#[derive(Debug)]
pub(crate) struct Inner {
    out: Arc<Output>,
    catalog: Catalog,
    toolkit_root: PathBuf,
    data_dir: PathBuf,
    rules: Rules,
    toolkit: Mutex<Option<(Toolkit, Value)>>,
    monitor: Mutex<Monitor>,
    external_port: Mutex<Option<ExternalPort>>,
    admission: Mutex<AdmissionState>,
    build_busy: AtomicBool,
    device_busy: AtomicBool,
    build_cancel: AtomicBool,
    device_cancel: AtomicBool,
    draining: AtomicBool,
    backups: Backups,
    trust: TrustStore,
    observer: Observer,
    fonts_dir: PathBuf,
    ai_bus: nodu_ai_bus::ToolBus,
}

/// Device-queue jobs that use the probe of a live observation link instead of suspending it.
const OBSERVE_JOBS: [&str; 6] = [
    "readMemory",
    "readSymbols",
    "writeSymbol",
    "readFramebuffer",
    "observeOpen",
    "rttOpen",
];

#[derive(Debug)]
struct ExternalPort {
    token: String,
    port: String,
    baud: u32,
    was_open: bool,
    lock: locks::ResourceLock,
}

#[derive(Debug)]
pub struct Service {
    inner: Arc<Inner>,
}

impl Service {
    pub fn new(
        resources: PathBuf,
        toolkit_root: PathBuf,
        data_dir: PathBuf,
        sink: Box<dyn std::io::Write + Send>,
    ) -> Self {
        Self::with_fonts(resources, toolkit_root, data_dir, None, sink)
    }

    /// `fonts`: bundled bitmap fonts; defaults to `fonts/` next to the STM32 resources.
    pub fn with_fonts(
        resources: PathBuf,
        toolkit_root: PathBuf,
        data_dir: PathBuf,
        fonts: Option<PathBuf>,
        sink: Box<dyn std::io::Write + Send>,
    ) -> Self {
        let out = Arc::new(Output::new(sink));
        let observer = Observer::openocd(Arc::clone(&out));
        Self::assemble(resources, toolkit_root, data_dir, fonts, out, observer)
    }

    /// Tests inject the probe backend.
    #[cfg(test)]
    fn with_backend(
        resources: PathBuf,
        toolkit_root: PathBuf,
        data_dir: PathBuf,
        sink: Box<dyn std::io::Write + Send>,
        backend: Arc<dyn observe::Backend>,
    ) -> Self {
        let out = Arc::new(Output::new(sink));
        let observer = Observer::new(Arc::clone(&out), backend);
        Self::assemble(resources, toolkit_root, data_dir, None, out, observer)
    }

    fn assemble(
        resources: PathBuf,
        toolkit_root: PathBuf,
        data_dir: PathBuf,
        fonts: Option<PathBuf>,
        out: Arc<Output>,
        observer: Observer,
    ) -> Self {
        let rules = Rules::load(&resources.join("diagnostics.zh-CN.json"));
        let fonts_dir = fonts.unwrap_or_else(|| {
            resources
                .parent()
                .map_or_else(|| resources.join("fonts"), |p| p.join("fonts"))
        });
        let inner = Arc::new_cyclic(|weak_inner| {
            let backend = Arc::new(crate::ai::ServiceToolBackend::from_weak(weak_inner.clone()));
            let ai_bus = nodu_ai_bus::ToolBus::with_runtime_backend(
                nodu_ai_bus::CapabilitySet::desktop_full(),
                backend,
            );
            Inner {
                out,
                observer,
                fonts_dir,
                catalog: Catalog::new(&resources),
                toolkit_root,
                backups: Backups::new(&data_dir),
                trust: TrustStore::new(&data_dir),
                data_dir,
                rules,
                toolkit: Mutex::new(None),
                monitor: Mutex::new(Monitor::default()),
                external_port: Mutex::new(None),
                admission: Mutex::new(AdmissionState::default()),
                build_busy: AtomicBool::new(false),
                device_busy: AtomicBool::new(false),
                build_cancel: AtomicBool::new(false),
                device_cancel: AtomicBool::new(false),
                draining: AtomicBool::new(false),
                ai_bus,
            }
        });
        Self { inner }
    }

    /// Borrows the internal [`nodu_ai_bus::ToolBus`] bound to this [`Service`].
    pub fn tool_bus(&self) -> &nodu_ai_bus::ToolBus {
        &self.inner.ai_bus
    }

    /// Creates a [`nodu_ai_bus::RuntimeToolBackend`] retaining this [`Service`] for external MCP servers.
    pub fn runtime_tool_backend(&self) -> Arc<dyn nodu_ai_bus::RuntimeToolBackend> {
        Arc::new(crate::ai::ServiceToolBackend::from_strong(Arc::clone(
            &self.inner,
        )))
    }

    /// Gracefully stops active jobs, serial monitor, and OpenOCD observation sessions.
    pub fn shutdown(&self) {
        self.inner.shutdown_resources();
        process::kill_all();
    }

    /// Inspects live update readiness of this sidecar without modifying leases, monitors, or probes.
    pub fn update_readiness(&self) -> nodu_coordinator::UpdateReadiness {
        self.inner.update_readiness()
    }

    /// Serve until stdin closes, then end every tool process still running.
    pub fn serve(&self, input: impl BufRead) {
        self.serve_lines(input);
        process::kill_all();
    }

    /// Requests until EOF, then stop jobs, the monitor and observation (OpenOCD) in order.
    fn serve_lines(&self, input: impl BufRead) {
        for line in input.lines() {
            let Ok(line) = line else { break };
            if line.trim().is_empty() {
                continue;
            }
            if line.len() > MAX_LINE {
                self.inner.out.reply(
                    &Value::Null,
                    Err(Failure::new("badRequest", "请求超过 4 MiB。")),
                );
                continue;
            }
            match serde_json::from_str::<Value>(&line) {
                Ok(request) => {
                    let id = request.get("id").cloned().unwrap_or(Value::Null);
                    let method = request
                        .get("method")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let args = request.get("args").cloned().unwrap_or_else(|| json!({}));
                    Inner::handle(&self.inner, id, &method, args);
                    if self.inner.draining.load(Ordering::Acquire) {
                        break;
                    }
                }
                Err(e) => self.inner.out.reply(
                    &Value::Null,
                    Err(Failure::new("badRequest", format!("无法解析请求：{e}"))),
                ),
            }
        }
        self.inner.shutdown_resources();
    }
}

impl Inner {
    fn shutdown_resources(&self) {
        self.build_cancel.store(true, Ordering::Relaxed);
        self.device_cancel.store(true, Ordering::Relaxed);
        if let Ok(mut external) = self.external_port.lock()
            && external.take().is_some()
        {
            self.device_busy.store(false, Ordering::Release);
        }
        // The programming command is deliberately non-cancellable. Do not kill
        // a write just because the desktop window closed; let the worker finish
        // its journal and release the probe before service shutdown.
        while self.device_busy.load(Ordering::Acquire) {
            thread::sleep(std::time::Duration::from_millis(50));
        }
        if let Ok(mut monitor) = self.monitor.lock() {
            monitor.close(&self.out);
        }
        self.observer.shutdown();
    }

    fn admit_borrowed(&self) -> Outcome<BorrowedDispatchGuard<'_>> {
        let mut guard = self
            .admission
            .lock()
            .expect("service admission state poisoned");
        if guard.draining || self.draining.load(Ordering::Acquire) {
            return Err(Failure::new(
                "serviceShuttingDown",
                "服务正在排空退出以应用更新，请稍后重试。",
            ));
        }
        guard.in_flight_dispatches += 1;
        drop(guard);
        Ok(BorrowedDispatchGuard(&self.admission))
    }

    fn admit_owned(inner: &Arc<Self>) -> Outcome<OwnedDispatchGuard> {
        let mut guard = inner
            .admission
            .lock()
            .expect("service admission state poisoned");
        if guard.draining || inner.draining.load(Ordering::Acquire) {
            return Err(Failure::new(
                "serviceShuttingDown",
                "服务正在排空退出以应用更新，请稍后重试。",
            ));
        }
        guard.in_flight_dispatches += 1;
        drop(guard);
        Ok(OwnedDispatchGuard(Arc::clone(inner)))
    }

    pub(crate) fn update_readiness(&self) -> nodu_coordinator::UpdateReadiness {
        let guard = self
            .admission
            .lock()
            .expect("service admission state poisoned");
        self.update_readiness_locked(&guard)
    }

    fn update_readiness_locked(
        &self,
        admission: &AdmissionState,
    ) -> nodu_coordinator::UpdateReadiness {
        let device_busy = self.device_busy.load(Ordering::Acquire);
        let external_active = self.external_port.lock().is_ok_and(|guard| guard.is_some());
        let build_busy = self.build_busy.load(Ordering::Acquire);

        let mut blockers = Vec::new();
        if device_busy || external_active {
            blockers.push(nodu_coordinator::UpdateBlocker::DeviceWriteActive);
        }
        if build_busy {
            blockers.push(nodu_coordinator::UpdateBlocker::BuildActive);
        }
        if blockers.is_empty() && admission.in_flight_dispatches > 0 {
            blockers.push(nodu_coordinator::UpdateBlocker::SidecarBusy);
        }

        let serial_sessions = usize::from(
            self.monitor
                .lock()
                .is_ok_and(|mon| mon.status()["open"] == json!(true)),
        );
        let observe_sessions = usize::from(self.observer.status()["state"] == json!("running"))
            + usize::from(self.observer.rtt_status()["open"] == json!(true));

        nodu_coordinator::UpdateReadiness::from_blockers(
            blockers,
            nodu_coordinator::UpdateReadinessCounts {
                active_device_operations: usize::from(device_busy || external_active),
                connected_clients: 1,
                observe_sessions,
                serial_sessions,
                editor_leases: 0,
            },
        )
    }

    pub(crate) fn execute_quick(&self, method: &str, args: &Value) -> Outcome<Value> {
        self.quick(method, args)
    }

    pub(crate) fn execute_queued(
        &self,
        queue: Queue,
        method: &str,
        args: &Value,
    ) -> Outcome<Value> {
        let _dispatch_guard = self.admit_borrowed()?;
        let (busy, cancel) = match queue {
            Queue::Build => (&self.build_busy, &self.build_cancel),
            Queue::Device => (&self.device_busy, &self.device_cancel),
        };
        if busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
            .is_err()
        {
            return Err(match queue {
                Queue::Build => Failure::new("buildBusy", "正在编译。等它完成，或先停止。"),
                Queue::Device => {
                    Failure::new("deviceBusy", "正在下载或识别开发板。等它完成，或先停止。")
                }
            });
        }
        let _busy = BusyGuard(busy);
        cancel.store(false, Ordering::Relaxed);
        let suspended = queue == Queue::Device
            && !OBSERVE_JOBS.contains(&method)
            && self
                .observer
                .suspend("下载器正用于下载、识别或复位，观测暂停。");
        let mut resume_guard = ResumeGuard {
            observer: &self.observer,
            active: suspended,
        };
        let result = self.job(method, args);
        if resume_guard.active {
            resume_guard.active = false;
            self.observer.resume();
        }
        result
    }

    pub(crate) fn open_project_status(&self, path: &str) -> Outcome<Value> {
        let _dispatch_guard = self.admit_borrowed()?;
        let project = self.project(&json!({ "path": path }))?;
        Ok(self.project_status(&project))
    }

    pub(crate) fn project_watch_expressions(&self, path: &str) -> Outcome<Value> {
        let _dispatch_guard = self.admit_borrowed()?;
        let project = self.project(&json!({ "path": path }))?;
        Ok(project
            .manifest
            .pointer("/debug/watch")
            .cloned()
            .unwrap_or_else(|| json!([])))
    }

    pub(crate) fn ai_debug_snapshot_value(&self, args: &Value) -> Outcome<Value> {
        let _dispatch_guard = self.admit_borrowed()?;
        self.ai_debug_snapshot(args)
    }

    fn handle(inner: &Arc<Self>, id: Value, method: &str, args: Value) {
        let queue = match method {
            "build" | "configure" | "checkToolkit" | "test" | "generateFonts" => Some(Queue::Build),
            "identify" | "flash" | "reset" | "restore" | "inspectBoard" | "flashImage"
            | "restoreImage" | "resetBoard" => Some(Queue::Device),
            m if OBSERVE_JOBS.contains(&m) => Some(Queue::Device),
            _ => None,
        };
        let Some(queue) = queue else {
            let result = inner.quick(method, &args);
            inner.out.reply(&id, result);
            return;
        };
        let dispatch_guard = match Self::admit_owned(inner) {
            Ok(g) => g,
            Err(failure) => {
                inner.out.reply(&id, Err(failure));
                return;
            }
        };
        let (busy, cancel) = match queue {
            Queue::Build => (&inner.build_busy, &inner.build_cancel),
            Queue::Device => (&inner.device_busy, &inner.device_cancel),
        };
        if busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
            .is_err()
        {
            let failure = match queue {
                Queue::Build => Failure::new("buildBusy", "正在编译。等它完成，或先停止。"),
                Queue::Device => {
                    Failure::new("deviceBusy", "正在下载或识别开发板。等它完成，或先停止。")
                }
            };
            inner.out.reply(&id, Err(failure));
            return;
        }
        cancel.store(false, Ordering::Relaxed);
        let worker = Arc::clone(inner);
        let method = method.to_string();
        thread::spawn(move || {
            let _dispatch_guard = dispatch_guard;
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _busy = BusyGuard(match queue {
                    Queue::Build => &worker.build_busy,
                    Queue::Device => &worker.device_busy,
                });
                // Downloads, identification and resets take the probe from a live observation
                // link and give it back afterwards (contracts §3.2).
                let suspended = queue == Queue::Device
                    && !OBSERVE_JOBS.contains(&method.as_str())
                    && worker
                        .observer
                        .suspend("下载器正用于下载、识别或复位，观测暂停。");
                let mut resume_guard = ResumeGuard {
                    observer: &worker.observer,
                    active: suspended,
                };
                let result = worker.job(&method, &args);
                if resume_guard.active {
                    resume_guard.active = false;
                    worker.observer.resume();
                }
                result
            }));
            let result = if let Ok(res) = outcome {
                res
            } else {
                match queue {
                    Queue::Build => worker.build_busy.store(false, Ordering::Release),
                    Queue::Device => worker.device_busy.store(false, Ordering::Release),
                }
                Err(Failure::new("internal", "内部任务异常中止。"))
            };
            worker.out.reply(&id, result);
        });
    }

    fn toolkit(&self) -> Outcome<Toolkit> {
        let mut guard = self
            .toolkit
            .lock()
            .map_err(|_| Failure::new("internal", "工具包状态不可用"))?;
        if guard.is_none() {
            let toolkit = Toolkit::open(&self.toolkit_root)?;
            let report = toolkit.check(toolkit::CheckLevel::Quick, None);
            *guard = Some((toolkit, report));
        }
        let (toolkit, report) = guard.as_ref().expect("set above");
        if report["ok"] != json!(true) {
            return Err(Failure::new(
                "toolkitBroken",
                format!("STM32 工具包有 {} 个文件缺失或损坏。重新安装 Nodu 可以修复；如果反复出现，检查杀毒软件是否隔离了 Nodu 的文件。", report["problemCount"]),
            )
            .with_detail(report.clone()));
        }
        Ok(toolkit.clone())
    }

    fn check_cache(&self) -> PathBuf {
        self.data_dir.join("stm32").join("toolkit-check.json")
    }

    fn project(&self, args: &Value) -> Outcome<Project> {
        Project::open(Path::new(arg_str(args, "path")?), &self.catalog)
    }

    fn trusted(&self, project: &Project) -> Outcome<()> {
        if self.trust.is_trusted(&project.root) {
            Ok(())
        } else {
            Err(Failure::new(
                "untrusted",
                "这个工程还没有被信任。编译会执行工程里的 CMake 脚本，确认来源可靠后再信任。",
            ))
        }
    }

    fn project_status(&self, project: &Project) -> Value {
        let current = read_json(&project.state_dir().join("current-build.json")).ok();
        let toolkit = self.toolkit();
        let input_digest = toolkit
            .as_ref()
            .ok()
            .and_then(|t| project.input_digest(t).ok());
        let stale = match (&current, &input_digest) {
            (Some(current), Some(digest)) => {
                !self.trust.is_trusted(&project.root)
                    || !crate::inputs::fresh(project, current, digest)
            }
            _ => true,
        };
        let mut summary = project.summary();
        summary["lockedToolkitVersion"] = read_json(&project.root.join("nodu.lock.json"))
            .ok()
            .and_then(|v| v.pointer("/toolkit/version").cloned())
            .unwrap_or(Value::Null);
        summary["trusted"] = json!(self.trust.is_trusted(&project.root));
        summary["currentBuild"] = current.unwrap_or(Value::Null);
        summary["buildStale"] = json!(stale);
        summary["inputDigest"] = json!(input_digest);
        summary["toolkit"] = match toolkit {
            Ok(t) => {
                json!({"ok": true, "version": t.version(), "root": crate::util::external_tool_path(&t.root)})
            }
            Err(f) => {
                json!({"ok": false, "code": f.code, "message": f.message, "detail": f.detail})
            }
        };
        summary["buildFiles"] = upgrade::status(project, &self.catalog);
        summary["reserve"] = reserve::status(project);
        summary["manifestError"] = match build::check_manifest(project) {
            Ok(()) => Value::Null,
            Err(f) => json!({"code": f.code, "message": f.message}),
        };
        summary
    }

    /// Save manifest edits after the same checks a build makes.
    fn save_manifest(
        project: &mut Project,
        edits: &[(&str, Option<Value>)],
        checked: bool,
    ) -> Outcome<()> {
        let manifest = project.edited_manifest(edits);
        if checked {
            manifest::validate(&manifest, &project.chip)?;
            upgrade::require(project, &manifest)?;
        }
        project.write_manifest(manifest)
    }

    fn quick(&self, method: &str, args: &Value) -> Outcome<Value> {
        if method == "updateReadiness" {
            return serde_json::to_value(self.update_readiness())
                .map_err(|e| Failure::new("internal", format!("序列化更新就绪状态失败：{e}")));
        }
        if method == "shutdownIfIdle" {
            let mut guard = self
                .admission
                .lock()
                .expect("service admission state poisoned");
            if guard.draining || self.draining.load(Ordering::Acquire) {
                return Ok(json!({
                    "accepted": true,
                    "draining": true,
                }));
            }
            let readiness = self.update_readiness_locked(&guard);
            if !readiness.is_ready() || guard.in_flight_dispatches > 0 {
                return Err(Failure::new("coordinatorBusy", readiness.busy_message())
                    .with_detail(readiness.to_busy_detail_value()));
            }
            guard.draining = true;
            self.draining.store(true, Ordering::Release);
            return Ok(json!({
                "accepted": true,
                "draining": true,
            }));
        }
        let _dispatch_guard = self.admit_borrowed()?;
        match method {
            "acquireExternalPort" => {
                let port = arg_str(args, "port")?;
                let token = arg_str(args, "token")?;
                if self
                    .device_busy
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
                    .is_err()
                {
                    return Err(Failure::new("deviceBusy", "设备操作正在进行。"));
                }
                let result = (|| {
                    let mut external = self
                        .external_port
                        .lock()
                        .map_err(|_| Failure::new("internal", "串口状态不可用"))?;
                    let mut monitor = self
                        .monitor
                        .lock()
                        .map_err(|_| Failure::new("internal", "监视器不可用"))?;
                    monitor.available()?;
                    let was_open = monitor.is_on(port);
                    let baud = monitor.status()["baud"]
                        .as_u64()
                        .and_then(|b| u32::try_from(b).ok())
                        .unwrap_or(115_200);
                    let lock = if was_open {
                        monitor
                            .lend(&self.out)
                            .ok_or_else(|| Failure::new("internal", "串口交接失败"))?
                            .1
                    } else {
                        locks::lock_port(port, "Arduino 上传")?
                    };
                    *external = Some(ExternalPort {
                        token: token.to_string(),
                        port: port.to_string(),
                        baud,
                        was_open,
                        lock,
                    });
                    Ok(json!({"wasOpen": was_open, "baud": baud}))
                })();
                if result.is_err() {
                    self.device_busy.store(false, Ordering::Release);
                }
                result
            }
            "releaseExternalPort" => {
                let token = arg_str(args, "token")?;
                let mut external = self
                    .external_port
                    .lock()
                    .map_err(|_| Failure::new("internal", "串口状态不可用"))?;
                if external.as_ref().is_none_or(|e| e.token != token) {
                    return Err(Failure::new("badRequest", "串口交接已失效。"));
                }
                let Some(lease) = external.take() else {
                    return Err(Failure::new("badRequest", "串口交接已失效。"));
                };
                let result = (|| {
                    if lease.was_open {
                        let mut monitor = self
                            .monitor
                            .lock()
                            .map_err(|_| Failure::new("internal", "监视器不可用"))?;
                        let restore = arg_bool(args, "restore");
                        let target = arg_opt_str(args, "port").unwrap_or(&lease.port);
                        if restore
                            && locks::canonical_port(target) != locks::canonical_port(&lease.port)
                        {
                            match locks::lock_port(target, "Arduino 串口监视器") {
                                Ok(next) => {
                                    drop(lease.lock);
                                    monitor.finish_external(
                                        &self.out,
                                        target,
                                        lease.baud,
                                        next,
                                        crate::monitor::ExternalPortFinish::Restore,
                                    );
                                }
                                Err(error) => {
                                    monitor.finish_external(
                                        &self.out,
                                        &lease.port,
                                        lease.baud,
                                        lease.lock,
                                        crate::monitor::ExternalPortFinish::Close,
                                    );
                                    return Err(error);
                                }
                            }
                        } else {
                            monitor.finish_external(
                                &self.out,
                                &lease.port,
                                lease.baud,
                                lease.lock,
                                if restore {
                                    crate::monitor::ExternalPortFinish::Restore
                                } else {
                                    crate::monitor::ExternalPortFinish::Close
                                },
                            );
                        }
                    }
                    Ok(json!({"released": true}))
                })();
                self.device_busy.store(false, Ordering::Release);
                result
            }
            "ping" => Ok(
                json!({"version": env!("CARGO_PKG_VERSION"), "bridgeProtocol": 1,
                "capabilities": ["dacir.inspectBoard", "dacir.flashImage", "dacir.restoreImage", "dacir.resetBoard",
                    "build.libraries", "build.hooks", "flash.reserve", "size.report", "project.upgrade",
                "observe.memory", "observe.session", "observe.rtt", "components", "fonts", "test.host",
                "ai.bus", "ai.debugSnapshot"]}),
            ),
            "catalog" => self.catalog.listing(),
            "readToolkitLicense" => {
                Toolkit::open(&self.toolkit_root)?.license_text(arg_str(args, "file")?)
            }
            "checkToolkit" => {
                let full = arg_bool(args, "full");
                let toolkit = Toolkit::open(&self.toolkit_root)?;
                let report = if full {
                    toolkit.check(toolkit::CheckLevel::Full, Some(&self.check_cache()))
                } else {
                    toolkit::cached_full_check(&self.check_cache(), &toolkit).map_or_else(
                        || toolkit.check(toolkit::CheckLevel::Quick, None),
                        |mut cached| {
                            // Sizes are re-checked every time; hashes come from the cached full check.
                            let quick = toolkit.check(toolkit::CheckLevel::Quick, None);
                            if quick["ok"] == json!(true) {
                                cached["fullCheckedAt"] = cached["checkedAt"].clone();
                                cached["inventory"] = quick["inventory"].clone();
                                cached
                            } else {
                                quick
                            }
                        },
                    )
                };
                if let Ok(mut guard) = self.toolkit.lock() {
                    *guard = Some((toolkit, report.clone()));
                }
                Ok(report)
            }
            "createProject" => {
                let toolkit = self.toolkit()?;
                let request = NewProject {
                    parent: Path::new(arg_str(args, "parent")?),
                    name: arg_str(args, "name")?,
                    board: arg_str(args, "board")?,
                    template: arg_str(args, "template")?,
                    led: args.get("led").filter(|v| v.is_object()),
                    method: arg_opt_str(args, "method").unwrap_or("stlink"),
                };
                let root = project::create(&request, &self.catalog, &toolkit)?;
                self.trust.trust(&root)?;
                let project = Project::open(&root, &self.catalog)?;
                Ok(self.project_status(&project))
            }
            "detectExternal" => {
                crate::exchange::detect(Path::new(arg_str(args, "path")?), &self.catalog)
            }
            "importExternal" => {
                let root = crate::exchange::import(
                    Path::new(arg_str(args, "path")?),
                    arg_str(args, "board")?,
                    &self.catalog,
                )?;
                Ok(self.project_status(&Project::open(&root, &self.catalog)?))
            }
            "exportProject" => crate::exchange::export(
                &self.project(args)?,
                &self.toolkit()?,
                Path::new(arg_str(args, "destination")?),
            ),
            "acceptToolkit" => {
                let project = self.project(args)?;
                crate::exchange::accept_toolkit(&project, &self.toolkit()?)?;
                Ok(self.project_status(&project))
            }
            "openProject" => {
                let project = self.project(args)?;
                Ok(self.project_status(&project))
            }
            "upgradeProject" => {
                if self.build_busy.load(Ordering::Acquire) {
                    return Err(Failure::new("buildBusy", "编译结束后再升级构建文件。"));
                }
                let project = self.project(args)?;
                self.trusted(&project)?;
                let apply = arg_bool(args, "apply");
                let _lock = if apply {
                    Some(build::lock_build(&project).map_err(|f| {
                        if f.code == "badPath" {
                            Failure::new("upgradeConflict", f.message)
                        } else {
                            f
                        }
                    })?)
                } else {
                    None
                };
                upgrade::upgrade(
                    &project,
                    &self.catalog,
                    if apply {
                        upgrade::UpgradeMode::Apply
                    } else {
                        upgrade::UpgradeMode::Preview
                    },
                )
            }
            "sizeReport" => {
                let toolkit = self.toolkit()?;
                let project = self.project(args)?;
                let top = args
                    .get("top")
                    .and_then(Value::as_u64)
                    .unwrap_or(20)
                    .clamp(1, 200) as usize;
                size::project_report(&toolkit, &project, arg_opt_str(args, "bundle"), top)
            }
            "createModule" => {
                if self.build_busy.load(Ordering::Acquire) {
                    return Err(Failure::new("buildBusy", "编译结束后再创建模块。"));
                }
                project::create_module(&self.project(args)?, arg_str(args, "name")?)
            }
            "trustProject" => {
                let project = self.project(args)?;
                self.trust.trust(&project.root)?;
                Ok(self.project_status(&project))
            }
            "setProjectOption" => {
                let mut project = self.project(args)?;
                let value = args.get("value").cloned().unwrap_or(Value::Null);
                let (pointer, value) = match arg_str(args, "key")? {
                    "flashMethod" if value == "stlink" || value == "uart" => {
                        ("/flash/method", value)
                    }
                    "monitorBaud"
                        if value
                            .as_u64()
                            .is_some_and(|b| (1200..=4_000_000).contains(&b)) =>
                    {
                        ("/monitor/baud", value)
                    }
                    "monitorEncoding" if value == "utf-8" || value == "gbk" => {
                        ("/monitor/encoding", value)
                    }
                    "printfFloat" if value.is_boolean() => ("/build/printfFloat", value),
                    "chipVendor" if value == "st" || value == "compatible" => {
                        ("/target/vendor", value)
                    }
                    "preset" if value == "debug" || value == "release" || value == "size-debug" => {
                        ("/build/preset", value)
                    }
                    "uartPort" if value.is_string() || value.is_null() => ("/flash/port", value),
                    _ => return Err(Failure::new("badRequest", "不支持的工程选项。")),
                };
                Self::save_manifest(
                    &mut project,
                    &[(pointer, Some(value))],
                    pointer == "/build/preset",
                )?;
                Ok(self.project_status(&project))
            }
            "setProjectOptions" => {
                if self.build_busy.load(Ordering::Acquire)
                    || self.device_busy.load(Ordering::Acquire)
                {
                    return Err(Failure::new("busy", "任务结束后再保存工程设置。"));
                }
                let mut project = self.project(args)?;
                let options = args["options"]
                    .as_object()
                    .ok_or_else(|| Failure::new("badRequest", "工程设置无效。"))?;
                let mut values = Vec::new();
                let mut checked = false;
                for (key, value) in options {
                    // Whole-value replacements of the v2 fields; null removes the field.
                    let replaced = match key.as_str() {
                        "reserveTailKiB" if value.is_u64() || value.is_null() => {
                            Some("/flash/reserveTailKiB")
                        }
                        "libraries" if value.is_object() || value.is_null() => {
                            Some("/build/libraries")
                        }
                        "includeDirs" if value.is_array() || value.is_null() => {
                            Some("/build/includeDirs")
                        }
                        "hooks" if value.is_object() || value.is_array() || value.is_null() => {
                            Some("/build/hooks")
                        }
                        "watch" if value.is_array() || value.is_null() => Some("/debug/watch"),
                        "framebuffers" if value.is_array() || value.is_null() => {
                            Some("/debug/framebuffers")
                        }
                        "fonts" if value.is_array() || value.is_null() => Some("/fonts"),
                        _ => None,
                    };
                    if let Some(pointer) = replaced {
                        let value = if key == "hooks" && value.is_array() {
                            json!({"preBuild": value})
                        } else {
                            value.clone()
                        };
                        values.push((pointer, (!value.is_null()).then_some(value)));
                        checked = true;
                        continue;
                    }
                    let pointer = match key.as_str() {
                        "autoBoot" => {
                            crate::auto_boot::AutoBoot::parse(value, project.chip.id())?;
                            "/flash/autoBoot"
                        }
                        "printfFloat" if value.is_boolean() => "/build/printfFloat",
                        "preset"
                            if value == "debug" || value == "release" || value == "size-debug" =>
                        {
                            checked = true;
                            "/build/preset"
                        }
                        "chipVendor" if value == "st" || value == "compatible" => "/target/vendor",
                        "keilAutoSync"
                            if value.is_boolean()
                                && project
                                    .manifest
                                    .pointer("/build/sourceOnly")
                                    .and_then(Value::as_bool)
                                    != Some(true)
                                && !project.is_external()
                                && (project.manifest.pointer("/build/adapter").is_none()
                                    || project
                                        .manifest
                                        .pointer("/build/adapter")
                                        .and_then(Value::as_str)
                                        == Some("nodu-hal-f103-72mhz-v1"))
                                && matches!(
                                    project.chip.id(),
                                    "STM32F103C8Tx" | "STM32F407ZGTx"
                                ) =>
                        {
                            "/keil/autoSync"
                        }
                        _ => return Err(Failure::new("badRequest", "不支持的工程设置。")),
                    };
                    values.push((pointer, Some(value.clone())));
                }
                Self::save_manifest(&mut project, &values, checked)?;
                Ok(self.project_status(&project))
            }
            "cancel" => {
                let flag = match arg_opt_str(args, "queue") {
                    Some("device") => &self.device_cancel,
                    _ => &self.build_cancel,
                };
                flag.store(true, Ordering::Relaxed);
                Ok(json!({"cancelled": true}))
            }
            "listProbes" => Ok(json!(crate::probes::list())),
            "listPorts" => {
                let ports: Vec<Value> = nodu_serial::list_ports()
                    .into_iter()
                    .filter(|p| !(cfg!(target_os = "macos") && p.path.starts_with("/dev/tty.")))
                    .filter_map(|p| serde_json::to_value(p).ok())
                    .map(|mut p| {
                        let st = p["vid"].as_u64() == Some(0x0483);
                        p["stlinkVcp"] = json!(st);
                        p
                    })
                    .collect();
                Ok(json!(ports))
            }
            "listBackups" => Ok(json!(self.backups.list(arg_opt_str(args, "uid")))),
            "openMonitor" => {
                let port = arg_str(args, "port")?;
                let baud =
                    u32::try_from(args.get("baud").and_then(Value::as_u64).unwrap_or(115_200))
                        .unwrap_or(u32::MAX);
                let mut monitor = self
                    .monitor
                    .lock()
                    .map_err(|_| Failure::new("internal", "监视器不可用"))?;
                let profile = if args["path"].is_string() {
                    let project = self.project(args)?;
                    crate::auto_boot::AutoBoot::parse(
                        &project.manifest["flash"]["autoBoot"],
                        project.chip.id(),
                    )?
                } else {
                    None
                };
                if args.get("arduinoCdc").and_then(Value::as_bool) == Some(true) {
                    monitor.open_with_dtr(&self.out, port, baud, profile, Some(true))
                } else {
                    monitor.open(&self.out, port, baud, profile)
                }
            }
            "closeMonitor" => {
                if let Ok(mut monitor) = self.monitor.lock() {
                    monitor.available()?;
                    monitor.close(&self.out);
                }
                Ok(json!({"open": false}))
            }
            "writeMonitor" => {
                let data = monitor_payload(args)?;
                self.monitor
                    .lock()
                    .map_err(|_| Failure::new("internal", "监视器不可用"))?
                    .write(&data)?;
                Ok(json!({"sent": data.len()}))
            }
            "monitorStatus" => Ok(self
                .monitor
                .lock()
                .map(|m| m.status())
                .unwrap_or(json!({"open": false}))),
            "listSymbols" => {
                self.observer
                    .list_symbols(&self.project(args)?, &self.toolkit()?, args)
            }
            "observeUpdate" => {
                let project = args["path"]
                    .is_string()
                    .then(|| self.project(args))
                    .transpose()?;
                self.observer.update(project.as_ref(), args)
            }
            "observeClose" => self.observer.close(args),
            "observeStatus" => Ok(self.observer.status()),
            "rttWrite" => {
                let data = match args.get("text").and_then(Value::as_str) {
                    Some(text)
                        if args.get("data").is_none()
                            && !text.is_empty()
                            && text.len() <= 65536 =>
                    {
                        text.as_bytes().to_vec()
                    }
                    _ => monitor_payload(args)?,
                };
                self.observer.rtt_write(&data, args)
            }
            "rttClose" => self.observer.rtt_close(args),
            "rttStatus" => Ok(self.observer.rtt_status()),
            "listComponents" => components::list(&self.catalog, &self.project(args)?),
            "addComponent" => {
                if self.build_busy.load(Ordering::Acquire) {
                    return Err(Failure::new("buildBusy", "编译结束后再加入组件。"));
                }
                let project = self.project(args)?;
                let _lock = if arg_bool(args, "apply") {
                    self.trusted(&project)?;
                    Some(build::lock_build(&project)?)
                } else {
                    None
                };
                components::add(&self.catalog, &project, args)
            }
            "clangd" => {
                let toolkit = self.toolkit()?;
                let project = self.project(args)?;
                Ok(json!({
                    "command": crate::util::external_tool_path(&toolkit.clangd()),
                    "args": [
                        format!("--compile-commands-dir={}", crate::util::external_tool_path(&project.build_dir())),
                        format!("--query-driver={}", crate::util::external_tool_path(&toolkit.gcc_tool("gcc"))),
                        "--header-insertion=never", "--background-index", "--clang-tidy=false",
                        "--log=error", "-j=2", "--pch-storage=memory",
                    ],
                    "cwd": crate::util::external_tool_path(&project.root),
                    "env": toolkit.child_env(),
                    "sdk": crate::util::external_tool_path(&toolkit.sdk(project.chip.sdk_dir())),
                }))
            }
            "aiListTools" => crate::ai::list_tools(&self.ai_bus, args),
            "aiDebugSnapshot" => self.ai_debug_snapshot(args),
            "aiCallTool" => crate::ai::call_tool(&self.ai_bus, args),
            "aiCheckProvider" => crate::ai::check_provider(args),
            _ => Err(Failure::new("badRequest", format!("未知方法 {method}"))),
        }
    }

    fn job(&self, method: &str, args: &Value) -> Outcome<Value> {
        if method == "checkToolkit" {
            return self.quick(method, args);
        }
        let toolkit = self.toolkit()?;
        if method == "inspectBoard"
            || method == "flashImage"
            || method == "restoreImage"
            || method == "resetBoard"
        {
            return self.dacir_device(method, args, &toolkit);
        }
        let project = self.project(args)?;
        let watch = observe::Ctx {
            project: &project,
            toolkit: &toolkit,
            cancel: &self.device_cancel,
        };
        match method {
            "readMemory" => self.observer.read_memory(&watch, args),
            "readSymbols" => self.observer.read_symbols(&watch, args),
            "writeSymbol" => {
                self.trusted(&project)?;
                self.observer.write_symbol(&watch, args)
            }
            "readFramebuffer" => self.observer.read_framebuffer(&watch, args),
            "observeOpen" => self.observer.open(&watch, args),
            "rttOpen" => self.observer.rtt_open(&watch, args),
            "generateFonts" => {
                let _lock = build::lock_build(&project)?;
                let fonts = crate::fonts::generate(&project, &self.fonts_dir)?;
                Ok(json!({"fonts": fonts}))
            }
            "test" => {
                self.trusted(&project)?;
                let env = Env {
                    toolkit: &toolkit,
                    rules: &self.rules,
                    out: &self.out,
                    cancel: &self.build_cancel,
                    fonts: &self.fonts_dir,
                    host_path: None,
                };
                crate::host_test::run(&env, &project, args)
            }
            "configure" | "build" => {
                self.trusted(&project)?;
                let host_path = host_path_arg(args)?;
                let env = Env {
                    toolkit: &toolkit,
                    rules: &self.rules,
                    out: &self.out,
                    cancel: &self.build_cancel,
                    fonts: &self.fonts_dir,
                    host_path,
                };
                if method == "configure" {
                    let request = build::ConfigureRequest {
                        force: arg_bool(args, "force"),
                        invalidate_current: arg_bool(args, "invalidateCurrent"),
                        prepare: arg_bool(args, "prepare"),
                        clean: arg_bool(args, "clean"),
                    };
                    return build::configure(&env, &project, &request);
                }
                let build_id = new_id("b");
                self.out.event(
                    "build.started",
                    json!({"buildId": build_id, "path": crate::util::external_tool_path(&project.root)}),
                );
                let request = build::BuildRequest {
                    clean: arg_bool(args, "clean"),
                    expected_input: arg_opt_str(args, "expectedInputDigest"),
                    size: arg_bool(args, "size"),
                    prepared: arg_bool(args, "prepared"),
                };
                let result = build::build(&env, &project, &build_id, &request);
                let done = match &result {
                    Ok(value) => value.clone(),
                    Err(f) => {
                        json!({"ok": false, "buildId": build_id, "code": f.code, "message": f.message})
                    }
                };
                self.out.event("build.done", done);
                result
            }
            "identify" => {
                let method = arg_opt_str(args, "method").unwrap_or(project.flash_method());
                if method == "uart" {
                    return Err(Failure::new(
                        "badRequest",
                        "串口方式在下载时识别芯片（需要先进入引导模式）。",
                    ));
                }
                let probe = arg_opt_str(args, "probe").unwrap_or_default();
                let session = stlink::Session {
                    toolkit: &toolkit,
                    chip: &project.chip,
                    board: &project.board,
                    serial: probe,
                    out: &self.out,
                    cancel: &self.device_cancel,
                    run_id: "identify",
                };
                let (probe, _lock) = stlink::select_probe(&session)?;
                let session = stlink::Session {
                    serial: &probe,
                    ..session
                };
                let mut identity = session.identify()?;
                identity["matches"] = json!(
                    flash::check_identity(&project.chip, &identity, 0)
                        .map_err(|f| f.message)
                        .err()
                );
                identity["deviceName"] = json!(flash::device_name(
                    identity["deviceId"].as_u64().unwrap_or(0)
                ));
                identity["hasBackup"] = json!(self.backups.has(&identity));
                Ok(identity)
            }
            "reset" => {
                let probe = arg_opt_str(args, "probe").unwrap_or_default();
                let session = stlink::Session {
                    toolkit: &toolkit,
                    chip: &project.chip,
                    board: &project.board,
                    serial: probe,
                    out: &self.out,
                    cancel: &self.device_cancel,
                    run_id: "reset",
                };
                let (probe, _lock) = stlink::select_probe(&session)?;
                let session = stlink::Session {
                    serial: &probe,
                    ..session
                };
                flash::check_identity(&project.chip, &session.identify()?, 0)?;
                session.reset()?;
                Ok(json!({"reset": true}))
            }
            "flash" | "restore" => self.download(method, args, &toolkit, &project),
            _ => Err(Failure::new("badRequest", format!("未知方法 {method}"))),
        }
    }

    fn ai_debug_snapshot(&self, args: &Value) -> Outcome<Value> {
        let raw_path = match arg_opt_str(args, "path").or_else(|| arg_opt_str(args, "project")) {
            Some(p) => p,
            None => arg_str(args, "path")?,
        };
        let project = Project::open(Path::new(raw_path), &self.catalog)?;
        let trusted = self.trust.is_trusted(&project.root);
        let toolkit = self.toolkit().ok();
        let serial_status = self
            .monitor
            .lock()
            .map_or_else(|_| json!({"open": false}), |m| m.status());
        let runtime = crate::ai::SnapshotRuntime {
            project: &project,
            trusted,
            toolkit: toolkit.as_ref(),
            observe_status: self.observer.status(),
            rtt_status: self.observer.rtt_status(),
            serial_status,
            device_busy: self.device_busy.load(Ordering::Acquire),
        };
        crate::ai::build_debug_snapshot(&runtime, args)
    }

    fn resolve_catalog_chip(&self, raw_mcu: &str) -> Outcome<crate::catalog::Chip> {
        match self.catalog.chip(raw_mcu) {
            Ok(chip) => Ok(chip),
            Err(first_err) => {
                // Commercial part numbers in `studio.project.json` (e.g. `STM32F103C8T6`,
                // `STM32G474RET6`, `GD32F303CCT6`) map to `...Tx` / `...Cx` catalog IDs.
                let bytes = raw_mcu.as_bytes();
                if first_err.code == "unknownChip"
                    && bytes.len() >= 4
                    && bytes[bytes.len() - 1].is_ascii_digit()
                    && bytes[bytes.len() - 2].is_ascii_alphabetic()
                {
                    let candidate = format!("{}x", &raw_mcu[..raw_mcu.len() - 1]);
                    if let Ok(chip) = self.catalog.chip(&candidate) {
                        return Ok(chip);
                    }
                }
                Err(first_err)
            }
        }
    }

    fn parse_manifest_reserve_kib(manifest: &Value, chip: &crate::catalog::Chip) -> Outcome<u64> {
        let kib = match manifest.get("flash") {
            None | Some(Value::Null) => 0,
            Some(Value::Object(flash)) => match flash.get("reserveTailKiB") {
                None | Some(Value::Null) => 0,
                Some(value) => {
                    let kib = value.as_u64().ok_or_else(|| {
                        Failure::new(
                            "badManifest",
                            "nodu.json：flash.reserveTailKiB 必须是非负整数。",
                        )
                    })?;
                    reserve::check(chip, kib)?;
                    kib
                }
            },
            Some(_) => return Err(Failure::new("badManifest", "nodu.json：flash 必须是对象。")),
        };
        Ok(kib)
    }

    /// Resolves the target [`crate::catalog::Chip`], [`crate::catalog::Board`], and optional
    /// `reserveTailKiB` for internal bridge operations (`inspectBoard`, `flashImage`,
    /// `restoreImage`, `resetBoard`). Fails closed when `projectPath` is unreadable, malformed,
    /// or names an unknown target chip.
    fn bridge_target_and_reserve(
        &self,
        args: &Value,
    ) -> Outcome<(crate::catalog::Chip, crate::catalog::Board, Option<u64>)> {
        let explicit_mcu = arg_opt_str(args, "mcu");
        let Some(raw) = args.get("projectPath").filter(|v| !v.is_null()) else {
            let chip = match explicit_mcu {
                Some(mcu) => self.resolve_catalog_chip(mcu)?,
                None => self.catalog.chip("STM32F103C8Tx")?,
            };
            let board = if chip.id() == "STM32F103C8Tx" {
                self.catalog.board("chip-f103c8@1")?
            } else {
                crate::catalog::Board {
                    value: json!({"id": "bridge", "mcu": chip.id()}),
                    dir: self.catalog.root.clone(),
                }
            };
            return Ok((chip, board, None));
        };

        let path_str = raw
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 4096 && !s.contains('\0'))
            .ok_or_else(|| Failure::new("badRequest", "参数 projectPath 无效。"))?;
        let root = fs::canonicalize(Path::new(path_str))
            .map_err(|e| Failure::new("notProject", format!("无法打开联动工程 {path_str}：{e}")))?;

        let nodu_path = root.join("nodu.json");
        let studio_path = root.join("studio.project.json");
        let (chip, board, manifest) = if nodu_path.is_file() {
            let manifest = read_json(&nodu_path)?;
            if !manifest.is_object() {
                return Err(Failure::new(
                    "badManifest",
                    "nodu.json 不是有效的 JSON 对象。",
                ));
            }
            if crate::util::str_field(&manifest, &["kind"]) != Some("stm32-hal") {
                return Err(Failure::new(
                    "notProject",
                    "nodu.json 的 kind 不是 stm32-hal。",
                ));
            }
            let mcu = crate::util::str_field(&manifest, &["target", "mcu"])
                .ok_or_else(|| Failure::new("badManifest", "nodu.json 缺少 target.mcu。"))?;
            let chip = self.catalog.chip(mcu)?;
            let board = match crate::util::str_field(&manifest, &["target", "board"]) {
                Some(board_ref) => match self.catalog.board(board_ref) {
                    Ok(board) => {
                        if board.mcu() != chip.id() {
                            return Err(Failure::new(
                                "badManifest",
                                format!(
                                    "板卡包 {board_ref} 的芯片是 {}，与 target.mcu {} 不一致。",
                                    board.mcu(),
                                    chip.id()
                                ),
                            ));
                        }
                        board
                    }
                    Err(err) if err.code == "unknownBoard" => crate::catalog::Board {
                        value: json!({"id": board_ref, "mcu": chip.id()}),
                        dir: self.catalog.root.clone(),
                    },
                    Err(err) => return Err(err),
                },
                None => crate::catalog::Board {
                    value: json!({"id": "bridge", "mcu": chip.id()}),
                    dir: self.catalog.root.clone(),
                },
            };
            (chip, board, manifest)
        } else if studio_path.is_file() {
            let studio = read_json(&studio_path)?;
            if !studio.is_object() {
                return Err(Failure::new(
                    "badManifest",
                    "studio.project.json 不是有效的 JSON 对象。",
                ));
            }
            let raw_mcu = crate::util::str_field(&studio, &["mcu"])
                .or_else(|| crate::util::str_field(&studio, &["target", "mcu"]))
                .ok_or_else(|| {
                    Failure::new("badManifest", "studio.project.json 缺少 mcu 目标芯片声明。")
                })?;
            let chip = self.resolve_catalog_chip(raw_mcu)?;
            let board = crate::catalog::Board {
                value: json!({"id": "studio-bridge", "mcu": chip.id()}),
                dir: self.catalog.root.clone(),
            };
            (chip, board, studio)
        } else {
            return Err(Failure::new(
                "notProject",
                "联动工程目录里没有 nodu.json 或 studio.project.json，拒绝下载。",
            ));
        };

        if let Some(expected_mcu) = explicit_mcu {
            let expected_chip = self.resolve_catalog_chip(expected_mcu)?;
            if chip.id() != expected_chip.id() {
                return Err(Failure::new(
                    "wrongChip",
                    format!(
                        "联动工程的目标芯片是 {}，与桥接烧写目标 {} 不一致，没有写入。",
                        chip.id(),
                        expected_chip.id()
                    ),
                ));
            }
        }

        let kib = Self::parse_manifest_reserve_kib(&manifest, &chip)?;
        Ok((chip, board, Some(kib)))
    }

    /// Internal desktop bridge for linked course/workbench targets. The public Nodu
    /// frontend does not expose this method; the native host binds authorization,
    /// project revision, inspected UID and a verified immutable image to it.
    fn dacir_device(&self, method: &str, args: &Value, toolkit: &Toolkit) -> Outcome<Value> {
        let (chip, board, resolved_reserve_kib) = self.bridge_target_and_reserve(args)?;
        let root = self.data_dir.join("stm32").join("dacir-bridge");
        fs::create_dir_all(&root).map_err(|e| Failure::io("创建烧写记录目录", &e))?;
        let mut project = Project {
            root,
            manifest: json!({"name": "DACIR", "kind": "stm32-hal"}),
            chip,
            board,
        };
        let reserve_checked = if method == "flashImage" {
            match resolved_reserve_kib {
                Some(kib) => {
                    if kib > 0 {
                        project.manifest["flash"] = json!({"reserveTailKiB": kib});
                    }
                    Some(true)
                }
                None => Some(false),
            }
        } else {
            None
        };
        let transport = arg_opt_str(args, "method").unwrap_or("stlink");
        if !["stlink", "uart"].contains(&transport) {
            return Err(Failure::new("badRequest", "下载方式无效。"));
        }
        let probe = arg_opt_str(args, "probe").unwrap_or("");
        let port = arg_opt_str(args, "port").unwrap_or("");
        if transport == "stlink" && probe.is_empty() {
            return Err(Failure::new("noProbe", "请选择 ST-LINK。"));
        }
        if transport == "uart" && port.is_empty() {
            return Err(Failure::new("noPort", "请选择 ISP 串口。"));
        }
        // The coordinator suspends all monitor subscribers before borrowing ISP.
        let _port_lock = if transport == "uart" {
            Some(locks::lock_port(port, "DACIR ISP")?)
        } else {
            None
        };
        if method == "inspectBoard" && transport == "uart" {
            let mut link = uart::wait_for_rom(port, 115_200, &self.device_cancel)?;
            let mut identity = uart::identify(
                &mut link,
                project.chip.reg("flashSize"),
                project.chip.reg("uid"),
            )?;
            flash::check_identity(&project.chip, &identity, 0)?;
            identity["hasBackup"] = json!(self.backups.has(&identity));
            return Ok(identity);
        }
        if method == "inspectBoard" {
            let session = stlink::Session {
                toolkit,
                chip: &project.chip,
                board: &project.board,
                serial: probe,
                out: &self.out,
                cancel: &self.device_cancel,
                run_id: "inspect",
            };
            let (selected, _lock) = stlink::select_probe(&session)?;
            let session = stlink::Session {
                serial: &selected,
                ..session
            };
            let mut identity = session.identify()?;
            flash::check_identity(&project.chip, &identity, 0)?;
            identity["hasBackup"] = json!(self.backups.has(&identity));
            return Ok(identity);
        }
        let operation = arg_str(args, "operationId")?;
        let uid = arg_str(args, "uid")?;
        if method == "resetBoard" {
            if transport != "stlink" {
                return Err(Failure::new(
                    "manualReset",
                    "串口 ISP 请手动恢复 BOOT 并复位。",
                ));
            }
            if operation.len() != 32
                || !operation.bytes().all(|b| b.is_ascii_hexdigit())
                || uid.len() != 24
                || !uid.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err(Failure::new("badRequest", "复位身份无效。"));
            }
            let dir = project.root.join("operations").join(operation);
            if dir.exists() {
                return read_json(&dir.join("operation.json"));
            }
            fs::create_dir_all(&dir).map_err(|e| Failure::io("记录复位", &e))?;
            let mut record = json!({"operationId":operation,"planId":args.get("planId"),"projectId":args.get("projectId"),"buildId":args.get("buildId"),"uid":uid,"state":"started","kind":"reset"});
            write_json(&dir.join("operation.json"), &record)?;
            let session = stlink::Session {
                toolkit,
                chip: &project.chip,
                board: &project.board,
                serial: probe,
                out: &self.out,
                cancel: &self.device_cancel,
                run_id: operation,
            };
            let result = (|| {
                let (selected, _lock) = stlink::select_probe(&session)?;
                let session = stlink::Session {
                    serial: &selected,
                    ..session
                };
                let identity = session.identify()?;
                if identity["uid"] != uid {
                    return Err(Failure::new("chipChanged", "目标芯片已变化，没有复位。"));
                }
                session.start_verified(identity["uidWords"].as_str().unwrap_or_default(), None)
            })();
            match result {
                Ok(value) => {
                    record["state"] = json!("completed");
                    record["result"] = value;
                }
                Err(error) => {
                    record["state"] = json!("failed");
                    record["error"] = json!({"code":error.code,"message":error.message});
                }
            }
            write_json(&dir.join("operation.json"), &record)?;
            return Ok(record);
        }
        let expected_sha = arg_str(args, "sha256")?;
        let valid_hex = |text: &str, n: usize| {
            text.len() == n
                && text
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        if !valid_hex(operation, 32) || !valid_hex(uid, 24) || !valid_hex(expected_sha, 64) {
            return Err(Failure::new(
                "badRequest",
                "烧写操作身份、目标芯片或摘要无效。",
            ));
        }
        let restored = if method == "restoreImage" {
            let (record, file) = self.backups.get(arg_str(args, "backup")?)?;
            if record["uid"] != uid || record["deviceId"] != project.chip.device_id() {
                return Err(Failure::new("wrongBackup", "备份不属于目标芯片。"));
            }
            Some(fs::read(file).map_err(|e| Failure::io("读取备份", &e))?)
        } else {
            None
        };
        let flash_capacity = usize::try_from(project.chip.flash_size()).unwrap_or(usize::MAX);
        let max_image_bytes = if method == "restoreImage" {
            if project.chip.id() == "STM32F103C8Tx" {
                flash_capacity.max(131_072)
            } else {
                flash_capacity
            }
        } else {
            flash_capacity
        };
        let max_encoded_len = max_image_bytes
            .div_ceil(3)
            .saturating_mul(4)
            .saturating_add(64);
        let encoded = args
            .get("data")
            .and_then(Value::as_str)
            .filter(|s| s.len() <= max_encoded_len)
            .unwrap_or("");
        let bytes = if let Some(bytes) = restored {
            bytes
        } else {
            B64.decode(encoded)
                .map_err(|_| Failure::new("badRequest", "固件编码无效。"))?
        };
        if !(8..=max_image_bytes).contains(&bytes.len()) || sha256_hex(&bytes) != expected_sha {
            return Err(Failure::new(
                "badArtifact",
                "固件大小或摘要不匹配，没有写入。",
            ));
        }
        let word = |i: usize| {
            u64::from(u32::from_le_bytes([
                bytes[i],
                bytes[i + 1],
                bytes[i + 2],
                bytes[i + 3],
            ]))
        };
        let stack = word(0);
        let reset = word(4);
        let stack_valid = stack % 4 == 0
            && project
                .chip
                .spec()
                .all_ram_regions()
                .any(|r| stack > r.base() && stack <= r.end());
        let flash_base = project.chip.flash_base();
        let reset_addr = reset & !1;
        let reset_valid = reset & 1 == 1
            && reset_addr >= flash_base.saturating_add(8)
            && reset_addr < flash_base.saturating_add(bytes.len() as u64);
        if method != "restoreImage" && (!stack_valid || !reset_valid) {
            return Err(Failure::new(
                "badArtifact",
                format!("固件向量表不适用于 {}，没有写入。", project.chip.name()),
            ));
        }
        let operations = project.root.join("operations");
        fs::create_dir_all(&operations).map_err(|e| Failure::io("创建操作目录", &e))?;
        let dir = operations.join(operation);
        match fs::create_dir(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let record = read_json(&dir.join("operation.json"))?;
                if record["sha256"] != expected_sha
                    || record["uid"] != uid
                    || record["probe"] != probe
                    || record["method"] != transport
                    || record["port"] != port
                {
                    return Err(Failure::new(
                        "operationConflict",
                        "操作身份已用于其他目标或固件。",
                    ));
                }
                return Ok(record);
            }
            Err(e) => return Err(Failure::io("创建烧写操作", &e)),
        }
        let file = dir.join("firmware.bin");
        write_atomic(&file, &bytes)?;
        let mut journal = json!({"operationId":operation,"state":"started","uid":uid,"probe":probe,
            "sha256":expected_sha,"bytes":bytes.len(),"method":transport,"port":port,"planId":args.get("planId"),"backup":args.get("backup"),"projectId":args.get("projectId"),"buildId":args.get("buildId"),"mcu":project.chip.id()});
        if let Some(checked) = reserve_checked {
            journal["reserveChecked"] = json!(checked);
        }
        write_json(&dir.join("operation.json"), &journal)?;
        let image = Image {
            file,
            bytes: bytes.len() as u64,
            sha256: expected_sha.to_string(),
            bundle: None,
            tick: None,
            restore_uid: if method == "restoreImage" {
                Some(uid.to_string())
            } else {
                None
            },
        };
        let target = Target {
            method: transport,
            probe,
            port,
            baud: 115_200,
            skip_backup: false,
            expected_uid: Some(uid),
        };
        let ctx = Ctx {
            toolkit,
            project: &project,
            backups: &self.backups,
            out: &self.out,
            cancel: &self.device_cancel,
        };
        let result = flash::run(&ctx, &target, &image, operation);
        match &result {
            Ok(value) => {
                let mut value = value.clone();
                if let Some(checked) = reserve_checked {
                    value["reserveChecked"] = json!(checked);
                }
                journal["state"] = json!("completed");
                journal["result"] = value;
            }
            Err(error) => {
                journal["state"] = json!("failed");
                journal["error"] = json!({"code":error.code,"message":error.message});
            }
        }
        write_json(&dir.join("operation.json"), &journal)?;
        // Return the durable record even for a reported failure. A lost reply
        // remains unknown to the client and must never trigger an automatic retry.
        Ok(journal)
    }

    fn download(
        &self,
        method: &str,
        args: &Value,
        toolkit: &Toolkit,
        project: &Project,
    ) -> Outcome<Value> {
        check_compatible(&project.manifest, args)?;
        let mut build_id = Value::Null;
        let image = if method == "restore" {
            let (record, file) = self.backups.get(arg_str(args, "backup")?)?;
            Image {
                bytes: record["bytes"].as_u64().unwrap_or(0),
                sha256: record["sha256"].as_str().unwrap_or_default().to_string(),
                file,
                bundle: None,
                tick: None,
                restore_uid: record["uid"].as_str().map(str::to_string),
            }
        } else {
            self.trusted(project)?;
            let (record, dir) =
                build::current_artifact(project, toolkit, arg_opt_str(args, "bundle"))?;
            build_id = record["buildId"].clone();
            Image {
                file: dir.join("firmware.bin"),
                bytes: record["binaryBytes"].as_u64().unwrap_or(0),
                sha256: record["binarySha256"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                bundle: record["bundleSha256"].as_str().map(str::to_string),
                tick: record["tickAddress"].as_u64(),
                restore_uid: None,
            }
        };
        let profile = crate::auto_boot::AutoBoot::parse(
            &project.manifest["flash"]["autoBoot"],
            project.chip.id(),
        )?;
        let method_name = arg_opt_str(args, "method")
            .unwrap_or(project.flash_method())
            .to_string();
        let port = arg_opt_str(args, "port")
            .or_else(|| crate::util::str_field(&project.manifest, &["flash", "port"]))
            .unwrap_or_default()
            .to_string();
        let baud = crate::util::u64_field(&project.board.value, &["flash", "uart", "baud"])
            .and_then(|b| u32::try_from(b).ok())
            .unwrap_or(115_200);
        let target = Target {
            method: &method_name,
            probe: arg_opt_str(args, "probe").unwrap_or_default(),
            port: &port,
            baud,
            skip_backup: arg_bool(args, "skipBackup"),
            expected_uid: None,
        };
        let run_id = new_id("r");
        let erase = if method == "restore" {
            project.chip.erase_plan(image.bytes)
        } else {
            reserve::erase_plan(project, image.bytes)
        };
        self.out.event("flash.started", json!({"runId": run_id, "path": crate::util::external_tool_path(&project.root), "method": method_name, "restore": method == "restore",
            "bytes": image.bytes, "erase": erase}));
        let restores_reserve = method == "restore" && reserve::bytes(project) > 0;
        if restores_reserve {
            self.out.event(
                "flash.output",
                json!({"runId": run_id, "line": RESTORE_RESERVE_NOTICE}),
            );
        }
        let ctx = Ctx {
            toolkit,
            project,
            backups: &self.backups,
            out: &self.out,
            cancel: &self.device_cancel,
        };

        // Serial ISP borrows the monitor's port lock and gives it back afterwards (§9).
        let mut resume = None;
        let port_lock = if method_name == "uart" {
            if port.is_empty() {
                return Err(Failure::new("noPort", "串口下载需要先选择串口。"));
            }
            let mut monitor = self
                .monitor
                .lock()
                .map_err(|_| Failure::new("internal", "监视器不可用"))?;
            if monitor.is_on(&port) {
                let baud = monitor.status()["baud"]
                    .as_u64()
                    .and_then(|b| u32::try_from(b).ok())
                    .unwrap_or(115_200);
                let (name, lock) = monitor
                    .lend(&self.out)
                    .ok_or_else(|| Failure::new("internal", "监视器交接失败"))?;
                resume = Some((name, baud));
                Some(lock)
            } else {
                Some(locks::lock_port(&port, "STM32 串口下载")?)
            }
        } else {
            None
        };
        let result = flash::run(&ctx, &target, &image, &run_id).map(|mut value| {
            value["buildId"] = build_id;
            if restores_reserve {
                value["reserveRestored"] = json!(true);
                value["notice"] = json!(RESTORE_RESERVE_NOTICE);
            }
            value
        });
        if let (Some((name, baud)), Some(lock)) = (resume, port_lock)
            && let Ok(mut monitor) = self.monitor.lock()
        {
            monitor.resume(&self.out, &name, baud, lock, profile);
        }
        let done = match &result {
            Ok(value) => value.clone(),
            Err(f) => {
                json!({"ok": false, "runId": run_id, "code": f.code, "message": f.message, "detail": f.detail})
            }
        };
        self.out.event("flash.done", done);
        result
    }
}

fn host_path_arg(args: &Value) -> Outcome<Option<&str>> {
    match args.get("hostPath") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.len() <= 65_536 && !s.contains('\0') => Ok(Some(s.as_str())),
        Some(_) => Err(Failure::new("badRequest", "参数 hostPath 无效。")),
    }
}

fn monitor_payload(args: &Value) -> Outcome<Vec<u8>> {
    const MAX_BYTES: usize = 64 * 1024;
    // Serial data is bounded by its decoded size, not the 4096-byte limit
    // used for paths and other short request arguments.
    let encoded = args
        .get("data")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Failure::new("badRequest", "缺少参数 data"))?;
    if encoded.len() > MAX_BYTES.div_ceil(3) * 4 {
        return Err(Failure::new("badRequest", "一次最多发送 64 KB。"));
    }
    let data = B64
        .decode(encoded)
        .map_err(|_| Failure::new("badRequest", "数据不是有效的 base64。"))?;
    if data.len() > MAX_BYTES {
        return Err(Failure::new("badRequest", "一次最多发送 64 KB。"));
    }
    Ok(data)
}

fn check_compatible(manifest: &Value, args: &Value) -> Outcome<()> {
    if manifest.pointer("/target/vendor").and_then(Value::as_str) == Some("compatible")
        && !arg_bool(args, "compatibleConfirmed")
    {
        return Err(Failure::new(
            "compatibilityConfirmation",
            "兼容芯片尚未验证，请确认具体型号后再下载。",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod arduino_port_tests {
    use super::*;

    #[test]
    fn monitor_payload_accepts_large_serial_messages_up_to_64_kib() {
        for size in [3073, 4200, 64 * 1024] {
            let bytes: Vec<u8> = (0u8..=u8::MAX).cycle().take(size).collect();
            assert_eq!(
                monitor_payload(&json!({"data": B64.encode(&bytes)})).unwrap(),
                bytes
            );
        }
    }

    #[test]
    fn monitor_payload_rejects_oversized_or_invalid_data() {
        for size in [64 * 1024 + 1, 64 * 1024 + 3] {
            assert!(monitor_payload(&json!({"data": B64.encode(vec![0; size])})).is_err());
        }
        for value in [
            json!({}),
            json!({"data": 42}),
            json!({"data": ""}),
            json!({"data": "invalid!"}),
        ] {
            assert!(monitor_payload(&value).is_err());
        }
    }

    #[test]
    fn external_upload_keeps_cross_process_reservation_until_owned_release() {
        let root = std::env::temp_dir().join(new_id("arduino-lease"));
        let service = Service::new(
            root.join("resources"),
            root.join("toolkit"),
            root.join("data"),
            Box::new(std::io::sink()),
        );
        // A reservation does not open hardware; absent monitor state remains closed.
        let port = format!("/dev/{}", new_id("nodu-test"));
        let acquired = service
            .inner
            .quick(
                "acquireExternalPort",
                &json!({"port": port, "token": "owner"}),
            )
            .unwrap();
        assert_eq!(acquired["wasOpen"], false);
        assert!(service.inner.device_busy.load(Ordering::Acquire));
        assert!(locks::lock_port(&port, "second client").is_err());
        assert!(
            service
                .inner
                .quick(
                    "releaseExternalPort",
                    &json!({"token": "stale", "restore": false})
                )
                .is_err()
        );
        assert!(locks::lock_port(&port, "second client").is_err());
        service
            .inner
            .quick(
                "releaseExternalPort",
                &json!({"token": "owner", "restore": false}),
            )
            .unwrap();
        assert!(!service.inner.device_busy.load(Ordering::Acquire));
        assert!(locks::lock_port(&port, "second client").is_ok());
        assert!(
            service
                .inner
                .quick(
                    "releaseExternalPort",
                    &json!({"token": "owner", "restore": false})
                )
                .is_err()
        );
    }
}

#[cfg(test)]
mod observe_service_tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::observe::testing::{Sink, backend, project, toolkit};

    fn service(dir: &Path) -> (Service, Sink, Arc<crate::observe::testing::FakeBackend>) {
        let sink = Sink::default();
        let fake = backend(dir);
        let resources =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scope-extension/resources/stm32");
        let toolkit_root = toolkit(dir).root;
        let service = Service::with_backend(
            resources,
            toolkit_root,
            dir.join("data"),
            Box::new(sink.clone()),
            Arc::clone(&fake) as Arc<dyn observe::Backend>,
        );
        (service, sink, fake)
    }

    fn reply(sink: &Sink, id: u64) -> Value {
        let lines = sink.wait(&format!("reply {id}"), |l| l.iter().any(|m| m["id"] == id));
        lines.into_iter().find(|m| m["id"] == id).unwrap()
    }

    #[test]
    fn downloads_suspend_and_resume_the_live_link() {
        let temp = tempfile::tempdir().unwrap();
        let (service, sink, fake) = service(temp.path());
        let a = project(temp.path(), "a").root.display().to_string();
        Inner::handle(
            &service.inner,
            json!(1),
            "observeOpen",
            json!({"path": a, "expressions": [], "rtt": true}),
        );
        let session = reply(&sink, 1)["result"]["session"]
            .as_str()
            .unwrap()
            .to_string();
        Inner::handle(&service.inner, json!(2), "flash", json!({"path": a}));
        assert_eq!(
            reply(&sink, 2)["code"],
            "untrusted",
            "the download itself is refused before any device access"
        );
        let lines = sink.lines();
        let states: Vec<&Value> = lines
            .iter()
            .filter(|m| m["event"] == "observe.state" && m["data"]["session"] == session.as_str())
            .map(|m| &m["data"]["state"])
            .collect();
        assert_eq!(states, ["suspended", "running"]);
        assert_eq!(fake.connector.connects.load(Ordering::SeqCst), 2);
        assert!(fake.connector.mock(0).is_shutdown());
        Inner::handle(&service.inner, json!(3), "observeStatus", json!({}));
        assert_eq!(reply(&sink, 3)["result"]["state"], "running");
        Inner::handle(&service.inner, json!(4), "ping", json!({}));
        let capabilities = reply(&sink, 4)["result"]["capabilities"].clone();
        for wanted in [
            "observe.memory",
            "observe.session",
            "observe.rtt",
            "components",
            "fonts",
            "test.host",
        ] {
            assert!(
                capabilities.as_array().unwrap().iter().any(|c| c == wanted),
                "{wanted}"
            );
        }
        service.inner.observer.shutdown();
    }

    #[test]
    fn device_queue_excludes_downloads_while_a_link_opens_and_cancel_stops_it() {
        let temp = tempfile::tempdir().unwrap();
        let (service, sink, fake) = service(temp.path());
        let a = project(temp.path(), "a").root.display().to_string();
        fake.connector.gate.store(true, Ordering::Relaxed);
        Inner::handle(&service.inner, json!(1), "observeOpen", json!({"path": a}));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !service.inner.device_busy.load(Ordering::Acquire) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        Inner::handle(&service.inner, json!(2), "flash", json!({"path": a}));
        assert_eq!(reply(&sink, 2)["code"], "deviceBusy");
        Inner::handle(
            &service.inner,
            json!(3),
            "readSymbols",
            json!({"path": a, "expressions": ["x"]}),
        );
        assert_eq!(reply(&sink, 3)["code"], "deviceBusy");
        service
            .inner
            .quick("cancel", &json!({"queue": "device"}))
            .unwrap();
        assert_eq!(reply(&sink, 1)["code"], "cancelled");
        assert_eq!(fake.connector.connects.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn service_exit_ends_openocd() {
        let temp = tempfile::tempdir().unwrap();
        let (service, sink, fake) = service(temp.path());
        let a = project(temp.path(), "a").root.display().to_string();
        let input = format!(
            "{}\n",
            json!({"id": 1, "method": "observeOpen", "args": {"path": a, "expressions": []}})
        );
        service.serve_lines(std::io::Cursor::new(input));
        assert!(reply(&sink, 1)["result"]["session"].is_string());
        assert!(
            fake.connector.mock(0).is_shutdown(),
            "stdin closing shuts OpenOCD down"
        );
        assert!(
            sink.events("observe.state")
                .iter()
                .any(|e| e["state"] == "closed" && e["reason"] == "服务已退出")
        );
    }

    #[test]
    fn worker_panic_resets_busy_flag_via_raii_guard_and_replies_internal_error() {
        let temp = tempfile::tempdir().unwrap();
        let (service, sink, fake) = service(temp.path());
        let a = project(temp.path(), "a").root.display().to_string();
        fake.connector.panic_once.store(true, Ordering::SeqCst);
        Inner::handle(
            &service.inner,
            json!(1),
            "readMemory",
            json!({"path": a, "address": 0x2000_0000_u32, "length": 4}),
        );
        assert_eq!(reply(&sink, 1)["code"], "internal");
        assert!(
            !service.inner.device_busy.load(Ordering::Acquire),
            "RAII guard cleared device_busy on panic"
        );

        // Subsequent device-queue requests proceed normally instead of deadlocking on deviceBusy.
        Inner::handle(
            &service.inner,
            json!(2),
            "readMemory",
            json!({"path": a, "address": 0x2000_0020_u32, "length": 4}),
        );
        assert_eq!(reply(&sink, 2)["result"]["halted"], false);
    }
}

#[cfg(test)]
mod dacir_bridge_tests {
    use super::*;

    fn test_service(dir: &Path) -> (Service, Toolkit) {
        let resources =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scope-extension/resources/stm32");
        let toolkit_root = dir.join("toolkit");
        fs::create_dir_all(&toolkit_root).unwrap();
        write_json(
            &toolkit_root.join("toolkit.json"),
            &json!({"version": "test", "files": []}),
        )
        .unwrap();
        let toolkit = Toolkit::open(&toolkit_root).unwrap();
        let service = Service::new(
            resources,
            toolkit_root,
            dir.join("data"),
            Box::new(std::io::sink()),
        );
        (service, toolkit)
    }

    fn valid_f103_image(len: usize) -> Vec<u8> {
        let mut bytes = vec![0xffu8; len];
        bytes[0..4].copy_from_slice(&0x2000_5000u32.to_le_bytes());
        bytes[4..8].copy_from_slice(&0x0800_0101u32.to_le_bytes());
        bytes
    }

    fn flash_args(op_byte: char, bytes: &[u8], project_path: Option<&Path>) -> Value {
        let mut args = json!({
            "method": "stlink",
            // Invalid selector syntax stops before any USB enumeration or OpenOCD launch.
            "probe": "invalid!probe",
            "operationId": op_byte.to_string().repeat(32),
            "uid": "b".repeat(24),
            "sha256": sha256_hex(bytes),
            "data": B64.encode(bytes),
        });
        if let Some(p) = project_path {
            args["projectPath"] = json!(p.display().to_string());
        }
        args
    }

    #[test]
    fn flash_image_refuses_unopenable_projects_chip_mismatch_and_invalid_reserve() {
        let temp = tempfile::tempdir().unwrap();
        let (service, toolkit) = test_service(temp.path());
        let full_image = valid_f103_image(65536);

        // Missing directory, missing nodu.json, broken JSON and non-STM32 manifests are refused.
        assert_eq!(
            service
                .inner
                .dacir_device(
                    "flashImage",
                    &flash_args('1', &full_image, Some(&temp.path().join("missing"))),
                    &toolkit
                )
                .unwrap_err()
                .code,
            "notProject",
        );
        let empty = temp.path().join("empty");
        fs::create_dir_all(&empty).unwrap();
        assert_eq!(
            service
                .inner
                .dacir_device(
                    "flashImage",
                    &flash_args('2', &full_image, Some(&empty)),
                    &toolkit
                )
                .unwrap_err()
                .code,
            "notProject",
        );
        let broken = temp.path().join("broken");
        fs::create_dir_all(&broken).unwrap();
        fs::write(broken.join("nodu.json"), "{not-json").unwrap();
        assert_eq!(
            service
                .inner
                .dacir_device(
                    "flashImage",
                    &flash_args('3', &full_image, Some(&broken)),
                    &toolkit
                )
                .unwrap_err()
                .code,
            "badFile",
        );

        // Explicit `mcu` mismatch against `projectPath` is refused; unknown chip IDs fail closed.
        let f407 = temp.path().join("f407");
        fs::create_dir_all(&f407).unwrap();
        write_json(
            &f407.join("nodu.json"),
            &json!({"kind": "stm32-hal", "target": {"mcu": "STM32F407ZGTx", "board": "chip-f407zg@1"}, "flash": {"reserveTailKiB": 128}}),
        )
        .unwrap();
        let mut mismatch_args = flash_args('4', &full_image, Some(&f407));
        mismatch_args["mcu"] = json!("STM32F103C8Tx");
        assert_eq!(
            service
                .inner
                .dacir_device("flashImage", &mismatch_args, &toolkit)
                .unwrap_err()
                .code,
            "wrongChip",
        );

        let unknown_mcu = temp.path().join("unknown-mcu");
        fs::create_dir_all(&unknown_mcu).unwrap();
        write_json(
            &unknown_mcu.join("nodu.json"),
            &json!({"kind": "stm32-hal", "target": {"mcu": "STM32X999ZZTx", "board": "future-board@99"}}),
        )
        .unwrap();
        assert_eq!(
            service
                .inner
                .dacir_device(
                    "flashImage",
                    &flash_args('5', &full_image, Some(&unknown_mcu)),
                    &toolkit
                )
                .unwrap_err()
                .code,
            "unknownChip",
        );

        // Non-F103 projects (`nodu.json` and `studio.project.json`) resolve their real chip geometry via `nodu-target`
        // instead of falling back to STM32F103C8Tx!
        let mut g4_over = vec![0xffu8; 508 * 1024 + 16];
        g4_over[0..4].copy_from_slice(&0x2001_8000u32.to_le_bytes());
        g4_over[4..8].copy_from_slice(&0x0800_0101u32.to_le_bytes());
        let studio_g4 = temp.path().join("studio-g474");
        fs::create_dir_all(&studio_g4).unwrap();
        write_json(
            &studio_g4.join("studio.project.json"),
            &json!({"mcu": "STM32G474RET6", "flash": {"reserveTailKiB": 4}}),
        )
        .unwrap();
        let g4_journal = service
            .inner
            .dacir_device(
                "flashImage",
                &flash_args('9', &g4_over, Some(&studio_g4)),
                &toolkit,
            )
            .unwrap();
        assert_eq!(g4_journal["mcu"], "STM32G474RETx");
        assert_eq!(g4_journal["reserveChecked"], true);
        assert_eq!(g4_journal["error"]["code"], "flashReserved");

        let mut g4_fit = vec![0xffu8; 100 * 1024];
        g4_fit[0..4].copy_from_slice(&0x1000_8000u32.to_le_bytes()); // G474 CCM RAM top
        g4_fit[4..8].copy_from_slice(&0x0800_0101u32.to_le_bytes());
        let g4_ok_journal = service
            .inner
            .dacir_device(
                "flashImage",
                &flash_args('a', &g4_fit, Some(&studio_g4)),
                &toolkit,
            )
            .unwrap();
        assert_eq!(g4_ok_journal["mcu"], "STM32G474RETx");
        assert_eq!(g4_ok_journal["reserveChecked"], true);
        assert_eq!(
            g4_ok_journal["error"]["code"], "badProbe",
            "100 KiB G474 image with CCM stack passed F103-exceeding size & reserve checks"
        );

        // Project::open fails on an unknown board pack, fallback reads nodu.json and enforces reserveTailKiB.
        let unknown_board = temp.path().join("unknown-board");
        fs::create_dir_all(&unknown_board).unwrap();
        write_json(
            &unknown_board.join("nodu.json"),
            &json!({"kind": "stm32-hal", "target": {"mcu": "STM32F103C8Tx", "board": "future-board@99"}, "flash": {"reserveTailKiB": 1}}),
        ).unwrap();
        assert!(Project::open(&unknown_board, &service.inner.catalog).is_err());
        let journal = service
            .inner
            .dacir_device(
                "flashImage",
                &flash_args('6', &full_image, Some(&unknown_board)),
                &toolkit,
            )
            .unwrap();
        assert_eq!(journal["state"], "failed");
        assert_eq!(journal["error"]["code"], "flashReserved");
        assert_eq!(journal["reserveChecked"], true);

        // Invalid `reserveTailKiB` values are rejected on both openable and fallback projects, never treated as 0.
        for bad_flash in [
            json!({"reserveTailKiB": "1"}),
            json!({"reserveTailKiB": 1.5}),
            json!({"reserveTailKiB": -1}),
            json!({"reserveTailKiB": true}),
            json!({"reserveTailKiB": 64}),
            json!("not-an-object"),
        ] {
            for board in ["chip-f103c8@1", "future-board@99"] {
                let dir = temp.path().join(new_id("bad-reserve"));
                fs::create_dir_all(&dir).unwrap();
                write_json(&dir.join("nodu.json"), &json!({"kind": "stm32-hal", "target": {"mcu": "STM32F103C8Tx", "board": board}, "flash": bad_flash})).unwrap();
                assert_eq!(
                    service
                        .inner
                        .dacir_device(
                            "flashImage",
                            &flash_args('7', &full_image, Some(&dir)),
                            &toolkit
                        )
                        .unwrap_err()
                        .code,
                    "badManifest",
                    "{board}: {bad_flash}",
                );
            }
        }

        // Without `projectPath`, existing behaviour is preserved and the journal marks `reserveChecked: false`.
        let unchecked = service
            .inner
            .dacir_device("flashImage", &flash_args('8', &full_image, None), &toolkit)
            .unwrap();
        assert_eq!(unchecked["reserveChecked"], false);
        assert_eq!(
            unchecked["error"]["code"], "badProbe",
            "passed reserve check and stopped on invalid probe selector"
        );

        // `upgradeProject` requires a trusted project, matching `build`.
        let p_dir = temp.path().join("untrusted-upgrade");
        fs::create_dir_all(p_dir.join("cmake")).unwrap();
        fs::write(p_dir.join("cmake/nodu.cmake"), "# v1\n").unwrap();
        write_json(&p_dir.join("nodu.json"), &json!({"kind": "stm32-hal", "target": {"mcu": "STM32F103C8Tx", "board": "chip-f103c8@1"}})).unwrap();
        assert_eq!(
            service
                .inner
                .quick(
                    "upgradeProject",
                    &json!({"path": p_dir.display().to_string(), "apply": false})
                )
                .unwrap_err()
                .code,
            "untrusted",
        );
        service
            .inner
            .quick(
                "trustProject",
                &json!({"path": p_dir.display().to_string()}),
            )
            .unwrap();
        assert!(
            service
                .inner
                .quick(
                    "upgradeProject",
                    &json!({"path": p_dir.display().to_string(), "apply": false})
                )
                .is_ok()
        );

        // `addComponent` allows preview on untrusted projects, but `apply: true` requires trust.
        let c_dir = temp.path().join("untrusted-component");
        fs::create_dir_all(&c_dir).unwrap();
        write_json(&c_dir.join("nodu.json"), &json!({"kind": "stm32-hal", "target": {"mcu": "STM32F103C8Tx", "board": "chip-f103c8@1"}})).unwrap();
        let preview = service
            .inner
            .quick(
                "addComponent",
                &json!({"path": c_dir.display().to_string(), "id": "rtt", "apply": false}),
            )
            .unwrap();
        assert_eq!(preview["applied"], false);
        assert_eq!(
            service
                .inner
                .quick(
                    "addComponent",
                    &json!({"path": c_dir.display().to_string(), "id": "rtt", "apply": true})
                )
                .unwrap_err()
                .code,
            "untrusted",
        );
        assert!(!c_dir.join("App/nodu_rtt.c").exists());
        service
            .inner
            .quick(
                "trustProject",
                &json!({"path": c_dir.display().to_string()}),
            )
            .unwrap();
        let applied = service
            .inner
            .quick(
                "addComponent",
                &json!({"path": c_dir.display().to_string(), "id": "rtt", "apply": true}),
            )
            .unwrap();
        assert_eq!(applied["applied"], true);
    }
}

#[cfg(test)]
mod ai_bus_service_tests {
    use super::*;

    fn test_service(dir: &Path) -> Service {
        let resources =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scope-extension/resources/stm32");
        let toolkit_root = dir.join("toolkit");
        fs::create_dir_all(&toolkit_root).unwrap();
        write_json(
            &toolkit_root.join("toolkit.json"),
            &json!({"version": "test", "files": [{"path": "marker.txt", "size": 2, "sha256": sha256_hex(b"ok")}]}),
        )
        .unwrap();
        fs::write(toolkit_root.join("marker.txt"), b"ok").unwrap();
        Service::new(
            resources,
            toolkit_root,
            dir.join("data"),
            Box::new(std::io::sink()),
        )
    }

    #[test]
    fn ai_list_tools_and_call_tool_enforce_capability_sets_and_schemars() {
        let temp = tempfile::tempdir().unwrap();
        let service = test_service(temp.path());

        let ro_list = service
            .inner
            .quick("aiListTools", &json!({}))
            .expect("default aiListTools");
        let ro_names: Vec<&str> = ro_list["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(ro_names.contains(&"c_ast_inspect"));
        assert!(ro_names.contains(&"debug_snapshot"));
        assert!(ro_names.contains(&"build_project"));
        assert!(!ro_names.contains(&"flash_firmware"));
        assert!(!ro_names.contains(&"write_symbol"));
        // Verify schemars auto-derived JSON Schema object is attached.
        let ast_tool = ro_list["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "c_ast_inspect")
            .unwrap();
        assert_eq!(ast_tool["inputSchema"]["type"], "object");

        let rw_list = service
            .inner
            .quick("aiListTools", &json!({"allowDeviceWrite": true}))
            .expect("rw aiListTools");
        let rw_names: Vec<&str> = rw_list["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(rw_names.contains(&"flash_firmware"));
        assert!(rw_names.contains(&"write_symbol"));

        // Built-in `c_ast_inspect` succeeds in default read-only mode.
        let ast = service
            .inner
            .quick(
                "aiCallTool",
                &json!({
                    "name": "c_ast_inspect",
                    "arguments": {"source": "#include <stdint.h>\nint pid_step(int err) { return err * 2; }\n"}
                }),
            )
            .expect("c_ast_inspect");
        assert_eq!(ast["hasSyntaxErrors"], false);
        assert_eq!(ast["functions"], json!(["pid_step"]));

        // `flash_firmware` is blocked by CapabilitySet when `allowDeviceWrite` is false.
        let denied = service
            .inner
            .quick(
                "aiCallTool",
                &json!({
                    "name": "flash_firmware",
                    "arguments": {}
                }),
            )
            .unwrap_err();
        assert_eq!(denied.code, "permissionDenied");
    }

    #[test]
    fn ai_debug_snapshot_aggregates_target_freshness_reserve_and_c_ast_envelope() {
        let temp = tempfile::tempdir().unwrap();
        let service = test_service(temp.path());
        let proj = temp.path().join("demo");
        fs::create_dir_all(proj.join("App")).unwrap();
        fs::create_dir_all(proj.join("Core/Src")).unwrap();
        write_json(
            &proj.join("nodu.json"),
            &json!({
                "schema": 2,
                "kind": "stm32-hal",
                "name": "Demo",
                "target": {"mcu": "STM32F407ZGTx", "board": "chip-f407zg@1"},
                "flash": {"reserveTailKiB": 128}
            }),
        )
        .unwrap();
        fs::write(
            proj.join("App/control.c"),
            "int clamp_pwm(int v) { return v > 100 ? 100 : v; }\n",
        )
        .unwrap();
        fs::write(
            proj.join("Core/Src/broken.c"),
            "int broken( { return 0; }\n",
        )
        .unwrap();

        // Untrusted project reports `untrustedProject` inside an `UntrustedEnvelope`.
        let snap_untrusted = service
            .inner
            .quick(
                "aiDebugSnapshot",
                &json!({"path": proj.display().to_string()}),
            )
            .expect("untrusted snapshot");
        let decoded: nodu_ai_bus::UntrustedEnvelope<nodu_ai_bus::HardwareDebugSnapshot> =
            serde_json::from_value(snap_untrusted.clone()).expect("valid UntrustedEnvelope");
        assert_eq!(snap_untrusted["untrusted"], true);
        assert_eq!(
            decoded.as_untrusted_payload().freshness,
            nodu_ai_bus::FreshnessState::UntrustedProject
        );
        assert_eq!(
            decoded.as_untrusted_payload().target.chip_id,
            "STM32F407ZGTx"
        );
        assert_eq!(
            decoded.as_untrusted_payload().target.reserved_flash_bytes,
            128 * 1024
        );
        assert!(
            decoded
                .as_untrusted_payload()
                .target
                .memory_regions
                .iter()
                .any(|r| r.base_address == 0x1000_0000 && r.size_bytes == 64 * 1024),
            "CCM RAM included in target memory regions"
        );
        assert_eq!(
            decoded
                .as_untrusted_payload()
                .source_health
                .inspected_file_count,
            2
        );
        assert_eq!(
            decoded
                .as_untrusted_payload()
                .source_health
                .files_with_syntax_errors,
            1
        );
        assert!(
            decoded
                .as_untrusted_payload()
                .source_health
                .defined_functions
                .contains(&"clamp_pwm".to_string())
        );

        // After trusting, freshness transitions to `noBuild`.
        service
            .inner
            .quick("trustProject", &json!({"path": proj.display().to_string()}))
            .unwrap();
        let snap_trusted = service
            .inner
            .quick(
                "aiDebugSnapshot",
                &json!({"path": proj.display().to_string()}),
            )
            .expect("trusted snapshot");
        assert_eq!(snap_trusted["freshness"], "noBuild");
    }

    #[test]
    fn ai_check_provider_validates_all_rig_providers_and_redacts_secrets() {
        let temp = tempfile::tempdir().unwrap();
        let service = test_service(temp.path());
        let secret = "sk-live-ultra-secret-credential-998877";

        for provider in [
            "openai-chat",
            "openai-responses",
            "anthropic",
            "gemini",
            "deepseek",
        ] {
            let checked = service
                .inner
                .quick(
                    "aiCheckProvider",
                    &json!({
                        "provider": provider,
                        "modelId": "test-model-v1",
                        "apiKey": secret,
                        "maxTokens": 2048,
                    }),
                )
                .expect(provider);
            assert_eq!(checked["ok"], true);
            assert_eq!(checked["hasApiKey"], true);
            assert_eq!(checked["apiKey"], nodu_ai_bus::REDACTED_SECRET_LITERAL);
            assert!(
                !checked.to_string().contains(secret),
                "secret must never appear in response: {checked}"
            );
        }

        // Ollama works without an API key.
        let ollama = service
            .inner
            .quick(
                "aiCheckProvider",
                &json!({
                    "provider": "ollama",
                    "modelId": "qwen3:8b",
                    "baseUrl": "http://127.0.0.1:11434",
                }),
            )
            .expect("ollama");
        assert_eq!(ollama["ok"], true);
        assert_eq!(ollama["hasApiKey"], false);
        assert!(ollama["apiKey"].is_null());

        // Invalid baseUrl fails closed without leaking the secret in the error message.
        let bad_err = service
            .inner
            .quick(
                "aiCheckProvider",
                &json!({
                    "provider": "openai-chat",
                    "modelId": "gpt-4o",
                    "baseUrl": format!("ftp://bad-host/{secret}"),
                    "apiKey": secret,
                }),
            )
            .unwrap_err();
        assert_eq!(bad_err.code, "badProvider");
        assert!(!bad_err.message.contains(secret));
    }

    #[test]
    fn runtime_tool_backend_binds_all_standard_tools_and_mcp_server_never_exposes_unbound_shells() {
        let temp = tempfile::tempdir().unwrap();
        let service = test_service(temp.path());

        let proj = temp.path().join("f407-hil");
        fs::create_dir_all(proj.join("App")).unwrap();
        write_json(
            &proj.join("nodu.json"),
            &json!({
                "schema": 2,
                "kind": "stm32-hal",
                "name": "F407HilDemo",
                "target": {"mcu": "STM32F407ZGTx", "board": "chip-f407zg@1"},
                "flash": {"reserveTailKiB": 128}
            }),
        )
        .unwrap();
        fs::write(
            proj.join("App/motor.c"),
            "#include <stdint.h>\nint32_t step_current(int32_t target) { return target / 2; }\n",
        )
        .unwrap();
        let proj_str = proj.display().to_string();
        service
            .inner
            .quick("trustProject", &json!({"path": proj_str}))
            .expect("trust F407 project");

        // 1. Default `CapabilitySet::mcp_default()` completely hides DeviceWrite / DebugHalt / ToolingMaintenance tools.
        let ro_tools = service
            .tool_bus()
            .list_tools(&nodu_ai_bus::CapabilitySet::mcp_default());
        assert_eq!(ro_tools.len(), 11);
        for desc in &ro_tools {
            assert!(
                !matches!(
                    desc.operation_class,
                    nodu_ai_bus::OperationClass::DeviceWrite
                        | nodu_ai_bus::OperationClass::DebugHalt
                        | nodu_ai_bus::OperationClass::ToolingMaintenance
                ),
                "default MCP tool list must never include mutation/halt/maintenance tool: {}",
                desc.name
            );
        }

        // 2. Calling `debug_snapshot`, `project_status`, `c_ast_inspect`, and `monitor_read` via `ToolBus`
        // returns real structured `Service` outputs (zero "runtime handler is not attached").
        let snap_res = service
            .inner
            .quick(
                "aiCallTool",
                &json!({
                    "path": proj_str,
                    "name": "debug_snapshot",
                    "arguments": {}
                }),
            )
            .expect("call debug_snapshot via ToolBus");
        assert_eq!(snap_res["untrusted"], true);
        let decoded_snap: nodu_ai_bus::UntrustedEnvelope<nodu_ai_bus::HardwareDebugSnapshot> =
            serde_json::from_value(snap_res).expect("decode HardwareDebugSnapshot envelope");
        let payload = decoded_snap.as_untrusted_payload();
        assert_eq!(payload.target.chip_id, "STM32F407ZGTx");
        assert_eq!(
            payload.target.memory_regions.len(),
            3,
            "1 Flash + 2 RAM domains (SRAM + CCM) on STM32F407ZGTx"
        );
        assert_eq!(payload.freshness, nodu_ai_bus::FreshnessState::NoBuild);
        assert_eq!(payload.source_health.inspected_file_count, 1);
        assert!(
            payload
                .source_health
                .defined_functions
                .contains(&"step_current".to_owned())
        );

        let proj_info = service
            .inner
            .quick(
                "aiCallTool",
                &json!({
                    "path": proj_str,
                    "name": "project_status",
                    "arguments": {}
                }),
            )
            .expect("call project_status via ToolBus");
        assert_eq!(proj_info["chip"]["id"], "STM32F407ZGTx");
        assert_eq!(proj_info["trusted"], true);
        assert_eq!(proj_info["reserve"]["bytes"], 128 * 1024);

        let ast_file = service
            .inner
            .quick(
                "aiCallTool",
                &json!({
                    "path": proj_str,
                    "name": "c_ast_inspect",
                    "arguments": {"file": "App/motor.c"}
                }),
            )
            .expect("call c_ast_inspect on project file");
        assert_eq!(ast_file["hasSyntaxErrors"], false);
        assert_eq!(ast_file["functions"], json!(["step_current"]));

        let mon_status = service
            .inner
            .quick(
                "aiCallTool",
                &json!({
                    "path": proj_str,
                    "name": "monitor_read",
                    "arguments": {"source": "rtt"}
                }),
            )
            .expect("call monitor_read (rtt) via ToolBus");
        assert_eq!(mon_status["untrusted"], true);
        assert_eq!(mon_status["source"], "rtt");
        assert_eq!(mon_status["rtt"]["open"], false);

        // 3. Even write tools (when `allowDeviceWrite: true`) invoke real Service logic, never an unbound handler!
        let write_attempt = service
            .inner
            .quick(
                "aiCallTool",
                &json!({
                    "path": proj_str,
                    "allowDeviceWrite": true,
                    "name": "write_symbol",
                    "arguments": {"expression": "g_missing", "value": 1}
                }),
            )
            .expect_err("no build yet -> real Service noBuild failure, never unbound handler");
        assert!(
            !write_attempt
                .message
                .contains("runtime handler is not attached"),
            "unexpected unbound message: {}",
            write_attempt.message
        );
        assert!(
            write_attempt.message.contains("noBuild"),
            "expected real Service noBuild failure, got: {}",
            write_attempt.message
        );

        // 4. `build_mcp_server` binds real Service when resources are found, and falls back to
        // `ToolBus::with_standalone_tools` (only 2 tools) in a bare binary directory.
        let resources =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scope-extension/resources/stm32");
        let (full_mcp, backing) = crate::ai::build_mcp_server(
            crate::ai::McpStdioOptions {
                allow_device_write: false,
                project_root: Some(proj.clone()),
                resources: Some(resources),
                toolkit: Some(temp.path().join("toolkit")),
                data_dir: Some(temp.path().join("mcp-data")),
                fonts: None,
            },
            None,
            None,
        )
        .expect("build Service-backed MCP server");
        assert!(backing.is_some());
        assert_eq!(full_mcp.mcp_tools().len(), 11);

        let bare_exe = temp.path().join("isolated/bin/nodu-embedded");
        fs::create_dir_all(bare_exe.parent().unwrap()).unwrap();
        let (standalone_mcp, standalone_backing) = crate::ai::build_mcp_server(
            crate::ai::McpStdioOptions {
                allow_device_write: true,
                project_root: Some(proj),
                resources: None,
                toolkit: None,
                data_dir: None,
                fonts: None,
            },
            Some(&bare_exe),
            Some(temp.path()),
        )
        .expect("build standalone fallback MCP server");
        assert!(standalone_backing.is_none());
        let standalone_names: Vec<String> = standalone_mcp
            .mcp_tools()
            .into_iter()
            .map(|t| t.name.into_owned())
            .collect();
        assert_eq!(standalone_names, ["debug_snapshot", "c_ast_inspect"]);
    }

    #[test]
    fn sidecar_update_readiness_and_shutdown_if_idle_respect_busy_state_and_drain_serve() {
        struct VecSink(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for VecSink {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let temp = tempfile::tempdir().unwrap();
        let service = test_service(temp.path());

        // 1. Idle sidecar reports `ready: true`, `busy: false`, and zero blockers.
        let idle = service
            .inner
            .quick("updateReadiness", &json!({}))
            .expect("idle updateReadiness");
        assert_eq!(idle["ready"], true);
        assert_eq!(idle["busy"], false);
        assert_eq!(idle["blockers"], json!([]));
        assert_eq!(idle["activeDebug"], false);
        assert_eq!(idle["activeDeviceOperations"], 0);

        // 2. Holding `acquireExternalPort` marks device_busy -> `updateReadiness` reports
        // `device_write_active` and `shutdownIfIdle` refuses with `coordinatorBusy`.
        service
            .inner
            .quick(
                "acquireExternalPort",
                &json!({"port": "/dev/cu.nodu-update-readiness-test", "token": "tok-1"}),
            )
            .expect("acquireExternalPort");
        let busy = service
            .inner
            .quick("updateReadiness", &json!({}))
            .expect("busy updateReadiness");
        assert_eq!(busy["ready"], false);
        assert_eq!(busy["busy"], true);
        assert_eq!(busy["blockers"], json!(["device_write_active"]));
        assert_eq!(busy["activeDeviceOperations"], 1);

        let refused = service
            .inner
            .quick("shutdownIfIdle", &json!({}))
            .expect_err("must refuse shutdownIfIdle while external upload port is held");
        assert_eq!(refused.code, "coordinatorBusy");
        let detail = refused.detail.expect("busy detail");
        assert_eq!(detail["accepted"], false);
        assert_eq!(detail["draining"], false);
        assert_eq!(detail["blockers"], json!(["device_write_active"]));

        service
            .inner
            .quick(
                "releaseExternalPort",
                &json!({"token": "tok-1", "restore": false}),
            )
            .expect("releaseExternalPort");
        assert!(service.update_readiness().is_ready());

        // 3. Admitted in-flight dispatch blocks `updateReadiness` with `sidecar_busy` and refuses `shutdownIfIdle`.
        {
            let guard = service
                .inner
                .admit_borrowed()
                .expect("admit in-flight dispatch");
            let busy_inflight = service
                .inner
                .quick("updateReadiness", &json!({}))
                .expect("updateReadiness during admitted dispatch");
            assert_eq!(busy_inflight["ready"], false);
            assert_eq!(busy_inflight["busy"], true);
            assert_eq!(busy_inflight["blockers"], json!(["sidecar_busy"]));

            let refused_inflight = service
                .inner
                .quick("shutdownIfIdle", &json!({}))
                .expect_err("must refuse shutdownIfIdle while admitted dispatch is in flight");
            assert_eq!(refused_inflight.code, "coordinatorBusy");
            assert_eq!(
                refused_inflight.detail.expect("busy detail")["blockers"],
                json!(["sidecar_busy"])
            );
            drop(guard);
        }
        assert!(service.update_readiness().is_ready());

        // 4. `aiListTools` (even with `allowDeviceWrite: true`) never exposes self-update RPCs.
        let rw_tools = service
            .inner
            .quick("aiListTools", &json!({"allowDeviceWrite": true}))
            .expect("aiListTools");
        let tool_names: Vec<&str> = rw_tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(!tool_names.contains(&"updateReadiness"));
        assert!(!tool_names.contains(&"shutdownIfIdle"));

        // 4. `Service::serve` flushes `{"accepted": true, "draining": true}` and exits before trailing lines.
        let shared_buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let resources =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scope-extension/resources/stm32");
        let served = Service::new(
            resources,
            temp.path().join("toolkit"),
            temp.path().join("data-serve"),
            Box::new(VecSink(Arc::clone(&shared_buf))),
        );
        let input = concat!(
            r#"{"id":1,"method":"updateReadiness","args":{}}"#,
            "\n",
            r#"{"id":2,"method":"shutdownIfIdle","args":{}}"#,
            "\n",
            r#"{"id":3,"method":"ping","args":{}}"#,
            "\n",
        );
        served.serve_lines(std::io::Cursor::new(input.as_bytes()));
        let output_text =
            String::from_utf8(shared_buf.lock().unwrap().clone()).expect("utf8 output");
        let replies: Vec<Value> = output_text
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).expect("json reply"))
            .collect();
        assert_eq!(
            replies.len(),
            2,
            "serve loop must stop after shutdownIfIdle"
        );
        assert_eq!(replies[0]["id"], 1);
        assert_eq!(replies[0]["result"]["ready"], true);
        assert_eq!(replies[1]["id"], 2);
        assert_eq!(
            replies[1]["result"],
            json!({"accepted": true, "draining": true})
        );
    }
}
