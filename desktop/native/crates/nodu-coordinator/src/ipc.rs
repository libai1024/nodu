// SPDX-License-Identifier: MIT
//! Cross-platform IPC endpoint calculation, single-instance startup lock, and listener transport.

use std::fs;
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use fs2::FileExt as _;
use serde::{Deserialize, Serialize};

use crate::digest::{atomic_write_json, create_private_dir_all, now_ms, read_json, sha256_hex};
use crate::error::CoordinatorError;

/// Filename of the update-maintenance sentinel inside the coordinator home directory
/// (`<home_dir>/update-maintenance.json`) that blocks coordinator cold-start during an update.
pub const UPDATE_MAINTENANCE_SENTINEL_FILE: &str = "update-maintenance.json";

/// Filename of the exclusive `fs2` coordinator lifetime lock inside the coordinator home directory
/// (`<home_dir>/coordinator.lock`).
pub const COORDINATOR_LOCK_FILE: &str = "coordinator.lock";

const MALFORMED_SENTINEL_MAX_AGE: Duration = Duration::from_secs(60);
const MAX_SENTINEL_BYTES: u64 = 64 * 1024;

/// Resolves the coordinator state directory (`NODU_DACIR_HOME` or `~/.nodu-dacir`),
/// matching `client.cjs:12` `home()`.
///
/// # Errors
///
/// Returns [`CoordinatorError::MissingHomeDirectory`] if neither `NODU_DACIR_HOME` nor the
/// platform user home variable (`HOME` / `USERPROFILE`) is set.
pub fn resolve_home_dir() -> Result<PathBuf, CoordinatorError> {
    if let Ok(custom) = std::env::var("NODU_DACIR_HOME")
        && !custom.is_empty()
    {
        return Ok(PathBuf::from(custom));
    }
    #[cfg(unix)]
    let home = std::env::var_os("HOME").filter(|v| !v.is_empty());
    #[cfg(windows)]
    let home = std::env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("HOME").filter(|v| !v.is_empty()));
    #[cfg(not(any(unix, windows)))]
    let home = std::env::var_os("HOME").filter(|v| !v.is_empty());

    let Some(base) = home else {
        return Err(CoordinatorError::MissingHomeDirectory);
    };
    Ok(PathBuf::from(base).join(".nodu-dacir"))
}

/// Discovers the current process effective UID on Unix without `unsafe` by inspecting
/// a temporary directory created by the current process (`OnceLock`-cached).
#[cfg(unix)]
fn current_effective_uid() -> Result<u32, CoordinatorError> {
    use std::os::unix::fs::MetadataExt as _;
    use std::sync::OnceLock;
    static UID: OnceLock<u32> = OnceLock::new();
    if let Some(&uid) = UID.get() {
        return Ok(uid);
    }
    let temp = tempfile::tempdir().map_err(|e| CoordinatorError::io("probe effective uid", e))?;
    let uid = fs::metadata(temp.path())
        .map_err(|e| CoordinatorError::io("stat uid probe dir", e))?
        .uid();
    let _ = UID.set(uid);
    Ok(uid)
}

/// Computes the IPC socket or named-pipe address for `home`, matching `client.cjs:13` `endpoint()`.
///
/// Note that `home` is hashed as-is without `canonicalize` so it matches `client.cjs` byte-for-byte.
///
/// # Errors
///
/// Returns [`CoordinatorError::Io`] on Unix if probing the current effective UID fails.
pub fn endpoint_for_home(home: &Path) -> Result<String, CoordinatorError> {
    let home_str = home.to_string_lossy();
    let full_hash = sha256_hex(home_str.as_bytes());
    let hash20 = &full_hash[..20];
    #[cfg(windows)]
    {
        Ok(format!(r"\\.\pipe\nodu-dacir-{hash20}"))
    }
    #[cfg(unix)]
    {
        let uid = current_effective_uid()?;
        let sock_path = std::env::temp_dir().join(format!("nodu-dacir-{uid}-{hash20}.sock"));
        Ok(sock_path.to_string_lossy().into_owned())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let sock_path = std::env::temp_dir().join(format!("nodu-dacir-0-{hash20}.sock"));
        Ok(sock_path.to_string_lossy().into_owned())
    }
}

