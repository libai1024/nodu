// SPDX-License-Identifier: MIT
//! Non-halting observation (contracts §3.2) on top of `nodu-probe`.
//!
//! - Offline: `listSymbols` reads the ELF of the current build.
//! - One-shot (`readMemory`, `readSymbols`, `writeSymbol`, `readFramebuffer`): device-queue
//!   jobs. They reuse the live OpenOCD link of the same project, or open a temporary one.
//! - Live link: one OpenOCD process per observed project carries the watch session
//!   (`observe.*` events) and RTT (`monitor.*` events with `port: "rtt:<channel>"`).
//!   Device-queue jobs (identify, flash, reset, restore, …) suspend it first and resume it
//!   afterwards; a link that cannot be re-established is closed with the reason.
//!
//! `verified` compares the Flash of the target with the current build once per non-empty chip
//! UID and bundle within a single `Live` connection lifetime; closing all sessions or suspending
//! for a device job drops the cached verification so external reflashes are detected.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use nodu_probe::{
    Firmware, FramebufferSpec, Launch, MemoryMap, ProbeError, Region, RttChannel, RttOptions,
    Session, SessionOptions,
};
use serde_json::{Value, json};

use crate::catalog::{Board, Chip};
use crate::locks::ResourceLock;
use crate::project::Project;
use crate::proto::{Failure, Outcome, Output, arg_opt_str, arg_str};
use crate::toolkit::Toolkit;
use crate::util::new_id;

pub const MAX_EXPRESSIONS: usize = 32;
const MAX_EXPRESSION_LEN: usize = 256;
const MAX_READ: u64 = 4096;
const DEFAULT_INTERVAL: u64 = 500;
const DEFAULT_FRAME_INTERVAL: u64 = 1000;
const IDLE_TICK: Duration = Duration::from_millis(200);
const MISMATCH_WARNING: &str =
    "开发板上的程序与当前编译结果不一致，变量地址可能不对。重新下载后再观测。";

pub fn probe_failure(error: ProbeError) -> Failure {
    Failure {
        code: error.code,
        message: error.message,
        detail: error.detail,
    }
}

/// Errors after which the OpenOCD connection cannot be used again.
fn breaks_link(code: &str) -> bool {
    matches!(code, "disconnected" | "timeout" | "processExited")
}

/// What a link connects to.
#[derive(Debug, Clone)]
pub struct Target {
    pub chip: Chip,
    pub board: Board,
    /// Requested probe selector; empty selects the only ST-LINK present.
    pub probe: String,
}

/// A running OpenOCD session holding the probe.
#[derive(Debug)]
pub struct Link {
    pub session: Session,
    pub probe: String,
    pub lock: Option<ResourceLock>,
}

impl Link {
    fn close(self) {
        let Self { session, lock, .. } = self;
        session.close();
        drop(lock);
    }
}

/// Opens links. Production selects the probe like downloads do and starts OpenOCD;
/// tests inject a fake backend.
pub trait Connector: Send + Sync + fmt::Debug {
    /// Opens an observation link to `target`.
    ///
    /// # Errors
    ///
    /// Returns an error if `target` lacks an `OpenOCD` target configuration, probe selection or
    /// locking fails, `OpenOCD` fails to start, or `cancel` is set.
    fn connect(&self, target: &Target, cancel: &AtomicBool) -> Outcome<Link>;
}

/// ST-LINK through the toolkit's OpenOCD: `select_probe` and the probe lock, the same
/// target configuration and speed as `stlink.rs`, then `nodu-probe` adds the Tcl port and `init`.
#[derive(Debug)]
pub struct OpenOcdConnector {
    pub toolkit: Toolkit,
    pub out: Arc<Output>,
}

impl Connector for OpenOcdConnector {
    fn connect(&self, target: &Target, cancel: &AtomicBool) -> Outcome<Link> {
        target.chip.require_openocd_target()?;
        let session = crate::stlink::Session {
            toolkit: &self.toolkit,
            chip: &target.chip,
            board: &target.board,
            serial: &target.probe,
            out: &self.out,
            cancel,
            run_id: "observe",
        };
        let (probe, lock) = crate::stlink::select_probe(&session)?;
        let config = crate::stlink::Session {
            serial: &probe,
            ..session
        }
        .config_args()?;
        let mut launch = Launch::new(self.toolkit.openocd(), config);
        launch.cwd = Some(self.toolkit.root.clone());
        launch.env = Some(self.toolkit.child_env());
        let session = Session::open_strict(
            SessionOptions::new(launch, memory_map(&target.chip)),
            &self.toolkit.openocd_scripts(),
        )
        .map_err(probe_failure)?;
        Ok(Link {
            session,
            probe,
            lock: Some(lock),
        })
    }
}

/// Chip RAM regions (SRAM, CCM, DTCM, ITCM, AXI-SRAM, BackupRAM) are readable and writable;
/// Flash and the 96-bit unique ID are readable. Peripherals are not.
pub fn memory_map(chip: &Chip) -> MemoryMap {
    let to_region = |base: u64, size: u64| -> Option<Region> {
        let start = u32::try_from(base).ok()?;
        let len = u32::try_from(size).ok()?;
        u64::from(start)
            .checked_add(u64::from(len))
            .filter(|&end| end <= (1u64 << 32))
            .map(|_| Region::new(start, len))
    };
    let mut ram = Vec::new();
    let mut flash = Vec::new();
    let mut readable = Vec::new();
    for region in chip.spec().memory() {
        if !region.capabilities().is_readable() {
            continue;
        }
        let Some(mapped) = to_region(region.base(), region.size()) else {
            continue;
        };
        if region.is_ram() && region.capabilities().is_writable() {
            ram.push(mapped);
        } else if region.kind() == nodu_target::MemoryKind::Flash {
            flash.push(mapped);
        } else {
            readable.push(mapped);
        }
    }
    if ram.is_empty()
        && let Some(r) = to_region(chip.ram_base(), chip.ram_size())
    {
        ram.push(r);
    }
    if flash.is_empty()
        && let Some(f) = to_region(chip.flash_base(), chip.flash_size())
    {
        flash.push(f);
    }
    if let Some(uid_addr) = chip.spec().identity().uid_reg()
        && let Some(uid_region) = to_region(uid_addr, 12)
    {
        readable.push(uid_region);
    }
    MemoryMap {
        ram,
        flash,
        readable,
    }
}

/// Where links and firmware come from. Production: OpenOCD and the artifact store; tests inject fakes.
pub trait Backend: Send + Sync + fmt::Debug {
    fn connector(&self, toolkit: &Toolkit) -> Arc<dyn Connector>;
    /// Returns the bundle digest and ELF path of the current build for `project`.
    ///
    /// # Errors
    ///
    /// Returns an error if `project` has no completed build (`noBuild`), the build is stale
    /// (`staleBuild`), or reading build metadata with `toolkit` fails.
    fn artifact(&self, project: &Project, toolkit: &Toolkit) -> Outcome<(String, PathBuf)>;
}

#[derive(Debug)]
pub struct OpenOcdBackend {
    pub out: Arc<Output>,
}

impl Backend for OpenOcdBackend {
    fn connector(&self, toolkit: &Toolkit) -> Arc<dyn Connector> {
        Arc::new(OpenOcdConnector {
            toolkit: toolkit.clone(),
            out: Arc::clone(&self.out),
        })
    }

    fn artifact(&self, project: &Project, toolkit: &Toolkit) -> Outcome<(String, PathBuf)> {
        let (record, dir) =
            crate::build::current_artifact(project, toolkit, None).map_err(artifact_failure)?;
        Ok((
            record["bundleSha256"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            dir.join("firmware.elf"),
        ))
    }
}

/// Request context of a device-queue observation job.
#[derive(Debug)]
pub struct Ctx<'a> {
    pub project: &'a Project,
    pub toolkit: &'a Toolkit,
    pub cancel: &'a AtomicBool,
}

#[derive(Debug)]
struct FrameSource {
    name: String,
    symbol: String,
    spec: FramebufferSpec,
    last: Option<String>,
}

#[derive(Debug)]
struct Watch {
    id: String,
    expressions: Vec<String>,
    frames: Vec<FrameSource>,
    interval: Duration,
    frame_interval: Duration,
    next_sample: Instant,
    next_frame: Instant,
    seq: u64,
    started: Instant,
}

#[derive(Debug)]
struct Rtt {
    id: String,
    channel: u32,
    writer: Option<RttChannel>,
    reader: Option<(Arc<AtomicBool>, JoinHandle<()>)>,
    broken: Arc<AtomicBool>,
    channels: Value,
}

impl Rtt {
    fn port(&self) -> String {
        format!("rtt:{}", self.channel)
    }

    /// Stop the reader; the caller joins the handle after releasing the state lock.
    fn stop(&mut self) -> Option<JoinHandle<()>> {
        self.writer.take();
        self.reader.take().map(|(stop, handle)| {
            stop.store(true, Ordering::Relaxed);
            handle
        })
    }
}

type VerifiedCache = BTreeMap<(String, String), bool>;

#[derive(Debug, Default)]
struct ReconnectSync {
    busy: Mutex<bool>,
    done: Condvar,
    cancel: AtomicBool,
}

impl ReconnectSync {
    fn wait_idle(&self) {
        let mut busy = lock(&self.busy);
        while *busy {
            busy = self
                .done
                .wait(busy)
                .expect("observe suspend condvar lock poisoned");
        }
    }
}

struct ReconnectGuard<'a>(&'a ReconnectSync);

impl Drop for ReconnectGuard<'_> {
    fn drop(&mut self) {
        *lock(&self.0.busy) = false;
        self.0.done.notify_all();
    }
}

#[derive(Debug)]
struct Live {
    link_id: String,
    project: Project,
    toolkit: Toolkit,
    backend: Arc<dyn Backend>,
    target: Target,
    bundle: String,
    firmware: Arc<Firmware>,
    link: Option<Link>,
    /// Reason while a device job holds the probe.
    suspended: Option<String>,
    verify: bool,
    verified: Option<bool>,
    verified_cache: VerifiedCache,
    reconnect: Arc<ReconnectSync>,
    watch: Option<Watch>,
    rtt: Option<Rtt>,
}

impl Live {
    fn path(&self) -> String {
        self.project.root.display().to_string()
    }
    fn probe(&self) -> String {
        self.link
            .as_ref()
            .map_or_else(|| self.target.probe.clone(), |l| l.probe.clone())
    }
    fn state(&self) -> &'static str {
        if self.suspended.is_some() {
            "suspended"
        } else {
            "running"
        }
    }
}

pub struct Observer {
    out: Arc<Output>,
    backend: Arc<dyn Backend>,
    live: Arc<Mutex<Option<Live>>>,
    firmware: Mutex<Option<(String, Arc<Firmware>)>>,
}

impl fmt::Debug for Observer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Observer").finish_non_exhaustive()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().expect("observe state lock poisoned")
}

fn hex_uid(bytes: &[u8]) -> String {
    crate::util::hex(bytes)
}

enum VerifyCheck {
    Matched,
    Mismatch,
    Unverified(Option<ProbeError>),
}

impl VerifyCheck {
    fn as_option(&self) -> Option<bool> {
        match self {
            Self::Matched => Some(true),
            Self::Mismatch => Some(false),
            Self::Unverified(_) => None,
        }
    }
}

/// Compare Flash with the build once per non-empty chip UID and bundle within a single `Live`
/// connection. Empty UIDs are never cached.
fn verify_check(
    session: &mut Session,
    chip: &Chip,
    firmware: &Firmware,
    bundle: &str,
    cache: Option<&mut VerifiedCache>,
) -> Result<VerifyCheck, ProbeError> {
    let uid = if let Some(uid_addr) = u32::try_from(chip.reg("uid"))
        .ok()
        .filter(|&addr| addr != 0)
    {
        match session.read_memory(uid_addr, 12) {
            Ok(bytes) => hex_uid(&bytes),
            Err(error) if breaks_link(error.code) => return Err(error),
            Err(_) => String::new(),
        }
    } else {
        String::new()
    };
    if !uid.is_empty()
        && let Some(known) = cache
            .as_deref()
            .and_then(|c| c.get(&(uid.clone(), bundle.to_string())).copied())
    {
        return Ok(if known {
            VerifyCheck::Matched
        } else {
            VerifyCheck::Mismatch
        });
    }
    match session.verify_firmware(firmware) {
        Ok(Some(result)) => {
            if !uid.is_empty()
                && let Some(cache) = cache
            {
                cache.insert((uid, bundle.to_string()), result.matched);
            }
            Ok(if result.matched {
                VerifyCheck::Matched
            } else {
                VerifyCheck::Mismatch
            })
        }
        Ok(None) => Ok(VerifyCheck::Unverified(None)),
        Err(error) if breaks_link(error.code) => Err(error),
        Err(error) => Ok(VerifyCheck::Unverified(Some(error))),
    }
}

