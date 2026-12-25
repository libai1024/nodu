// SPDX-License-Identifier: MIT
//! Halting OpenOCD debug lease, multi-chip target resolution, port retry, and safe Tcl resume.

use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::error::RpcFailure;

const MAX_PORT_ATTEMPTS: usize = 4;
const OPENOCD_STARTUP_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_OUTPUT_TAIL_BYTES: usize = 16_000;
const TCL_RESUME_TIMEOUT: Duration = Duration::from_millis(700);
const PROCESS_STOP_GRACE: Duration = Duration::from_millis(1_500);

/// Active halting debug lease held exclusively by a desktop client (`service.cjs:167`).
#[derive(Debug)]
pub(crate) struct DebugLease {
    pub(crate) id: String,
    pub(crate) owner: String,
    pub(crate) path: PathBuf,
    pub(crate) expires_at_ms: u64,
    pub(crate) stopping: bool,
    pub(crate) tcl_port: Option<u16>,
    pub(crate) child: Option<Arc<Mutex<Child>>>,
}

/// Validates ST-LINK selector syntax: `usb:<bus>-<port>(.<subport>)*` or `[A-Za-z0-9_-]{1,128}`
/// (`service.cjs:180`).
#[must_use]
pub(crate) fn is_valid_probe_selector(selector: &str) -> bool {
    if let Some(usb_loc) = selector.strip_prefix("usb:") {
        let Some((bus, rest)) = usb_loc.split_once('-') else {
            return false;
        };
        if bus.is_empty() || !bus.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        if rest.is_empty() {
            return false;
        }
        rest.split('.')
            .all(|seg| !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_digit()))
    } else {
        (1..=128).contains(&selector.len())
            && selector
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    }
}

/// Resolves the OpenOCD target configuration script for `status.chip`:
/// 1. Fails closed (`None`) if `status.chip.debugUnavailableReason` is present.
/// 2. `status.chip.openocdTarget` if present and safe (fails closed if present and unsafe).
/// 3. `<project>/chips/<id>.json`, `<resources>/chips/<id>.json`, or `<resources>/targets/<id>.json`
///    (fails closed if the resolved chip JSON declares `debugUnavailableReason` or lacks a valid `openocdTarget`).
/// 4. Built-in verified STM32 family table (`STM32F1/F4/G0/G4/H743/H7`; never guesses GD32 targets).
#[must_use]
pub(crate) fn resolve_openocd_target(
    chip_val: Option<&Value>,
    resources_dir: &Path,
    project_dir: &Path,
) -> Option<String> {
    let chip_obj = chip_val?;
    if has_debug_unavailable_reason(chip_obj) {
        return None;
    }
    if let Some(direct_val) = chip_obj.get("openocdTarget").filter(|v| !v.is_null()) {
        let direct = direct_val.as_str()?;
        return is_safe_openocd_target_script(direct).then(|| direct.to_owned());
    }
    let chip_id = chip_obj.get("id").and_then(Value::as_str)?;
    if !is_safe_chip_identifier(chip_id) {
        return None;
    }
    let filename = format!("{chip_id}.json");
    let candidate_files = [
        project_dir.join("chips").join(&filename),
        resources_dir.join("chips").join(&filename),
        resources_dir.join("targets").join(&filename),
    ];
    for candidate in candidate_files {
        if let Ok(bytes) = fs::read(&candidate) {
            let Ok(parsed) = serde_json::from_slice::<Value>(&bytes) else {
                return None;
            };
            if !parsed.is_object() || has_debug_unavailable_reason(&parsed) {
                return None;
            }
            let target_cfg = parsed.get("openocdTarget").and_then(Value::as_str)?;
            return is_safe_openocd_target_script(target_cfg).then(|| target_cfg.to_owned());
        }
    }
    builtin_openocd_target(chip_id).map(ToOwned::to_owned)
}

fn has_debug_unavailable_reason(obj: &Value) -> bool {
    match obj.get("debugUnavailableReason") {
        None | Some(Value::Null) => false,
        Some(Value::String(s)) => !s.trim().is_empty(),
        Some(_) => true,
    }
}