#[derive(Debug, Deserialize, Serialize)]
struct StartupOwner {
    pid: u32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateMaintenanceSentinel {
    #[serde(default)]
    pid: u32,
    expires_at_ms: u64,
}

/// Inspects `<root>/update-maintenance.json` before coordinator startup.
///
/// Refuses coordinator startup with [`CoordinatorError::ServiceUpdating`] while an in-progress
/// application update sentinel is active. Automatically deletes stale sentinels (`now >= expiresAtMs`,
/// dead creator PID returning `ESRCH` on Unix, or malformed JSON at least 60 seconds old) so a
/// crashed updater can never permanently block coordinator startup.
pub(crate) fn enforce_update_maintenance_sentinel(root: &Path) -> Result<(), CoordinatorError> {
    let sentinel_path = root.join(UPDATE_MAINTENANCE_SENTINEL_FILE);
    let meta = match fs::symlink_metadata(&sentinel_path) {
        Ok(m) => m,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(CoordinatorError::io(
                "stat update-maintenance sentinel",
                err,
            ));
        }
    };

    let raw_opt = if meta.is_file() && meta.len() <= MAX_SENTINEL_BYTES {
        match fs::read(&sentinel_path) {
            Ok(bytes) => Some(bytes),
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(_) => None,
        }
    } else {
        None
    };

    let Some(parsed) = raw_opt
        .as_deref()
        .and_then(|bytes| serde_json::from_slice::<UpdateMaintenanceSentinel>(bytes).ok())
    else {
        if is_recent_modification(&meta, MALFORMED_SENTINEL_MAX_AGE) {
            return Err(CoordinatorError::ServiceUpdating);
        }
        remove_stale_sentinel(&sentinel_path);
        return Ok(());
    };

    let now = now_ms();
    if parsed.expires_at_ms > now && !is_sentinel_creator_dead(parsed.pid) {
        return Err(CoordinatorError::ServiceUpdating);
    }

    remove_stale_sentinel(&sentinel_path);
    Ok(())
}

fn is_recent_modification(meta: &fs::Metadata, max_age: Duration) -> bool {
    let Ok(modified) = meta.modified() else {
        return false;
    };
    match SystemTime::now().duration_since(modified) {
        Ok(age) => age < max_age,
        Err(_) => true,
    }
}

fn is_sentinel_creator_dead(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        !is_process_alive_or_inaccessible(pid)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

fn remove_stale_sentinel(path: &Path) {
    if fs::remove_file(path).is_err() {
        let _ = fs::remove_dir_all(path);
    }
}

/// Exclusive `fs2` lifetime lock (`<root>/coordinator.lock`) held while the coordinator serves.
#[derive(Debug)]
pub(crate) struct CoordinatorLifetimeLock {
    path: PathBuf,
    file: Option<fs::File>,
}

impl CoordinatorLifetimeLock {
    /// Attempts a non-blocking exclusive `fs2` lock on `<root>/coordinator.lock`.
    ///
    /// Returns `Ok(None)` when another active coordinator instance currently holds the lock.
    pub(crate) fn try_acquire(root: &Path) -> Result<Option<Self>, CoordinatorError> {
        create_private_dir_all(root)?;
        let path = root.join(COORDINATOR_LOCK_FILE);
        #[cfg(unix)]
        let open_res = {
            use std::os::unix::fs::OpenOptionsExt as _;
            fs::OpenOptions::new()
                .create(true)
                .read(true)
                .write(true)
                .truncate(false)
                .mode(0o600)
                .open(&path)
        };
        #[cfg(not(unix))]
        let open_res = fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&path);

        let file = open_res.map_err(|e| CoordinatorError::io("open coordinator.lock", e))?;
        match file.try_lock_exclusive() {
            Ok(()) => Ok(Some(Self {
                path,
                file: Some(file),
            })),
            Err(err)
                if err.kind() == io::ErrorKind::WouldBlock
                    || err.raw_os_error() == fs2::lock_contended_error().raw_os_error() =>
            {
                Ok(None)
            }
            Err(err) => Err(CoordinatorError::io("lock coordinator.lock", err)),
        }
    }

    #[must_use]
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn release(&mut self) {
        if let Some(file) = self.file.take() {
            let _ = file.unlock();
            drop(file);
        }
    }
}