fn verify(
    session: &mut Session,
    chip: &Chip,
    firmware: &Firmware,
    bundle: &str,
    cache: Option<&mut VerifiedCache>,
) -> Result<Option<bool>, ProbeError> {
    verify_check(session, chip, firmware, bundle, cache).map(|v| v.as_option())
}

fn artifact_failure(failure: Failure) -> Failure {
    match failure.code {
        "noBuild" => Failure::new("noBuild", "还没有成功编译的程序。先编译并下载，再观测。"),
        "staleBuild" => Failure::new(
            "staleBuild",
            "编译之后源码有修改。观测按最近一次编译的程序读取变量，请重新编译并下载后再观测。",
        ),
        _ => failure,
    }
}

fn parse_address(value: Option<&Value>) -> Outcome<u64> {
    let bad = || Failure::new("badRequest", "address 应为数字或 0x 开头的十六进制字符串。");
    match value {
        Some(Value::Number(n)) => n.as_u64().ok_or_else(bad),
        Some(Value::String(text)) => {
            let text = text.trim();
            match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
                Some(hex) => u64::from_str_radix(hex, 16).map_err(|_| bad()),
                None => text.parse().map_err(|_| bad()),
            }
        }
        _ => Err(bad()),
    }
    .and_then(|address| {
        if u32::try_from(address).is_ok() {
            Ok(address)
        } else {
            Err(bad())
        }
    })
}

fn expressions(value: Option<&Value>, fallback: &Value) -> Outcome<Vec<String>> {
    let list = match value {
        None | Some(Value::Null) => fallback.as_array().cloned().unwrap_or_default(),
        Some(Value::Array(items)) => items.clone(),
        Some(_) => return Err(Failure::new("badRequest", "expressions 应为字符串数组。")),
    };
    if list.len() > MAX_EXPRESSIONS {
        return Err(Failure::new(
            "badRequest",
            format!("一次最多 {MAX_EXPRESSIONS} 个表达式。"),
        ));
    }
    list.iter()
        .map(|item| {
            item.as_str()
                .filter(|s| {
                    !s.trim().is_empty()
                        && s.len() <= MAX_EXPRESSION_LEN
                        && !s.chars().any(char::is_control)
                })
                .map(|s| s.trim().to_string())
                .ok_or_else(|| {
                    Failure::new(
                        "badExpression",
                        format!("表达式应为不超过 {MAX_EXPRESSION_LEN} 字节的单行文本。"),
                    )
                })
        })
        .collect()
}

fn frame_spec(item: &Value, what: &str) -> Outcome<(String, String, FramebufferSpec)> {
    let symbol = item["symbol"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= MAX_EXPRESSION_LEN)
        .ok_or_else(|| Failure::new("badFramebuffer", format!("{what} 缺少 symbol。")))?;
    let dimension = |key: &str| {
        item[key]
            .as_u64()
            .filter(|v| (1..=4096).contains(v))
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| Failure::new("badFramebuffer", format!("{what} 的 {key} 应为 1–4096。")))
    };
    let format = item["format"]
        .as_str()
        .unwrap_or_default()
        .parse()
        .map_err(probe_failure)?;
    let spec = FramebufferSpec::new(dimension("width")?, dimension("height")?, format)
        .map_err(probe_failure)?;
    let name = item["name"].as_str().unwrap_or(symbol).to_string();
    Ok((name, symbol.to_string(), spec))
}

/// Framebuffers by `debug.framebuffers` name or inline spec; `None` selects every configured one.
fn frames(project: &Project, value: Option<&Value>) -> Outcome<Vec<FrameSource>> {
    let configured = project
        .manifest
        .pointer("/debug/framebuffers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let items: Vec<Value> = match value {
        None | Some(Value::Null) => configured.clone(),
        Some(Value::Array(items)) => items.clone(),
        Some(_) => return Err(Failure::new("badRequest", "framebuffers 应为数组。")),
    };
    if items.len() > 8 {
        return Err(Failure::new("badRequest", "一次最多观测 8 块显存。"));
    }
    items
        .iter()
        .map(|item| {
            let item = match item.as_str() {
                Some(name) => configured
                    .iter()
                    .find(|f| f["name"] == name)
                    .cloned()
                    .ok_or_else(|| {
                        Failure::new(
                            "badFramebuffer",
                            format!("nodu.json 的 debug.framebuffers 中没有 {name}。"),
                        )
                    })?,
                None => item.clone(),
            };
            let (name, symbol, spec) = frame_spec(&item, "显存")?;
            Ok(FrameSource {
                name,
                symbol,
                spec,
                last: None,
            })
        })
        .collect()
}

fn interval(args: &Value, key: &str, default: u64, min: u64) -> Outcome<Duration> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(Duration::from_millis(default)),
        Some(value) => value
            .as_u64()
            .filter(|v| (min..=60_000).contains(v))
            .map(Duration::from_millis)
            .ok_or_else(|| {
                Failure::new("badRequest", format!("{key} 应在 {min}–60000 毫秒之间。"))
            }),
    }
}

fn rtt_channel(args: &Value) -> Outcome<u32> {
    let value = match args.get("rtt") {
        Some(Value::Object(options)) => options.get("channel").cloned(),
        _ => args.get("channel").cloned(),
    };
    match value {
        None | Some(Value::Null) => Ok(0),
        Some(v) => v
            .as_u64()
            .filter(|c| *c < 16)
            .and_then(|c| u32::try_from(c).ok())
            .ok_or_else(|| Failure::new("badRequest", "RTT 通道应为 0–15。")),
    }
}

fn rtt_snapshot(live: Option<&Live>) -> Value {
    match live.and_then(|l| l.rtt.as_ref().map(|r| (l, r))) {
        Some((live, rtt)) => {
            json!({"open": true, "state": if live.suspended.is_some() { "suspended" } else { "open" },
            "port": rtt.port(), "channel": rtt.channel, "session": rtt.id, "sessionId": rtt.id, "path": live.path(), "channels": rtt.channels})
        }
        None => {
            json!({"open": false, "state": "closed", "port": "rtt:0", "channel": 0, "session": null, "sessionId": null})
        }
    }
}

fn watch_snapshot(live: &Live) -> Value {
    let Some(watch) = &live.watch else {
        return json!({"session": null, "state": "closed"});
    };
    json!({"session": watch.id, "state": live.state(), "path": live.path(), "bundle": live.bundle, "probe": live.probe(),
        "expressions": watch.expressions, "framebuffers": watch.frames.iter().map(|f| f.name.clone()).collect::<Vec<_>>(),
        "intervalMs": u64::try_from(watch.interval.as_millis()).unwrap_or(u64::MAX),
        "frameIntervalMs": u64::try_from(watch.frame_interval.as_millis()).unwrap_or(u64::MAX),
        "verified": live.verified, "rtt": live.rtt.as_ref().map(|_| rtt_snapshot(Some(live))), "reason": live.suspended})
}

fn rtt_state(out: &Output, rtt: &Rtt, state: &str, message: Option<&str>) {
    out.event("monitor.state", json!({"port": rtt.port(), "session": rtt.id, "sessionId": rtt.id, "state": state, "message": message}));
}

fn observe_state(
    out: &Output,
    watch: &Watch,
    state: &str,
    reason: Option<&str>,
    code: Option<&str>,
) {
    out.event(
        "observe.state",
        json!({"session": watch.id, "state": state, "reason": reason, "code": code}),
    );
}

fn spawn_reader(
    mut channel: RttChannel,
    out: Arc<Output>,
    id: String,
    port: String,
    stop: Arc<AtomicBool>,
    broken: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut pending = Vec::new();
        let mut last = Instant::now();
        let mut buffer = [0u8; 4096];
        let flush = |pending: &mut Vec<u8>| {
            if !pending.is_empty() {
                out.event("monitor.data", json!({"port": port, "session": id, "sessionId": id, "data": B64.encode(&pending[..])}));
                pending.clear();
            }
        };
        while !stop.load(Ordering::Relaxed) {
            if let Ok(n) = channel.read(&mut buffer, Duration::from_millis(20)) {
                pending.extend_from_slice(&buffer[..n]);
            } else {
                if !stop.load(Ordering::Relaxed) {
                    broken.store(true, Ordering::Relaxed);
                }
                break;
            }
            if pending.len() >= 4096
                || (!pending.is_empty() && last.elapsed() >= Duration::from_millis(40))
            {
                flush(&mut pending);
                last = Instant::now();
            }
        }
        flush(&mut pending);
    })
}

fn rtt_not_found(firmware: &Firmware, error: ProbeError) -> Failure {
    if error.code != nodu_probe::code::RTT_NOT_FOUND {
        return probe_failure(error);
    }
    let message = if firmware.rtt_control_block().is_some() {
        "固件里有 _SEGGER_RTT，但控制块还没有初始化。确认程序已运行到 nodu_rtt_init() 之后再打开 RTT。"
    } else {
        "RAM 中没有找到 RTT 控制块。在工程中加入 rtt 组件并调用 nodu_rtt_init()，下载后再打开 RTT。"
    };
    Failure::new("rttNotFound", message).with_detail(json!({"cause": error.message}))
}

/// Start RTT on the live link and its reader thread.
fn start_rtt(live: &mut Live, out: &Arc<Output>) -> Outcome<()> {
    let chip = live.target.chip.clone();
    let firmware = Arc::clone(&live.firmware);
    let (Some(link), Some(rtt)) = (live.link.as_mut(), live.rtt.as_mut()) else {
        return Ok(());
    };
    let ram_base = u32::try_from(chip.ram_base())
        .map_err(|_| Failure::new("notInRam", "RAM 起始地址超出 32 位地址空间。"))?;
    let ram_size = u32::try_from(chip.ram_size())
        .map_err(|_| Failure::new("notInRam", "RAM 容量超出 32 位地址空间。"))?;
    let ram = Region::new(ram_base, ram_size);
    let mut options = RttOptions::new(ram);
    options.channel = rtt.channel;
    let channel = match firmware.rtt_control_block() {
        Some(block) => link.session.rtt_open_at(&options, block.start),
        None => link.session.rtt_open(&options),
    }
    .map_err(|e| rtt_not_found(&firmware, e))?;
    let reader = channel.try_clone().map_err(probe_failure)?;
    rtt.channels = json!({
        "up": channel.channels().up.iter().map(|c| json!({"index": c.index, "name": c.name, "size": c.size, "flags": c.flags})).collect::<Vec<_>>(),
        "down": channel.channels().down.iter().map(|c| json!({"index": c.index, "name": c.name, "size": c.size, "flags": c.flags})).collect::<Vec<_>>(),
    });
    rtt.broken.store(false, Ordering::Relaxed);
    let stop = Arc::new(AtomicBool::new(false));
    let handle = spawn_reader(
        reader,
        Arc::clone(out),
        rtt.id.clone(),
        rtt.port(),
        Arc::clone(&stop),
        Arc::clone(&rtt.broken),
    );
    rtt.writer = Some(channel);
    rtt.reader = Some((stop, handle));
    rtt_state(out, rtt, "open", None);
    Ok(())
}

struct ReconnectSpec {
    link_id: String,
    sync: Arc<ReconnectSync>,
    backend: Arc<dyn Backend>,
    toolkit: Toolkit,
    project: Project,
    target: Target,
    old_bundle: String,
    old_firmware: Arc<Firmware>,
    need_verify: bool,
}

impl Live {
    fn begin_reconnect(&mut self) -> ReconnectSpec {
        self.verified_cache.clear();
        self.verified = None;
        self.reconnect.cancel.store(false, Ordering::Relaxed);
        *lock(&self.reconnect.busy) = true;
        ReconnectSpec {
            link_id: self.link_id.clone(),
            sync: Arc::clone(&self.reconnect),
            backend: Arc::clone(&self.backend),
            toolkit: self.toolkit.clone(),
            project: self.project.clone(),
            target: self.target.clone(),
            old_bundle: self.bundle.clone(),
            old_firmware: Arc::clone(&self.firmware),
            need_verify: self.verify && self.watch.is_some(),
        }
    }
}

