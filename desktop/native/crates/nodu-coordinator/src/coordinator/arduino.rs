// SPDX-License-Identifier: MIT
//! Desktop-only upload executor. The UI may disappear at any point after admission.
use super::{
    ClientContext, ClientRole, CoordinatorInner, RpcFailure, Value, atomic_write_json, file_hash,
    is_lower_hex, json, now_ms, read_json, sha256_hex, uuid_v4,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(test)]
mod tests {
    use super::*;
    fn port(path: &str, serial: Option<&str>) -> Port {
        Port {
            path: path.to_owned(),
            vid: Some(0x303a),
            pid: Some(0x1001),
            serial_number: serial.map(String::from),
        }
    }
    #[test]
    fn identity_survives_reenumeration_but_not_duplicates() {
        let old = port("COM4", Some("one"));
        let new = Port {
            pid: Some(0x1002),
            ..port("COM5", Some("one"))
        };
        assert_eq!(old.select(std::slice::from_ref(&new)), Some(&new));
        assert!(old.select(&[new, old.clone()]).is_none());
        assert!(old.select(&[port("COM4", Some("two"))]).is_none());
    }
    #[test]
    fn bridge_without_serial_requires_same_port_vid_and_pid() {
        let old = port("COM4", None);
        assert!(old.select(std::slice::from_ref(&old)).is_some());
        assert!(old.select(&[port("COM5", None)]).is_none());
        assert!(
            old.select(&[Port {
                pid: None,
                ..old.clone()
            }])
            .is_none()
        );
    }
    #[test]
    fn cancellation_of_monitor_does_not_erase_cli_success() {
        let mut report = Report::pending("id", "sig", "build");
        report.finish(Some(0));
        report.monitor = Monitor::Cancelled;
        assert_eq!(report.write_outcome, Write::ToolSucceeded);
        assert_eq!(report.verification, Verification::Unconfirmed);
    }
    #[test]
    fn interrupted_writes_are_never_reported_as_cancelled() {
        let mut report = Report::pending("id", "sig", "build");
        report.finish(None);
        assert_eq!(report.write_outcome, Write::Unknown);
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("job.json");
        atomic_write_json(&path, &report).unwrap();
        assert!(replay(&path, "other").is_err());
        assert_eq!(
            replay(&path, "sig").unwrap().unwrap().write_outcome,
            Write::Unknown
        );
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Port {
    path: String,
    vid: Option<u16>,
    pid: Option<u16>,
    serial_number: Option<String>,
}
impl Port {
    fn select<'a>(&self, ports: &'a [Self]) -> Option<&'a Self> {
        let mut matched = ports.iter().filter(|p| {
            if self.serial_number.as_deref().is_some_and(|s| !s.is_empty()) {
                p.serial_number == self.serial_number && p.vid == self.vid
            } else {
                self.vid.is_some() && self.pid.is_some() && *p == self
            }
        });
        let first = matched.next()?;
        matched.next().is_none().then_some(first)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Job {
    operation_id: String,
    build_id: String,
    project: PathBuf,
    profile: String,
    target: String,
    configuration: String,
    port: Port,
    files: BTreeMap<String, String>,
    profile_digest: String,
}
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Write {
    NotStarted,
    ToolSucceeded,
    Failed,
    Unknown,
}
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Verification {
    Unconfirmed,
    ToolVerified,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Monitor {
    NotRequested,
    Restored,
    Unavailable,
    Cancelled,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    operation_id: String,
    signature: String,
    build_id: String,
    write_outcome: Write,
    verification: Verification,
    monitor: Monitor,
    created_at: u64,
    port: Option<String>,
    upload_port: Option<String>,
    error: Option<String>,
    output: String,
}
impl Report {
    fn pending(id: &str, sig: &str, build: &str) -> Self {
        Self {
            operation_id: id.into(),
            signature: sig.into(),
            build_id: build.into(),
            created_at: now_ms(),
            write_outcome: Write::Unknown,
            verification: Verification::Unconfirmed,
            monitor: Monitor::NotRequested,
            port: None,
            upload_port: None,
            error: None,
            output: String::new(),
        }
    }
    fn finish(&mut self, code: Option<i32>) {
        self.write_outcome = match code {
            Some(0) => Write::ToolSucceeded,
            Some(_) => Write::Failed,
            None => Write::Unknown,
        };
        if self.write_outcome == Write::ToolSucceeded
            && self.output.contains("Hash of data verified")
        {
            self.verification = Verification::ToolVerified;
        }
    }
}

fn replay(file: &Path, sig: &str) -> Result<Option<Report>, RpcFailure> {
    if !file
        .try_exists()
        .map_err(|e| RpcFailure::internal(e.to_string()))?
    {
        return Ok(None);
    }
    let result: Report = read_json(file)?;
    if result.signature != sig {
        return Err(RpcFailure::new(
            "operationConflict",
            "操作编号已绑定到其他设备或构建。",
        ));
    }
    Ok(Some(result))
}

pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 100
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}
fn invalid() -> RpcFailure {
    RpcFailure::new("invalidUpload", "烧录计划无效或固件已变化，请重新编译。")
}

fn arduino_home() -> Result<PathBuf, RpcFailure> {
    std::env::var_os("NODU_ARDUINO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|p| p.join(".nodu/arduino")))
        .ok_or_else(invalid)
}

impl Job {
    fn command(&self) -> Result<Command, RpcFailure> {
        if !valid_id(&self.build_id)
            || !valid_id(&self.profile)
            || !self.project.is_absolute()
            || !matches!(self.target.as_str(), "esp32s3" | "esp32c3")
            || !self.configuration.starts_with("esp32:esp32:")
            || self.configuration.contains("UploadMode=cdc")
            || self.files.len() > 64
        {
            return Err(invalid());
        }
        let home = arduino_home()?;
        let directory = home.join("builds").join(&self.build_id);
        let config = home.join("arduino-cli.yaml");
        let name = self
            .project
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or_else(invalid)?;
        if file_hash(&self.project.join("sketch.yaml"))? != self.profile_digest
            || !config.is_file()
            || !self.files.contains_key("flash_args")
            || !self.files.contains_key("build.options.json")
            || !self.files.contains_key(&format!("{name}.ino.bin"))
            || !self
                .files
                .contains_key(&format!("{name}.ino.bootloader.bin"))
        {
            return Err(invalid());
        }
        let receipt: Value = read_json(&directory.join("receipt.json")).map_err(|_| invalid())?;
        if receipt["schema"] != 1
            || receipt["buildId"] != self.build_id
            || receipt["target"] != self.target
            || receipt["configuration"] != self.configuration
            || receipt["project"] != json!(self.project)
            || receipt["binarySha256"] != self.files[&format!("{name}.ino.bin")]
            || self
                .files
                .get(&format!("{name}.ino.elf"))
                .is_some_and(|hash| receipt["elfSha256"].as_str() != Some(hash))
            || !fs::symlink_metadata(&directory).is_ok_and(|m| m.is_dir())
        {
            return Err(invalid());
        }
        for (file, digest) in &self.files {
            let path = directory.join(file);
            if file.contains(['/', '\\', ':'])
                || !is_lower_hex(digest, 64)
                || !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file())
                || file_hash(&path)? != *digest
            {
                return Err(invalid());
            }
        }
        let os = if cfg!(windows) {
            "win32"
        } else if cfg!(target_os = "macos") {
            "darwin"
        } else {
            "linux"
        };
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x64"
        };
        let managed = home.join("bin/1.5.1").join(format!("{os}-{arch}"));
        let cli = if let Some(override_cli) = std::env::var_os("NODU_ARDUINO_CLI") {
            PathBuf::from(override_cli)
        } else {
            let path = managed.join(if cfg!(windows) {
                "arduino-cli.exe"
            } else {
                "arduino-cli"
            });
            let receipt: Value = read_json(&managed.join("receipt.json"))?;
            if receipt["binary"] != file_hash(&path)? {
                return Err(invalid());
            }
            path
        };
        let mut cmd = Command::new(cli);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("ARDUINO_") {
                cmd.env_remove(key);
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            cmd.creation_flags(0x0800_0000);
        }
        cmd.current_dir(&self.project)
            .arg("--config-file")
            .arg(config)
            .args(["upload", "--profile", &self.profile, "--input-dir"])
            .arg(directory)
            .args([
                "--port",
                &self.port.path,
                "--protocol",
                "serial",
                "--discovery-timeout",
                "10s",
                "--verify",
            ])
            .arg(&self.project)
            .stdin(Stdio::null());
        Ok(cmd)
    }
}

// Keep the device lease for the full process lifetime even if the RPC reader times out.
// A bounded tail is returned instead of buffering potentially unbounded CLI output.
fn execute(mut command: Command, report: &mut Report) -> std::io::Result<()> {
    let mut log = tempfile::tempfile()?;
    command.stdout(log.try_clone()?).stderr(log.try_clone()?);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            report.write_outcome = Write::NotStarted;
            return Err(e);
        }
    };
    let result = child.wait()?;
    let len = log.metadata()?.len();
    log.seek(SeekFrom::Start(len.saturating_sub(64 * 1024)))?;
    let mut bytes = Vec::new();
    log.read_to_end(&mut bytes)?;
    report.output = String::from_utf8_lossy(&bytes).into_owned();
    report.finish(result.code());
    Ok(())
}

