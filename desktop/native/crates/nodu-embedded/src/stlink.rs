// SPDX-License-Identifier: MIT
//! ST-LINK through OpenOCD (FUNCTIONAL-DESIGN §7.2).
//!
//! Each step is one OpenOCD process driven by `-c` commands. Values come back
//! as `NODU:key=value` lines from `echo`; a Tcl `error` aborts the remaining
//! commands, which is how the chip guards stop a write on the wrong board.
//! `reset_config none`: reset goes through SYSRESETREQ, so boards without
//! NRST wired to the probe work too.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use regex::Regex;
use serde_json::{Value, json};

use crate::catalog::{Board, Chip};
use crate::process::{self, Control};
use crate::proto::{Failure, Outcome, Output};
use crate::toolkit::Toolkit;

/// Whether an OpenOCD step honours user cancellation (`cancel` flag).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cancellation {
    /// Read-only / backup / reset steps that may stop when `cancel` is set.
    Cancellable,
    /// Destructive Flash erase/program/start steps that must complete atomically.
    NonInterruptible,
}

#[derive(Debug)]
pub struct Session<'a> {
    pub toolkit: &'a Toolkit,
    pub chip: &'a Chip,
    pub board: &'a Board,
    /// USB serial of the probe to use; empty selects the only one present.
    pub serial: &'a str,
    pub out: &'a Output,
    pub cancel: &'a AtomicBool,
    pub run_id: &'a str,
}

/// Validate selectors before interpolating them into Tcl commands.
fn validate_selector(selector: &str) -> Outcome<()> {
    let valid = if let Some(location) = selector.strip_prefix("usb:") {
        Regex::new(r"^\d+-\d+(?:\.\d+)*$")
            .expect("regex")
            .is_match(location)
    } else {
        !selector.is_empty()
            && selector.len() <= 128
            && selector
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    };
    if valid {
        Ok(())
    } else {
        Err(Failure::new(
            "badProbe",
            "下载器标识无效，请刷新下载器列表。",
        ))
    }
}

fn unique_match(matches: &[String], incomplete: bool) -> Outcome<String> {
    if incomplete {
        return Err(Failure::new(
            "probeScanIncomplete",
            "部分 ST-LINK 无法识别，请在设备面板明确选择下载器。",
        ));
    }
    match matches {
        [only] => Ok(only.clone()),
        [] => Err(Failure::new(
            "wrongChip",
            "没有找到与工程芯片匹配的 ST-LINK，请检查目标芯片或明确选择下载器。",
        )),
        _ => Err(Failure::new(
            "ambiguousProbe",
            "多个 ST-LINK 连接了匹配芯片，请在设备面板选择下载器。",
        )),
    }
}

/// Enumeration never resets or halts targets. Keep the chosen resource locked through writing.
///
/// # Errors
///
/// Returns an error if `session.chip` lacks an `OpenOCD` target (`probeUnsupported`), the
/// requested selector is invalid (`badProbe`) or absent (`noProbe`), no probe or multiple matching
/// probes are connected (`noProbe`, `wrongChip`, `ambiguousProbe`, or `probeScanIncomplete`),
/// `session.cancel` is set (`cancelled`), or acquiring the probe lock fails.
pub fn select_probe(session: &Session<'_>) -> Outcome<(String, crate::locks::ResourceLock)> {
    session.chip.require_openocd_target()?;
    let probes = crate::probes::list();
    let requested = session.serial;
    let chosen = if !requested.is_empty() {
        validate_selector(requested)?;
        if !probes.iter().any(|p| {
            crate::probes::selector(p) == requested || p["serial"].as_str() == Some(requested)
        }) {
            return Err(Failure::new(
                "noProbe",
                "所选 ST-LINK 已断开，请刷新下载器列表。",
            ));
        }
        requested.to_string()
    } else if probes.len() == 1 {
        crate::probes::selector(&probes[0]).to_string()
    } else if probes.is_empty() {
        return Err(Failure::new("noProbe", "没有检测到 ST-LINK。"));
    } else {
        let mut matches = Vec::new();
        let mut incomplete = false;
        let mut seen = std::collections::BTreeSet::new();
        for probe in &probes {
            if session.cancel.load(Ordering::Relaxed) {
                return Err(Failure::cancelled());
            }
            let serial = crate::probes::selector(probe);
            if serial.is_empty() || !seen.insert(serial) {
                return Err(Failure::new(
                    "ambiguousProbe",
                    "无法区分这些 ST-LINK，请只保留目标下载器连接。",
                ));
            }
            validate_selector(serial)?;
            let _lock = crate::locks::lock_probe(serial, "自动匹配芯片")?;
            let candidate = Session { serial, ..*session };
            match candidate.identify() {
                Ok(identity)
                    if identity["deviceId"].as_u64() == Some(session.chip.device_id())
                        && identity["flashKiB"].as_u64().unwrap_or(0) * 1024
                            >= session.chip.flash_size() =>
                {
                    matches.push(serial.to_string());
                }
                Ok(_) => {}
                Err(error) if error.code == "cancelled" => return Err(error),
                Err(_) => incomplete = true,
            }
        }
        unique_match(&matches, incomplete)?
    };
    let lock = crate::locks::lock_probe(&chosen, "ST-LINK 操作")?;
    session.out.event("flash.output", json!({"runId": session.run_id, "line": format!("下载器：{}", if chosen.is_empty() { "ST-LINK" } else { &chosen })}));
    Ok((chosen, lock))
}