struct EstablishedLink {
    link: Link,
    bundle: String,
    firmware: Arc<Firmware>,
    refreshed: bool,
    verified: Option<bool>,
    cache: VerifiedCache,
}

/// Open a new `Link`, reload the ELF if a newer build exists, and optionally compare Flash,
/// all without holding `Observer.live`.
fn establish_link(spec: &ReconnectSpec) -> Outcome<EstablishedLink> {
    let mut link = spec
        .backend
        .connector(&spec.toolkit)
        .connect(&spec.target, &spec.sync.cancel)?;
    let mut bundle = spec.old_bundle.clone();
    let mut firmware = Arc::clone(&spec.old_firmware);
    let mut refreshed = false;
    if let Ok((next_bundle, elf)) = spec.backend.artifact(&spec.project, &spec.toolkit)
        && next_bundle != bundle
        && let Ok(loaded) = Firmware::load(&elf)
    {
        firmware = Arc::new(loaded);
        bundle = next_bundle;
        refreshed = true;
    }
    let mut cache = VerifiedCache::new();
    let verified = if spec.need_verify {
        match verify(
            &mut link.session,
            &spec.target.chip,
            &firmware,
            &bundle,
            Some(&mut cache),
        ) {
            Ok(v) => v,
            Err(error) => {
                link.close();
                return Err(probe_failure(error));
            }
        }
    } else {
        None
    };
    Ok(EstablishedLink {
        link,
        bundle,
        firmware,
        refreshed,
        verified,
        cache,
    })
}

fn apply_established(
    live: &mut Live,
    mut established: EstablishedLink,
    need_verify: bool,
    out: &Arc<Output>,
) {
    let extra_verify = !need_verify && live.verify && live.watch.is_some();
    if extra_verify
        && let Ok(v) = verify(
            &mut established.link.session,
            &live.target.chip,
            &established.firmware,
            &established.bundle,
            Some(&mut established.cache),
        )
    {
        established.verified = v;
    }
    live.bundle = established.bundle;
    live.firmware = established.firmware;
    if established.refreshed
        && let Some(watch) = &mut live.watch
    {
        watch.frames.iter_mut().for_each(|f| f.last = None);
    }
    if need_verify || extra_verify {
        live.verified = established.verified;
        live.verified_cache = established.cache;
    }
    live.link = Some(established.link);
    if live.rtt.is_some()
        && let Err(error) = start_rtt(live, out)
        && let Some(mut rtt) = live.rtt.take()
    {
        let _ = rtt.stop();
        rtt_state(out, &rtt, "closed", Some(&error.message));
    }
}

/// Tear down a live link that left the state; emits the final events.
fn finish(mut live: Live, out: &Output, reason: &str, code: Option<&str>) {
    live.reconnect.cancel.store(true, Ordering::Relaxed);
    if let Some(watch) = &live.watch {
        observe_state(out, watch, "closed", Some(reason), code);
    }
    let reader = live.rtt.as_mut().and_then(Rtt::stop);
    if let Some(rtt) = &live.rtt {
        rtt_state(out, rtt, "closed", Some(reason));
    }
    if let Some(handle) = reader {
        let _ = handle.join();
    }
    if let Some(link) = live.link.take() {
        link.close();
    }
}

fn sample_tick(live: &mut Live, out: &Arc<Output>) -> Duration {
    let now = Instant::now();
    let firmware = Arc::clone(&live.firmware);
    let (Some(watch), Some(link)) = (live.watch.as_mut(), live.link.as_mut()) else {
        return IDLE_TICK;
    };
    if now >= watch.next_sample {
        let values = link
            .session
            .read_expressions(firmware.program(), &watch.expressions);
        watch.seq += 1;
        out.event(
            "observe.data",
            json!({
                "session": watch.id,
                "seq": watch.seq,
                "t": u64::try_from(watch.started.elapsed().as_millis()).unwrap_or(u64::MAX),
                "values": values.iter().map(nodu_probe::ExpressionValue::to_json).collect::<Vec<_>>(),
            }),
        );
        watch.next_sample = now + watch.interval;
    }
    if !watch.frames.is_empty() && now >= watch.next_frame {
        for frame in &mut watch.frames {
            let event = match link.session.read_framebuffer(
                firmware.program(),
                &frame.symbol,
                &frame.spec,
            ) {
                Ok(captured) if frame.last.as_deref() == Some(captured.sha256.as_str()) => None,
                Ok(captured) => {
                    frame.last = Some(captured.sha256.clone());
                    let mut value = captured.to_json();
                    value["session"] = json!(watch.id);
                    value["name"] = json!(frame.name);
                    Some(value)
                }
                Err(error) => {
                    let key = format!("error:{}", error.code);
                    (frame.last.as_deref() != Some(key.as_str())).then(|| {
                        frame.last = Some(key);
                        json!({"session": watch.id, "name": frame.name, "width": frame.spec.width, "height": frame.spec.height, "format": frame.spec.format.as_str(),
                            "png": "", "sha256": "", "error": {"code": error.code, "message": error.message}})
                    })
                }
            };
            if let Some(event) = event {
                out.event("observe.frame", event);
            }
        }
        watch.next_frame = now + watch.frame_interval;
    }
    let next = if watch.frames.is_empty() {
        watch.next_sample
    } else {
        watch.next_sample.min(watch.next_frame)
    };
    next.saturating_duration_since(Instant::now())
        .clamp(Duration::from_millis(5), IDLE_TICK)
}

fn poll(live: &Arc<Mutex<Option<Live>>>, out: &Arc<Output>, link_id: &str) {
    loop {
        let reconnect_plan = {
            let mut guard = lock(live);
            let Some(current) = guard.as_mut().filter(|l| l.link_id == link_id) else {
                return;
            };
            if current.suspended.is_some() {
                drop(guard);
                thread::sleep(Duration::from_millis(100));
                continue;
            }
            let broken = current
                .rtt
                .as_ref()
                .is_some_and(|r| r.broken.load(Ordering::Relaxed))
                || current
                    .link
                    .as_mut()
                    .is_none_or(|l| l.session.broken().is_some());
            if broken {
                let reader = current.rtt.as_mut().and_then(Rtt::stop);
                let old_link = current.link.take();
                Some((current.begin_reconnect(), reader, old_link))
            } else {
                None
            }
        };

        if let Some((spec, reader, old_link)) = reconnect_plan {
            let active_guard = ReconnectGuard(&spec.sync);
            if let Some(handle) = reader {
                let _ = handle.join();
            }
            if let Some(link) = old_link {
                link.close();
            }
            match establish_link(&spec) {
                Ok(established) => {
                    let mut discard = None;
                    let mut closed_live = None;
                    {
                        let mut guard = lock(live);
                        match guard.as_mut().filter(|l| l.link_id == link_id) {
                            None => discard = Some(established.link),
                            Some(current) if current.suspended.is_some() => {
                                discard = Some(established.link);
                            }
                            Some(current) if current.watch.is_none() && current.rtt.is_none() => {
                                discard = Some(established.link);
                                closed_live = guard.take();
                            }
                            Some(current) => {
                                apply_established(current, established, spec.need_verify, out);
                            }
                        }
                    }
                    if let Some(link) = discard {
                        link.close();
                    }
                    drop(active_guard);
                    if let Some(taken) = closed_live {
                        finish(taken, out, "已关闭", None);
                        return;
                    }
                }
                Err(error) => {
                    let mut closed_live = None;
                    let mut should_exit = false;
                    {
                        let mut guard = lock(live);
                        match guard.as_mut().filter(|l| l.link_id == link_id) {
                            None => should_exit = true,
                            Some(current) if current.suspended.is_some() => {}
                            Some(_) => {
                                closed_live = guard.take();
                                should_exit = true;
                            }
                        }
                    }
                    drop(active_guard);
                    if let Some(taken) = closed_live {
                        finish(
                            taken,
                            out,
                            &format!("与开发板的连接中断，重新连接失败：{}", error.message),
                            Some(error.code),
                        );
                    }
                    if should_exit {
                        return;
                    }
                }
            }
        }

        let wait = {
            let mut guard = lock(live);
            let Some(current) = guard.as_mut().filter(|l| l.link_id == link_id) else {
                return;
            };
            if current.suspended.is_some() {
                Duration::from_millis(100)
            } else {
                sample_tick(current, out)
            }
        };
        thread::sleep(wait);
    }
}

impl Observer {
    pub fn new(out: Arc<Output>, backend: Arc<dyn Backend>) -> Self {
        Self {
            out,
            backend,
            live: Arc::new(Mutex::new(None)),
            firmware: Mutex::new(None),
        }
    }

    /// Production observer: OpenOCD from the toolkit.
    pub fn openocd(out: Arc<Output>) -> Self {
        let backend = Arc::new(OpenOcdBackend {
            out: Arc::clone(&out),
        });
        Self::new(out, backend)
    }

    /// ELF of the current build, parsed once per bundle.
    fn firmware(&self, project: &Project, toolkit: &Toolkit) -> Outcome<(String, Arc<Firmware>)> {
        let (bundle, elf) = self.backend.artifact(project, toolkit)?;
        if let Some((cached, firmware)) = lock(&self.firmware).as_ref()
            && *cached == bundle
        {
            return Ok((bundle, Arc::clone(firmware)));
        }
        let firmware = Arc::new(Firmware::load(&elf).map_err(probe_failure)?);
        *lock(&self.firmware) = Some((bundle.clone(), Arc::clone(&firmware)));
        Ok((bundle, firmware))
    }

    fn target(project: &Project, args: &Value) -> Target {
        Target {
            chip: project.chip.clone(),
            board: project.board.clone(),
            probe: arg_opt_str(args, "probe").unwrap_or_default().to_string(),
        }
    }

    fn busy_elsewhere(live: &Live, project: &Project, args: &Value) -> Outcome<()> {
        if live.project.root != project.root {
            return Err(Failure::new(
                "observeBusy",
                format!(
                    "工程 {} 正在实时观测或使用 RTT，先关闭它。",
                    live.project.name()
                ),
            ));
        }
        if let Some(probe) =
            arg_opt_str(args, "probe").filter(|p| *p != live.probe() && *p != live.target.probe)
        {
            return Err(Failure::new(
                "observeBusy",
                format!(
                    "实时观测正在使用下载器 {}，不能同时使用 {probe}。",
                    live.probe()
                ),
            ));
        }
        Ok(())
    }

    /// Run `f` on the live link of this project, or on a temporary link.
    fn with_session<T>(
        &self,
        ctx: &Ctx<'_>,
        args: &Value,
        f: impl FnOnce(&mut Session, Option<&mut VerifiedCache>) -> Outcome<T>,
    ) -> Outcome<T> {
        ctx.project.chip.require_openocd_target()?;
        {
            let mut guard = lock(&self.live);
            if let Some(live) = guard.as_mut() {
                Self::busy_elsewhere(live, ctx.project, args)?;
                if live.suspended.is_some() {
                    return Err(Failure::new(
                        "deviceBusy",
                        "下载器正被下载或识别占用，结束后再试。",
                    ));
                }
                let link = live.link.as_mut().ok_or_else(|| {
                    Failure::new("disconnected", "与开发板的连接正在恢复，稍后再试。")
                })?;
                return f(&mut link.session, Some(&mut live.verified_cache));
            }
        }
        let mut link = self
            .backend
            .connector(ctx.toolkit)
            .connect(&Self::target(ctx.project, args), ctx.cancel)?;
        let result = f(&mut link.session, None);
        link.close();
        result
    }

    /// Lists debug symbols from the current build ELF of `project`, filtered by `args`.
    ///
    /// # Errors
    ///
    /// Returns an error if `project` has no current build (`noBuild` or `staleBuild`), loading the
    /// ELF fails, or the ELF contains no debug info (`noSymbol`).
    pub fn list_symbols(
        &self,
        project: &Project,
        toolkit: &Toolkit,
        args: &Value,
    ) -> Outcome<Value> {
        let (bundle, firmware) = self.firmware(project, toolkit)?;
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(200)
            .clamp(1, 5000) as usize;
        let query = arg_opt_str(args, "query").filter(|q| q.len() <= MAX_EXPRESSION_LEN);
        if !firmware.has_debug_info() {
            return Err(Failure::new(
                "noSymbol",
                "程序没有调试信息，无法按变量观测。用 debug 或 size-debug 档位编译。",
            ));
        }
        let symbols: Vec<Value> = firmware
            .search_symbols(query, limit)
            .iter()
            .map(nodu_probe::SymbolInfo::to_json)
            .collect();
        Ok(json!({"bundle": bundle, "symbols": symbols}))
    }