impl Drop for CoordinatorLifetimeLock {
    fn drop(&mut self) {
        self.release();
    }
}

/// Directory-based startup mutex (`<root>/daemon-start/owner.json`, `service.cjs:831-837`).
#[derive(Debug)]
pub(crate) struct StartupLock {
    dir: PathBuf,
    pid: u32,
    released: bool,
}

impl StartupLock {
    /// Attempts to acquire `<root>/daemon-start`. Returns `Ok(None)` if another live process
    /// currently owns startup (`service.cjs:833` `process.exit()`).
    pub(crate) fn try_acquire(root: &Path) -> Result<Option<Self>, CoordinatorError> {
        create_private_dir_all(root)?;
        enforce_update_maintenance_sentinel(root)?;
        let dir = root.join("daemon-start");
        let pid = std::process::id();
        if try_create_single_private_dir(&dir).is_err() {
            // Directory already exists; inspect owner.json to see whether owner is dead (`ESRCH`).
            let owner_file = dir.join("owner.json");
            let Ok(owner) = read_json::<StartupOwner>(&owner_file) else {
                return Ok(None);
            };
            if is_process_alive_or_inaccessible(owner.pid) {
                return Ok(None);
            }
            if fs::remove_dir_all(&dir).is_err() || try_create_single_private_dir(&dir).is_err() {
                return Ok(None);
            }
        }
        atomic_write_json(&dir.join("owner.json"), &StartupOwner { pid })?;
        let mut lock = Self {
            dir,
            pid,
            released: false,
        };
        if let Err(err) = enforce_update_maintenance_sentinel(root) {
            lock.release();
            return Err(err);
        }
        Ok(Some(lock))
    }

    /// Releases the startup lock if it is still owned by this process.
    pub(crate) fn release(&mut self) {
        if self.released {
            return;
        }
        self.released = true;
        if let Ok(owner) = read_json::<StartupOwner>(&self.dir.join("owner.json"))
            && owner.pid == self.pid
        {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

impl Drop for StartupLock {
    fn drop(&mut self) {
        self.release();
    }
}

fn try_create_single_private_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    {
        fs::DirBuilder::new().create(path)
    }
}

fn is_process_alive_or_inaccessible(pid: u32) -> bool {
    #[cfg(unix)]
    {
        use nix::errno::Errno;
        use nix::sys::signal::kill;
        use nix::unistd::Pid;
        let Ok(raw_pid) = i32::try_from(pid) else {
            return false;
        };
        if raw_pid <= 0 {
            return false;
        }
        !matches!(kill(Pid::from_raw(raw_pid), None), Err(Errno::ESRCH))
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

/// Duplex IPC connection accepted by [`EndpointListener`].
pub(crate) struct AcceptedClient {
    pub(crate) reader: BufReader<Box<dyn Read + Send>>,
    pub(crate) writer: Arc<Mutex<Box<dyn Write + Send>>>,
}

impl std::fmt::Debug for AcceptedClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AcceptedClient").finish_non_exhaustive()
    }
}

/// Outcome of attempting to bind the single-instance coordinator endpoint.
#[derive(Debug)]
pub(crate) enum BindOutcome {
    /// Successfully bound the endpoint and ready to accept client connections.
    Bound(EndpointListener),
    /// Another live coordinator instance already owns the endpoint (`EADDRINUSE` or live probe).
    AlreadyRunning,
}

/// Handle capable of waking up a blocking [`EndpointListener::accept`] call during shutdown.
#[derive(Debug, Clone)]
pub(crate) struct ListenerWaker {
    shutting_down: Arc<AtomicBool>,
    #[cfg(unix)]
    address: PathBuf,
    #[cfg(windows)]
    shutdown_notify: Arc<tokio::sync::Notify>,
}

impl ListenerWaker {
    /// Signals shutdown and wakes up the accept loop immediately.
    pub(crate) fn wake(&self) {
        self.shutting_down.store(true, Ordering::Release);
        #[cfg(unix)]
        {
            let _ = std::os::unix::net::UnixStream::connect(&self.address);
        }
        #[cfg(windows)]
        {
            self.shutdown_notify.notify_waiters();
        }
    }

    #[must_use]
    pub(crate) fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::Acquire)
    }
}