/// Tcl brace-quoted path. Braces and newlines cannot be expressed safely.
///
/// # Errors
///
/// Returns `badPath` if `path` contains `{`, `}`, `\n`, or `\r`.
pub fn tcl_path(path: &Path) -> Outcome<String> {
    let text = path.display().to_string().replace('\\', "/");
    if text.contains(['{', '}', '\n', '\r']) {
        return Err(Failure::new(
            "badPath",
            format!("路径中不能有花括号或换行：{text}"),
        ));
    }
    Ok(format!("{{{text}}}"))
}

fn hex32(value: u64) -> String {
    format!("0x{value:08x}")
}

/// Values OpenOCD prints for `read_memory`, e.g. `0x6410` or `0x671ff37 0x3634574e 0x431e5512`.
fn parse_words(text: &str) -> Vec<u64> {
    text.split_whitespace()
        .filter_map(|w| u64::from_str_radix(w.trim_start_matches("0x"), 16).ok())
        .collect()
}

#[derive(Debug, Default)]
pub struct Markers {
    pub values: BTreeMap<String, String>,
    pub voltage: Option<f64>,
    pub probe: Option<String>,
}

impl Session<'_> {
    /// Probe selection, target script, `reset_config none` and speed: the configuration part
    /// shared by one-shot steps and non-halting observation sessions (no ports, `init` or commands).
    ///
    /// # Errors
    ///
    /// Returns `probeUnsupported` if `self.chip` has no configured `OpenOCD` target script.
    pub fn config_args(&self) -> Outcome<Vec<String>> {
        let target_cfg = self.chip.require_openocd_target()?;
        let mut args = vec![
            "-s".into(),
            self.toolkit.openocd_scripts().display().to_string(),
            "-f".into(),
            "interface/stlink.cfg".into(),
        ];
        if let Some(location) = self.serial.strip_prefix("usb:") {
            args.extend(["-c".into(), format!("adapter usb location {location}")]);
        } else if !self.serial.is_empty() {
            args.extend(["-c".into(), format!("adapter serial {}", self.serial)]);
        }
        // Accept any debug-port ID: the F4 config would refuse an F103 before
        // Nodu can read its device ID and say which chip is on the board.
        args.extend(["-c".into(), "set CPUTAPID 0".into()]);
        args.extend(["-f".into(), target_cfg.to_string()]);
        for command in [
            "reset_config none".to_string(),
            format!("adapter speed {}", self.board.stlink_speed()),
        ] {
            args.extend(["-c".into(), command]);
        }
        Ok(args)
    }

    fn args(&self, commands: &[String]) -> Outcome<Vec<String>> {
        let mut args = self.config_args()?;
        for command in [
            "gdb_port disabled".to_string(),
            "telnet_port disabled".into(),
            "tcl_port disabled".into(),
            "init".into(),
        ]
        .into_iter()
        .chain(commands.iter().cloned())
        .chain(std::iter::once("shutdown".to_string()))
        {
            args.extend(["-c".into(), command]);
        }
        Ok(args)
    }

    /// Run one OpenOCD session; `step` lines become `flash.step` events.
    fn run(
        &self,
        commands: &[String],
        timeout: Duration,
        cancellation: Cancellation,
    ) -> Outcome<(process::Finished, Markers)> {
        let cancellable = cancellation == Cancellation::Cancellable;
        let cli_args = self.args(commands)?;
        if !self.serial.is_empty() {
            validate_selector(self.serial)?;
        }
        let marker = Regex::new(r"^NODU:([a-z0-9]+)=(.*)$").expect("regex");
        let voltage = Regex::new(r"Target voltage: ([\d.]+)").expect("regex");
        let probe = Regex::new(r"Info : (STLINK \S+).*VID:PID").expect("regex");
        let mut markers = Markers::default();
        let finished = process::run(
            &self.toolkit.openocd(),
            &cli_args,
            &self.toolkit.root,
            &self.toolkit.child_env(),
            timeout,
            &|| cancellable && self.cancel.load(Ordering::Relaxed),
            &mut |line| {
                if let Some(c) = marker.captures(line) {
                    if &c[1] == "step" {
                        let step = match c[2].trim() {
                            "halt" | "program" => Some("program"),
                            "verify" => Some("verify"),
                            "backup" => Some("backup"),
                            "run" => Some("run"),
                            _ => None,
                        };
                        if let Some(step) = step {
                            self.out.event(
                                "flash.step",
                                json!({"runId": self.run_id, "step": step, "state": "running"}),
                            );
                        }
                    }
                    markers
                        .values
                        .insert(c[1].to_string(), c[2].trim().to_string());
                } else if let Some(c) = voltage.captures(line) {
                    markers.voltage = c[1].parse().ok();
                } else if let Some(c) = probe.captures(line) {
                    markers.probe = Some(c[1].to_string());
                }
                self.out
                    .event("flash.output", json!({"runId": self.run_id, "line": line}));
                Control::Continue
            },
        )?;
        Ok((finished, markers))
    }

    fn guards(&self, uid: &str) -> Vec<String> {
        let mut checks = vec![
            format!(
                "if {{([read_memory {} 32 1] & 0xfff) != {}}} {{error NODU_WRONG_CHIP}}",
                hex32(self.chip.reg("idcode")),
                hex32(self.chip.device_id())
            ),
            format!(
                "if {{[read_memory {} 32 3] ne {{{uid}}}}} {{error NODU_CHIP_CHANGED}}",
                hex32(self.chip.reg("uid"))
            ),
        ];
        if let Some(guard) = self.chip.spec().flash_option_guard() {
            checks.push(format!(
                "if {{([read_memory {} 32 1] & {}) != {}}} {{error NODU_FLASH_GEOMETRY_MISMATCH}}",
                hex32(u64::from(guard.register())),
                hex32(u64::from(guard.mask())),
                hex32(u64::from(guard.expected())),
            ));
        }
        checks
    }

    /// Reads a single 32-bit hardware register via `OpenOCD` without halting the core.
    ///
    /// # Errors
    ///
    /// Returns an error if `OpenOCD` fails to start, times out, is cancelled, fails to connect to
    /// the probe or target, or prints an unparseable or out-of-range 32-bit register value.
    pub fn read_u32(&self, address: u32) -> Outcome<u32> {
        let commands = vec![
            format!(
                "echo \"NODU:reg32=[read_memory {} 32 1]\"",
                hex32(u64::from(address))
            ),
            "echo NODU:done=read32".to_string(),
        ];
        let (finished, markers) = self.run(
            &commands,
            Duration::from_secs(20),
            Cancellation::Cancellable,
        )?;
        let raw = markers
            .values
            .get("reg32")
            .map(String::as_str)
            .unwrap_or_default();
        if !finished.ok() || !markers.values.contains_key("done") || raw.is_empty() {
            return Err(classify(&finished.output, markers.voltage));
        }
        let word = parse_words(raw).first().copied().ok_or_else(|| {
            Failure::new(
                "openocd",
                format!("无法解析寄存器 0x{address:08x} 的返回值：{raw}"),
            )
        })?;
        u32::try_from(word).map_err(|_| {
            Failure::new(
                "openocd",
                format!("寄存器 0x{address:08x} 返回值超出 32 位范围：0x{word:x}"),
            )
        })
    }

    /// Validates an option-byte register value against `chip.spec().flash_option_guard()`.
    ///
    /// # Errors
    ///
    /// Returns `flashGeometryMismatch` if `chip` defines a flash option guard and `actual` does
    /// not match the required masked bits.
    pub fn check_flash_option_guard(chip: &Chip, actual: u32) -> Outcome<()> {
        let Some(guard) = chip.spec().flash_option_guard() else {
            return Ok(());
        };
        if guard.matches(actual) {
            return Ok(());
        }
        let reg = guard.register();
        let mask = guard.mask();
        let masked = actual & mask;
        let expected = guard.expected();
        Err(Failure::new(
            "flashGeometryMismatch",
            format!(
                "{} Flash Option Byte 几何不匹配，已拒绝擦除或写入：寄存器 0x{reg:08x} 实测值 0x{actual:08x}（掩码 0x{mask:08x} 下为 0x{masked:08x}），当前目标几何要求 0x{expected:08x}（模式 {}：{}）。",
                chip.name(),
                guard.mode_name(),
                guard.description(),
            ),
        )
        .with_detail(json!({
            "chip": chip.id(),
            "register": format!("0x{reg:08x}"),
            "registerAddress": reg,
            "mask": format!("0x{mask:08x}"),
            "actual": format!("0x{actual:08x}"),
            "actualMasked": format!("0x{masked:08x}"),
            "expected": format!("0x{expected:08x}"),
            "mode": guard.mode_name(),
            "description": guard.description(),
        })))
    }

    /// Reads and verifies any hardware `FlashOptionGuard` (e.g. STM32G474 `FLASH_OPTR.DBANK`)
    /// before erasing or writing Flash. Fails closed with `flashGeometryMismatch` on mismatch.
    ///
    /// # Errors
    ///
    /// Returns an error if reading the option-byte register fails or the register value violates
    /// the chip's flash geometry guard (`flashGeometryMismatch`).
    pub fn verify_flash_option_guard(&self) -> Outcome<Option<u32>> {
        let Some(guard) = self.chip.spec().flash_option_guard() else {
            return Ok(None);
        };
        let actual = self.read_u32(guard.register())?;
        Self::check_flash_option_guard(self.chip, actual)?;
        Ok(Some(actual))
    }

    /// Read device ID, flash size, UID and read protection without halting.
    ///
    /// # Errors
    ///
    /// Returns an error if `OpenOCD` cannot connect to the probe or target, is cancelled or times
    /// out, or fails to report the target `idcode`.
    pub fn identify(&self) -> Outcome<Value> {
        let rdp = self.chip.spec().identity().rdp();
        let rdp_address = rdp.map_or(0, nodu_target::RdpSpec::address);
        // The flash-size, UID and option registers live at family-specific
        // addresses; reading them on another family faults, so they are read
        // only after the device ID matches the project's chip.
        let commands = vec![
            format!(
                "set nodu_id [read_memory {} 32 1]",
                hex32(self.chip.reg("idcode"))
            ),
            "echo \"NODU:idcode=$nodu_id\"".to_string(),
            format!(
                "if {{($nodu_id & 0xfff) == {}}} {{echo \"NODU:flashkib=[read_memory {} 16 1]\"; echo \"NODU:uid=[read_memory {} 32 3]\"; echo \"NODU:rdp=[read_memory {} 32 1]\"}}",
                hex32(self.chip.device_id()),
                hex32(self.chip.reg("flashSize")),
                hex32(self.chip.reg("uid")),
                hex32(rdp_address)
            ),
            "echo NODU:done=identify".to_string(),
        ];
        let (finished, markers) = self.run(
            &commands,
            Duration::from_secs(20),
            Cancellation::Cancellable,
        )?;
        let get = |k: &str| {
            markers
                .values
                .get(k)
                .map(String::as_str)
                .unwrap_or_default()
        };
        if !finished.ok() || !markers.values.contains_key("done") || get("idcode").is_empty() {
            return Err(classify(&finished.output, markers.voltage));
        }
        let idcode = parse_words(get("idcode")).first().copied().unwrap_or(0);
        if get("uid").is_empty() {
            // Another chip family: report what is on the board, nothing more.
            return Ok(json!({
                "method": "stlink", "deviceId": idcode & 0xfff, "deviceIdHex": format!("0x{:03x}", idcode & 0xfff),
                "revisionId": format!("0x{:04x}", idcode >> 16), "flashKiB": Value::Null, "uid": Value::Null,
                "uidWords": Value::Null, "readProtected": Value::Null, "voltage": markers.voltage, "probe": markers.probe, "probeId": self.serial,
            }));
        }
        let flash_kib = parse_words(get("flashkib")).first().copied().unwrap_or(0);
        let rdp_value = parse_words(get("rdp")).first().copied();
        // Missing register data must never be interpreted as unprotected.
        let protected = match (rdp_value, rdp) {
            (Some(value), Some(spec)) => Some(spec.is_read_protected(value)),
            _ => None,
        };
        let uid_words = parse_words(get("uid"));
        let mut uid_hex = String::with_capacity(uid_words.len() * 8);
        for w in &uid_words {
            use std::fmt::Write as _;
            let _ = write!(uid_hex, "{w:08x}");
        }
        Ok(json!({
            "method": "stlink",
            "deviceId": idcode & 0xfff,
            "deviceIdHex": format!("0x{:03x}", idcode & 0xfff),
            "revisionId": format!("0x{:04x}", idcode >> 16),
            "flashKiB": flash_kib,
            "uid": uid_hex,
            "uidWords": get("uid"),
            "readProtected": protected,
            "voltage": markers.voltage,
            "probe": markers.probe, "probeId": self.serial,
        }))
    }

    /// Whole-flash backup while the current program keeps its state (halt / resume).
    ///
    /// # Errors
    ///
    /// Returns an error if `file` cannot be represented as a Tcl path (`badPath`), the target
    /// fails chip, UID, or geometry guards (`wrongChip`, `chipChanged`, or
    /// `flashGeometryMismatch`), or dumping `bytes` of Flash via `OpenOCD` fails or is cancelled.
    pub fn backup(&self, uid_words: &str, file: &Path, bytes: u64) -> Outcome<()> {
        let mut commands = self.guards(uid_words);
        commands.extend([
            "echo NODU:step=backup".into(),
            "halt".into(),
            format!(
                "dump_image {} {} {bytes}",
                tcl_path(file)?,
                hex32(self.chip.flash_base())
            ),
            "resume".into(),
            "echo NODU:done=backup".into(),
        ]);
        let (finished, markers) = self.run(
            &commands,
            Duration::from_secs(300),
            Cancellation::Cancellable,
        )?;
        if !finished.ok() || !markers.values.contains_key("done") {
            return Err(classify(&finished.output, markers.voltage));
        }
        Ok(())
    }

    /// Erase, write, tool-verify and dump the written range while halted.
    /// Not cancellable: stopping OpenOCD mid-erase leaves the chip half written.
    /// A separate host-side digest check must succeed before `start_verified`.
    ///
    /// # Errors
    ///
    /// Returns an error if `image` or `readback` cannot be Tcl-quoted (`badPath`), the flash
    /// option guard or chip/UID check fails, or halting, erasing, programming, verifying, or
    /// dumping Flash via `OpenOCD` fails.
    pub fn program(&self, uid_words: &str, image: &Path, readback: &Path, len: u64) -> Outcome<()> {
        self.verify_flash_option_guard()?;
        let base = hex32(self.chip.flash_base());
        let mut commands = self.guards(uid_words);
        commands.extend([
            "echo NODU:step=halt".into(),
            "reset halt".into(),
            "echo NODU:step=program".into(),
            format!("flash write_image erase {} {base} bin", tcl_path(image)?),
            "echo NODU:step=verify".into(),
            format!("verify_image {} {base} bin", tcl_path(image)?),
            format!("dump_image {} {base} {len}", tcl_path(readback)?),
            "echo NODU:written=1".into(),
        ]);
        let (finished, markers) = self.run(
            &commands,
            Duration::from_secs(300),
            Cancellation::NonInterruptible,
        )?;
        if !finished.ok() || !markers.values.contains_key("written") {
            let mut failure = classify(&finished.output, markers.voltage);
            if finished.output.contains("NODU_WRONG_CHIP")
                || finished.output.contains("NODU_CHIP_CHANGED")
                || finished.output.contains("NODU_FLASH_GEOMETRY_MISMATCH")
            {
                return Err(failure);
            }
            if markers.values.get("step").is_some_and(|s| s != "halt") {
                failure.message = format!(
                    "{} 芯片里的程序可能不完整，重新下载即可恢复。",
                    failure.message
                );
                failure.code = "writeFailed";
            }
            return Err(failure);
        }
        Ok(())
    }

    /// Recheck the same chip before starting an image whose readback matched.
    ///
    /// # Errors
    ///
    /// Returns an error if the chip, UID, or geometry guards fail or `OpenOCD` fails to reset and
    /// start the target.
    pub fn start_verified(&self, uid_words: &str, tick: Option<u64>) -> Outcome<Value> {
        let mut commands = self.guards(uid_words);
        commands.extend([
            "echo NODU:step=run".into(),
            "reset run".into(),
            "echo NODU:started=1".into(),
        ]);
        if let Some(tick) = tick {
            commands.extend([
                "sleep 300".into(),
                format!("echo \"NODU:tick1=[read_memory {} 32 1]\"", hex32(tick)),
                "sleep 300".into(),
                format!("echo \"NODU:tick2=[read_memory {} 32 1]\"", hex32(tick)),
            ]);
        }
        let (finished, markers) = self.run(
            &commands,
            Duration::from_secs(30),
            Cancellation::NonInterruptible,
        )?;
        if !finished.ok() || !markers.values.contains_key("started") {
            return Err(classify(&finished.output, markers.voltage));
        }
        let ticks: Vec<u64> = ["tick1", "tick2"]
            .iter()
            .filter_map(|k| {
                markers
                    .values
                    .get(*k)
                    .and_then(|v| parse_words(v).first().copied())
            })
            .collect();
        let running = (ticks.len() == 2).then(|| ticks[1] > ticks[0]);
        Ok(json!({"running": running, "ticks": ticks}))
    }

    /// Resets and starts the target MCU via `OpenOCD` (`reset run`).
    ///
    /// # Errors
    ///
    /// Returns an error if `OpenOCD` fails to connect, times out, is cancelled, or fails to reset
    /// the target.
    pub fn reset(&self) -> Outcome<()> {
        let (finished, markers) = self.run(
            &["reset run".into(), "echo NODU:done=reset".into()],
            Duration::from_secs(20),
            Cancellation::Cancellable,
        )?;
        if !finished.ok() || !markers.values.contains_key("done") {
            return Err(classify(&finished.output, markers.voltage));
        }
        Ok(())
    }
}