    /// Reads a raw memory range from the target without halting the CPU.
    ///
    /// # Errors
    ///
    /// Returns an error if `address` or `length` in `args` is invalid (`badRequest`), the range
    /// exceeds 32-bit address space or allowed regions (`notInRam`), the observer or probe is
    /// busy, or reading target memory fails.
    pub fn read_memory(&self, ctx: &Ctx<'_>, args: &Value) -> Outcome<Value> {
        let address = parse_address(args.get("address"))?;
        let length = args
            .get("length")
            .and_then(Value::as_u64)
            .filter(|l| (1..=MAX_READ).contains(l))
            .ok_or_else(|| Failure::new("badRequest", format!("length 应为 1–{MAX_READ}。")))?;
        if address + length > 1 << 32 {
            return Err(Failure::new("notInRam", "读取范围超出 32 位地址。"));
        }
        let addr32 = u32::try_from(address)
            .map_err(|_| Failure::new("notInRam", "读取范围超出 32 位地址。"))?;
        let len32 = u32::try_from(length)
            .map_err(|_| Failure::new("badRequest", format!("length 应为 1–{MAX_READ}。")))?;
        let data = self.with_session(ctx, args, |session, _| {
            session.read_memory(addr32, len32).map_err(probe_failure)
        })?;
        Ok(json!({"address": address, "data": B64.encode(data), "halted": false}))
    }

    /// Evaluates one or more C expressions against the target and current build ELF.
    ///
    /// # Errors
    ///
    /// Returns an error if `expressions` in `args` is empty or invalid, `ctx.project` has no
    /// valid build, the observer or probe is busy, or connecting to the target fails.
    pub fn read_symbols(&self, ctx: &Ctx<'_>, args: &Value) -> Outcome<Value> {
        let list = expressions(args.get("expressions"), &Value::Null)?;
        if list.is_empty() {
            return Err(Failure::new("badRequest", "至少给出一个表达式。"));
        }
        let (bundle, firmware) = self.firmware(ctx.project, ctx.toolkit)?;
        let check = args.get("verify").and_then(Value::as_bool) != Some(false);
        let chip = ctx.project.chip.clone();
        let (verified, values) = self.with_session(ctx, args, |session, cache| {
            let verified = if check {
                verify(session, &chip, &firmware, &bundle, cache).map_err(probe_failure)?
            } else {
                None
            };
            Ok((
                verified,
                session.read_expressions(firmware.program(), &list),
            ))
        })?;
        let mut result = json!({"bundle": bundle, "verified": verified, "values": values.iter().map(nodu_probe::ExpressionValue::to_json).collect::<Vec<_>>()});
        if verified == Some(false) {
            result["warning"] = json!(MISMATCH_WARNING);
        }
        Ok(result)
    }

    /// Writes a scalar `value` to a target symbol `expression` after verifying Flash matches the ELF.
    ///
    /// # Errors
    ///
    /// Returns an error if `expression` or `value` in `args` is missing or invalid, `ctx.project`
    /// has no valid build, target Flash cannot be verified or mismatches the ELF (`elfMismatch`
    /// or `readFailed`), or writing target memory fails.
    pub fn write_symbol(&self, ctx: &Ctx<'_>, args: &Value) -> Outcome<Value> {
        let expression =
            expressions(Some(&json!([arg_str(args, "expression")?])), &Value::Null)?.remove(0);
        let value = args
            .get("value")
            .cloned()
            .filter(|v| !v.is_null())
            .ok_or_else(|| Failure::new("badValue", "缺少要写入的值。"))?;
        let (bundle, firmware) = self.firmware(ctx.project, ctx.toolkit)?;
        let chip = ctx.project.chip.clone();
        let outcome = self.with_session(ctx, args, |session, cache| {
            match verify_check(session, &chip, &firmware, &bundle, cache).map_err(probe_failure)? {
                VerifyCheck::Matched => session.write_scalar(firmware.program(), &expression, &value).map_err(probe_failure),
                VerifyCheck::Mismatch => Err(Failure::new(
                    "elfMismatch",
                    "开发板上的程序与当前编译结果不一致，按当前符号表写入可能改错内存，已拒绝。重新下载后再写入。",
                )),
                VerifyCheck::Unverified(Some(error)) => Err(Failure::new(
                    "readFailed",
                    format!("无法核对板内固件与当前构建是否一致，已拒绝写入内存（{}）。", error.message),
                )),
                VerifyCheck::Unverified(None) => Err(Failure::new(
                    "elfMismatch",
                    "无法核对板内固件与当前构建是否一致，已拒绝写入内存。",
                )),
            }
        })?;
        Ok(
            json!({"expression": outcome.expression, "address": outcome.address, "previous": outcome.previous, "written": outcome.written}),
        )
    }

    /// Captures a single framebuffer snapshot from target RAM using a configured name or inline spec.
    ///
    /// # Errors
    ///
    /// Returns an error if the framebuffer specification in `args` is invalid (`badFramebuffer`),
    /// `ctx.project` has no valid build, the observer or probe is busy, or reading the framebuffer
    /// fails.
    pub fn read_framebuffer(&self, ctx: &Ctx<'_>, args: &Value) -> Outcome<Value> {
        let source = match arg_opt_str(args, "name") {
            Some(name) if args.get("symbol").is_none() => {
                frames(ctx.project, Some(&json!([name])))?.remove(0)
            }
            _ => {
                let (name, symbol, spec) = frame_spec(args, "显存")?;
                FrameSource {
                    name,
                    symbol,
                    spec,
                    last: None,
                }
            }
        };
        let (_, firmware) = self.firmware(ctx.project, ctx.toolkit)?;
        let frame = self.with_session(ctx, args, |session, _| {
            session
                .read_framebuffer(firmware.program(), &source.symbol, &source.spec)
                .map_err(probe_failure)
        })?;
        let mut value = frame.to_json();
        value["name"] = json!(source.name);
        Ok(value)
    }

    fn watch(project: &Project, args: &Value, id: String) -> Outcome<Watch> {
        let fallback = project
            .manifest
            .pointer("/debug/watch")
            .cloned()
            .unwrap_or(Value::Null);
        let now = Instant::now();
        Ok(Watch {
            id,
            expressions: expressions(args.get("expressions"), &fallback)?,
            frames: frames(project, args.get("framebuffers"))?,
            interval: interval(args, "intervalMs", DEFAULT_INTERVAL, 100)?,
            frame_interval: interval(args, "frameIntervalMs", DEFAULT_FRAME_INTERVAL, 200)?,
            next_sample: now,
            next_frame: now,
            seq: 0,
            started: now,
        })
    }

    /// A new live link for this project (no watch, no RTT yet).
    fn open_live(&self, ctx: &Ctx<'_>, args: &Value, verify_flash: bool) -> Outcome<Live> {
        ctx.project.chip.require_openocd_target()?;
        let (bundle, firmware) = self.firmware(ctx.project, ctx.toolkit)?;
        let target = Self::target(ctx.project, args);
        let mut link = self
            .backend
            .connector(ctx.toolkit)
            .connect(&target, ctx.cancel)?;
        let mut verified_cache = VerifiedCache::new();
        let verified = if verify_flash {
            match verify(
                &mut link.session,
                &target.chip,
                &firmware,
                &bundle,
                Some(&mut verified_cache),
            ) {
                Ok(verified) => verified,
                Err(error) => {
                    link.close();
                    return Err(probe_failure(error));
                }
            }
        } else {
            None
        };
        Ok(Live {
            link_id: new_id("link"),
            project: ctx.project.clone(),
            toolkit: ctx.toolkit.clone(),
            backend: Arc::clone(&self.backend),
            target,
            bundle,
            firmware,
            link: Some(link),
            suspended: None,
            verify: verify_flash,
            verified,
            verified_cache,
            reconnect: Arc::new(ReconnectSync::default()),
            watch: None,
            rtt: None,
        })
    }

    fn spawn_poller(&self, link_id: String) {
        let (live, out) = (Arc::clone(&self.live), Arc::clone(&self.out));
        thread::spawn(move || poll(&live, &out, &link_id));
    }

    /// Install a new live link, or report why another one stays.
    fn install(&self, live: Live) -> Outcome<()> {
        let mut guard = lock(&self.live);
        if let Some(existing) = guard.as_ref() {
            let failure = Failure::new(
                "observeBusy",
                format!(
                    "工程 {} 正在实时观测或使用 RTT，先关闭它。",
                    existing.project.name()
                ),
            );
            drop(guard);
            finish(live, &self.out, "已有观测会话", None);
            return Err(failure);
        }
        let link_id = live.link_id.clone();
        *guard = Some(live);
        drop(guard);
        self.spawn_poller(link_id);
        Ok(())
    }

    /// Opens or attaches to a live non-halting watch session (and optional RTT channel).
    ///
    /// # Errors
    ///
    /// Returns an error if another project or probe is already being observed (`observeBusy`),
    /// watch parameters in `args` are invalid, `ctx.project` has no valid build, or connecting to
    /// the probe fails.
    pub fn open(&self, ctx: &Ctx<'_>, args: &Value) -> Outcome<Value> {
        let check = args.get("verify").and_then(Value::as_bool) != Some(false);
        let wants_rtt = matches!(args.get("rtt"), Some(Value::Bool(true) | Value::Object(_)));
        {
            let mut guard = lock(&self.live);
            if let Some(live) = guard.as_mut() {
                Self::busy_elsewhere(live, ctx.project, args)?;
                // `attach` joins a running watch without changing what it samples.
                if args.get("attach").and_then(Value::as_bool) == Some(true) && live.watch.is_some()
                {
                    let mut snapshot = watch_snapshot(live);
                    if live.verified == Some(false) {
                        snapshot["warning"] = json!(MISMATCH_WARNING);
                    }
                    return Ok(snapshot);
                }
                let id = live
                    .watch
                    .as_ref()
                    .map_or_else(|| new_id("o"), |w| w.id.clone());
                let watch = Self::watch(ctx.project, args, id)?;
                if live.verified.is_none()
                    && check
                    && let Some(link) = live.link.as_mut()
                {
                    live.verified = verify(
                        &mut link.session,
                        &live.target.chip,
                        &live.firmware,
                        &live.bundle,
                        Some(&mut live.verified_cache),
                    )
                    .map_err(probe_failure)?;
                }
                live.verify |= check;
                live.watch = Some(watch);
                let mut snapshot = watch_snapshot(live);
                if live.verified == Some(false) {
                    snapshot["warning"] = json!(MISMATCH_WARNING);
                }
                drop(guard);
                if wants_rtt {
                    let _ = self.rtt_open(ctx, args);
                    let guard = lock(&self.live);
                    let Some(live) = guard.as_ref().filter(|l| l.watch.is_some()) else {
                        return Err(Failure::new(
                            "disconnected",
                            "观测连接在打开期间中断，请重新打开。",
                        ));
                    };
                    let mut updated = watch_snapshot(live);
                    if live.verified == Some(false) {
                        updated["warning"] = json!(MISMATCH_WARNING);
                    }
                    return Ok(updated);
                }
                return Ok(snapshot);
            }
        }
        let mut live = self.open_live(ctx, args, check)?;
        live.watch = Some(Self::watch(ctx.project, args, new_id("o"))?);
        if wants_rtt {
            live.rtt = Some(Rtt {
                id: new_id("r"),
                channel: rtt_channel(args)?,
                writer: None,
                reader: None,
                broken: Arc::new(AtomicBool::new(false)),
                channels: Value::Null,
            });
            if let Err(error) = start_rtt(&mut live, &self.out)
                && let Some(rtt) = live.rtt.take()
            {
                rtt_state(&self.out, &rtt, "closed", Some(&error.message));
            }
        }
        let mut snapshot = watch_snapshot(&live);
        if live.verified == Some(false) {
            snapshot["warning"] = json!(MISMATCH_WARNING);
        }
        self.install(live)?;
        Ok(snapshot)
    }