impl CoordinatorInner {
    fn upload_ports(self: &Arc<Self>) -> Result<Vec<Port>, RpcFailure> {
        serde_json::from_value(self.call_sidecar("listPorts", &json!({}))?).map_err(|_| invalid())
    }

    pub(super) fn arduino(
        self: &Arc<Self>,
        ctx: &ClientContext,
        method: &str,
        args: &Value,
    ) -> Result<Value, RpcFailure> {
        if ctx.role != ClientRole::Desktop {
            return Err(RpcFailure::new("forbidden", "Arduino 上传需要桌面授权。"));
        }
        let id = args["operationId"]
            .as_str()
            .filter(|s| valid_id(s))
            .ok_or_else(invalid)?;
        let path = self
            .root
            .join("arduino-operations")
            .join(format!("{}.json", sha256_hex(id.as_bytes())));
        if method == "arduinoOperation" {
            let report: Report = read_json(&path)?;
            return Ok(json!(report));
        }
        if method == "arduinoStopRestore" {
            let mut guard = self.state.lock().expect("coordinator state poisoned");
            if let Some((owner, operation, stop)) = &mut guard.arduino
                && owner == &ctx.id
                && operation == id
            {
                *stop = true;
            }
            return Ok(json!({"writingNotCancelled":true}));
        }
        let job: Job = serde_json::from_value(args.clone()).map_err(|_| invalid())?;
        let signature = sha256_hex(&serde_json::to_vec(&job).map_err(|_| invalid())?);
        if let Some(report) = replay(&path, &signature)? {
            return Ok(json!(report));
        }
        {
            let _admission = self
                .device_admission
                .lock()
                .expect("device admission poisoned");
            let mut state = self.state.lock().expect("coordinator state poisoned");
            if state.active_devices != 0
                || state.external_port_token.is_some()
                || state.debug_lease.is_some()
                || !state.observers.is_empty()
                || state.arduino.is_some()
            {
                return Err(RpcFailure::new("deviceBusy", "另一设备操作正在进行。"));
            }
            state.arduino = Some((ctx.id.clone(), id.into(), false));
            state.active_devices += 1;
            state.active_device_writes += 1;
            state.active_device_owner = Some(format!("arduino:{id}"));
        }
        let result = self.upload_job(&job, &path, &signature);
        // A typed refusal before the write intent is different from a lost reply.
        if let Err(error) = &result
            && path.try_exists().is_ok_and(|exists| !exists)
        {
            let mut report = Report::pending(&job.operation_id, &signature, &job.build_id);
            report.write_outcome = Write::NotStarted;
            report.error = Some(error.message().to_owned());
            let _ = atomic_write_json(&path, &report);
        }
        let mut state = self.state.lock().expect("coordinator state poisoned");
        state.arduino = None;
        state.active_devices -= 1;
        state.active_device_writes -= 1;
        if state.active_devices == 0 {
            state.active_device_owner = None;
        }
        result
    }