/// Map OpenOCD output to the first failed check (diagnosis card, F9).
pub fn classify(output: &str, voltage: Option<f64>) -> Failure {
    let detail = json!({"output": process::tail(output, 6000), "voltage": voltage});
    let failure = if output.contains("NODU_WRONG_CHIP") || output.contains("UNEXPECTED idcode") {
        Failure::new("wrongChip", "板上的芯片与工程的目标芯片不同，没有写入。")
    } else if output.contains("NODU_CHIP_CHANGED") {
        Failure::new("chipChanged", "识别之后换了板子，没有写入。重新运行即可。")
    } else if output.contains("NODU_FLASH_GEOMETRY_MISMATCH") {
        Failure::new(
            "flashGeometryMismatch",
            "目标芯片 Flash Option Byte（如 DBANK）与当前烧写几何不匹配，没有擦写。",
        )
    } else if output.contains("LIBUSB_ERROR_BUSY") || output.contains("LIBUSB_ERROR_ACCESS") {
        Failure::new(
            "probeBusy",
            "ST-LINK 正被其他程序（例如 STM32CubeProgrammer）使用。关闭它后重试。",
        )
    } else if output.contains("open failed")
        || output.contains("No device found")
        || output.contains("unable to open")
    {
        Failure::new(
            "noProbe",
            "没有检测到 ST-LINK。检查 USB 线是否插好，或换一个 USB 口。",
        )
    } else if voltage.is_some_and(|v| v < 1.5) {
        Failure::new(
            "noPower",
            "开发板没有供电（目标电压接近 0 V）。检查开发板电源，或 ST-LINK 的 3.3V 是否接到板上。",
        )
    } else if output.contains("init mode failed")
        || output.contains("unable to connect to the target")
        || output.contains("Error connecting DP")
    {
        Failure::new(
            "noTarget",
            "ST-LINK 连不上芯片。检查 SWDIO、SWCLK、GND 三根线；芯片在低功耗模式时，按住复位键再点运行。",
        )
    } else if output.contains("timed out while waiting for target halted")
        || output.contains("reset device failed")
    {
        Failure::new(
            "haltFailed",
            "芯片没有响应停止命令。按一下开发板的复位键后重试。",
        )
    } else if output.contains("flash write failed")
        || output.contains("failed erasing sectors")
        || output.contains("error writing to flash")
    {
        Failure::new("writeFailed", "写入 Flash 失败。")
    } else if output.contains("verify failed") || output.contains("checksum mismatch") {
        Failure::new("verifyFailed", "写入后校验不一致。")
    } else {
        Failure::new("openocd", "下载器操作失败。展开详情查看 OpenOCD 输出。")
    };
    failure.with_detail(detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_never_guesses_on_ambiguous_or_unreadable_targets() {
        assert_eq!(
            unique_match(&["usb:3-1.2.4".into()], false).unwrap(),
            "usb:3-1.2.4"
        );
        assert_eq!(unique_match(&[], false).unwrap_err().code, "wrongChip");
        assert_eq!(
            unique_match(&["a".into(), "b".into()], false)
                .unwrap_err()
                .code,
            "ambiguousProbe"
        );
        assert_eq!(
            unique_match(&["a".into()], true).unwrap_err().code,
            "probeScanIncomplete"
        );
        for value in ["usb:3-1.2.4", "ABC123"] {
            assert!(validate_selector(value).is_ok());
        }
        for value in ["usb:3-1;reset", "[reset]", "abc\nreset", "usb:"] {
            assert!(validate_selector(value).is_err());
        }
    }

    #[test]
    fn words_and_paths() {
        assert_eq!(
            parse_words("0x671ff37 0x3634574e 0x431e5512"),
            vec![0x0671_ff37, 0x3634_574e, 0x431e_5512]
        );
        assert_eq!(
            tcl_path(Path::new("/a b/中文/x.bin")).unwrap(),
            "{/a b/中文/x.bin}"
        );
        assert!(tcl_path(Path::new("/a{b}")).is_err());
    }

    #[test]
    fn classification_order() {
        assert_eq!(classify("Error: open failed", None).code, "noProbe");
        assert_eq!(classify("Info : Target voltage: 0.012\nError: init mode failed (unable to connect to the target)", Some(0.012)).code, "noPower");
        assert_eq!(
            classify(
                "Error: init mode failed (unable to connect to the target)",
                Some(3.2)
            )
            .code,
            "noTarget"
        );
        assert_eq!(classify("NODU_WRONG_CHIP\n", Some(3.3)).code, "wrongChip");
        assert_eq!(
            classify("NODU_FLASH_GEOMETRY_MISMATCH\n", Some(3.3)).code,
            "flashGeometryMismatch"
        );
    }

    fn shipped_catalog() -> crate::catalog::Catalog {
        crate::catalog::Catalog::new(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scope-extension/resources/stm32"),
        )
    }

    #[test]
    fn gd32f303_swd_fails_closed_with_probe_unsupported_and_reason() {
        let catalog = shipped_catalog();
        let gd32 = catalog.chip("GD32F303CCTx").expect("GD32F303CCTx");
        let board = Board {
            value: json!({"id": "gd32f303-test", "mcu": "GD32F303CCTx"}),
            dir: catalog.root.clone(),
        };
        let temp = tempfile::tempdir().expect("tempdir");
        let toolkit = Toolkit {
            root: temp.path().to_path_buf(),
            manifest: json!({}),
        };
        let out = Output::new(Box::new(std::io::sink()));
        let cancel = AtomicBool::new(false);
        let session = Session {
            toolkit: &toolkit,
            chip: &gd32,
            board: &board,
            serial: "FAKE0001",
            out: &out,
            cancel: &cancel,
            run_id: "gd32-test",
        };

        for err in [
            select_probe(&session).expect_err("select_probe must reject GD32F303CCTx"),
            session
                .config_args()
                .expect_err("config_args must reject GD32F303CCTx"),
            session
                .identify()
                .expect_err("identify must reject GD32F303CCTx"),
            session
                .program(
                    "0x00000001 0x00000002 0x00000003",
                    &temp.path().join("fw.bin"),
                    &temp.path().join("rb.bin"),
                    8,
                )
                .expect_err("program must reject GD32F303CCTx"),
        ] {
            assert_eq!(err.code, "probeUnsupported");
            assert_eq!(
                Some(err.message.as_str()),
                gd32.spec().debug_unavailable_reason()
            );
            assert!(err.message.contains("GD32F30x"), "{}", err.message);
        }
    }

    #[cfg(unix)]
    #[test]
    fn g474_dbank_option_guard_allows_dual_bank_and_blocks_single_bank_before_erase() {
        use std::os::unix::fs::PermissionsExt as _;

        let catalog = shipped_catalog();
        let g474 = catalog.chip("STM32G474RETx").expect("STM32G474RETx");
        let board = Board {
            value: json!({"id": "g474-test", "mcu": "STM32G474RETx"}),
            dir: catalog.root.clone(),
        };
        let temp = tempfile::tempdir().expect("tempdir");
        let tk_root = temp.path().join("toolkit");
        let bin_dir = tk_root.join("openocd/bin");
        std::fs::create_dir_all(&bin_dir).expect("mkdir openocd/bin");
        std::fs::create_dir_all(tk_root.join("openocd/share/openocd/scripts"))
            .expect("mkdir scripts");

        let optr_file = temp.path().join("optr.txt");
        let log_file = temp.path().join("openocd.log");
        let openocd_bin = bin_dir.join("openocd");
        let script = format!(
            r#"#!/bin/sh
OPTR_VAL=$(cat "{optr}")
printf 'INVOCATION %s\n' "$*" >> "{log}"
while [ "$#" -gt 0 ]; do
  if [ "$1" = "-c" ]; then
    shift
    CMD="$1"
    printf 'CMD %s\n' "$CMD" >> "{log}"
    case "$CMD" in
      'echo "NODU:reg32=[read_memory 0x40022020 32 1]"')
        printf 'NODU:reg32=%s\n' "$OPTR_VAL"
        ;;
      'echo NODU:done=read32')
        printf 'NODU:done=read32\n'
        ;;
      'dump_image '*)
        REST="${{CMD#dump_image {{}}"
        RB_PATH="${{REST%%}}*}}"
        cp "{fw}" "$RB_PATH"
        ;;
      'echo NODU:written=1')
        printf 'NODU:written=1\n'
        ;;
    esac
  fi
  shift