    /// Updates watched expressions, framebuffers, or sampling intervals of an active watch session.
    ///
    /// # Errors
    ///
    /// Returns an error if `session` in `args` is missing or does not match an active watch
    /// session (`noSession`), or if any updated expression, framebuffer, or interval is invalid.
    pub fn update(&self, project: Option<&Project>, args: &Value) -> Outcome<Value> {
        let session = arg_str(args, "session")?;
        let mut guard = lock(&self.live);
        let live = guard
            .as_mut()
            .filter(|l| l.watch.as_ref().is_some_and(|w| w.id == session))
            .ok_or_else(|| Failure::new("noSession", "观测会话已结束，请重新打开。"))?;
        let project = project.unwrap_or(&live.project).clone();
        let Some(watch) = live.watch.as_mut() else {
            return Err(Failure::new("noSession", "观测会话已结束，请重新打开。"));
        };
        if args.get("expressions").is_some() {
            watch.expressions = expressions(args.get("expressions"), &Value::Null)?;
        }
        if args.get("framebuffers").is_some() {
            watch.frames = frames(&project, args.get("framebuffers"))?;
        }
        if args.get("intervalMs").is_some() {
            watch.interval = interval(args, "intervalMs", DEFAULT_INTERVAL, 100)?;
        }
        if args.get("frameIntervalMs").is_some() {
            watch.frame_interval = interval(args, "frameIntervalMs", DEFAULT_FRAME_INTERVAL, 200)?;
        }
        watch.next_sample = Instant::now();
        watch.next_frame = Instant::now();
        Ok(watch_snapshot(live))
    }

    /// Closes the watch session; the link stays open while RTT uses it.
    ///
    /// # Errors
    ///
    /// Returns an error if `session` is missing or not a string in `args` (`badRequest`).
    pub fn close(&self, args: &Value) -> Outcome<Value> {
        let session = arg_str(args, "session")?.to_string();
        let mut guard = lock(&self.live);
        let Some(live) = guard
            .as_mut()
            .filter(|l| l.watch.as_ref().is_some_and(|w| w.id == session))
        else {
            return Ok(json!({"session": session, "state": "closed"}));
        };
        let Some(watch) = live.watch.take() else {
            return Ok(json!({"session": session, "state": "closed"}));
        };
        observe_state(&self.out, &watch, "closed", Some("已关闭"), None);
        if live.rtt.is_none() {
            let taken = guard.take();
            drop(guard);
            if let Some(taken) = taken {
                finish(taken, &self.out, "已关闭", None);
            }
        }
        Ok(json!({"session": session, "state": "closed"}))
    }

    pub fn status(&self) -> Value {
        lock(&self.live).as_ref().map_or_else(
            || json!({"session": null, "state": "closed"}),
            watch_snapshot,
        )
    }

    /// Opens an RTT channel on the live observation link, starting a new link if needed.
    ///
    /// # Errors
    ///
    /// Returns an error if the requested channel in `args` is outside `0..=15` (`badRequest`),
    /// another project or probe holds observation (`observeBusy`), `ctx.project` has no valid
    /// build, or the RTT control block cannot be opened (`rttNotFound`).
    pub fn rtt_open(&self, ctx: &Ctx<'_>, args: &Value) -> Outcome<Value> {
        let channel = rtt_channel(args)?;
        {
            let mut guard = lock(&self.live);
            if let Some(live) = guard.as_mut() {
                Self::busy_elsewhere(live, ctx.project, args)?;
                if live
                    .rtt
                    .as_ref()
                    .is_some_and(|r| r.channel == channel && r.writer.is_some())
                {
                    return Ok(rtt_snapshot(Some(live)));
                }
                let reader = live.rtt.as_mut().and_then(Rtt::stop);
                if let Some(old) = live.rtt.take() {
                    rtt_state(&self.out, &old, "closed", Some("已切换 RTT 通道"));
                }
                if let Some(handle) = reader {
                    let _ = handle.join();
                }
                live.rtt = Some(Rtt {
                    id: new_id("r"),
                    channel,
                    writer: None,
                    reader: None,
                    broken: Arc::new(AtomicBool::new(false)),
                    channels: Value::Null,
                });
                if let Err(error) = start_rtt(live, &self.out) {
                    live.rtt = None;
                    if live.watch.is_none() {
                        let taken = guard.take();
                        drop(guard);
                        if let Some(taken) = taken {
                            finish(taken, &self.out, &error.message, Some(error.code));
                        }
                    }
                    return Err(error);
                }
                return Ok(rtt_snapshot(Some(live)));
            }
        }
        let mut live = self.open_live(ctx, args, false)?;
        live.rtt = Some(Rtt {
            id: new_id("r"),
            channel,
            writer: None,
            reader: None,
            broken: Arc::new(AtomicBool::new(false)),
            channels: Value::Null,
        });
        if let Err(error) = start_rtt(&mut live, &self.out) {
            live.rtt = None;
            finish(live, &self.out, &error.message, Some(error.code));
            return Err(error);
        }
        let snapshot = rtt_snapshot(Some(&live));
        self.install(live)?;
        Ok(snapshot)
    }

    /// Writes `data` to the down-channel of the currently open RTT session.
    ///
    /// # Errors
    ///
    /// Returns an error if RTT is not open (`notOpen`), `session` in `args` does not match the
    /// active RTT session (`sessionChanged`), RTT is suspended (`deviceBusy`) or reconnecting
    /// (`disconnected`), or the probe write fails.
    pub fn rtt_write(&self, data: &[u8], args: &Value) -> Outcome<Value> {
        let mut guard = lock(&self.live);
        let live = guard
            .as_mut()
            .filter(|l| l.rtt.is_some())
            .ok_or_else(|| Failure::new("notOpen", "RTT 没有打开。"))?;
        let suspended = live.suspended.is_some();
        let Some(rtt) = live.rtt.as_mut() else {
            return Err(Failure::new("notOpen", "RTT 没有打开。"));
        };
        if arg_opt_str(args, "session").is_some_and(|s| s != rtt.id) {
            return Err(Failure::new(
                "sessionChanged",
                "RTT 会话已变化，请重新打开。",
            ));
        }
        if suspended {
            return Err(Failure::new(
                "deviceBusy",
                "下载期间 RTT 暂停，结束后自动恢复。",
            ));
        }
        let writer = rtt
            .writer
            .as_mut()
            .ok_or_else(|| Failure::new("disconnected", "RTT 连接正在恢复，稍后再发送。"))?;
        writer.write_all(data).map_err(probe_failure)?;
        Ok(json!({"session": rtt.id, "sent": data.len(), "data": B64.encode(data)}))
    }

    /// Closes the active RTT session if it matches the optional `session` filter in `args`.
    ///
    /// # Errors
    ///
    /// This method currently does not return an error; it returns `Outcome<Value>` for uniform
    /// command-handler dispatch.
    pub fn rtt_close(&self, args: &Value) -> Outcome<Value> {
        let mut guard = lock(&self.live);
        let Some(live) = guard.as_mut().filter(|l| {
            l.rtt
                .as_ref()
                .is_some_and(|r| arg_opt_str(args, "session").is_none_or(|s| s == r.id))
        }) else {
            return Ok(rtt_snapshot(None));
        };
        let reader = live.rtt.as_mut().and_then(Rtt::stop);
        let Some(rtt) = live.rtt.take() else {
            return Ok(rtt_snapshot(None));
        };
        if let Some(link) = live.link.as_mut() {
            link.session.rtt_close();
        }
        rtt_state(&self.out, &rtt, "closed", None);
        let taken = if live.watch.is_none() {
            guard.take()
        } else {
            None
        };
        drop(guard);
        if let Some(handle) = reader {
            let _ = handle.join();
        }
        if let Some(taken) = taken {
            finish(taken, &self.out, "已关闭", None);
        }
        Ok(rtt_snapshot(None))
    }

    pub fn rtt_status(&self) -> Value {
        rtt_snapshot(lock(&self.live).as_ref())
    }

    /// Before a device-queue job: release the probe. Returns whether a link was suspended.
    pub fn suspend(&self, reason: &str) -> bool {
        let mut guard = lock(&self.live);
        let Some(live) = guard.as_mut().filter(|l| l.suspended.is_none()) else {
            return false;
        };
        live.suspended = Some(reason.to_string());
        live.verified_cache.clear();
        live.verified = None;
        live.reconnect.cancel.store(true, Ordering::Relaxed);
        let sync = Arc::clone(&live.reconnect);
        let link = live.link.take();
        let reader = live.rtt.as_mut().and_then(Rtt::stop);
        if let Some(watch) = &live.watch {
            observe_state(&self.out, watch, "suspended", Some(reason), None);
        }
        if let Some(rtt) = &live.rtt {
            rtt_state(&self.out, rtt, "suspended", Some(reason));
        }
        drop(guard);
        if let Some(handle) = reader {
            let _ = handle.join();
        }
        if let Some(link) = link {
            link.close();
        }
        sync.wait_idle();
        true
    }

    /// After the device job: reconnect, or close with the reason.
    pub fn resume(&self) {
        let spec = {
            let mut guard = lock(&self.live);
            let Some(live) = guard.as_mut().filter(|l| l.suspended.is_some()) else {
                return;
            };
            live.begin_reconnect()
        };
        let active_guard = ReconnectGuard(&spec.sync);
        match establish_link(&spec) {
            Ok(established) => {
                let mut discard = None;
                let mut closed_live = None;
                {
                    let mut guard = lock(&self.live);
                    match guard
                        .as_mut()
                        .filter(|l| l.link_id == spec.link_id && l.suspended.is_some())
                    {
                        None => discard = Some(established.link),
                        Some(live) if live.watch.is_none() && live.rtt.is_none() => {
                            discard = Some(established.link);
                            closed_live = guard.take();
                        }
                        Some(live) => {
                            apply_established(live, established, spec.need_verify, &self.out);
                            live.suspended = None;
                            if let Some(watch) = &mut live.watch {
                                watch.next_sample = Instant::now();
                                watch.next_frame = Instant::now();
                                let reason =
                                    (live.verified == Some(false)).then_some(MISMATCH_WARNING);
                                observe_state(&self.out, watch, "running", reason, None);
                            }
                        }
                    }
                }
                if let Some(link) = discard {
                    link.close();
                }
                drop(active_guard);
                if let Some(taken) = closed_live {
                    finish(taken, &self.out, "已关闭", None);
                }
            }
            Err(error) => {
                let taken = {
                    let mut guard = lock(&self.live);
                    if guard.as_ref().is_some_and(|l| l.link_id == spec.link_id) {
                        guard.take()
                    } else {
                        None
                    }
                };
                drop(active_guard);
                if let Some(taken) = taken {
                    finish(
                        taken,
                        &self.out,
                        &format!("下载结束后无法恢复观测：{}", error.message),
                        Some(error.code),
                    );
                }
            }
        }
    }

    /// Service shutdown: end OpenOCD.
    pub fn shutdown(&self) {
        let taken = lock(&self.live).take();
        if let Some(taken) = taken {
            let sync = Arc::clone(&taken.reconnect);
            finish(taken, &self.out, "服务已退出", None);
            sync.wait_idle();
        }
    }