/// Bound local IPC listener (`UnixListener` with `0600` mode on Unix; multi-instance `tokio` named pipe on Windows).
#[derive(Debug)]
pub(crate) struct EndpointListener {
    address: String,
    shutting_down: Arc<AtomicBool>,
    #[cfg(unix)]
    inner: std::os::unix::net::UnixListener,
    #[cfg(windows)]
    rt: Arc<tokio::runtime::Runtime>,
    #[cfg(windows)]
    pipe: Option<tokio::net::windows::named_pipe::NamedPipeServer>,
    #[cfg(windows)]
    shutdown_notify: Arc<tokio::sync::Notify>,
}

impl EndpointListener {
    /// Probes for stale endpoints and binds `address` (`service.cjs:845-847`).
    pub(crate) fn bind(
        address: &str,
        startup_lock: &mut StartupLock,
    ) -> Result<BindOutcome, CoordinatorError> {
        #[cfg(unix)]
        {
            Self::bind_unix(address, startup_lock)
        }
        #[cfg(windows)]
        {
            Self::bind_windows(address, startup_lock)
        }
    }

    #[cfg(unix)]
    fn bind_unix(
        address: &str,
        startup_lock: &mut StartupLock,
    ) -> Result<BindOutcome, CoordinatorError> {
        use std::os::unix::fs::PermissionsExt as _;
        use std::os::unix::net::{UnixListener, UnixStream};

        let sock_path = Path::new(address);
        if fs::symlink_metadata(sock_path).is_ok() {
            match UnixStream::connect(sock_path) {
                Ok(_live_stream) => {
                    startup_lock.release();
                    return Ok(BindOutcome::AlreadyRunning);
                }
                Err(err) if err.kind() == io::ErrorKind::ConnectionRefused => {
                    let _ = fs::remove_file(sock_path);
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(_) => {
                    startup_lock.release();
                    return Ok(BindOutcome::AlreadyRunning);
                }
            }
        }
        if let Some(parent) = sock_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let listener = match UnixListener::bind(sock_path) {
            Ok(l) => l,
            Err(err) if err.kind() == io::ErrorKind::AddrInUse => {
                startup_lock.release();
                return Ok(BindOutcome::AlreadyRunning);
            }
            Err(err) => {
                startup_lock.release();
                return Err(CoordinatorError::io("bind unix coordinator socket", err));
            }
        };
        fs::set_permissions(sock_path, fs::Permissions::from_mode(0o600))
            .map_err(|e| CoordinatorError::io("chmod 0600 coordinator socket", e))?;
        startup_lock.release();
        Ok(BindOutcome::Bound(Self {
            address: address.to_owned(),
            shutting_down: Arc::new(AtomicBool::new(false)),
            inner: listener,
        }))
    }

    #[cfg(windows)]
    fn bind_windows(
        address: &str,
        startup_lock: &mut StartupLock,
    ) -> Result<BindOutcome, CoordinatorError> {
        use tokio::net::windows::named_pipe::ServerOptions;

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_io()
            .enable_time()
            .thread_name("nodu-coord-ipc")
            .build()
            .map_err(|e| CoordinatorError::io("create windows pipe runtime", e))?;
        let first_pipe = {
            let _enter = rt.enter();
            ServerOptions::new()
                .first_pipe_instance(true)
                .in_buffer_size(65_536)
                .out_buffer_size(65_536)
                .create(address)
        };
        let pipe = match first_pipe {
            Ok(p) => p,
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::PermissionDenied | io::ErrorKind::AddrInUse
                ) =>
            {
                startup_lock.release();
                return Ok(BindOutcome::AlreadyRunning);
            }
            Err(err) => {
                startup_lock.release();
                return Err(CoordinatorError::io("create windows named pipe", err));
            }
        };
        startup_lock.release();
        Ok(BindOutcome::Bound(Self {
            address: address.to_owned(),
            shutting_down: Arc::new(AtomicBool::new(false)),
            rt: Arc::new(rt),
            pipe: Some(pipe),
            shutdown_notify: Arc::new(tokio::sync::Notify::new()),
        }))
    }