done
exit 0
"#,
            optr = optr_file.display(),
            log = log_file.display(),
            fw = temp.path().join("firmware.bin").display(),
        );
        std::fs::write(&openocd_bin, script).expect("write stand-in openocd");
        std::fs::set_permissions(&openocd_bin, std::fs::Permissions::from_mode(0o755))
            .expect("chmod +x");

        let fw_path = temp.path().join("firmware.bin");
        let rb_path = temp.path().join("readback.bin");
        std::fs::write(&fw_path, [0x00, 0x80, 0x01, 0x20, 0x01, 0x01, 0x00, 0x08])
            .expect("write firmware.bin");

        let toolkit = Toolkit {
            root: tk_root,
            manifest: json!({}),
        };
        let out = Output::new(Box::new(std::io::sink()));
        let cancel = AtomicBool::new(false);
        let session = Session {
            toolkit: &toolkit,
            chip: &g474,
            board: &board,
            serial: "FAKEG474",
            out: &out,
            cancel: &cancel,
            run_id: "g474-dbank",
        };
        let uid_words = "0x0671ff37 0x3634574e 0x431e5512";

        // Case 1: DBANK = 0 (`0x0000_0000`, single-bank 4 KiB pages) -> fail-closed BEFORE any erase/write!
        std::fs::write(&optr_file, "0x00000000").expect("set DBANK=0");
        let err = session
            .program(uid_words, &fw_path, &rb_path, 8)
            .expect_err("DBANK=0 must be blocked with flashGeometryMismatch");
        assert_eq!(err.code, "flashGeometryMismatch");
        assert!(err.message.contains("0x40022020"), "{}", err.message);
        assert!(err.message.contains("0x00000000"), "{}", err.message);
        assert!(err.message.contains("0x00400000"), "{}", err.message);
        assert!(err.message.contains("dual-bank"), "{}", err.message);
        let log_dbank0 = std::fs::read_to_string(&log_file).expect("read log");
        assert!(
            !log_dbank0.contains("flash write_image"),
            "no flash erase/write command may run when DBANK=0: {log_dbank0}"
        );
        assert!(
            !log_dbank0.contains("reset halt"),
            "target must not even be halted for erase when DBANK=0: {log_dbank0}"
        );
        assert!(!rb_path.exists());

        // Case 2: DBANK = 1 (`0x0040_0000`, dual-bank 2 KiB pages) -> passes option guard and programs!
        std::fs::write(&log_file, "").expect("clear log");
        std::fs::write(&optr_file, "0x00400000").expect("set DBANK=1");
        assert_eq!(
            session.verify_flash_option_guard().expect("DBANK=1 guard"),
            Some(0x0040_0000)
        );
        session
            .program(uid_words, &fw_path, &rb_path, 8)
            .expect("DBANK=1 program succeeds");
        let log_dbank1 = std::fs::read_to_string(&log_file).expect("read log");
        assert!(
            log_dbank1.contains("flash write_image erase"),
            "DBANK=1 runs flash write_image erase: {log_dbank1}"
        );
        assert!(
            log_dbank1.contains("NODU_FLASH_GEOMETRY_MISMATCH"),
            "atomic Tcl option-byte guard is also embedded in program commands: {log_dbank1}"
        );
    }
}
