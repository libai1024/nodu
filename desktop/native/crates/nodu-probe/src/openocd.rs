// SPDX-License-Identifier: MIT
//! Starting and ending the OpenOCD process for an observation session.
//!
//! The caller chooses probe, speed and target configuration (`Launch::args`);
//! this module validates those arguments, appends `bindto`, the Tcl port, closes
//! the gdb and telnet ports and runs `init`. OpenOCD runs in its own process
//! group so closing the session ends everything it started.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::error::{ProbeError, Result, code};

const LOG_LIMIT: usize = 16 * 1024;

/// How to start OpenOCD. `args` carry `-s`, `-f` and configuration `-c` options only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    /// `None` inherits the caller's environment; `Some` replaces it entirely.
    pub env: Option<BTreeMap<String, String>>,
}

impl Launch {
    #[must_use]
    pub fn new(program: impl Into<PathBuf>, args: Vec<String>) -> Self {
        Self {
            program: program.into(),
            args,
            cwd: None,
            env: None,
        }
    }

    /// Refuse anything but `-s <dir>`, `-f <file>`, `-d<n>`, `-l <file>` and
    /// whitelisted configuration commands in `-c`.
    ///
    /// # Errors
    ///
    /// Returns [`code::COMMAND_REJECTED`] on any non-whitelisted flag or `-c` command.
    pub fn validate(&self) -> Result<()> {
        let mut args = self.args.iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "-s" | "-f" | "-l" | "--search" | "--file" | "--log_output" => {
                    let value = args.next().ok_or_else(|| bad_arg(arg))?;
                    if value.is_empty() || value.chars().any(char::is_control) {
                        return Err(bad_arg(value));
                    }
                }
                "-c" | "--command" => check_config(args.next().ok_or_else(|| bad_arg(arg))?)?,
                "-d0" | "-d1" | "-d2" | "-d3" => {}
                other => return Err(bad_arg(other)),
            }
        }
        Ok(())
    }

    /// [`Launch::validate`] plus the strict rules for toolkit scripts: every `-s` names
    /// `scripts` (and at least one is present), `-f` is only `interface/<name>.cfg`,
    /// `target/<name>.cfg` or `board/<name>.cfg`, and `-l` is refused.
    ///
    /// # Errors
    ///
    /// Returns [`code::COMMAND_REJECTED`] when `self` violates [`Launch::validate`] or
    /// references scripts outside `scripts`.
    pub fn validate_strict(&self, scripts: &Path) -> Result<()> {
        self.validate()?;
        let strict = |arg: &str, why: &str| {
            let shown: String = arg.chars().take(120).collect();
            ProbeError::new(
                code::COMMAND_REJECTED,
                format!("严格模式不接受 OpenOCD 参数 {shown}：{why}"),
            )
        };
        let mut search = false;
        let mut args = self.args.iter();
        while let Some(arg) = args.next() {
            let value = || args.clone().next().map_or("", String::as_str);
            match arg.as_str() {
                "-s" | "--search" => {
                    if !same_directory(value(), scripts) {
                        return Err(strict(
                            value(),
                            &format!("脚本目录只能是 {}", scripts.display()),
                        ));
                    }
                    search = true;
                    args.next();
                }
                "-f" | "--file" => {
                    if !toolkit_config(value()) {
                        return Err(strict(
                            value(),
                            "只能是 interface/、target/、board/ 下的 .cfg 文件名",
                        ));
                    }
                    args.next();
                }
                "-l" | "--log_output" => return Err(strict(arg, "不开放日志文件")),
                "-c" | "--command" => {
                    args.next();
                }
                _ => {}
            }
        }
        if search {
            Ok(())
        } else {
            Err(strict(
                "-s",
                &format!("必须用 -s 指定 {}", scripts.display()),
            ))
        }
    }

    /// The full argument list for a session on `tcl_port`.
    #[must_use]
    pub fn session_args(&self, tcl_port: u16) -> Vec<String> {
        let mut args = self.args.clone();
        for command in [
            "bindto 127.0.0.1".to_string(),
            "gdb_port disabled".into(),
            "telnet_port disabled".into(),
            format!("tcl_port {tcl_port}"),
            "init".into(),
        ] {
            args.push("-c".into());
            args.push(command);
        }
        args
    }
}