fn is_safe_chip_identifier(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn is_safe_openocd_target_script(script: &str) -> bool {
    !script.is_empty()
        && script.len() <= 128
        && !script.contains(['\\', '\0', ';', '\r', '\n'])
        && !Path::new(script).is_absolute()
        && !script.starts_with('/')
        && std::path::Path::new(script)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cfg"))
        && script
            .split('/')
            .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

fn builtin_openocd_target(chip_id: &str) -> Option<&'static str> {
    if chip_id == "STM32F103C8Tx" || chip_id.starts_with("STM32F1") {
        Some("target/stm32f1x.cfg")
    } else if chip_id == "STM32F407ZGTx" || chip_id.starts_with("STM32F4") {
        Some("target/stm32f4x.cfg")
    } else if chip_id.starts_with("STM32G0") {
        Some("target/stm32g0x.cfg")
    } else if chip_id.starts_with("STM32G4") {
        Some("target/stm32g4x.cfg")
    } else if chip_id.starts_with("STM32H743") {
        Some("target/stm32h7x_dual_bank.cfg")
    } else if chip_id.starts_with("STM32H7") {
        Some("target/stm32h7x.cfg")
    } else {
        None
    }
}

/// Allocates two distinct ephemeral `127.0.0.1` ports simultaneously.
fn allocate_port_pair() -> Result<(u16, u16), RpcFailure> {
    let first = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .map_err(|e| RpcFailure::internal(format!("分配调试端口失败：{e}")))?;
    let second = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .map_err(|e| RpcFailure::internal(format!("分配调试端口失败：{e}")))?;
    let gdb_port = first
        .local_addr()
        .map_err(|e| RpcFailure::internal(e.to_string()))?
        .port();
    let tcl_port = second
        .local_addr()
        .map_err(|e| RpcFailure::internal(e.to_string()))?
        .port();
    drop(first);
    drop(second);
    Ok((gdb_port, tcl_port))
}

enum OcdEvent {
    Chunk(String),
    Closed,
}

/// Successfully started OpenOCD process with allocated GDB and Tcl ports.
pub(crate) struct StartedOpenOcd {
    pub(crate) gdb_port: u16,
    pub(crate) tcl_port: u16,
    pub(crate) child: Arc<Mutex<Child>>,
}

/// Spawns halting OpenOCD with bounded retry on ephemeral port bind conflicts (`Must fix 5`).
pub(crate) fn spawn_halting_openocd<F, E>(
    toolkit_root: &Path,
    selector: &str,
    target_cfg: &str,
    mut precheck: F,
    on_unexpected_exit: E,
) -> Result<StartedOpenOcd, RpcFailure>
where
    F: FnMut() -> Result<(), RpcFailure>,
    E: FnOnce() + Send + 'static,
{
    let exe_name = if cfg!(windows) {
        "openocd.exe"
    } else {
        "openocd"
    };
    let executable = toolkit_root.join("openocd").join("bin").join(exe_name);
    let scripts_dir = toolkit_root
        .join("openocd")
        .join("share")
        .join("openocd")
        .join("scripts");
    let adapter_cmd = if let Some(loc) = selector.strip_prefix("usb:") {
        format!("adapter usb location {loc}")
    } else {
        format!("adapter serial {selector}")
    };

    for attempt in 0..MAX_PORT_ATTEMPTS {
        let (gdb_port, tcl_port) = allocate_port_pair()?;
        precheck()?;

        let mut cmd = Command::new(&executable);
        cmd.arg("-s")
            .arg(&scripts_dir)
            .arg("-f")
            .arg("interface/stlink.cfg")
            .arg("-c")
            .arg("bindto 127.0.0.1")
            .arg("-c")
            .arg(format!("gdb_port {gdb_port}"))
            .arg("-c")
            .arg(format!("tcl_port {tcl_port}"))
            .arg("-c")
            .arg("telnet_port disabled")
            .arg("-c")
            .arg(&adapter_cmd)
            .arg("-f")
            .arg(target_cfg)
            .arg("-c")
            .arg("reset_config none")
            .arg("-c")
            .arg("adapter speed 1000")
            .arg("-c")
            .arg("$_TARGETNAME configure -event gdb-attach { halt }")
            .arg("-c")
            .arg("$_TARGETNAME configure -event gdb-detach { resume }")
            .arg("-c")
            .arg("init")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| RpcFailure::internal(format!("启动 OpenOCD 失败：{e}")))?;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let child_arc = Arc::new(Mutex::new(child));

        let (tx, rx) = mpsc::channel::<OcdEvent>();
        if let Some(out) = stdout {
            spawn_pipe_forwarder(out, tx.clone());
        }
        if let Some(err) = stderr {
            spawn_pipe_forwarder(err, tx.clone());
        }
        drop(tx);

        let ready_banner = format!("Listening on port {gdb_port} for gdb connections");
        let deadline = Instant::now() + OPENOCD_STARTUP_TIMEOUT;
        let mut output_tail = String::new();
        let mut ready = false;
        let mut exited_early = false;

        while !ready && !exited_early {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            match rx.recv_timeout(
                deadline
                    .saturating_duration_since(now)
                    .min(Duration::from_millis(50)),
            ) {
                Ok(OcdEvent::Chunk(chunk)) => {
                    append_bounded_tail(&mut output_tail, &chunk);
                    if output_tail.contains(&ready_banner) {
                        ready = true;
                    }
                }
                Ok(OcdEvent::Closed) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    // Check whether child also exited.
                    exited_early = true;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let has_exited = child_arc
                        .lock()
                        .expect("openocd child lock poisoned")
                        .try_wait()
                        .ok()
                        .flatten()
                        .is_some();
                    if has_exited {
                        // Drain any remaining buffered chunks quickly.
                        while let Ok(OcdEvent::Chunk(chunk)) = rx.try_recv() {
                            append_bounded_tail(&mut output_tail, &chunk);
                        }
                        if output_tail.contains(&ready_banner) {
                            ready = true;
                        } else {
                            exited_early = true;
                        }
                    }
                }
            }
        }

        if ready {
            let watcher_child = Arc::clone(&child_arc);
            thread::spawn(move || {
                while let Ok(ev) = rx.recv() {
                    if matches!(ev, OcdEvent::Closed) {
                        break;
                    }
                }
                let _ = watcher_child
                    .lock()
                    .expect("openocd child lock poisoned")
                    .wait();
                on_unexpected_exit();
            });
            return Ok(StartedOpenOcd {
                gdb_port,
                tcl_port,
                child: child_arc,
            });
        }

        graceful_stop_openocd(&child_arc, None);

        if !exited_early {
            return Err(RpcFailure::with_detail(
                "debugTimeout",
                "OpenOCD 启动超时。",
                Value::String(output_tail),
            ));
        }

        let bind_conflict = is_port_bind_conflict(&output_tail);
        if bind_conflict && attempt + 1 < MAX_PORT_ATTEMPTS {
            continue;
        }
        return Err(RpcFailure::with_detail(
            "debugServer",
            "OpenOCD 调试服务已退出。",
            Value::String(output_tail),
        ));
    }

    Err(RpcFailure::new("debugServer", "OpenOCD 调试端口分配冲突。"))
}

