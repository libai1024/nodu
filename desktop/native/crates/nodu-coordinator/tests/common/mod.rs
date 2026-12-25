// SPDX-License-Identifier: MIT
//! Shared IPC test client and fake sidecar/OpenOCD fixture builders for `nodu-coordinator` integration tests.

#![allow(dead_code)]

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::OpenOptionsExt as _;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use nodu_coordinator::{
    CORE_DIGEST_FILES, Coordinator, CoordinatorConfig, CoordinatorHandle, PROTOCOL_VERSION,
    core_digest, sha256_hex,
};
use serde_json::{Value, json};
use tempfile::TempDir;

/// Real embedded-core source directory in the repository (read-only).
pub fn repo_embedded_core_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../scope-extension/resources/embedded-core")
        .canonicalize()
        .expect("embedded-core directory exists in repo")
}

/// Copies `embedded-core` into `dst` so tests can inspect or mutate an isolated copy.
pub fn copy_embedded_core(dst: &Path) {
    let src = repo_embedded_core_dir();
    fs::create_dir_all(dst).expect("create embedded-core copy dir");
    for name in CORE_DIGEST_FILES {
        fs::copy(src.join(name), dst.join(name)).expect("copy core file");
    }
}

/// Writes an executable script (`chmod 0755`) atomically so `execve` never hits `ETXTBSY`.
pub fn write_executable_script(path: &Path, script: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create script parent dir");
    }
    let tmp = path.with_extension(format!("tmp-{}", fastrand::u64(..)));
    {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o755)
            .open(&tmp)
            .expect("open temp script");
        f.write_all(script.as_bytes()).expect("write script bytes");
        f.sync_all().expect("sync script");
    }
    fs::rename(&tmp, path).expect("rename executable script");
}

/// Returns `(node_platform, node_arch)` matching `toolkit.rs`.
pub const fn node_platform_arch() -> (&'static str, &'static str) {
    let platform = if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "windows") {
        "win32"
    } else {
        "linux"
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else if cfg!(target_arch = "x86_64") {
        "x64"
    } else {
        std::env::consts::ARCH
    };
    (platform, arch)
}

/// Standard fake OpenOCD script (using Python 3 on macOS/Linux) that binds `gdb_port` and `tcl_port`,
/// prints `Listening on port <gdb_port> for gdb connections`, records Tcl commands to `log_file` if
/// provided, replies `ok\x1a`, and exits cleanly on `shutdown` or `SIGTERM`.
pub fn standard_fake_openocd_script(log_file: Option<&Path>) -> String {
    let log_expr = log_file.map_or_else(
        || "None".to_owned(),
        |p| format!("{:?}", p.to_string_lossy()),
    );
    format!(
        r#"#!/usr/bin/env python3
import signal, socket, sys, threading

args = sys.argv[1:]
def find_port(prefix):
    for a in args:
        if a.startswith(prefix + " "):
            return int(a.split(" ", 1)[1])
    return 0

log_path = {log_expr}
def rec(line):
    if log_path:
        with open(log_path, "a", encoding="utf-8") as f:
            f.write(line + "\n")

rec("ARGS " + " | ".join(args))
gdb_port = find_port("gdb_port")
tcl_port = find_port("tcl_port")

stop_ev = threading.Event()
gdb_sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
gdb_sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
gdb_sock.bind(("127.0.0.1", gdb_port))
gdb_sock.listen(4)

tcl_sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
tcl_sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
tcl_sock.bind(("127.0.0.1", tcl_port))
tcl_sock.listen(4)
tcl_sock.settimeout(0.1)

sys.stderr.write(f"Listening on port {{gdb_port}} for gdb connections\n")
sys.stderr.flush()

def on_term(_sig, _frame):
    rec("SIGTERM")
    stop_ev.set()

signal.signal(signal.SIGTERM, on_term)

while not stop_ev.is_set():
    try:
        conn, _ = tcl_sock.accept()
    except socket.timeout:
        continue
    except OSError:
        break
    with conn:
        conn.settimeout(0.5)
        while not stop_ev.is_set():
            try:
                data = conn.recv(1024)
            except socket.timeout:
                continue
            except OSError:
                break
            if not data:
                break
            text = data.decode("utf-8", errors="replace")
            for cmd in text.split("\x1a"):
                cmd = cmd.strip()
                if cmd:
                    rec("TCL " + cmd)
            conn.sendall(b"ok\x1a")
            if "shutdown" in text:
                stop_ev.set()
                break

gdb_sock.close()
tcl_sock.close()
rec("EXIT")
"#
    )
}