fn same_directory(value: &str, scripts: &Path) -> bool {
    let value = Path::new(value);
    value == scripts
        || matches!(
            (std::fs::canonicalize(value), std::fs::canonicalize(scripts)),
            (Ok(a), Ok(b)) if a == b
        )
}

/// `interface/<name>.cfg`, `target/<name>.cfg` or `board/<name>.cfg`, one level, no dot files.
fn toolkit_config(name: &str) -> bool {
    let Some((directory, file)) = name.split_once('/') else {
        return false;
    };
    matches!(directory, "interface" | "target" | "board")
        && file.len() > 4
        && file.len() <= 96
        && Path::new(file).extension().is_some_and(|e| e == "cfg")
        && !file.starts_with('.')
        && file
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn bad_arg(arg: &str) -> ProbeError {
    let shown: String = arg.chars().take(120).collect();
    ProbeError::new(
        code::COMMAND_REJECTED,
        format!("观测会话不接受 OpenOCD 参数：{shown}"),
    )
}

fn token(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 128
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':' | '/'))
}

/// Configuration commands allowed before `init`: probe selection, speed, transport,
/// target script variables and `reset_config none`. Everything that could halt,
/// reset, program or open extra ports is refused.
///
/// # Errors
///
/// Returns [`code::COMMAND_REJECTED`] when `command` is outside the startup whitelist.
pub fn check_config(command: &str) -> Result<()> {
    let tokens: Vec<&str> = command.split(' ').collect();
    let allowed = match tokens.as_slice() {
        ["adapter", "speed", khz] => {
            khz.bytes().all(|b| b.is_ascii_digit()) && !khz.is_empty() && khz.len() <= 6
        }
        ["adapter", "serial" | "driver", value]
        | ["adapter", "usb", "location", value]
        | ["transport", "select", value]
        | ["hla_serial", value] => token(value),
        ["set", name, value] => {
            name.chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
                && !name.is_empty()
                && token(value)
        }
        ["reset_config", "none"] => true,
        ["debug_level", level] => matches!(*level, "0" | "1" | "2" | "3"),
        _ => false,
    };
    if allowed {
        Ok(())
    } else {
        Err(bad_arg(command))
    }
}

#[derive(Debug, Default)]
struct Log {
    text: String,
}

impl Log {
    fn push(&mut self, chunk: &str) {
        self.text.push_str(chunk);
        if self.text.len() > LOG_LIMIT * 2 {
            let mut cut = self.text.len() - LOG_LIMIT;
            while !self.text.is_char_boundary(cut) {
                cut += 1;
            }
            self.text.drain(..cut);
        }
    }
}