fn spawn_pipe_forwarder<R: Read + Send + 'static>(mut pipe: R, tx: mpsc::Sender<OcdEvent>) {
    thread::spawn(move || {
        let mut buf = [0_u8; 4096];
        loop {
            match pipe.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let chunk = String::from_utf8_lossy(&buf[..n]).into_owned();
                    if tx.send(OcdEvent::Chunk(chunk)).is_err() {
                        return;
                    }
                }
            }
        }
        let _ = tx.send(OcdEvent::Closed);
    });
}

fn append_bounded_tail(buffer: &mut String, chunk: &str) {
    buffer.push_str(chunk);
    if buffer.len() > MAX_OUTPUT_TAIL_BYTES {
        let min_keep = buffer.len() - MAX_OUTPUT_TAIL_BYTES;
        let boundary = (min_keep..=buffer.len())
            .find(|&idx| buffer.is_char_boundary(idx))
            .unwrap_or(buffer.len());
        buffer.drain(..boundary);
    }
}

fn is_port_bind_conflict(output: &str) -> bool {
    let lower = output.to_ascii_lowercase();
    lower.contains("address already in use")
        || lower.contains("eaddrinuse")
        || lower.contains("couldn't bind")
}

/// Resumes the halted MCU over OpenOCD's Tcl socket (`resume\x1a` -> `shutdown\x1a`) before
/// terminating the OpenOCD process (`service.cjs:138-154`).
pub(crate) fn graceful_stop_openocd(child_arc: &Arc<Mutex<Child>>, tcl_port: Option<u16>) {
    let already_exited = child_arc
        .lock()
        .expect("openocd child lock poisoned")
        .try_wait()
        .ok()
        .flatten()
        .is_some();
    if already_exited {
        return;
    }

    if let Some(port) = tcl_port {
        send_tcl_resume_and_shutdown(port);
    }

    // Send polite termination first on Unix, then escalate to SIGKILL after 1500ms.
    #[cfg(unix)]
    {
        use nix::sys::signal::{Signal, kill};
        use nix::unistd::Pid;
        let pid = child_arc.lock().expect("openocd child lock poisoned").id();
        if let Ok(raw_pid) = i32::try_from(pid) {
            let _ = kill(Pid::from_raw(raw_pid), Signal::SIGTERM);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = child_arc
            .lock()
            .expect("openocd child lock poisoned")
            .kill();
    }

    let deadline = Instant::now() + PROCESS_STOP_GRACE;
    loop {
        let exited = child_arc
            .lock()
            .expect("openocd child lock poisoned")
            .try_wait()
            .ok()
            .flatten()
            .is_some();
        if exited {
            return;
        }
        if Instant::now() >= deadline {
            let mut guard = child_arc.lock().expect("openocd child lock poisoned");
            let _ = guard.kill();
            let _ = guard.wait();
            return;
        }
        thread::sleep(Duration::from_millis(25));
    }
}

fn send_tcl_resume_and_shutdown(port: u16) {
    let addr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, TCL_RESUME_TIMEOUT) else {
        return;
    };
    let _ = stream.set_read_timeout(Some(TCL_RESUME_TIMEOUT));
    let _ = stream.set_write_timeout(Some(TCL_RESUME_TIMEOUT));
    if stream.write_all(b"resume\x1a").is_err() {
        return;
    }
    let _ = stream.flush();
    let mut reply = [0_u8; 256];
    if let Ok(n) = stream.read(&mut reply)
        && n > 0
    {
        let _ = stream.write_all(b"shutdown\x1a");
        let _ = stream.flush();
    }
}