/// Builds a valid toolkit directory with `openocd/bin/openocd` and `toolkit.json`, returning `(dir, digest)`.
pub fn create_toolkit_dir(dir: &Path, version: &str, openocd_script: &str) -> String {
    let ocd_bin = dir.join("openocd/bin/openocd");
    write_executable_script(&ocd_bin, openocd_script);
    let ocd_bytes = fs::read(&ocd_bin).expect("read fake openocd");
    let (platform, arch) = node_platform_arch();
    let manifest = json!({
        "schema": 1,
        "id": "nodu-stm32-toolkit",
        "version": version,
        "platform": platform,
        "hostArch": arch,
        "files": [
            {
                "path": "openocd/bin/openocd",
                "size": ocd_bytes.len(),
                "sha256": sha256_hex(&ocd_bytes),
            }
        ]
    });
    let manifest_bytes = serde_json::to_vec(&manifest).expect("serialize toolkit manifest");
    let digest = sha256_hex(&manifest_bytes);
    fs::write(dir.join("toolkit.json"), &manifest_bytes).expect("write toolkit.json");
    digest
}

/// Wire error returned by [`TestClient::request`].
#[derive(Debug, Clone)]
pub struct WireRpcError {
    pub code: String,
    pub message: String,
    pub detail: Option<Value>,
}

/// Event received asynchronously by [`TestClient`].
#[derive(Debug, Clone)]
pub struct ReceivedEvent {
    pub event: String,
    pub data: Value,
}

type PendingMap = HashMap<u64, SyncSender<Result<Value, WireRpcError>>>;

/// Concurrent JSONL client over `UnixStream` mirroring `client.cjs`'s `Client`.
pub struct TestClient {
    writer: Arc<Mutex<UnixStream>>,
    next_id: AtomicU64,
    pending: Arc<Mutex<PendingMap>>,
    events: Arc<Mutex<Vec<ReceivedEvent>>>,
}

impl TestClient {
    /// Connects to `endpoint` without performing the `hello` handshake.
    pub fn connect_raw(endpoint: &str) -> Self {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let stream = loop {
            match UnixStream::connect(endpoint) {
                Ok(s) => break s,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                    ) && std::time::Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("connect to coordinator unix socket: {e:?}"),
            }
        };
        let reader_stream = stream.try_clone().expect("clone client stream");
        let writer = Arc::new(Mutex::new(stream));
        let pending: Arc<Mutex<PendingMap>> = Arc::new(Mutex::new(HashMap::new()));
        let events = Arc::new(Mutex::new(Vec::new()));

        let pending_bg = Arc::clone(&pending);
        let events_bg = Arc::clone(&events);
        thread::spawn(move || {
            let reader = BufReader::new(reader_stream);
            for line in reader.lines() {
                let Ok(line) = line else {
                    break;
                };
                let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if let Some(ev_name) = msg.get("event").and_then(Value::as_str) {
                    events_bg.lock().expect("events lock").push(ReceivedEvent {
                        event: ev_name.to_owned(),
                        data: msg.get("data").cloned().unwrap_or(Value::Null),
                    });
                } else if let Some(id) = msg.get("id").and_then(Value::as_u64) {
                    let tx = pending_bg.lock().expect("pending lock").remove(&id);
                    if let Some(tx) = tx {
                        if let Some(err_str) = msg.get("error").and_then(Value::as_str) {
                            let _ = tx.send(Err(WireRpcError {
                                code: msg
                                    .get("code")
                                    .and_then(Value::as_str)
                                    .unwrap_or("internal")
                                    .to_owned(),
                                message: err_str.to_owned(),
                                detail: msg.get("detail").cloned(),
                            }));
                        } else {
                            let _ = tx.send(Ok(msg.get("result").cloned().unwrap_or(Value::Null)));
                        }
                    }
                }
            }
            let remaining = std::mem::take(&mut *pending_bg.lock().expect("pending lock"));
            for (_, tx) in remaining {
                let _ = tx.send(Err(WireRpcError {
                    code: "outcomeUnknown".to_owned(),
                    message: "共同服务连接已断开，操作结果需查询。".to_owned(),
                    detail: None,
                }));
            }
        });