/// Map OpenOCD's output at exit to a stable error (codes match the sidecar's `classify`).
#[must_use]
pub fn classify_exit(output: &str, status: Option<ExitStatus>) -> ProbeError {
    let voltage = output
        .lines()
        .find_map(|l| l.split("Target voltage: ").nth(1))
        .and_then(|v| v.split_whitespace().next()?.parse::<f64>().ok());
    let error = if output.contains("LIBUSB_ERROR_BUSY") || output.contains("LIBUSB_ERROR_ACCESS") {
        ProbeError::new(
            code::PROBE_BUSY,
            "ST-LINK 正被其他程序（例如 STM32CubeProgrammer）使用。关闭它后重试。",
        )
    } else if output.contains("open failed")
        || output.contains("No device found")
        || output.contains("unable to open")
    {
        ProbeError::new(
            code::NO_PROBE,
            "没有检测到 ST-LINK。检查 USB 线是否插好，或换一个 USB 口。",
        )
    } else if voltage.is_some_and(|v| v < 1.5) {
        ProbeError::new(
            code::NO_POWER,
            "开发板没有供电（目标电压接近 0 V）。检查开发板电源，或 ST-LINK 的 3.3V 是否接到板上。",
        )
    } else if output.contains("init mode failed")
        || output.contains("unable to connect to the target")
        || output.contains("Error connecting DP")
    {
        ProbeError::new(
            code::NO_TARGET,
            "ST-LINK 连不上芯片。检查 SWDIO、SWCLK、GND 三根线。",
        )
    } else {
        let status = status
            .and_then(|s| s.code())
            .map_or_else(|| "被信号结束".to_string(), |c| format!("退出码 {c}"));
        ProbeError::new(
            code::PROCESS_EXITED,
            format!("OpenOCD 已退出（{status}）。展开详情查看输出。"),
        )
    };
    error.with_detail(json!({"output": tail(output, 6000)}))
}

fn tail(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GroupSignal {
    Terminate,
    ForceKill,
}

/// A running OpenOCD. Dropping it signals the process group without blocking.
#[derive(Debug)]
pub struct OpenOcd {
    child: Option<Child>,
    pid: u32,
    log: Arc<Mutex<Log>>,
    status: Option<ExitStatus>,
    signals: u32,
}

fn drain(stream: impl Read + Send + 'static, log: Arc<Mutex<Log>>) {
    thread::spawn(move || {
        let mut stream = stream;
        let mut chunk = [0u8; 4096];
        loop {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if let Ok(mut log) = log.lock() {
                        log.push(&String::from_utf8_lossy(&chunk[..n]));
                    }
                }
            }
        }
    });
}

impl OpenOcd {
    /// Validate `launch` and start OpenOCD with the Tcl server on `127.0.0.1:tcl_port`.
    ///
    /// # Errors
    ///
    /// Returns [`code::COMMAND_REJECTED`] on invalid `launch` arguments, or
    /// [`code::TOOL_START`] if the OpenOCD process cannot be spawned.
    pub fn spawn(launch: &Launch, tcl_port: u16) -> Result<Self> {
        launch.validate()?;
        let mut command = Command::new(&launch.program);
        command
            .args(launch.session_args(tcl_port))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(cwd) = &launch.cwd {
            command.current_dir(cwd);
        }
        if let Some(env) = &launch.env {
            command.env_clear().envs(env);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
        }
        let mut child = command.spawn().map_err(|e| {
            ProbeError::new(
                code::TOOL_START,
                format!("无法启动 OpenOCD（{}）：{e}", launch.program.display()),
            )
        })?;
        let pid = child.id();
        let log = Arc::new(Mutex::new(Log::default()));
        if let Some(stdout) = child.stdout.take() {
            drain(stdout, log.clone());
        }
        if let Some(stderr) = child.stderr.take() {
            drain(stderr, log.clone());
        }
        Ok(Self {
            child: Some(child),
            pid,
            log,
            status: None,
            signals: 0,
        })
    }

    #[must_use]
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Exit status once the process has ended.
    pub fn exited(&mut self) -> Option<ExitStatus> {
        if self.status.is_none()
            && let Some(child) = &mut self.child
        {
            self.status = child.try_wait().ok().flatten();
        }
        self.status
    }

    /// The last 16 `KiB` of combined stdout and stderr.
    #[must_use]
    pub fn log(&self) -> String {
        self.log
            .lock()
            .map(|l| tail(&l.text, LOG_LIMIT))
            .unwrap_or_default()
    }

    /// Classified error for an exited process (waits briefly for the log to drain).
    pub fn exit_error(&mut self) -> ProbeError {
        thread::sleep(Duration::from_millis(50));
        let status = self.exited();
        classify_exit(&self.log(), status)
    }

