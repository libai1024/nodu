// SPDX-License-Identifier: MIT
//! Serial monitor (FUNCTIONAL-DESIGN §8): bytes are batched every 40 ms or
//! 4 KiB and sent base64-encoded; the frontend decodes (UTF-8 or GBK). A
//! vanished port is retried every second and output is kept (M6). Serial
//! ISP on the same port borrows the lock in-process, so no other program can
//! grab the port between monitor and download (§9).

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde_json::{Value, json};

use crate::auto_boot::AutoBoot;
use crate::locks::{ResourceLock, canonical_port, lock_port};
use crate::proto::{Failure, Outcome, Output};

type Port = Box<dyn serialport::SerialPort>;

/// Post-upload disposition when returning an externally leased serial port.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalPortFinish {
    /// Reopen the serial monitor on the port.
    Restore,
    /// Release the port lock and mark the monitor closed.
    Close,
}

#[derive(Debug)]
struct MonitorConfig {
    port: String,
    baud: u32,
    profile: Option<AutoBoot>,
    dtr: Option<bool>,
}

struct MonitorSessionArgs {
    out: Arc<Output>,
    config: MonitorConfig,
    stop: Arc<AtomicBool>,
    writer: Arc<Mutex<Option<Port>>>,
    first: Option<Port>,
}

#[derive(Debug)]
struct Running {
    port: String,
    baud: u32,
    profile: Option<AutoBoot>,
    dtr: Option<bool>,
    stop: Arc<AtomicBool>,
    writer: Arc<Mutex<Option<Port>>>,
    thread: JoinHandle<ResourceLock>,
}

#[derive(Debug, Default)]
pub struct Monitor {
    running: Option<Running>,
    lent: Option<(String, u32)>,
    lent_dtr: Option<bool>,
}

fn open(
    port: &str,
    baud: u32,
    profile: Option<AutoBoot>,
    dtr: Option<bool>,
) -> serialport::Result<Port> {
    let mut handle = serialport::new(port, baud)
        .timeout(Duration::from_millis(40))
        .dtr_on_open(dtr.unwrap_or_else(|| profile.is_some_and(AutoBoot::idle_dtr)))
        .open()?;
    // No reset pulse; explicit auto-boot profiles keep BOOT0 low and reset inactive.
    if let Some(p) = profile {
        handle.write_request_to_send(p.idle_rts())?;
    } else {
        let _ = handle.write_request_to_send(false);
    }
    Ok(handle)
}

fn state(out: &Output, port: &str, baud: u32, value: &str, message: Option<&str>) {
    out.event(
        "monitor.state",
        json!({"port": port, "baud": baud, "state": value, "message": message}),
    );
}

impl Monitor {
    pub fn status(&self) -> Value {
        if let Some((port, baud)) = &self.lent {
            return json!({"open": true, "port": port, "baud": baud, "state": "lent"});
        }
        match &self.running {
            Some(r) => json!({"open": true, "port": r.port, "baud": r.baud,
                "state": if r.writer.lock().is_ok_and(|w| w.is_some()) { "open" } else { "disconnected" }}),
            None => json!({"open": false, "state": "closed"}),
        }
    }

    pub fn is_on(&self, port: &str) -> bool {
        self.running
            .as_ref()
            .is_some_and(|r| canonical_port(&r.port) == canonical_port(port))
    }

    /// Opens or reconfigures the serial monitor on `port` at `baud` using default `DTR` handling.
    ///
    /// # Errors
    ///
    /// Returns `portBusy` if the monitor port is currently lent or locked by another process,
    /// `badRequest` if `baud` is outside `1200..=4_000_000`, or `portOpen` if opening `port` fails.
    pub fn open(
        &mut self,
        out: &Arc<Output>,
        port: &str,
        baud: u32,
        profile: Option<AutoBoot>,
    ) -> Outcome<Value> {
        self.open_with_dtr(out, port, baud, profile, None)
    }