    /// Address string (`sock` path on Unix or `\\.\pipe\...` on Windows).
    #[must_use]
    pub(crate) fn address(&self) -> &str {
        &self.address
    }

    /// Creates a thread-safe [`ListenerWaker`] that unblocks [`Self::accept`].
    #[must_use]
    pub(crate) fn waker(&self) -> ListenerWaker {
        ListenerWaker {
            shutting_down: Arc::clone(&self.shutting_down),
            #[cfg(unix)]
            address: PathBuf::from(&self.address),
            #[cfg(windows)]
            shutdown_notify: Arc::clone(&self.shutdown_notify),
        }
    }

    /// Accepts the next client connection, returning `Ok(None)` once shutdown is triggered.
    pub(crate) fn accept(&mut self) -> Result<Option<AcceptedClient>, CoordinatorError> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Ok(None);
        }
        #[cfg(unix)]
        {
            match self.inner.accept() {
                Ok((stream, _addr)) => {
                    if self.shutting_down.load(Ordering::Acquire) {
                        return Ok(None);
                    }
                    let writer_stream = stream
                        .try_clone()
                        .map_err(|e| CoordinatorError::io("clone unix client stream", e))?;
                    Ok(Some(AcceptedClient {
                        reader: BufReader::new(Box::new(stream)),
                        writer: Arc::new(Mutex::new(Box::new(writer_stream))),
                    }))
                }
                Err(err) if self.shutting_down.load(Ordering::Acquire) => {
                    let _ = err;
                    Ok(None)
                }
                Err(err) => Err(CoordinatorError::io("accept unix client", err)),
            }
        }
        #[cfg(windows)]
        {
            use tokio::net::windows::named_pipe::ServerOptions;

            let Some(pipe) = self.pipe.take() else {
                return Ok(None);
            };
            let shutting_down = Arc::clone(&self.shutting_down);
            let notify = Arc::clone(&self.shutdown_notify);
            let connected = self.rt.block_on(async move {
                let notified = notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if shutting_down.load(Ordering::Acquire) {
                    return Ok(None);
                }
                tokio::select! {
                    biased;
                    () = &mut notified => Ok(None),
                    res = pipe.connect() => match res {
                        Ok(()) => Ok(Some(pipe)),
                        Err(e) => Err(e),
                    },
                }
            });
            let connected_pipe = match connected {
                Ok(Some(p)) => p,
                Ok(None) => return Ok(None),
                Err(err) => {
                    if !self.shutting_down.load(Ordering::Acquire) {
                        let _enter = self.rt.enter();
                        if let Ok(replacement) = ServerOptions::new()
                            .first_pipe_instance(false)
                            .in_buffer_size(65_536)
                            .out_buffer_size(65_536)
                            .create(&self.address)
                        {
                            self.pipe = Some(replacement);
                        }
                    }
                    return Err(CoordinatorError::io("connect windows pipe", err));
                }
            };
            if self.shutting_down.load(Ordering::Acquire) {
                return Ok(None);
            }
            let next_pipe = {
                let _enter = self.rt.enter();
                ServerOptions::new()
                    .first_pipe_instance(false)
                    .in_buffer_size(65_536)
                    .out_buffer_size(65_536)
                    .create(&self.address)
                    .map_err(|e| {
                        CoordinatorError::io("create next windows named pipe instance", e)
                    })?
            };
            self.pipe = Some(next_pipe);
            Ok(Some(spawn_windows_pipe_bridge(&self.rt, connected_pipe)))
        }
    }
}

#[cfg(unix)]
impl Drop for EndpointListener {
    fn drop(&mut self) {
        // Match Node's `server.close()` which unlinks its own Unix domain socket file.
        let _ = fs::remove_file(&self.address);
    }
}

#[cfg(windows)]
enum PipeWriteCmd {
    Write(Vec<u8>, std::sync::mpsc::SyncSender<io::Result<()>>),
    Flush(std::sync::mpsc::SyncSender<io::Result<()>>),
}

#[cfg(windows)]
struct WindowsPipeReader {
    _rt: Arc<tokio::runtime::Runtime>,
    rx: std::sync::mpsc::Receiver<io::Result<Vec<u8>>>,
    _stop_tx: tokio::sync::oneshot::Sender<()>,
    buf: Vec<u8>,
    pos: usize,
    eof: bool,
}