    /// Project of the live link (for request routing in tests and status).
    pub fn live_project(&self) -> Option<PathBuf> {
        lock(&self.live).as_ref().map(|l| l.project.root.clone())
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use std::io::Write;
    use std::sync::atomic::AtomicUsize;

    use nodu_probe::mock::MockOpenOcd;

    use super::*;

    /// A 52-byte ELF32 ARM header: no sections, no symbols, nothing to verify.
    pub fn minimal_elf() -> Vec<u8> {
        let mut elf = vec![0x7f, b'E', b'L', b'F', 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        for (value, width) in [
            (2u32, 2),
            (40, 2),
            (1, 4),
            (0, 4),
            (0, 4),
            (0, 4),
            (0x0500_0000, 4),
            (52, 2),
            (32, 2),
            (0, 2),
            (40, 2),
            (0, 2),
            (0, 2),
        ] {
            elf.extend_from_slice(&value.to_le_bytes()[..width]);
        }
        elf
    }

    pub type MemoryRegions = Vec<(u32, Vec<u8>)>;

    #[derive(Debug, Default)]
    pub struct FakeConnector {
        pub mocks: Mutex<Vec<Arc<MockOpenOcd>>>,
        pub connects: AtomicUsize,
        pub refuse: AtomicBool,
        /// Block inside `connect` until the request is cancelled or the gate opens.
        pub gate: AtomicBool,
        /// Trigger a panic on the next `connect` call to test worker RAII guards.
        pub panic_once: AtomicBool,
        /// Optional custom initial memory regions and faults for newly created mocks.
        pub custom_regions: Mutex<Option<MemoryRegions>>,
        pub initial_faults: Mutex<Vec<nodu_probe::mock::Fault>>,
    }

    impl FakeConnector {
        pub fn mock(&self, index: usize) -> Arc<MockOpenOcd> {
            Arc::clone(&lock(&self.mocks)[index])
        }
    }

    impl Connector for FakeConnector {
        fn connect(&self, target: &Target, cancel: &AtomicBool) -> Outcome<Link> {
            assert!(
                !self.panic_once.swap(false, Ordering::SeqCst),
                "simulated worker panic"
            );
            while self.gate.load(Ordering::Relaxed) {
                if cancel.load(Ordering::Relaxed) {
                    return Err(Failure::cancelled());
                }
                thread::sleep(Duration::from_millis(5));
            }
            self.connects.fetch_add(1, Ordering::SeqCst);
            if self.refuse.load(Ordering::Relaxed) {
                return Err(Failure::new("noProbe", "没有检测到 ST-LINK。"));
            }
            let regions = lock(&self.custom_regions).clone().unwrap_or_else(|| {
                let mut ram = vec![0u8; 20 * 1024];
                ram[0x100..0x10a].copy_from_slice(b"SEGGER RTT");
                ram[0x110..0x114].copy_from_slice(&1u32.to_le_bytes());
                ram[0x114..0x118].copy_from_slice(&1u32.to_le_bytes());
                ram[0x11c..0x120].copy_from_slice(&0x2000_0200u32.to_le_bytes());
                ram[0x120..0x124].copy_from_slice(&256u32.to_le_bytes());
                ram[0x134..0x138].copy_from_slice(&0x2000_0300u32.to_le_bytes());
                ram[0x138..0x13c].copy_from_slice(&16u32.to_le_bytes());
                ram[0x20] = 0x5a;
                vec![
                    (0x2000_0000, ram),
                    (0x0800_0000, vec![0xff; 64 * 1024]),
                    (0x1fff_f7e8, vec![7; 12]),
                ]
            });
            let faults = lock(&self.initial_faults).clone();
            let mock = Arc::new(
                MockOpenOcd::bind_with_faults(
                    std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
                    regions,
                    faults,
                )
                .map_err(|e| Failure::io("启动假 OpenOCD", &e))?,
            );
            let session = Session::attach(
                mock.address(),
                memory_map(&target.chip),
                Duration::from_secs(2),
            )
            .map_err(probe_failure)?;
            lock(&self.mocks).push(mock);
            Ok(Link {
                session,
                probe: "FAKE0001".into(),
                lock: None,
            })
        }
    }

    #[derive(Debug)]
    pub struct FakeBackend {
        pub connector: Arc<FakeConnector>,
        pub elf: PathBuf,
    }

    impl Backend for FakeBackend {
        fn connector(&self, _: &Toolkit) -> Arc<dyn Connector> {
            Arc::clone(&self.connector) as Arc<dyn Connector>
        }
        fn artifact(&self, _: &Project, _: &Toolkit) -> Outcome<(String, PathBuf)> {
            Ok(("b".repeat(64), self.elf.clone()))
        }
    }

    pub fn backend(dir: &std::path::Path) -> Arc<FakeBackend> {
        let elf = dir.join("firmware.elf");
        std::fs::write(&elf, minimal_elf()).unwrap();
        Arc::new(FakeBackend {
            connector: Arc::new(FakeConnector::default()),
            elf,
        })
    }

    /// Event and reply lines written by the service.
    #[derive(Debug, Clone, Default)]
    pub struct Sink(pub Arc<Mutex<Vec<u8>>>);

    impl Write for Sink {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            lock(&self.0).extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Sink {
        pub fn lines(&self) -> Vec<Value> {
            String::from_utf8_lossy(&lock(&self.0))
                .lines()
                .filter_map(|l| serde_json::from_str(l).ok())
                .collect()
        }
        pub fn events(&self, name: &str) -> Vec<Value> {
            self.lines()
                .into_iter()
                .filter(|l| l["event"] == name)
                .map(|l| l["data"].clone())
                .collect()
        }
        pub fn wait(&self, what: &str, test: impl Fn(&[Value]) -> bool) -> Vec<Value> {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let lines = self.lines();
                if test(&lines) {
                    return lines;
                }
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for {what}: {lines:#?}"
                );
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    pub fn catalog() -> crate::catalog::Catalog {
        crate::catalog::Catalog::new(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../scope-extension/resources/stm32"),
        )
    }

    pub fn project(dir: &std::path::Path, name: &str) -> Project {
        let root = dir.join(name);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("nodu.json"), json!({"kind": "stm32-hal", "name": name, "target": {"mcu": "STM32F103C8Tx", "board": "chip-f103c8@1"}}).to_string()).unwrap();
        Project::open(&root, &catalog()).unwrap()
    }

    pub fn toolkit(dir: &std::path::Path) -> Toolkit {
        let root = dir.join("toolkit");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("x"), b"x").unwrap();
        let manifest = json!({"schema": 1, "version": "test", "files": [{"path": "x", "size": 1, "sha256": crate::util::sha256_hex(b"x")}]});
        std::fs::write(root.join("toolkit.json"), manifest.to_string()).unwrap();
        Toolkit { root, manifest }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    struct Fixture {
        _temp: tempfile::TempDir,
        sink: Sink,
        backend: Arc<FakeBackend>,
        observer: Observer,
        a: Project,
        b: Project,
        toolkit: Toolkit,
        cancel: AtomicBool,
    }

    fn fixture() -> Fixture {
        let temp = tempfile::tempdir().unwrap();
        let sink = Sink::default();
        let backend = backend(temp.path());
        let observer = Observer::new(
            Arc::new(Output::new(Box::new(sink.clone()))),
            Arc::clone(&backend) as Arc<dyn Backend>,
        );
        let (a, b, toolkit) = (
            project(temp.path(), "a"),
            project(temp.path(), "b"),
            toolkit(temp.path()),
        );
        Fixture {
            _temp: temp,
            sink,
            backend,
            observer,
            a,
            b,
            toolkit,
            cancel: AtomicBool::new(false),
        }
    }

    impl Fixture {
        fn ctx<'a>(&'a self, project: &'a Project) -> Ctx<'a> {
            Ctx {
                project,
                toolkit: &self.toolkit,
                cancel: &self.cancel,
            }
        }
        fn connects(&self) -> usize {
            self.backend.connector.connects.load(Ordering::SeqCst)
        }
    }

    fn count(lines: &[Value], event: &str, field: &str, value: &str) -> usize {
        lines
            .iter()
            .filter(|l| l["event"] == event && l["data"][field] == value)
            .count()
    }

    #[test]
    fn device_jobs_suspend_the_link_and_resume_reconnects_watch_and_rtt() {
        let f = fixture();
        let opened = f
            .observer
            .open(
                &f.ctx(&f.a),
                &json!({"expressions": [], "intervalMs": 100, "rtt": true}),
            )
            .unwrap();
        let session = opened["session"].as_str().unwrap().to_string();
        assert_eq!(opened["state"], "running");
        assert_eq!(opened["rtt"]["port"], "rtt:0");
        assert_eq!(f.observer.status()["session"], json!(session));
        f.sink.wait("first sample", |l| {
            count(l, "observe.data", "session", &session) >= 1
        });
        f.backend.connector.mock(0).rtt_send(b"before");
        f.sink.wait("rtt data", |l| {
            l.iter()
                .any(|e| e["event"] == "monitor.data" && e["data"]["port"] == "rtt:0")
        });

        assert!(f.observer.suspend("下载中"));
        assert!(!f.observer.suspend("again"), "suspending twice is a no-op");
        assert!(
            f.backend
                .connector
                .mock(0)
                .wait_shutdown(Duration::from_secs(3)),
            "the probe is released before the job"
        );
        let lines = f.sink.lines();
        assert_eq!(count(&lines, "observe.state", "state", "suspended"), 1);
        assert!(lines.iter().any(|e| e["event"] == "monitor.state"
            && e["data"]["state"] == "suspended"
            && e["data"]["port"] == "rtt:0"));
        assert_eq!(
            f.observer.rtt_write(b"x", &json!({})).unwrap_err().code,
            "deviceBusy"
        );
        let samples = f.sink.events("observe.data").len();
        thread::sleep(Duration::from_millis(300));
        assert_eq!(
            f.sink.events("observe.data").len(),
            samples,
            "no sampling while suspended"
        );

        f.observer.resume();
        assert_eq!(f.connects(), 2);
        let lines = f.sink.wait("resumed", |l| {
            count(l, "observe.state", "state", "running") == 1
        });
        assert_eq!(
            lines
                .iter()
                .filter(|e| e["event"] == "monitor.state" && e["data"]["state"] == "open")
                .count(),
            2
        );
        f.sink.wait("sampling again", |l| {
            l.iter().filter(|e| e["event"] == "observe.data").count() > samples
        });
        f.observer
            .rtt_write("中文\n".as_bytes(), &json!({}))
            .unwrap();
        let mock = f.backend.connector.mock(1);
        let deadline = Instant::now() + Duration::from_secs(5);
        while mock.rtt_received() != "中文\n".as_bytes() {
            assert!(
                Instant::now() < deadline,
                "RTT bytes reach the target unchanged"
            );
            thread::sleep(Duration::from_millis(10));
        }
        f.observer.shutdown();
        assert!(mock.wait_shutdown(Duration::from_secs(3)));
        let lines = f.sink.lines();
        assert!(lines.iter().any(|e| e["event"] == "observe.state"
            && e["data"]["state"] == "closed"
            && e["data"]["reason"] == "服务已退出"));
        for command in mock.commands() {
            assert!(
                !["halt", "reset", "program", "flash", "mww"]
                    .iter()
                    .any(|bad| command.starts_with(bad)),
                "{command}"
            );
        }
    }

    #[test]
    fn a_failed_resume_closes_the_session_with_the_reason() {
        let f = fixture();
        let opened = f
            .observer
            .open(
                &f.ctx(&f.a),
                &json!({"expressions": [], "rtt": {"channel": 0}}),
            )
            .unwrap();
        f.observer.suspend("下载中");
        f.backend.connector.refuse.store(true, Ordering::Relaxed);
        f.observer.resume();
        let lines = f.sink.lines();
        let closed = lines
            .iter()
            .find(|e| e["event"] == "observe.state" && e["data"]["state"] == "closed")
            .expect("closed event");
        assert_eq!(closed["data"]["session"], opened["session"]);
        assert_eq!(closed["data"]["code"], "noProbe");
        assert!(
            closed["data"]["reason"]
                .as_str()
                .unwrap()
                .contains("无法恢复观测")
        );
        assert!(lines.iter().any(|e| e["event"] == "monitor.state"
            && e["data"]["state"] == "closed"
            && e["data"]["port"] == "rtt:0"));
        assert_eq!(f.observer.status()["state"], "closed");
        assert_eq!(f.observer.rtt_status()["open"], false);
        assert!(f.observer.live_project().is_none());
    }

    #[test]
    fn one_shots_share_the_live_link_and_other_projects_wait() {
        let f = fixture();
        let opened = f
            .observer
            .open(&f.ctx(&f.a), &json!({"expressions": []}))
            .unwrap();
        let read = f
            .observer
            .read_memory(&f.ctx(&f.a), &json!({"address": "0x20000020", "length": 4}))
            .unwrap();
        assert_eq!(read["data"], B64.encode([0x5a, 0, 0, 0]));
        assert_eq!(read["halted"], false);
        assert_eq!(f.connects(), 1, "the one-shot used the live link");
        assert_eq!(
            f.observer
                .read_memory(
                    &f.ctx(&f.b),
                    &json!({"address": 0x2000_0000_u32, "length": 4})
                )
                .unwrap_err()
                .code,
            "observeBusy"
        );
        assert_eq!(
            f.observer.open(&f.ctx(&f.b), &json!({})).unwrap_err().code,
            "observeBusy"
        );
        assert_eq!(
            f.observer
                .read_memory(
                    &f.ctx(&f.a),
                    &json!({"address": 0x4001_3804_u32, "length": 4})
                )
                .unwrap_err()
                .code,
            "notInRam",
            "peripherals stay unreadable"
        );
        assert_eq!(
            f.observer
                .read_memory(
                    &f.ctx(&f.a),
                    &json!({"address": 0x2000_0000_u32, "length": 4097})
                )
                .unwrap_err()
                .code,
            "badRequest"
        );
        f.observer
            .close(&json!({"session": opened["session"]}))
            .unwrap();
        assert!(
            f.backend
                .connector
                .mock(0)
                .wait_shutdown(Duration::from_secs(3))
        );
        f.observer
            .read_memory(
                &f.ctx(&f.b),
                &json!({"address": 0x2000_0000_u32, "length": 16}),
            )
            .unwrap();
        assert_eq!(
            f.connects(),
            2,
            "without a live link a temporary one is opened"
        );
        assert!(
            f.backend
                .connector
                .mock(1)
                .wait_shutdown(Duration::from_secs(3)),
            "and closed afterwards"
        );
    }

    #[test]
    fn a_broken_link_is_rebuilt_by_the_session() {
        let f = fixture();
        f.observer
            .open(&f.ctx(&f.a), &json!({"expressions": []}))
            .unwrap();
        f.backend
            .connector
            .mock(0)
            .add_fault(nodu_probe::mock::Fault::Drop {
                prefix: "read_memory".into(),
            });
        assert_eq!(
            f.observer
                .read_memory(
                    &f.ctx(&f.a),
                    &json!({"address": 0x2000_0000_u32, "length": 4})
                )
                .unwrap_err()
                .code,
            "disconnected"
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while f.connects() < 2 {
            assert!(Instant::now() < deadline, "the poller reconnects");
            thread::sleep(Duration::from_millis(10));
        }
        thread::sleep(Duration::from_millis(50));
        f.observer
            .read_memory(
                &f.ctx(&f.a),
                &json!({"address": 0x2000_0000_u32, "length": 4}),
            )
            .unwrap();
        assert_eq!(f.observer.status()["state"], "running");
    }

    #[test]
    fn connecting_stops_when_the_request_is_cancelled() {
        let f = fixture();
        f.backend.connector.gate.store(true, Ordering::Relaxed);
        let started = Instant::now();
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(100));
                f.cancel.store(true, Ordering::Relaxed);
            });
            assert_eq!(
                f.observer
                    .read_memory(
                        &f.ctx(&f.a),
                        &json!({"address": 0x2000_0000_u32, "length": 4})
                    )
                    .unwrap_err()
                    .code,
                "cancelled"
            );
        });
        assert!(started.elapsed() < Duration::from_secs(3));
        assert_eq!(f.connects(), 0);
    }