    // releaseExternalPort only requests a reopen. Confirm that the writer actually opened.
    fn confirm_restored(self: &Arc<Self>, port: &str, stopped: &impl Fn() -> bool) -> bool {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(3) {
            if stopped() {
                let _ = self.call_sidecar("closeMonitor", &json!({}));
                return false;
            }
            let Ok(status) = self.call_sidecar("monitorStatus", &json!({})) else {
                return false;
            };
            if status["state"] == "open" && status["port"] == port && !stopped() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = self.call_sidecar("closeMonitor", &json!({}));
        false
    }

    fn upload_job(
        self: &Arc<Self>,
        job: &Job,
        file: &Path,
        sig: &str,
    ) -> Result<Value, RpcFailure> {
        if let Some(report) = replay(file, sig)? {
            return Ok(json!(report));
        }
        let stopped = || {
            self.state
                .lock()
                .expect("coordinator state poisoned")
                .arduino
                .as_ref()
                .is_none_or(|a| a.2)
        };
        let gate = self.monitor_gate.lock().expect("monitor gate poisoned");
        let command = job.command()?;
        let ports = self.upload_ports()?;
        if job.port.select(&ports) != Some(&job.port)
            || ports.iter().filter(|p| p.path == job.port.path).count() != 1
        {
            return Err(RpcFailure::new(
                "portChanged",
                "串口已断开或换板，请重新选择。",
            ));
        }
        let token = uuid_v4();
        let lease = self.call_sidecar(
            "acquireExternalPort",
            &json!({"port":job.port.path,"token":token}),
        )?;
        let originally_shared = self
            .state
            .lock()
            .expect("coordinator state poisoned")
            .monitor
            .as_ref()
            .is_some_and(|m| m.port == job.port.path);
        drop(gate);
        let mut report = Report::pending(&job.operation_id, sig, &job.build_id);
        report.upload_port = Some(job.port.path.clone());
        let was_open = lease["wasOpen"] == true;
        if was_open {
            report.monitor = Monitor::Unavailable;
        }
        let result = (|| -> Result<(), RpcFailure> {
            if stopped() {
                return Err(RpcFailure::new("cancelled", "写入前已停止。"));
            }
            // Publish the project pointer only after admission. A rejected second
            // window must not replace the first window's recoverable operation.
            let project = job.project.to_str().ok_or_else(invalid)?;
            let pointer = arduino_home()?
                .join("projects")
                .join(sha256_hex(project.as_bytes()))
                .join("last-upload.json");
            atomic_write_json(file, &report)?;
            let link = json!({"operationId":job.operation_id, "buildId":job.build_id});
            if let Err(error) = atomic_write_json(&pointer, &link) {
                report.write_outcome = Write::NotStarted;
                report.error = Some(error.to_string());
                atomic_write_json(file, &report)?;
                return Err(error.into());
            }
            if let Err(e) = execute(command, &mut report) {
                report.error = Some(e.to_string());
            }
            atomic_write_json(file, &report)?;
            Ok(())
        })();
        let mut target = None;
        if result.is_ok() && was_open && report.write_outcome == Write::ToolSucceeded {
            let start = Instant::now();
            while !stopped() && start.elapsed() < Duration::from_secs(8) {
                let Ok(ports) = self.upload_ports() else {
                    break;
                };
                if let Some(next) = job.port.select(&ports) {
                    target = Some(next.path.clone());
                    break;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        }
        let _gate = self.monitor_gate.lock().expect("monitor gate poisoned");
        let user_closed = originally_shared
            && self
                .state
                .lock()
                .expect("coordinator state poisoned")
                .monitor
                .as_ref()
                .is_none_or(|m| m.subscribers.is_empty());
        if (stopped() || user_closed) && was_open {
            target = None;
            report.monitor = Monitor::Cancelled;
        }
        let release = self.call_sidecar(
            "releaseExternalPort",
            &json!({"token":token,"restore":target.is_some(),"port":target}),
        );
        result?;
        if let Some(port) = target
            && release.is_ok_and(|v| v["released"] == true)
            && self.confirm_restored(&port, &stopped)
        {
            let mut state = self.state.lock().expect("coordinator state poisoned");
            if let Some(m) = state.monitor.as_mut()
                && m.port == job.port.path
            {
                m.port.clone_from(&port);
            }
            report.monitor = Monitor::Restored;
            report.port = Some(port);
        }
        if stopped() && was_open && matches!(report.monitor, Monitor::Unavailable) {
            report.monitor = Monitor::Cancelled;
        }
        atomic_write_json(file, &report)?;
        Ok(json!(report))
    }
}