#[cfg(windows)]
impl Read for WindowsPipeReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.eof || out.is_empty() {
            return Ok(0);
        }
        while self.pos >= self.buf.len() {
            match self.rx.recv() {
                Ok(Ok(chunk)) => {
                    if chunk.is_empty() {
                        self.eof = true;
                        return Ok(0);
                    }
                    self.buf = chunk;
                    self.pos = 0;
                }
                Ok(Err(err)) => return Err(err),
                Err(_) => {
                    self.eof = true;
                    return Ok(0);
                }
            }
        }
        let available = self.buf.len() - self.pos;
        let to_copy = available.min(out.len());
        out[..to_copy].copy_from_slice(&self.buf[self.pos..self.pos + to_copy]);
        self.pos += to_copy;
        Ok(to_copy)
    }
}

#[cfg(windows)]
struct WindowsPipeWriter {
    _rt: Arc<tokio::runtime::Runtime>,
    tx: tokio::sync::mpsc::Sender<PipeWriteCmd>,
}

#[cfg(windows)]
impl Write for WindowsPipeWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let (ack_tx, ack_rx) = std::sync::mpsc::sync_channel(1);
        self.tx
            .blocking_send(PipeWriteCmd::Write(buf.to_vec(), ack_tx))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "windows pipe writer closed"))?;
        ack_rx.recv().map_err(|_| {
            io::Error::new(io::ErrorKind::BrokenPipe, "windows pipe writer dropped")
        })??;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let (ack_tx, ack_rx) = std::sync::mpsc::sync_channel(1);
        self.tx
            .blocking_send(PipeWriteCmd::Flush(ack_tx))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "windows pipe writer closed"))?;
        ack_rx
            .recv()
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "windows pipe writer dropped"))?
    }
}

#[cfg(windows)]
fn spawn_windows_pipe_bridge(
    rt: &Arc<tokio::runtime::Runtime>,
    pipe: tokio::net::windows::named_pipe::NamedPipeServer,
) -> AcceptedClient {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let (mut read_half, mut write_half) = tokio::io::split(pipe);
    let (read_tx, read_rx) = std::sync::mpsc::sync_channel::<io::Result<Vec<u8>>>(64);
    let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
    rt.spawn(async move {
        let mut chunk = [0u8; 8192];
        loop {
            let read_res = tokio::select! {
                biased;
                _ = &mut stop_rx => break,
                r = read_half.read(&mut chunk) => r,
            };
            match read_res {
                Ok(0) => {
                    let _ = read_tx.send(Ok(Vec::new()));
                    break;
                }
                Ok(n) => {
                    if read_tx.send(Ok(chunk[..n].to_vec())).is_err() {
                        break;
                    }
                }
                Err(err) => {
                    let _ = read_tx.send(Err(err));
                    break;
                }
            }
        }
    });

    let (write_tx, mut write_rx) = tokio::sync::mpsc::channel::<PipeWriteCmd>(64);
    rt.spawn(async move {
        while let Some(cmd) = write_rx.recv().await {
            match cmd {
                PipeWriteCmd::Write(bytes, ack) => {
                    let res = write_half.write_all(&bytes).await;
                    let failed = res.is_err();
                    let _ = ack.send(res);
                    if failed {
                        break;
                    }
                }
                PipeWriteCmd::Flush(ack) => {
                    let res = write_half.flush().await;
                    let failed = res.is_err();
                    let _ = ack.send(res);
                    if failed {
                        break;
                    }
                }
            }
        }
        let _ = write_half.shutdown().await;
    });

    let reader = WindowsPipeReader {
        _rt: Arc::clone(rt),
        rx: read_rx,
        _stop_tx: stop_tx,
        buf: Vec::new(),
        pos: 0,
        eof: false,
    };
    let writer = WindowsPipeWriter {
        _rt: Arc::clone(rt),
        tx: write_tx,
    };
    AcceptedClient {
        reader: BufReader::new(Box::new(reader)),
        writer: Arc::new(Mutex::new(Box::new(writer))),
    }
}