    #[test]
    fn closing_rtt_keeps_the_watch_and_closing_both_ends_openocd() {
        let f = fixture();
        let opened = f
            .observer
            .open(&f.ctx(&f.a), &json!({"expressions": []}))
            .unwrap();
        let rtt = f
            .observer
            .rtt_open(&f.ctx(&f.a), &json!({"channel": 0}))
            .unwrap();
        assert_eq!(
            (rtt["open"].clone(), rtt["port"].clone()),
            (json!(true), json!("rtt:0"))
        );
        assert_eq!(f.connects(), 1, "RTT shares the watch session's OpenOCD");
        assert_eq!(
            f.observer
                .rtt_open(&f.ctx(&f.a), &json!({"channel": 3}))
                .unwrap_err()
                .code,
            "rttNotFound"
        );
        assert_eq!(
            f.observer.status()["state"],
            "running",
            "a failed RTT channel leaves the watch running"
        );
        f.observer.rtt_open(&f.ctx(&f.a), &json!({})).unwrap();
        f.observer.rtt_close(&json!({})).unwrap();
        assert!(!f.backend.connector.mock(0).is_shutdown());
        f.observer
            .close(&json!({"session": opened["session"]}))
            .unwrap();
        assert!(
            f.backend
                .connector
                .mock(0)
                .wait_shutdown(Duration::from_secs(3))
        );
        assert_eq!(
            f.observer
                .update(None, &json!({"session": opened["session"]}))
                .unwrap_err()
                .code,
            "noSession"
        );
    }

    #[test]
    fn a_device_job_clears_the_verification_cache() {
        let f = fixture();
        f.observer
            .open(&f.ctx(&f.a), &json!({"expressions": []}))
            .unwrap();
        {
            let mut guard = lock(&f.observer.live);
            let live = guard.as_mut().unwrap();
            live.verified_cache
                .insert(("uid".into(), "bundle".into()), true);
            live.verified = Some(true);
        }
        assert!(f.observer.suspend("x"));
        {
            let guard = lock(&f.observer.live);
            let live = guard.as_ref().unwrap();
            assert!(
                live.verified_cache.is_empty(),
                "a download may have changed the Flash"
            );
            assert_eq!(live.verified, None);
        }
        f.observer.shutdown();
    }

    fn compiled_fixture_elf() -> Option<Vec<u8>> {
        let exe = if cfg!(windows) {
            "arm-none-eabi-gcc.exe"
        } else {
            "arm-none-eabi-gcc"
        };
        let platform_dir = if cfg!(windows) { "win32-x64" } else { "darwin" };
        let default_tk = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../.tools/stm32")
            .join(platform_dir);
        let root = std::env::var_os("NODU_STM32_TOOLKIT_DEV").map_or(default_tk, PathBuf::from);
        let gcc = root.join("arm-gnu/bin").join(exe);
        if !gcc.is_file() {
            eprintln!("跳过编译夹具 ELF 用例：{} 不存在", gcc.display());
            return None;
        }
        let fixtures =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../nodu-probe/tests/fixtures");
        let dir = tempfile::tempdir().ok()?;
        let out = dir.path().join("probe.elf");
        let status = std::process::Command::new(&gcc)
            .args([
                "-std=gnu11",
                "-g3",
                "-O0",
                "-mcpu=cortex-m3",
                "-mthumb",
                "-nostdlib",
                "-ffreestanding",
                "-fno-common",
            ])
            .arg("-Wl,--no-warn-rwx-segments")
            .arg("-T")
            .arg(fixtures.join("probe.ld"))
            .arg("-o")
            .arg(&out)
            .arg(fixtures.join("probe_main.c"))
            .arg(fixtures.join("probe_aux.c"))
            .status()
            .ok()?;
        status.success().then(|| std::fs::read(&out).ok()).flatten()
    }

    fn elf_regions(firmware: &Firmware) -> Vec<(u32, Vec<u8>)> {
        let mut ram = vec![0u8; 20 * 1024];
        let mut flash = vec![0xffu8; 64 * 1024];
        for section in firmware.sections() {
            if let Some(bytes) = firmware.initial_bytes(section.address, section.size) {
                if section.address >= 0x2000_0000
                    && (section.address - 0x2000_0000) as usize + bytes.len() <= ram.len()
                {
                    let off = (section.address - 0x2000_0000) as usize;
                    ram[off..off + bytes.len()].copy_from_slice(&bytes);
                } else if section.address >= 0x0800_0000
                    && (section.address - 0x0800_0000) as usize + bytes.len() <= flash.len()
                {
                    let off = (section.address - 0x0800_0000) as usize;
                    flash[off..off + bytes.len()].copy_from_slice(&bytes);
                }
            }
        }
        for seg in firmware.segments() {
            if seg.address >= 0x0800_0000
                && (seg.address - 0x0800_0000) as usize + seg.data.len() <= flash.len()
            {
                let off = (seg.address - 0x0800_0000) as usize;
                flash[off..off + seg.data.len()].copy_from_slice(&seg.data);
            }
        }
        vec![
            (0x2000_0000, ram),
            (0x0800_0000, flash),
            (0x1fff_f7e8, vec![7; 12]),
        ]
    }

    #[test]
    fn write_symbol_fails_closed_on_unverified_flash_and_never_caches_empty_uid() {
        let Some(elf_bytes) = compiled_fixture_elf() else {
            return;
        };
        let f = fixture();
        let firmware = Firmware::parse(&elf_bytes).unwrap();
        let regions = elf_regions(&firmware);
        *lock(&f.backend.connector.custom_regions) = Some(regions.clone());

        // Case 1: Flash read fails (e.g. read-out protection) -> `verify` is `None` for reads,
        // and `write_symbol` MUST fail closed (`readFailed`) without issuing `write_memory`.
        std::fs::write(&f.backend.elf, &elf_bytes).unwrap();
        *lock(&f.backend.connector.initial_faults) = vec![nodu_probe::mock::Fault::ReadError {
            start: 0x0800_0000,
            end: 0x0801_0000,
        }];
        let read = f
            .observer
            .read_symbols(&f.ctx(&f.a), &json!({"expressions": ["g_counter"]}))
            .unwrap();
        assert_eq!(read["verified"], Value::Null);
        let err = f
            .observer
            .write_symbol(
                &f.ctx(&f.a),
                &json!({"expression": "g_counter", "value": 99}),
            )
            .unwrap_err();
        assert_eq!(err.code, "readFailed");
        assert!(
            err.message
                .contains("无法核对板内固件与当前构建是否一致，已拒绝写入内存"),
            "{}",
            err.message
        );
        assert!(
            !f.backend
                .connector
                .mock(1)
                .commands()
                .iter()
                .any(|c| c.starts_with("write_memory")),
            "no write_memory when Flash cannot be verified",
        );

        // Case 2: ELF has no loadable Flash segments (`e_phnum = 0`) -> `verify_firmware` returns `Ok(None)`,
        // and `write_symbol` MUST fail closed (`elfMismatch`) without issuing `write_memory`.
        lock(&f.backend.connector.initial_faults).clear();
        let mut stripped_phdrs = elf_bytes.clone();
        stripped_phdrs[44..46].copy_from_slice(&0u16.to_le_bytes());
        std::fs::write(&f.backend.elf, &stripped_phdrs).unwrap();
        *lock(&f.observer.firmware) = None;
        let err_none = f
            .observer
            .write_symbol(
                &f.ctx(&f.a),
                &json!({"expression": "g_counter", "value": 99}),
            )
            .unwrap_err();
        assert_eq!(err_none.code, "elfMismatch");
        assert!(
            err_none
                .message
                .contains("无法核对板内固件与当前构建是否一致，已拒绝写入内存"),
            "{}",
            err_none.message
        );
        assert!(
            !f.backend
                .connector
                .mock(2)
                .commands()
                .iter()
                .any(|c| c.starts_with("write_memory")),
            "no write_memory when ELF has no comparable segments",
        );

        // Case 3: Empty UID (UID read fails) is never stored in `verified_cache`.
        std::fs::write(&f.backend.elf, &elf_bytes).unwrap();
        *lock(&f.observer.firmware) = None;
        *lock(&f.backend.connector.initial_faults) = vec![nodu_probe::mock::Fault::ReadError {
            start: 0x1fff_f7e8,
            end: 0x1fff_f7f4,
        }];
        let opened = f
            .observer
            .open(&f.ctx(&f.a), &json!({"expressions": []}))
            .unwrap();
        assert_eq!(opened["verified"], true);
        assert!(
            lock(&f.observer.live)
                .as_ref()
                .unwrap()
                .verified_cache
                .is_empty(),
            "empty UID must not enter cache"
        );
        let mock = f.backend.connector.mock(3);
        mock.poke(0x0800_0000, &[0x00, 0x00, 0x00, 0x00]);
        let mismatch = f
            .observer
            .write_symbol(
                &f.ctx(&f.a),
                &json!({"expression": "g_counter", "value": 99}),
            )
            .unwrap_err();
        assert_eq!(mismatch.code, "elfMismatch");
        f.observer
            .close(&json!({"session": opened["session"]}))
            .unwrap();
    }