    /// Opens or reconfigures the serial monitor on `port` at `baud` with an optional explicit `dtr` level.
    ///
    /// # Errors
    ///
    /// Returns `portBusy` if the monitor port is currently lent or locked by another process,
    /// `badRequest` if `baud` is outside `1200..=4_000_000`, or `portOpen` if opening `port` fails.
    pub fn open_with_dtr(
        &mut self,
        out: &Arc<Output>,
        port: &str,
        baud: u32,
        profile: Option<AutoBoot>,
        dtr: Option<bool>,
    ) -> Outcome<Value> {
        self.available()?;
        if !(1200..=4_000_000).contains(&baud) {
            return Err(Failure::new("badRequest", "波特率应在 1200–4000000 之间。"));
        }
        if self.running.as_ref().is_some_and(|r| {
            r.port == port && r.baud == baud && r.profile == profile && r.dtr == dtr
        }) {
            return Ok(self.status());
        }
        let previous = self.running.as_ref().map(|r| r.port.clone());
        let lock = match self.suspend() {
            Some((old, lock)) if canonical_port(&old) == canonical_port(port) => lock,
            _ => match lock_port(port, "串口监视器") {
                Ok(lock) => lock,
                Err(error) => {
                    if let Some(old) = &previous {
                        state(out, old, 0, "closed", None);
                    }
                    return Err(error);
                }
            },
        };
        // Report a wrong path now; a port that later disappears is retried.
        let first = match open(port, baud, profile, dtr) {
            Ok(handle) => handle,
            Err(error) => {
                if let Some(old) = &previous {
                    state(out, old, 0, "closed", None);
                }
                return Err(Failure::new(
                    "portOpen",
                    format!("无法打开串口 {port}：{error}"),
                ));
            }
        };
        self.start(
            out,
            MonitorConfig {
                port: port.to_string(),
                baud,
                profile,
                dtr,
            },
            lock,
            Some(first),
        );
        Ok(self.status())
    }

    fn start(
        &mut self,
        out: &Arc<Output>,
        config: MonitorConfig,
        lock: ResourceLock,
        first: Option<Port>,
    ) {
        let stop = Arc::new(AtomicBool::new(false));
        let writer: Arc<Mutex<Option<Port>>> = Arc::new(Mutex::new(None));
        let port = config.port.clone();
        let baud = config.baud;
        let profile = config.profile;
        let dtr = config.dtr;
        let session = MonitorSessionArgs {
            out: Arc::clone(out),
            config,
            stop: Arc::clone(&stop),
            writer: Arc::clone(&writer),
            first,
        };
        let thread = thread::spawn(move || {
            run(session);
            lock
        });
        self.running = Some(Running {
            port,
            baud,
            profile,
            dtr,
            stop,
            writer,
            thread,
        });
    }

    /// Stop reading and hand back the port lock (closing, or lending to ISP).
    pub fn suspend(&mut self) -> Option<(String, ResourceLock)> {
        let running = self.running.take()?;
        running.stop.store(true, Ordering::Relaxed);
        if let Ok(mut writer) = running.writer.lock() {
            writer.take();
        }
        let lock = running.thread.join().ok()?;
        Some((running.port, lock))
    }

    pub fn resume(
        &mut self,
        out: &Arc<Output>,
        port: &str,
        baud: u32,
        lock: ResourceLock,
        profile: Option<AutoBoot>,
    ) {
        self.lent = None;
        let dtr = self.lent_dtr.take();
        self.start(
            out,
            MonitorConfig {
                port: port.to_string(),
                baud,
                profile,
                dtr,
            },
            lock,
            None,
        );
    }

    /// A separate uploader can return the reservation without reopening a user-closed monitor.
    pub fn finish_external(
        &mut self,
        out: &Arc<Output>,
        port: &str,
        baud: u32,
        lock: ResourceLock,
        finish: ExternalPortFinish,
    ) {
        self.lent = None;
        let dtr = self.lent_dtr.take();
        match finish {
            ExternalPortFinish::Restore => self.start(
                out,
                MonitorConfig {
                    port: port.to_string(),
                    baud,
                    profile: None,
                    dtr,
                },
                lock,
                None,
            ),
            ExternalPortFinish::Close => {
                drop(lock);
                state(out, port, baud, "closed", None);
            }
        }
    }

    /// Checks that the monitor's serial port is not currently lent to a download task.
    ///
    /// # Errors
    ///
    /// Returns `portBusy` if the serial port is currently lent out for flashing.
    pub fn available(&self) -> Outcome<()> {
        if self.lent.is_some() {
            Err(Failure::new("portBusy", "串口正在用于下载。"))
        } else {
            Ok(())
        }
    }

    pub fn lend(&mut self, out: &Output) -> Option<(String, ResourceLock)> {
        let baud = self.running.as_ref()?.baud;
        self.lent_dtr = self.running.as_ref()?.dtr;
        let (port, lock) = self.suspend()?;
        self.lent = Some((port.clone(), baud));
        state(out, &port, baud, "lent", None);
        Some((port, lock))
    }