        Self {
            writer,
            next_id: AtomicU64::new(0),
            pending,
            events,
        }
    }

    /// Connects and completes a standard desktop `hello` handshake.
    pub fn connect_desktop(endpoint: &str, cfg: &CoordinatorConfig, app: &str) -> Self {
        Self::connect_with_role(endpoint, cfg, app, "desktop")
    }

    /// Connects and completes a `hello` handshake with the given `app` and `role`.
    pub fn connect_with_role(
        endpoint: &str,
        cfg: &CoordinatorConfig,
        app: &str,
        role: &str,
    ) -> Self {
        let client = Self::connect_raw(endpoint);
        let digest = core_digest(cfg.core_root()).expect("compute core digest");
        let info = client
            .request(
                "hello",
                json!({
                    "protocol": PROTOCOL_VERSION,
                    "coreDigest": digest,
                    "binary": cfg.binary().to_string_lossy(),
                    "toolkit": cfg.toolkit().to_string_lossy(),
                    "resources": cfg.resources().to_string_lossy(),
                    "app": app,
                    "role": role,
                }),
            )
            .expect("hello handshake succeeds");
        assert_eq!(info["protocol"], PROTOCOL_VERSION);
        client
    }

    /// Sends an RPC request and waits up to 15 seconds for its correlated response.
    pub fn request(&self, method: &str, args: Value) -> Result<Value, WireRpcError> {
        let rx = self.send_async(method, args);
        rx.recv_timeout(Duration::from_secs(15))
            .expect("test RPC timed out after 15s")
    }

    /// Sends an RPC request without waiting, returning a receiver for concurrent testing.
    pub fn send_async(
        &self,
        method: &str,
        args: Value,
    ) -> mpsc::Receiver<Result<Value, WireRpcError>> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = mpsc::sync_channel(1);
        self.pending.lock().expect("pending lock").insert(id, tx);
        let mut line = serde_json::to_string(&json!({
            "id": id,
            "method": method,
            "args": args,
        }))
        .expect("serialize request");
        line.push('\n');
        let mut guard = self.writer.lock().expect("writer lock");
        guard.write_all(line.as_bytes()).expect("write request");
        guard.flush().expect("flush request");
        rx
    }

    /// Returns a snapshot of all events received so far.
    pub fn events(&self) -> Vec<ReceivedEvent> {
        self.events.lock().expect("events lock").clone()
    }

    /// Polls until an event matching `pred` arrives (up to `timeout`).
    pub fn wait_for_event<F>(&self, timeout: Duration, mut pred: F) -> ReceivedEvent
    where
        F: FnMut(&ReceivedEvent) -> bool,
    {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(found) = self
                .events
                .lock()
                .expect("events lock")
                .iter()
                .find(|e| pred(e))
                .cloned()
            {
                return found;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for event; received: {:?}",
                self.events()
            );
            thread::sleep(Duration::from_millis(15));
        }
    }

    /// Explicitly shuts down the client socket (`client.close()`).
    pub fn close(self) {
        if let Ok(guard) = self.writer.lock() {
            let _ = guard.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// Complete temporary coordinator environment ready for integration tests.
pub struct TestHarness {
    pub temp: TempDir,
    pub home_dir: PathBuf,
    pub core_dir: PathBuf,
    pub resources_dir: PathBuf,
    pub builtin_toolkit_dir: PathBuf,
    pub builtin_digest: String,
    pub config: CoordinatorConfig,
    pub handle: CoordinatorHandle,
}

impl TestHarness {
    pub fn start_with_scripts(sidecar_script: &str, openocd_script: &str) -> Self {
        Self::start_with_options(sidecar_script, openocd_script, Duration::from_secs(20))
    }

    pub fn start_with_options(
        sidecar_script: &str,
        openocd_script: &str,
        debug_ttl: Duration,
    ) -> Self {
        let temp = tempfile::tempdir().expect("create tempdir");
        let root = temp.path();
        let home_dir = root.join("shared");
        let core_dir = root.join("embedded-core");
        let resources_dir = root.join("resources");
        let builtin_toolkit_dir = root.join("builtin-toolkit");
        let binary_path = root.join("fake-native");

        copy_embedded_core(&core_dir);
        fs::create_dir_all(&resources_dir).expect("create resources dir");
        write_executable_script(&binary_path, sidecar_script);
        let builtin_digest = create_toolkit_dir(&builtin_toolkit_dir, "builtin", openocd_script);

        let config = CoordinatorConfig::new(
            &core_dir,
            &binary_path,
            &builtin_toolkit_dir,
            &resources_dir,
        )
        .with_home_dir(&home_dir)
        .with_debug_lease_ttl(debug_ttl);

        let handle = Coordinator::start(config.clone())
            .expect("start coordinator")
            .expect("bind fresh coordinator endpoint");

        Self {
            temp,
            home_dir,
            core_dir,
            resources_dir,
            builtin_toolkit_dir,
            builtin_digest,
            config,
            handle,
        }
    }

    pub fn connect_desktop(&self, app: &str) -> TestClient {
        TestClient::connect_desktop(self.handle.endpoint(), &self.config, app)
    }

    pub fn shutdown(self) {
        self.handle.shutdown();
    }
}