    #[test]
    fn verification_cache_is_scoped_to_one_live_connection_and_detects_external_reflash() {
        let Some(elf_bytes) = compiled_fixture_elf() else {
            return;
        };
        let f = fixture();
        std::fs::write(&f.backend.elf, &elf_bytes).unwrap();
        let firmware = Firmware::parse(&elf_bytes).unwrap();
        let regions = elf_regions(&firmware);
        *lock(&f.backend.connector.custom_regions) = Some(regions.clone());

        // Session 1: Flash matches -> verified once, reused for `write_symbol` while `Live` stays open.
        let opened = f
            .observer
            .open(&f.ctx(&f.a), &json!({"expressions": []}))
            .unwrap();
        assert_eq!(opened["verified"], true);
        let mock0 = f.backend.connector.mock(0);
        let flash_reads_before = mock0
            .commands()
            .iter()
            .filter(|c| c.starts_with("read_memory 0x0800"))
            .count();
        assert!(flash_reads_before >= 1);
        let written = f
            .observer
            .write_symbol(
                &f.ctx(&f.a),
                &json!({"expression": "g_counter", "value": 123}),
            )
            .unwrap();
        assert_eq!(
            (written["previous"].clone(), written["written"].clone()),
            (json!(-7), json!(123))
        );
        let flash_reads_after = mock0
            .commands()
            .iter()
            .filter(|c| c.starts_with("read_memory 0x0800"))
            .count();
        assert_eq!(
            flash_reads_after, flash_reads_before,
            "resident Live session reuses verification"
        );
        f.observer
            .close(&json!({"session": opened["session"]}))
            .unwrap();

        // External tool (e.g. Keil µVision) reflashes the same board (same UID!) while observation is closed.
        let mut reflashed = regions;
        reflashed[1].1[0..4].copy_from_slice(&0xdead_beefu32.to_le_bytes());
        *lock(&f.backend.connector.custom_regions) = Some(reflashed);

        // One-shot `write_symbol` opens a temporary connection and re-checks Flash -> refuses!
        assert_eq!(
            f.observer
                .write_symbol(
                    &f.ctx(&f.a),
                    &json!({"expression": "g_counter", "value": 5})
                )
                .unwrap_err()
                .code,
            "elfMismatch",
        );

        // Re-opening `observeOpen` also re-checks Flash instead of hitting a stale cross-session cache.
        let reopened = f
            .observer
            .open(&f.ctx(&f.a), &json!({"expressions": []}))
            .unwrap();
        assert_eq!(reopened["verified"], false);
        assert!(reopened["warning"].as_str().unwrap().contains("不一致"));
        f.observer
            .close(&json!({"session": reopened["session"]}))
            .unwrap();
    }

    #[test]
    fn poller_reconnect_does_not_hold_live_lock_and_close_aborts_it_immediately() {
        let f = fixture();
        let opened = f
            .observer
            .open(&f.ctx(&f.a), &json!({"expressions": []}))
            .unwrap();
        let session = opened["session"].as_str().unwrap().to_string();
        f.backend.connector.gate.store(true, Ordering::Relaxed);
        f.backend
            .connector
            .mock(0)
            .add_fault(nodu_probe::mock::Fault::Drop {
                prefix: "read_memory".into(),
            });
        assert_eq!(
            f.observer
                .read_memory(
                    &f.ctx(&f.a),
                    &json!({"address": 0x2000_0000_u32, "length": 4})
                )
                .unwrap_err()
                .code,
            "disconnected"
        );

        // Wait until the background poller enters the gated `connect()` call.
        let sync = Arc::clone(&lock(&f.observer.live).as_ref().unwrap().reconnect);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !*lock(&sync.busy) {
            assert!(Instant::now() < deadline, "poller entered reconnect");
            thread::sleep(Duration::from_millis(10));
        }

        // Quick queries and `observeClose` must not wait on `connect()`.
        let started = Instant::now();
        assert_eq!(f.observer.status()["session"], json!(session));
        assert_eq!(f.observer.rtt_status()["open"], false);
        assert_eq!(
            f.observer.close(&json!({"session": session})).unwrap()["state"],
            "closed"
        );
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "quick calls did not block on poller reconnect"
        );

        // `finish` cancelled `sync.cancel`, so the gated `connect()` exits promptly without opening a second mock.
        sync.wait_idle();
        assert_eq!(f.connects(), 1);
    }

    #[test]
    fn rtt_open_uses_rtt_open_at_when_segger_rtt_symbol_is_known() {
        let Some(elf_bytes) = compiled_fixture_elf() else {
            return;
        };
        let f = fixture();
        std::fs::write(&f.backend.elf, &elf_bytes).unwrap();
        let firmware = Firmware::parse(&elf_bytes).unwrap();
        let cb_addr = firmware
            .rtt_control_block()
            .expect("_SEGGER_RTT symbol")
            .start;
        let regions = elf_regions(&firmware);
        *lock(&f.backend.connector.custom_regions) = Some(regions.clone());

        let rtt = f
            .observer
            .rtt_open(&f.ctx(&f.a), &json!({"channel": 0}))
            .unwrap();
        assert_eq!(rtt["open"], true);
        let commands = f.backend.connector.mock(0).commands();
        let expected_setup = format!("rtt setup 0x{cb_addr:08x} 96 \"SEGGER RTT\"");
        assert!(
            commands.contains(&expected_setup),
            "exact control block setup used: {commands:?}"
        );
        f.observer.rtt_close(&json!({})).unwrap();

        // Corrupt `up[0].buffer` (offset 28 in control block) to point into Flash -> rejected before `rtt setup`.
        let mut corrupt = regions;
        let cb_off = (cb_addr - 0x2000_0000) as usize;
        corrupt[0].1[cb_off + 28..cb_off + 32].copy_from_slice(&0x0800_0100u32.to_le_bytes());
        *lock(&f.backend.connector.custom_regions) = Some(corrupt);
        assert_eq!(
            f.observer
                .rtt_open(&f.ctx(&f.a), &json!({"channel": 0}))
                .unwrap_err()
                .code,
            "notInRam"
        );
        assert!(
            !f.backend
                .connector
                .mock(1)
                .commands()
                .iter()
                .any(|c| c.starts_with("rtt ")),
            "no rtt command issued when control block buffer is outside RAM",
        );
    }

    #[test]
    fn memory_map_includes_all_multi_domain_ram_regions() {
        let catalog = crate::catalog::Catalog::new(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../scope-extension/resources/stm32"),
        );

        let f407 = catalog.chip("STM32F407ZGTx").expect("f407");
        let f407_map = memory_map(&f407);
        assert!(f407_map.in_ram(0x2000_0000, 128 * 1024));
        assert!(f407_map.in_ram(0x1000_0000, 64 * 1024), "F407 CCM RAM");
        assert!(f407_map.can_read(0x1fff_7a10, 12), "F407 UID");

        let g474 = catalog.chip("STM32G474RETx").expect("g474");
        let g474_map = memory_map(&g474);
        assert!(g474_map.in_ram(0x2000_0000, 96 * 1024));
        assert!(g474_map.in_ram(0x1000_0000, 32 * 1024), "G474 CCM RAM");

        let h743 = catalog.chip("STM32H743VITx").expect("h743");
        let h743_map = memory_map(&h743);
        let h7_domains: [(u64, u64, &str); 8] = [
            (0x0000_0000, 64 * 1024, "ITCM"),
            (0x2000_0000, 128 * 1024, "DTCM"),
            (0x2400_0000, 512 * 1024, "AXI_SRAM"),
            (0x3000_0000, 128 * 1024, "SRAM1"),
            (0x3002_0000, 128 * 1024, "SRAM2"),
            (0x3004_0000, 32 * 1024, "SRAM3"),
            (0x3800_0000, 64 * 1024, "SRAM4"),
            (0x3880_0000, 4 * 1024, "BACKUP_SRAM"),
        ];
        for (base, size, label) in h7_domains {
            assert!(
                h743_map.can_read(base, size),
                "H743 {label} (0x{base:08x}, {size} B) must be readable"
            );
            assert!(
                h743_map.in_ram(base, size),
                "H743 {label} (0x{base:08x}, {size} B) must be writable in MemoryMap::ram"
            );
        }
        assert!(h743_map.in_flash(0x0800_0000, 2 * 1024 * 1024));
        assert!(
            !h743_map.can_read(0x4000_0000, 4) && !h743_map.in_ram(0x5800_0000, 4),
            "H743 peripheral MMIO registers must remain outside MemoryMap"
        );

        let h750 = catalog.chip("STM32H750VBTx").expect("h750");
        let h750_map = memory_map(&h750);
        for (base, size, label) in h7_domains {
            assert!(
                h750_map.can_read(base, size) && h750_map.in_ram(base, size),
                "H750 {label} (0x{base:08x}) must be readable and writable"
            );
        }
    }

    #[test]
    fn gd32f303_observation_fails_closed_with_probe_unsupported() {
        let f = fixture();
        let catalog = crate::catalog::Catalog::new(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../scope-extension/resources/stm32"),
        );
        let gd32_chip = catalog.chip("GD32F303CCTx").expect("GD32F303CCTx");
        let gd32_project = Project {
            root: f.a.root.clone(),
            manifest: f.a.manifest.clone(),
            chip: gd32_chip.clone(),
            board: Board {
                value: json!({"id": "gd32-board", "mcu": "GD32F303CCTx"}),
                dir: catalog.root.clone(),
            },
        };
        let gd32_ctx = Ctx {
            project: &gd32_project,
            toolkit: &f.toolkit,
            cancel: &f.cancel,
        };

        for err in [
            f.observer
                .read_memory(&gd32_ctx, &json!({"address": 0x2000_0000_u32, "length": 4}))
                .expect_err("read_memory on GD32F303CCTx must fail closed"),
            f.observer
                .open(&gd32_ctx, &json!({"expressions": []}))
                .expect_err("observeOpen on GD32F303CCTx must fail closed"),
            f.observer
                .rtt_open(&gd32_ctx, &json!({"channel": 0}))
                .expect_err("rttOpen on GD32F303CCTx must fail closed"),
            OpenOcdConnector {
                toolkit: f.toolkit.clone(),
                out: Arc::new(Output::new(Box::new(std::io::sink()))),
            }
            .connect(
                &Target {
                    chip: gd32_chip.clone(),
                    board: gd32_project.board.clone(),
                    probe: "FAKE0001".to_owned(),
                },
                &f.cancel,
            )
            .expect_err("OpenOcdConnector::connect on GD32F303CCTx must fail closed"),
        ] {
            assert_eq!(err.code, "probeUnsupported");
            assert_eq!(
                Some(err.message.as_str()),
                gd32_chip.spec().debug_unavailable_reason()
            );
            assert!(err.message.contains("GD32F30x"), "{}", err.message);
        }
        assert_eq!(f.connects(), 0, "no probe connection may be attempted");
    }

    #[test]
    fn observer_panics_immediately_on_poisoned_internal_locks() {
        let f = fixture();
        let live_lock = Arc::clone(&f.observer.live);
        let poison_join = thread::spawn(move || {
            let _held = live_lock.lock().expect("unpoisoned before simulated panic");
            panic!("simulated crash while mutating live observation state");
        })
        .join();
        assert!(poison_join.is_err(), "child thread must have panicked");
        assert!(
            f.observer.live.is_poisoned(),
            "observer live state mutex must be poisoned"
        );

        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f.observer.status()));
        let panic_payload = caught.expect_err("poisoned observer live lock must panic fail-fast");
        let message = panic_payload
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic_payload.downcast_ref::<&str>().copied())
            .unwrap_or_default();
        assert!(
            message.contains("observe state lock poisoned"),
            "unexpected panic message: {message}"
        );

        let sync = Arc::new(ReconnectSync {
            busy: Mutex::new(true),
            done: Condvar::new(),
            cancel: AtomicBool::new(false),
        });
        let waiter_sync = Arc::clone(&sync);
        let ready = Arc::new(std::sync::Barrier::new(2));
        let waiter_ready = Arc::clone(&ready);
        let waiter = thread::spawn(move || {
            waiter_ready.wait();
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                waiter_sync.wait_idle();
            }))
        });
        ready.wait();
        thread::sleep(Duration::from_millis(20));
        let poisoner_sync = Arc::clone(&sync);
        let cond_poison = thread::spawn(move || {
            let _held = poisoner_sync
                .busy
                .lock()
                .expect("wait() must release busy mutex");
            poisoner_sync.done.notify_all();
            panic!("simulated crash while holding reconnect condvar mutex");
        })
        .join();
        assert!(cond_poison.is_err(), "condvar poisoner must have panicked");
        let cond_caught = waiter.join().expect("waiter thread caught unwind");
        let cond_payload = cond_caught.expect_err("poisoned condvar wait must panic fail-fast");
        let cond_message = cond_payload
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| cond_payload.downcast_ref::<&str>().copied())
            .unwrap_or_default();
        assert!(
            cond_message.contains("observe suspend condvar lock poisoned")
                || cond_message.contains("observe state lock poisoned"),
            "unexpected condvar panic message: {cond_message}"
        );

        let wait_idle_caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            sync.wait_idle();
        }));
        assert!(
            wait_idle_caught.is_err(),
            "subsequent ReconnectSync::wait_idle on poisoned mutex must panic fail-fast"
        );
    }
}