    pub fn close(&mut self, out: &Output) {
        if let Some((port, _lock)) = self.suspend() {
            state(out, &port, 0, "closed", None);
        }
    }

    /// Writes raw `data` bytes to the active serial monitor connection.
    ///
    /// # Errors
    ///
    /// Returns `portBusy` if the port is lent for flashing, `notOpen` if the monitor is closed,
    /// `disconnected` if the device is currently unplugged, or `io` if writing to the port fails.
    pub fn write(&self, data: &[u8]) -> Outcome<()> {
        self.available()?;
        let running = self
            .running
            .as_ref()
            .ok_or_else(|| Failure::new("notOpen", "串口监视器没有打开。"))?;
        let mut guard = running
            .writer
            .lock()
            .map_err(|_| Failure::new("io", "串口不可用"))?;
        let writer = guard
            .as_mut()
            .ok_or_else(|| Failure::new("disconnected", "开发板已断开，等待重新连接。"))?;
        writer
            .write_all(data)
            .map_err(|e| Failure::io("发送到串口", &e))
    }
}

fn run(session: MonitorSessionArgs) {
    let MonitorSessionArgs {
        out,
        config:
            MonitorConfig {
                port,
                baud,
                profile,
                dtr,
            },
        stop,
        writer,
        mut first,
    } = session;
    let out = out.as_ref();
    let port = port.as_str();
    let stop = stop.as_ref();
    let writer = writer.as_ref();
    let mut announced_missing = false;
    while !stop.load(Ordering::Relaxed) {
        let handle = match first
            .take()
            .map_or_else(|| open(port, baud, profile, dtr), Ok)
        {
            Ok(handle) => handle,
            Err(e) => {
                if !announced_missing {
                    state(
                        out,
                        port,
                        baud,
                        "disconnected",
                        Some(&format!("开发板已断开（{e}）。重新插上后会自动连接。")),
                    );
                    announced_missing = true;
                }
                for _ in 0..10 {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
                continue;
            }
        };
        let mut reader = handle;
        if let (Ok(clone), Ok(mut slot)) = (reader.try_clone(), writer.lock()) {
            *slot = Some(clone);
        }
        state(out, port, baud, "open", None);
        let mut pending: Vec<u8> = Vec::new();
        let mut last_flush = Instant::now();
        let mut buffer = [0u8; 4096];
        loop {
            if stop.load(Ordering::Relaxed) {
                flush(out, port, &mut pending);
                return;
            }
            match reader.read(&mut buffer) {
                Ok(n) if n > 0 => pending.extend_from_slice(&buffer[..n]),
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {}
                Err(e) => {
                    flush(out, port, &mut pending);
                    if let Ok(mut slot) = writer.lock() {
                        slot.take();
                    }
                    state(
                        out,
                        port,
                        baud,
                        "disconnected",
                        Some(&format!("开发板已断开（{e}）。重新插上后会自动连接。")),
                    );
                    announced_missing = true;
                    break;
                }
            }
            if pending.len() >= 4096
                || (!pending.is_empty() && last_flush.elapsed() >= Duration::from_millis(40))
            {
                flush(out, port, &mut pending);
                last_flush = Instant::now();
            }
        }
    }
}

fn flush(out: &Output, port: &str, pending: &mut Vec<u8>) {
    if !pending.is_empty() {
        out.event(
            "monitor.data",
            json!({"port": port, "data": B64.encode(&pending[..])}),
        );
        pending.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lent_monitor_keeps_status_and_rejects_connection_changes() {
        let mut monitor = Monitor {
            running: None,
            lent: Some(("/dev/cu.test".into(), 9600)),
            lent_dtr: Some(true),
        };
        let out = Arc::new(Output::new(Box::new(Vec::<u8>::new())));
        assert_eq!(
            monitor.status(),
            json!({"open":true,"port":"/dev/cu.test","baud":9600,"state":"lent"})
        );
        assert_eq!(
            monitor
                .open(&out, "/dev/cu.other", 115_200, None)
                .unwrap_err()
                .code,
            "portBusy"
        );
        assert_eq!(monitor.write(b"PING").unwrap_err().code, "portBusy");
        assert_eq!(monitor.available().unwrap_err().code, "portBusy");
        assert_eq!(monitor.status()["state"], "lent");
    }
}