    /// Wait up to `timeout` for the process to exit on its own.
    pub fn wait_exit(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if self.exited().is_some() {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        self.exited().is_some()
    }

    /// End the whole process group (SIGTERM, then SIGKILL) and reap the child.
    ///
    /// Signals are sent only while the child is unreaped: its pid, and so its process
    /// group id, cannot be reused before that. Once reaped (it exited by itself),
    /// nothing is signalled; calling again, or dropping, does nothing.
    pub fn kill(&mut self) {
        if self.exited().is_some() || self.child.is_none() {
            return;
        }
        self.signal(GroupSignal::Terminate);
        if cfg!(unix) {
            let deadline = Instant::now() + Duration::from_millis(500);
            while Instant::now() < deadline {
                if self.exited().is_some() {
                    return;
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
        self.signal(GroupSignal::ForceKill);
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            if let Ok(status) = child.wait() {
                self.status = Some(status);
            }
        }
    }

    /// Non-blockingly terminate the process group and reap asynchronously if needed.
    ///
    /// Used by `Drop` implementations (`C-DTOR-BLOCK`) so dropping an unclosed
    /// [`OpenOcd`] or [`crate::Session`] never stalls the caller on sleeps or `wait()`.
    pub(crate) fn terminate_nonblocking(&mut self) {
        if self.exited().is_some() {
            return;
        }
        let Some(mut child) = self.child.take() else {
            return;
        };
        if let Ok(Some(status)) = child.try_wait() {
            self.status = Some(status);
            return;
        }
        self.signals += 1;
        #[cfg(unix)]
        {
            signal_group(self.pid, GroupSignal::ForceKill);
            let _ = child.kill();
            match child.try_wait() {
                Ok(Some(status)) => {
                    self.status = Some(status);
                }
                _ => {
                    let _ =
                        thread::Builder::new()
                            .name("nodu-probe-reap".into())
                            .spawn(move || {
                                let _ = child.wait();
                            });
                }
            }
        }
        #[cfg(windows)]
        {
            let _ = child.kill();
            let pid = self.pid;
            let reaped = match child.try_wait() {
                Ok(Some(status)) => {
                    self.status = Some(status);
                    true
                }
                _ => false,
            };
            let _ = thread::Builder::new()
                .name("nodu-probe-reap".into())
                .spawn(move || {
                    signal_group(pid, GroupSignal::ForceKill);
                    if !reaped {
                        let _ = child.wait();
                    }
                });
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = child.kill();
            match child.try_wait() {
                Ok(Some(status)) => {
                    self.status = Some(status);
                }
                _ => {
                    let _ =
                        thread::Builder::new()
                            .name("nodu-probe-reap".into())
                            .spawn(move || {
                                let _ = child.wait();
                            });
                }
            }
        }
    }

    fn signal(&mut self, kind: GroupSignal) {
        self.signals += 1;
        signal_group(self.pid, kind);
    }

    #[cfg(test)]
    pub(crate) fn signals_sent(&self) -> u32 {
        self.signals
    }
}

impl Drop for OpenOcd {
    fn drop(&mut self) {
        self.terminate_nonblocking();
    }
}

#[cfg(unix)]
fn signal_group(pid: u32, kind: GroupSignal) {
    use nix::sys::signal::{Signal, killpg};
    use nix::unistd::Pid;
    let Ok(raw_pid) = i32::try_from(pid) else {
        return;
    };
    if raw_pid <= 0 {
        return;
    }
    let signal = match kind {
        GroupSignal::Terminate => Signal::SIGTERM,
        GroupSignal::ForceKill => Signal::SIGKILL,
    };
    let _ = killpg(Pid::from_raw(raw_pid), signal);
}

#[cfg(windows)]
fn signal_group(pid: u32, kind: GroupSignal) {
    if kind == GroupSignal::ForceKill {
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

#[cfg(not(any(unix, windows)))]
fn signal_group(_pid: u32, _kind: GroupSignal) {}
