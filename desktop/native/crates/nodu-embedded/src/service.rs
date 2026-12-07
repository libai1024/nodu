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
use crate::process;
use crate::project::{self, NewProject, Project, TrustStore};
use crate::observe::{self, Observer};
use crate::{components, manifest, reserve, size, upgrade};
use crate::proto::{Failure, Outcome, Output, arg_bool, arg_opt_str, arg_str};
use crate::stlink;
use crate::uart;
use crate::toolkit::{self, Toolkit};
use crate::util::{new_id, read_json, sha256_hex, write_atomic, write_json};

const MAX_LINE: usize = 4 * 1024 * 1024;
const RESTORE_RESERVE_NOTICE: &str = "整片恢复会把备份中的内容写回整个 Flash，包括末尾保留区，保留区现有的数据会被备份里的内容替换。";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Queue {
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

#[derive(Debug)]
struct Inner {
    out: Arc<Output>,
    catalog: Catalog,
    toolkit_root: PathBuf,
    data_dir: PathBuf,
    rules: Rules,
    toolkit: Mutex<Option<(Toolkit, Value)>>,
    monitor: Mutex<Monitor>,
    external_port: Mutex<Option<ExternalPort>>,
    build_busy: AtomicBool,
    device_busy: AtomicBool,
    build_cancel: AtomicBool,
    device_cancel: AtomicBool,
    backups: Backups,
    trust: TrustStore,
    observer: Observer,
    fonts_dir: PathBuf,
}

/// Device-queue jobs that use the probe of a live observation link instead of suspending it.
const OBSERVE_JOBS: [&str; 6] = ["readMemory", "readSymbols", "writeSymbol", "readFramebuffer", "observeOpen", "rttOpen"];

#[derive(Debug)]
struct ExternalPort { token: String, port: String, baud: u32, was_open: bool, lock: locks::ResourceLock }

#[derive(Debug)]
pub struct Service {
    inner: Arc<Inner>,
}

impl Service {
    pub fn new(resources: PathBuf, toolkit_root: PathBuf, data_dir: PathBuf, sink: Box<dyn std::io::Write + Send>) -> Self {
        Self::with_fonts(resources, toolkit_root, data_dir, None, sink)
    }

    /// `fonts`: bundled bitmap fonts; defaults to `fonts/` next to the STM32 resources.
    pub fn with_fonts(resources: PathBuf, toolkit_root: PathBuf, data_dir: PathBuf, fonts: Option<PathBuf>, sink: Box<dyn std::io::Write + Send>) -> Self {
        let out = Arc::new(Output::new(sink));
        let observer = Observer::openocd(Arc::clone(&out));
        Self::assemble(resources, toolkit_root, data_dir, fonts, out, observer)
    }

    /// Tests inject the probe backend.
    #[cfg(test)]
    fn with_backend(resources: PathBuf, toolkit_root: PathBuf, data_dir: PathBuf, sink: Box<dyn std::io::Write + Send>, backend: Arc<dyn observe::Backend>) -> Self {
        let out = Arc::new(Output::new(sink));
        let observer = Observer::new(Arc::clone(&out), backend);
        Self::assemble(resources, toolkit_root, data_dir, None, out, observer)
    }

    fn assemble(resources: PathBuf, toolkit_root: PathBuf, data_dir: PathBuf, fonts: Option<PathBuf>, out: Arc<Output>, observer: Observer) -> Self {
        let rules = Rules::load(&resources.join("diagnostics.zh-CN.json"));
        let fonts_dir = fonts.unwrap_or_else(|| resources.parent().map_or_else(|| resources.join("fonts"), |p| p.join("fonts")));
        Self {
            inner: Arc::new(Inner {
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
                build_busy: AtomicBool::new(false),
                device_busy: AtomicBool::new(false),
                build_cancel: AtomicBool::new(false),
                device_cancel: AtomicBool::new(false),
            }),
        }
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
                self.inner.out.reply(&Value::Null, Err(Failure::new("badRequest", "请求超过 4 MiB。")));
                continue;
            }
            match serde_json::from_str::<Value>(&line) {
                Ok(request) => {
                    let id = request.get("id").cloned().unwrap_or(Value::Null);
                    let method = request.get("method").and_then(Value::as_str).unwrap_or_default().to_string();
                    let args = request.get("args").cloned().unwrap_or_else(|| json!({}));
                    Inner::handle(&self.inner, id, &method, args);
                }
                Err(e) => self.inner.out.reply(&Value::Null, Err(Failure::new("badRequest", format!("无法解析请求：{e}")))),
            }
        }
        self.inner.build_cancel.store(true, Ordering::Relaxed);
        self.inner.device_cancel.store(true, Ordering::Relaxed);
        if let Ok(mut external) = self.inner.external_port.lock() {
            if external.take().is_some() { self.inner.device_busy.store(false, Ordering::Release); }
        }
        // The programming command is deliberately non-cancellable. Do not kill
        // a write just because the desktop window closed; let the worker finish
        // its journal and release the probe before service shutdown.
        while self.inner.device_busy.load(Ordering::Acquire) {
            thread::sleep(std::time::Duration::from_millis(50));
        }
        if let Ok(mut monitor) = self.inner.monitor.lock() {
            monitor.close(&self.inner.out);
        }
        self.inner.observer.shutdown();
    }
}

impl Inner {
    fn handle(inner: &Arc<Self>, id: Value, method: &str, args: Value) {
        let queue = match method {
            "build" | "configure" | "checkToolkit" | "test" | "generateFonts" => Some(Queue::Build),
            "identify" | "flash" | "reset" | "restore" | "inspectBoard" | "flashImage" | "restoreImage" | "resetBoard" => Some(Queue::Device),
            m if OBSERVE_JOBS.contains(&m) => Some(Queue::Device),
            _ => None,
        };
        let Some(queue) = queue else {
            let result = inner.quick(method, &args);
            inner.out.reply(&id, result);
            return;
        };
        let (busy, cancel) = match queue {
            Queue::Build => (&inner.build_busy, &inner.build_cancel),
            Queue::Device => (&inner.device_busy, &inner.device_cancel),
        };
        if busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed).is_err() {
            let failure = match queue {
                Queue::Build => Failure::new("buildBusy", "正在编译。等它完成，或先停止。"),
                Queue::Device => Failure::new("deviceBusy", "正在下载或识别开发板。等它完成，或先停止。"),
            };
            inner.out.reply(&id, Err(failure));
            return;
        }
        cancel.store(false, Ordering::Relaxed);
        let worker = Arc::clone(inner);
        let method = method.to_string();
        thread::spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _busy = BusyGuard(match queue {
                    Queue::Build => &worker.build_busy,
                    Queue::Device => &worker.device_busy,
                });
                // Downloads, identification and resets take the probe from a live observation
                // link and give it back afterwards (contracts §3.2).
                let suspended = queue == Queue::Device && !OBSERVE_JOBS.contains(&method.as_str())
                    && worker.observer.suspend("下载器正用于下载、识别或复位，观测暂停。");
                let mut resume_guard = ResumeGuard { observer: &worker.observer, active: suspended };
                let result = worker.job(&method, &args);
                if resume_guard.active {
                    resume_guard.active = false;
                    worker.observer.resume();
                }
                result
            }));
            let result = match outcome {
                Ok(res) => res,
                Err(_) => {
                    match queue {
                        Queue::Build => worker.build_busy.store(false, Ordering::Release),
                        Queue::Device => worker.device_busy.store(false, Ordering::Release),
                    }
                    Err(Failure::new("internal", "内部任务异常中止。"))
                }
            };
            worker.out.reply(&id, result);
        });
    }

    fn toolkit(&self) -> Outcome<Toolkit> {
        let mut guard = self.toolkit.lock().map_err(|_| Failure::new("internal", "工具包状态不可用"))?;
        if guard.is_none() {
            let toolkit = Toolkit::open(&self.toolkit_root)?;
            let report = toolkit.check(false, None);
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
            Err(Failure::new("untrusted", "这个工程还没有被信任。编译会执行工程里的 CMake 脚本，确认来源可靠后再信任。"))
        }
    }

    fn project_status(&self, project: &Project) -> Value {
        let current = read_json(&project.state_dir().join("current-build.json")).ok();
        let toolkit = self.toolkit();
        let input_digest = toolkit.as_ref().ok().map(|t| project.input_digest(t));
        let stale = match (&current, &input_digest) {
            (Some(current), Some(digest)) => current.get("inputDigest").and_then(Value::as_str) != Some(digest.as_str()),
            _ => true,
        };
        let mut summary = project.summary();
        summary["lockedToolkitVersion"] = read_json(&project.root.join("nodu.lock.json")).ok().and_then(|v| v.pointer("/toolkit/version").cloned()).unwrap_or(Value::Null);
        summary["trusted"] = json!(self.trust.is_trusted(&project.root));
        summary["currentBuild"] = current.unwrap_or(Value::Null);
        summary["buildStale"] = json!(stale);
        summary["inputDigest"] = json!(input_digest);
        summary["toolkit"] = match toolkit {
            Ok(t) => json!({"ok": true, "version": t.version(), "root": t.root.display().to_string()}),
            Err(f) => json!({"ok": false, "code": f.code, "message": f.message, "detail": f.detail}),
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
    fn save_manifest(project: &mut Project, edits: &[(&str, Option<Value>)], checked: bool) -> Outcome<()> {
        let manifest = project.edited_manifest(edits);
        if checked {
            manifest::validate(&manifest, &project.chip)?;
            upgrade::require(project, &manifest)?;
        }
        project.write_manifest(manifest)
    }

    fn quick(&self, method: &str, args: &Value) -> Outcome<Value> {
        match method {
            "acquireExternalPort" => {
                let port = arg_str(args, "port")?;
                let token = arg_str(args, "token")?;
                if self.device_busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed).is_err() {
                    return Err(Failure::new("deviceBusy", "设备操作正在进行。"));
                }
                let result = (|| {
                    let mut external = self.external_port.lock().map_err(|_| Failure::new("internal", "串口状态不可用"))?;
                    let mut monitor = self.monitor.lock().map_err(|_| Failure::new("internal", "监视器不可用"))?;
                    monitor.available()?;
                    let was_open = monitor.is_on(port);
                    let baud = monitor.status()["baud"].as_u64().unwrap_or(115_200) as u32;
                    let lock = if was_open { monitor.lend(&self.out).ok_or_else(|| Failure::new("internal", "串口交接失败"))?.1 }
                        else { locks::lock_port(port, "Arduino 上传")? };
                    *external = Some(ExternalPort { token: token.to_string(), port: port.to_string(), baud, was_open, lock });
                    Ok(json!({"wasOpen": was_open, "baud": baud}))
                })();
                if result.is_err() { self.device_busy.store(false, Ordering::Release); }
                result
            }
            "releaseExternalPort" => {
                let token = arg_str(args, "token")?;
                let mut external = self.external_port.lock().map_err(|_| Failure::new("internal", "串口状态不可用"))?;
                if external.as_ref().is_none_or(|e| e.token != token) { return Err(Failure::new("badRequest", "串口交接已失效。")); }
                let lease = external.take().expect("checked above");
                let result = (|| {
                    if lease.was_open {
                        let mut monitor = self.monitor.lock().map_err(|_| Failure::new("internal", "监视器不可用"))?;
                        let restore = arg_bool(args, "restore");
                        let target = arg_opt_str(args, "port").unwrap_or(&lease.port);
                        if restore && locks::canonical_port(target) != locks::canonical_port(&lease.port) {
                            match locks::lock_port(target, "Arduino 串口监视器") {
                                Ok(next) => { drop(lease.lock); monitor.finish_external(&self.out, target, lease.baud, next, true); }
                                Err(error) => { monitor.finish_external(&self.out, &lease.port, lease.baud, lease.lock, false); return Err(error); }
                            }
                        } else { monitor.finish_external(&self.out, &lease.port, lease.baud, lease.lock, restore); }
                    }
                    Ok(json!({"released": true}))
                })();
                self.device_busy.store(false, Ordering::Release);
                result
            }
            "ping" => Ok(json!({"version": env!("CARGO_PKG_VERSION"), "bridgeProtocol": 1,
                "capabilities": ["dacir.inspectBoard", "dacir.flashImage", "dacir.restoreImage", "dacir.resetBoard",
                    "build.libraries", "build.hooks", "flash.reserve", "size.report", "project.upgrade",
                "observe.memory", "observe.session", "observe.rtt", "components", "fonts", "test.host"]})),
            "catalog" => self.catalog.listing(),
            "readToolkitLicense" => Toolkit::open(&self.toolkit_root)?.license_text(arg_str(args, "file")?),
            "checkToolkit" => {
                let full = arg_bool(args, "full");
                let toolkit = Toolkit::open(&self.toolkit_root)?;
                let report = if !full {
                    toolkit::cached_full_check(&self.check_cache(), &toolkit).map_or_else(|| toolkit.check(false, None), |mut cached| {
                        // Sizes are re-checked every time; hashes come from the cached full check.
                        let quick = toolkit.check(false, None);
                        if quick["ok"] != json!(true) { quick } else { cached["fullCheckedAt"] = cached["checkedAt"].clone(); cached["inventory"] = quick["inventory"].clone(); cached }
                    })
                } else {
                    toolkit.check(true, Some(&self.check_cache()))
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
            "detectExternal" => crate::exchange::detect(Path::new(arg_str(args, "path")?), &self.catalog),
            "importExternal" => {
                let root = crate::exchange::import(Path::new(arg_str(args, "path")?), arg_str(args, "board")?, &self.catalog)?;
                Ok(self.project_status(&Project::open(&root, &self.catalog)?))
            }
            "exportProject" => crate::exchange::export(&self.project(args)?, &self.toolkit()?, Path::new(arg_str(args, "destination")?)),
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
                if self.build_busy.load(Ordering::Acquire) { return Err(Failure::new("buildBusy", "编译结束后再升级构建文件。")); }
                let project = self.project(args)?;
                self.trusted(&project)?;
                let apply = arg_bool(args, "apply");
                let _lock = if apply {
                    Some(build::lock_build(&project).map_err(|f| {
                        if f.code == "badPath" { Failure::new("upgradeConflict", f.message) } else { f }
                    })?)
                } else {
                    None
                };
                upgrade::upgrade(&project, &self.catalog, apply)
            }
            "sizeReport" => {
                let toolkit = self.toolkit()?;
                let project = self.project(args)?;
                let top = args.get("top").and_then(Value::as_u64).unwrap_or(20).clamp(1, 200) as usize;
                size::project_report(&toolkit, &project, arg_opt_str(args, "bundle"), top)
            }
            "createModule" => {
                if self.build_busy.load(Ordering::Acquire) { return Err(Failure::new("buildBusy", "编译结束后再创建模块。")); }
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
                    "flashMethod" if value == "stlink" || value == "uart" => ("/flash/method", value),
                    "monitorBaud" if value.as_u64().is_some_and(|b| (1200..=4_000_000).contains(&b)) => ("/monitor/baud", value),
                    "monitorEncoding" if value == "utf-8" || value == "gbk" => ("/monitor/encoding", value),
                    "printfFloat" if value.is_boolean() => ("/build/printfFloat", value),
                    "chipVendor" if value == "st" || value == "compatible" => ("/target/vendor", value),
                    "preset" if value == "debug" || value == "release" || value == "size-debug" => ("/build/preset", value),
                    "uartPort" if value.is_string() || value.is_null() => ("/flash/port", value),
                    _ => return Err(Failure::new("badRequest", "不支持的工程选项。")),
                };
                Self::save_manifest(&mut project, &[(pointer, Some(value))], pointer == "/build/preset")?;
                Ok(self.project_status(&project))
            }
            "setProjectOptions" => {
                if self.build_busy.load(Ordering::Acquire) || self.device_busy.load(Ordering::Acquire) {
                    return Err(Failure::new("busy", "任务结束后再保存工程设置。"));
                }
                let mut project = self.project(args)?;
                let options = args["options"].as_object().ok_or_else(|| Failure::new("badRequest", "工程设置无效。"))?;
                let mut values = Vec::new();
                let mut checked = false;
                for (key, value) in options {
                    // Whole-value replacements of the v2 fields; null removes the field.
                    let replaced = match key.as_str() {
                        "reserveTailKiB" if value.is_u64() || value.is_null() => Some("/flash/reserveTailKiB"),
                        "libraries" if value.is_object() || value.is_null() => Some("/build/libraries"),
                        "includeDirs" if value.is_array() || value.is_null() => Some("/build/includeDirs"),
                        "hooks" if value.is_object() || value.is_array() || value.is_null() => Some("/build/hooks"),
                        "watch" if value.is_array() || value.is_null() => Some("/debug/watch"),
                        "framebuffers" if value.is_array() || value.is_null() => Some("/debug/framebuffers"),
                        "fonts" if value.is_array() || value.is_null() => Some("/fonts"),
                        _ => None,
                    };
                    if let Some(pointer) = replaced {
                        let value = if key == "hooks" && value.is_array() { json!({"preBuild": value}) } else { value.clone() };
                        values.push((pointer, (!value.is_null()).then_some(value)));
                        checked = true;
                        continue;
                    }
                    let pointer = match key.as_str() {
                        "autoBoot" => { crate::auto_boot::AutoBoot::parse(value, project.chip.id())?; "/flash/autoBoot" },
                        "printfFloat" if value.is_boolean() => "/build/printfFloat",
                        "preset" if value == "debug" || value == "release" || value == "size-debug" => { checked = true; "/build/preset" },
                        "chipVendor" if value == "st" || value == "compatible" => "/target/vendor",
                        "keilAutoSync" if value.is_boolean() && project.manifest.pointer("/build/sourceOnly").and_then(Value::as_bool) != Some(true) && !project.is_external() && (project.manifest.pointer("/build/adapter").is_none() || project.manifest.pointer("/build/adapter").and_then(Value::as_str) == Some("nodu-hal-f103-72mhz-v1")) && matches!(project.chip.id(), "STM32F103C8Tx" | "STM32F407ZGTx") => "/keil/autoSync",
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
                let baud = args.get("baud").and_then(Value::as_u64).unwrap_or(115_200) as u32;
                let mut monitor = self.monitor.lock().map_err(|_| Failure::new("internal", "监视器不可用"))?;
                let profile = if args["path"].is_string() { let project = self.project(args)?;
                    crate::auto_boot::AutoBoot::parse(&project.manifest["flash"]["autoBoot"], project.chip.id())?
                } else { None };
                if args.get("arduinoCdc").and_then(Value::as_bool) == Some(true) {
                    monitor.open_with_dtr(&self.out, port, baud, profile, Some(true))
                } else { monitor.open(&self.out, port, baud, profile) }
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
                self.monitor.lock().map_err(|_| Failure::new("internal", "监视器不可用"))?.write(&data)?;
                Ok(json!({"sent": data.len()}))
            }
            "monitorStatus" => Ok(self.monitor.lock().map(|m| m.status()).unwrap_or(json!({"open": false}))),
            "listSymbols" => self.observer.list_symbols(&self.project(args)?, &self.toolkit()?, args),
            "observeUpdate" => {
                let project = args["path"].is_string().then(|| self.project(args)).transpose()?;
                self.observer.update(project.as_ref(), args)
            }
            "observeClose" => self.observer.close(args),
            "observeStatus" => Ok(self.observer.status()),
            "rttWrite" => {
                let data = match args.get("text").and_then(Value::as_str) {
                    Some(text) if args.get("data").is_none() && !text.is_empty() && text.len() <= 65536 => text.as_bytes().to_vec(),
                    _ => monitor_payload(args)?,
                };
                self.observer.rtt_write(&data, args)
            }
            "rttClose" => self.observer.rtt_close(args),
            "rttStatus" => Ok(self.observer.rtt_status()),
            "listComponents" => components::list(&self.catalog, &self.project(args)?),
            "addComponent" => {
                if self.build_busy.load(Ordering::Acquire) { return Err(Failure::new("buildBusy", "编译结束后再加入组件。")); }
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
                    "command": toolkit.clangd().display().to_string(),
                    "args": [
                        format!("--compile-commands-dir={}", project.build_dir().display()),
                        format!("--query-driver={}", toolkit.gcc_tool("gcc").display()),
                        "--header-insertion=never", "--background-index", "--clang-tidy=false",
                        "--log=error", "-j=2", "--pch-storage=memory",
                    ],
                    "cwd": project.root.display().to_string(),
                    "env": toolkit.child_env(),
                    "sdk": toolkit.sdk(crate::util::str_field(&project.chip.0, &["sdk", "dir"]).unwrap_or_default()).display().to_string(),
                }))
            }
            _ => Err(Failure::new("badRequest", format!("未知方法 {method}"))),
        }
    }

    fn job(&self, method: &str, args: &Value) -> Outcome<Value> {
        if method == "checkToolkit" { return self.quick(method, args); }
        let toolkit = self.toolkit()?;
        if method == "inspectBoard" || method == "flashImage" || method == "restoreImage" || method == "resetBoard" { return self.dacir_device(method, args, &toolkit); }
        let project = self.project(args)?;
        let watch = observe::Ctx { project: &project, toolkit: &toolkit, cancel: &self.device_cancel };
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
                let env = Env { toolkit: &toolkit, rules: &self.rules, out: &self.out, cancel: &self.build_cancel, fonts: &self.fonts_dir, host_path: None };
                crate::host_test::run(&env, &project, args)
            }
            "configure" | "build" => {
                self.trusted(&project)?;
                let host_path = host_path_arg(args)?;
                let env = Env { toolkit: &toolkit, rules: &self.rules, out: &self.out, cancel: &self.build_cancel, fonts: &self.fonts_dir, host_path };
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
                self.out.event("build.started", json!({"buildId": build_id, "path": project.root.display().to_string()}));
                let request = build::BuildRequest { clean: arg_bool(args, "clean"), expected_input: arg_opt_str(args, "expectedInputDigest"),
                    size: arg_bool(args, "size"), prepared: arg_bool(args, "prepared") };
                let result = build::build(&env, &project, &build_id, &request);
                let done = match &result {
                    Ok(value) => value.clone(),
                    Err(f) => json!({"ok": false, "buildId": build_id, "code": f.code, "message": f.message}),
                };
                self.out.event("build.done", done);
                result
            }
            "identify" => {
                let method = arg_opt_str(args, "method").unwrap_or(project.flash_method());
                if method == "uart" {
                    return Err(Failure::new("badRequest", "串口方式在下载时识别芯片（需要先进入引导模式）。"));
                }
                let probe = arg_opt_str(args, "probe").unwrap_or_default();
                let session = stlink::Session { toolkit: &toolkit, chip: &project.chip, board: &project.board,
                    serial: probe, out: &self.out, cancel: &self.device_cancel, run_id: "identify" };
                let (probe, _lock) = stlink::select_probe(&session)?;
                let session = stlink::Session { serial: &probe, ..session };
                let mut identity = session.identify()?;
                identity["matches"] = json!(flash::check_identity(&project.chip, &identity, 0).map_err(|f| f.message).err());
                identity["deviceName"] = json!(flash::device_name(identity["deviceId"].as_u64().unwrap_or(0)));
                identity["hasBackup"] = json!(self.backups.has(&identity));
                Ok(identity)
            }
            "reset" => {
                let probe = arg_opt_str(args, "probe").unwrap_or_default();
                let session = stlink::Session { toolkit: &toolkit, chip: &project.chip, board: &project.board,
                    serial: probe, out: &self.out, cancel: &self.device_cancel, run_id: "reset" };
                let (probe, _lock) = stlink::select_probe(&session)?;
                let session = stlink::Session { serial: &probe, ..session };
                flash::check_identity(&project.chip, &session.identify()?, 0)?;
                session.reset()?;
                Ok(json!({"reset": true}))
            }
            "flash" | "restore" => self.download(method, args, &toolkit, &project),
            _ => Err(Failure::new("badRequest", format!("未知方法 {method}"))),
        }
    }

    /// Internal desktop bridge for the F103 course target. The public Nodu
    /// frontend does not expose this method; the native host binds authorization,
    /// project revision, inspected UID and a verified immutable image to it.
    fn dacir_device(&self, method: &str, args: &Value, toolkit: &Toolkit) -> Outcome<Value> {
        let chip = self.catalog.chip("STM32F103C8Tx")?;
        let board = self.catalog.board("chip-f103c8@1")?;
        let root = self.data_dir.join("stm32").join("dacir-bridge");
        fs::create_dir_all(&root).map_err(|e| Failure::io("创建烧写记录目录", &e))?;
        let mut project = Project { root, manifest: json!({"name":"DACIR", "kind":"stm32-hal"}), chip, board };
        // Linked projects keep their reserved Flash tail out of bridge downloads too.
        // When `projectPath` is supplied on `flashImage`, a missing/broken project, wrong chip or
        // invalid `reserveTailKiB` fails closed instead of silently treating the reserve as 0.
        let reserve_checked = if method == "flashImage" {
            match self.bridge_reserve_kib(args, &project.chip)? {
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
        if !["stlink", "uart"].contains(&transport) { return Err(Failure::new("badRequest", "下载方式无效。")); }
        let probe = arg_opt_str(args, "probe").unwrap_or("");
        let port = arg_opt_str(args, "port").unwrap_or("");
        if transport == "stlink" && probe.is_empty() { return Err(Failure::new("noProbe", "请选择 ST-LINK。")); }
        if transport == "uart" && port.is_empty() { return Err(Failure::new("noPort", "请选择 ISP 串口。")); }
        // The coordinator suspends all monitor subscribers before borrowing ISP.
        let _port_lock = if transport == "uart" { Some(locks::lock_port(port, "DACIR ISP")?) } else { None };
        if method == "inspectBoard" && transport == "uart" {
            let mut link = uart::wait_for_rom(port, 115200, &self.device_cancel)?;
            let mut identity = uart::identify(&mut link, project.chip.reg("flashSize"), project.chip.reg("uid"))?;
            flash::check_identity(&project.chip, &identity, 0)?;
            identity["hasBackup"] = json!(self.backups.has(&identity));
            return Ok(identity);
        }
        if method == "inspectBoard" {
            let session = stlink::Session { toolkit, chip: &project.chip, board: &project.board,
                serial: probe, out: &self.out, cancel: &self.device_cancel, run_id: "inspect" };
            let (selected, _lock) = stlink::select_probe(&session)?;
            let session = stlink::Session { serial: &selected, ..session };
            let mut identity = session.identify()?;
            flash::check_identity(&project.chip, &identity, 0)?;
            identity["hasBackup"] = json!(self.backups.has(&identity));
            return Ok(identity);
        }
        let operation = arg_str(args, "operationId")?;
        let uid = arg_str(args, "uid")?;
        if method == "resetBoard" {
            if transport != "stlink" { return Err(Failure::new("manualReset", "串口 ISP 请手动恢复 BOOT 并复位。")); }
            if operation.len() != 32 || !operation.bytes().all(|b| b.is_ascii_hexdigit()) || uid.len() != 24 || !uid.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(Failure::new("badRequest", "复位身份无效。"));
            }
            let dir = project.root.join("operations").join(operation);
            if dir.exists() { return read_json(&dir.join("operation.json")); }
            fs::create_dir_all(&dir).map_err(|e| Failure::io("记录复位", &e))?;
            let mut record = json!({"operationId":operation,"planId":args.get("planId"),"projectId":args.get("projectId"),"buildId":args.get("buildId"),"uid":uid,"state":"started","kind":"reset"});
            write_json(&dir.join("operation.json"), &record)?;
            let session = stlink::Session { toolkit, chip:&project.chip, board:&project.board, serial:probe, out:&self.out, cancel:&self.device_cancel, run_id:operation };
            let result = (|| {
                let (selected, _lock) = stlink::select_probe(&session)?;
                let session = stlink::Session { serial:&selected, ..session };
                let identity = session.identify()?;
                if identity["uid"] != uid { return Err(Failure::new("chipChanged", "目标芯片已变化，没有复位。")); }
                session.start_verified(identity["uidWords"].as_str().unwrap_or_default(), None)
            })();
            match result {
                Ok(value) => { record["state"] = json!("completed"); record["result"] = value; },
                Err(error) => { record["state"] = json!("failed"); record["error"] = json!({"code":error.code,"message":error.message}); },
            }
            write_json(&dir.join("operation.json"), &record)?;
            return Ok(record);
        }
        let expected_sha = arg_str(args, "sha256")?;
        let valid_hex = |text: &str, n: usize| text.len() == n && text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if !valid_hex(operation, 32) || !valid_hex(uid, 24) || !valid_hex(expected_sha, 64) {
            return Err(Failure::new("badRequest", "烧写操作身份、目标芯片或摘要无效。"));
        }
        let restored = if method == "restoreImage" {
            let (record, file) = self.backups.get(arg_str(args, "backup")?)?;
            if record["uid"] != uid || record["deviceId"] != 0x410 {
                return Err(Failure::new("wrongBackup", "备份不属于目标芯片。"));
            }
            Some(fs::read(file).map_err(|e| Failure::io("读取备份", &e))?)
        } else { None };
        let encoded = args.get("data").and_then(Value::as_str).filter(|s| s.len() <= 90_000)
            .unwrap_or("");
        let bytes = if let Some(bytes) = restored { bytes } else { B64.decode(encoded).map_err(|_| Failure::new("badRequest", "固件编码无效。"))? };
        if !(8..=if method == "restoreImage" { 131072 } else { 65536 }).contains(&bytes.len()) || sha256_hex(&bytes) != expected_sha {
            return Err(Failure::new("badArtifact", "固件大小或摘要不匹配，没有写入。"));
        }
        let word = |i: usize| u32::from_le_bytes([bytes[i], bytes[i+1], bytes[i+2], bytes[i+3]]);
        let stack = word(0); let reset = word(4);
        if method != "restoreImage" && (stack <= 0x2000_0000 || stack > 0x2000_5000 || stack % 4 != 0 || reset & 1 != 1
            || (reset & !1) < 0x0800_0008 || (reset & !1) >= 0x0800_0000 + bytes.len() as u32) {
            return Err(Failure::new("badArtifact", "固件向量表不适用于 STM32F103C8，没有写入。"));
        }
        let operations = project.root.join("operations");
        fs::create_dir_all(&operations).map_err(|e| Failure::io("创建操作目录", &e))?;
        let dir = operations.join(operation);
        match fs::create_dir(&dir) {
            Ok(()) => {},
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let record = read_json(&dir.join("operation.json"))?;
                if record["sha256"] != expected_sha || record["uid"] != uid || record["probe"] != probe || record["method"] != transport || record["port"] != port {
                    return Err(Failure::new("operationConflict", "操作身份已用于其他目标或固件。"));
                }
                return Ok(record);
            },
            Err(e) => return Err(Failure::io("创建烧写操作", &e)),
        }
        let file = dir.join("firmware.bin");
        write_atomic(&file, &bytes)?;
        let mut journal = json!({"operationId":operation,"state":"started","uid":uid,"probe":probe,
            "sha256":expected_sha,"bytes":bytes.len(),"method":transport,"port":port,"planId":args.get("planId"),"backup":args.get("backup"),"projectId":args.get("projectId"),"buildId":args.get("buildId")});
        if let Some(checked) = reserve_checked {
            journal["reserveChecked"] = json!(checked);
        }
        write_json(&dir.join("operation.json"), &journal)?;
        let image = Image { file, bytes: bytes.len() as u64, sha256: expected_sha.to_string(), bundle: None, tick: None, restore_uid: if method == "restoreImage" { Some(uid.to_string()) } else { None } };
        let target = Target { method:transport, probe, port, baud:115200, skip_backup:false, expected_uid:Some(uid) };
        let ctx = Ctx { toolkit, project:&project, backups:&self.backups, out:&self.out, cancel:&self.device_cancel };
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
            Err(error) => { journal["state"] = json!("failed"); journal["error"] = json!({"code":error.code,"message":error.message}); },
        }
        write_json(&dir.join("operation.json"), &journal)?;
        // Return the durable record even for a reported failure. A lost reply
        // remains unknown to the client and must never trigger an automatic retry.
        Ok(journal)
    }

    fn download(&self, method: &str, args: &Value, toolkit: &Toolkit, project: &Project) -> Outcome<Value> {
        check_compatible(&project.manifest, args)?;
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
            let (record, dir) = build::current_artifact(project, toolkit, arg_opt_str(args, "bundle"))?;
            Image {
                file: dir.join("firmware.bin"),
                bytes: record["binaryBytes"].as_u64().unwrap_or(0),
                sha256: record["binarySha256"].as_str().unwrap_or_default().to_string(),
                bundle: record["bundleSha256"].as_str().map(str::to_string),
                tick: record["tickAddress"].as_u64(),
                restore_uid: None,
            }
        };
        let profile = crate::auto_boot::AutoBoot::parse(&project.manifest["flash"]["autoBoot"], project.chip.id())?;
        let method_name = arg_opt_str(args, "method").unwrap_or(project.flash_method()).to_string();
        let port = arg_opt_str(args, "port")
            .or_else(|| crate::util::str_field(&project.manifest, &["flash", "port"]))
            .unwrap_or_default()
            .to_string();
        let baud = crate::util::u64_field(&project.board.value, &["flash", "uart", "baud"]).unwrap_or(115_200) as u32;
        let target = Target {
            method: &method_name,
            probe: arg_opt_str(args, "probe").unwrap_or_default(),
            port: &port,
            baud,
            skip_backup: arg_bool(args, "skipBackup"),
            expected_uid: None,
        };
        let run_id = new_id("r");
        let erase = if method == "restore" { project.chip.erase_plan(image.bytes) } else { reserve::erase_plan(project, image.bytes) };
        self.out.event("flash.started", json!({"runId": run_id, "path": project.root.display().to_string(), "method": method_name, "restore": method == "restore",
            "bytes": image.bytes, "erase": erase}));
        let restores_reserve = method == "restore" && reserve::bytes(project) > 0;
        if restores_reserve {
            self.out.event("flash.output", json!({"runId": run_id, "line": RESTORE_RESERVE_NOTICE}));
        }
        let ctx = Ctx { toolkit, project, backups: &self.backups, out: &self.out, cancel: &self.device_cancel };

        // Serial ISP borrows the monitor's port lock and gives it back afterwards (§9).
        let mut resume = None;
        let port_lock = if method_name == "uart" {
            if port.is_empty() {
                return Err(Failure::new("noPort", "串口下载需要先选择串口。"));
            }
            let mut monitor = self.monitor.lock().map_err(|_| Failure::new("internal", "监视器不可用"))?;
            if monitor.is_on(&port) {
                let baud = monitor.status()["baud"].as_u64().unwrap_or(115_200) as u32;
                let (name, lock) = monitor.lend(&self.out).ok_or_else(|| Failure::new("internal", "监视器交接失败"))?;
                resume = Some((name, baud));
                Some(lock)
            } else {
                Some(locks::lock_port(&port, "STM32 串口下载")?)
            }
        } else {
            None
        };
        let result = flash::run(&ctx, &target, &image, &run_id).map(|mut value| {
            if restores_reserve { value["reserveRestored"] = json!(true); value["notice"] = json!(RESTORE_RESERVE_NOTICE); }
            value
        });
        if let (Some((name, baud)), Some(lock)) = (resume, port_lock) {
            if let Ok(mut monitor) = self.monitor.lock() {
                monitor.resume(&self.out, &name, baud, lock, profile);
            }
        }
        let done = match &result {
            Ok(value) => value.clone(),
            Err(f) => json!({"ok": false, "runId": run_id, "code": f.code, "message": f.message, "detail": f.detail}),
        };
        self.out.event("flash.done", done);
        result
    }

    fn bridge_reserve_kib(&self, args: &Value, expected_chip: &crate::catalog::Chip) -> Outcome<Option<u64>> {
        let Some(raw) = args.get("projectPath").filter(|v| !v.is_null()) else {
            return Ok(None);
        };
        let path_str = raw
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 4096 && !s.contains('\0'))
            .ok_or_else(|| Failure::new("badRequest", "参数 projectPath 无效。"))?;
        let path = Path::new(path_str);
        let manifest = match Project::open(path, &self.catalog) {
            Ok(linked) => {
                if linked.chip.id() != expected_chip.id() {
                    return Err(Failure::new(
                        "wrongChip",
                        format!("联动工程的目标芯片是 {}，与桥接烧写目标 {} 不一致，没有写入。", linked.chip.id(), expected_chip.id()),
                    ));
                }
                linked.manifest
            }
            Err(_) => {
                // An older sidecar may not know a newly added board pack; fall back to reading nodu.json directly.
                let root = fs::canonicalize(path)
                    .map_err(|e| Failure::new("notProject", format!("无法打开联动工程 {path_str}：{e}")))?;
                let manifest_path = root.join("nodu.json");
                if !manifest_path.is_file() {
                    return Err(Failure::new("notProject", "联动工程目录里没有 nodu.json，拒绝下载。"));
                }
                let manifest = read_json(&manifest_path)?;
                if !manifest.is_object() {
                    return Err(Failure::new("badManifest", "nodu.json 不是有效的 JSON 对象。"));
                }
                if crate::util::str_field(&manifest, &["kind"]) != Some("stm32-hal") {
                    return Err(Failure::new("notProject", "nodu.json 的 kind 不是 stm32-hal。"));
                }
                match crate::util::str_field(&manifest, &["target", "mcu"]) {
                    Some(mcu) if mcu == expected_chip.id() => {}
                    Some(mcu) => {
                        return Err(Failure::new(
                            "wrongChip",
                            format!("联动工程的目标芯片是 {mcu}，与桥接烧写目标 {} 不一致，没有写入。", expected_chip.id()),
                        ));
                    }
                    None => return Err(Failure::new("badManifest", "nodu.json 缺少 target.mcu。")),
                }
                manifest
            }
        };
        let kib = match manifest.get("flash") {
            None | Some(Value::Null) => 0,
            Some(Value::Object(flash)) => match flash.get("reserveTailKiB") {
                None | Some(Value::Null) => 0,
                Some(value) => {
                    let kib = value.as_u64().ok_or_else(|| {
                        Failure::new("badManifest", "nodu.json：flash.reserveTailKiB 必须是非负整数。")
                    })?;
                    reserve::check(expected_chip, kib)?;
                    kib
                }
            },
            Some(_) => return Err(Failure::new("badManifest", "nodu.json：flash 必须是对象。")),
        };
        Ok(Some(kib))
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
    let encoded = args.get("data").and_then(Value::as_str).filter(|s| !s.is_empty())
        .ok_or_else(|| Failure::new("badRequest", "缺少参数 data"))?;
    if encoded.len() > MAX_BYTES.div_ceil(3) * 4 {
        return Err(Failure::new("badRequest", "一次最多发送 64 KB。"));
    }
    let data = B64.decode(encoded).map_err(|_| Failure::new("badRequest", "数据不是有效的 base64。"))?;
    if data.len() > MAX_BYTES {
        return Err(Failure::new("badRequest", "一次最多发送 64 KB。"));
    }
    Ok(data)
}

fn check_compatible(manifest: &Value, args: &Value) -> Outcome<()> {
    if manifest.pointer("/target/vendor").and_then(Value::as_str) == Some("compatible") && !arg_bool(args, "compatibleConfirmed") {
        return Err(Failure::new("compatibilityConfirmation", "兼容芯片尚未验证，请确认具体型号后再下载。"));
    }
    Ok(())
}

#[cfg(test)]
mod arduino_port_tests {
    use super::*;

    #[test]
    fn monitor_payload_accepts_large_serial_messages_up_to_64_kib() {
        for size in [3073, 4200, 64 * 1024] {
            let bytes: Vec<u8> = (0..size).map(|i| (i % 256) as u8).collect();
            assert_eq!(monitor_payload(&json!({"data": B64.encode(&bytes)})).unwrap(), bytes);
        }
    }

    #[test]
    fn monitor_payload_rejects_oversized_or_invalid_data() {
        for size in [64 * 1024 + 1, 64 * 1024 + 3] {
            assert!(monitor_payload(&json!({"data": B64.encode(vec![0; size])})).is_err());
        }
        for value in [json!({}), json!({"data": 42}), json!({"data": ""}), json!({"data": "invalid!"})] {
            assert!(monitor_payload(&value).is_err());
        }
    }

    #[test]
    fn external_upload_keeps_cross_process_reservation_until_owned_release() {
        let root = std::env::temp_dir().join(new_id("arduino-lease"));
        let service = Service::new(root.join("resources"), root.join("toolkit"), root.join("data"), Box::new(std::io::sink()));
        // A reservation does not open hardware; absent monitor state remains closed.
        let port = format!("/dev/{}", new_id("nodu-test"));
        let acquired = service.inner.quick("acquireExternalPort", &json!({"port": port, "token": "owner"})).unwrap();
        assert_eq!(acquired["wasOpen"], false);
        assert!(service.inner.device_busy.load(Ordering::Acquire));
        assert!(locks::lock_port(&port, "second client").is_err());
        assert!(service.inner.quick("releaseExternalPort", &json!({"token": "stale", "restore": false})).is_err());
        assert!(locks::lock_port(&port, "second client").is_err());
        service.inner.quick("releaseExternalPort", &json!({"token": "owner", "restore": false})).unwrap();
        assert!(!service.inner.device_busy.load(Ordering::Acquire));
        assert!(locks::lock_port(&port, "second client").is_ok());
        assert!(service.inner.quick("releaseExternalPort", &json!({"token": "owner", "restore": false})).is_err());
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
        let resources = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scope-extension/resources/stm32");
        let toolkit_root = toolkit(dir).root;
        let service = Service::with_backend(resources, toolkit_root, dir.join("data"), Box::new(sink.clone()), Arc::clone(&fake) as Arc<dyn observe::Backend>);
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
        Inner::handle(&service.inner, json!(1), "observeOpen", json!({"path": a, "expressions": [], "rtt": true}));
        let session = reply(&sink, 1)["result"]["session"].as_str().unwrap().to_string();
        Inner::handle(&service.inner, json!(2), "flash", json!({"path": a}));
        assert_eq!(reply(&sink, 2)["code"], "untrusted", "the download itself is refused before any device access");
        let lines = sink.lines();
        let states: Vec<&Value> = lines.iter().filter(|m| m["event"] == "observe.state" && m["data"]["session"] == session.as_str()).map(|m| &m["data"]["state"]).collect();
        assert_eq!(states, ["suspended", "running"]);
        assert_eq!(fake.connector.connects.load(Ordering::SeqCst), 2);
        assert!(fake.connector.mock(0).is_shutdown());
        Inner::handle(&service.inner, json!(3), "observeStatus", json!({}));
        assert_eq!(reply(&sink, 3)["result"]["state"], "running");
        Inner::handle(&service.inner, json!(4), "ping", json!({}));
        let capabilities = reply(&sink, 4)["result"]["capabilities"].clone();
        for wanted in ["observe.memory", "observe.session", "observe.rtt", "components", "fonts", "test.host"] {
            assert!(capabilities.as_array().unwrap().iter().any(|c| c == wanted), "{wanted}");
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
        Inner::handle(&service.inner, json!(3), "readSymbols", json!({"path": a, "expressions": ["x"]}));
        assert_eq!(reply(&sink, 3)["code"], "deviceBusy");
        service.inner.quick("cancel", &json!({"queue": "device"})).unwrap();
        assert_eq!(reply(&sink, 1)["code"], "cancelled");
        assert_eq!(fake.connector.connects.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn service_exit_ends_openocd() {
        let temp = tempfile::tempdir().unwrap();
        let (service, sink, fake) = service(temp.path());
        let a = project(temp.path(), "a").root.display().to_string();
        let input = format!("{}\n", json!({"id": 1, "method": "observeOpen", "args": {"path": a, "expressions": []}}));
        service.serve_lines(std::io::Cursor::new(input));
        assert!(reply(&sink, 1)["result"]["session"].is_string());
        assert!(fake.connector.mock(0).is_shutdown(), "stdin closing shuts OpenOCD down");
        assert!(sink.events("observe.state").iter().any(|e| e["state"] == "closed" && e["reason"] == "服务已退出"));
    }

    #[test]
    fn worker_panic_resets_busy_flag_via_raii_guard_and_replies_internal_error() {
        let temp = tempfile::tempdir().unwrap();
        let (service, sink, fake) = service(temp.path());
        let a = project(temp.path(), "a").root.display().to_string();
        fake.connector.panic_once.store(true, Ordering::SeqCst);
        Inner::handle(&service.inner, json!(1), "readMemory", json!({"path": a, "address": 0x2000_0000_u32, "length": 4}));
        assert_eq!(reply(&sink, 1)["code"], "internal");
        assert!(!service.inner.device_busy.load(Ordering::Acquire), "RAII guard cleared device_busy on panic");

        // Subsequent device-queue requests proceed normally instead of deadlocking on deviceBusy.
        Inner::handle(&service.inner, json!(2), "readMemory", json!({"path": a, "address": 0x2000_0020_u32, "length": 4}));
        assert_eq!(reply(&sink, 2)["result"]["halted"], false);
    }
}

#[cfg(test)]
mod dacir_bridge_tests {
    use super::*;

    fn test_service(dir: &Path) -> (Service, Toolkit) {
        let resources = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scope-extension/resources/stm32");
        let toolkit_root = dir.join("toolkit");
        fs::create_dir_all(&toolkit_root).unwrap();
        write_json(&toolkit_root.join("toolkit.json"), &json!({"version": "test", "files": []})).unwrap();
        let toolkit = Toolkit::open(&toolkit_root).unwrap();
        let service = Service::new(resources, toolkit_root, dir.join("data"), Box::new(std::io::sink()));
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
            service.inner.dacir_device("flashImage", &flash_args('1', &full_image, Some(&temp.path().join("missing"))), &toolkit).unwrap_err().code,
            "notProject",
        );
        let empty = temp.path().join("empty");
        fs::create_dir_all(&empty).unwrap();
        assert_eq!(
            service.inner.dacir_device("flashImage", &flash_args('2', &full_image, Some(&empty)), &toolkit).unwrap_err().code,
            "notProject",
        );
        let broken = temp.path().join("broken");
        fs::create_dir_all(&broken).unwrap();
        fs::write(broken.join("nodu.json"), "{not-json").unwrap();
        assert_eq!(
            service.inner.dacir_device("flashImage", &flash_args('3', &full_image, Some(&broken)), &toolkit).unwrap_err().code,
            "badFile",
        );

        // Wrong target chip (both openable project and unknown-board fallback) is refused.
        let f407 = temp.path().join("f407");
        fs::create_dir_all(&f407).unwrap();
        write_json(&f407.join("nodu.json"), &json!({"kind": "stm32-hal", "target": {"mcu": "STM32F407ZGTx", "board": "chip-f407zg@1"}})).unwrap();
        assert_eq!(
            service.inner.dacir_device("flashImage", &flash_args('4', &full_image, Some(&f407)), &toolkit).unwrap_err().code,
            "wrongChip",
        );
        let f407_unknown = temp.path().join("f407-unknown");
        fs::create_dir_all(&f407_unknown).unwrap();
        write_json(&f407_unknown.join("nodu.json"), &json!({"kind": "stm32-hal", "target": {"mcu": "STM32F407ZGTx", "board": "future-board@99"}})).unwrap();
        assert_eq!(
            service.inner.dacir_device("flashImage", &flash_args('5', &full_image, Some(&f407_unknown)), &toolkit).unwrap_err().code,
            "wrongChip",
        );

        // Project::open fails on an unknown board pack, fallback reads nodu.json and enforces reserveTailKiB.
        let unknown_board = temp.path().join("unknown-board");
        fs::create_dir_all(&unknown_board).unwrap();
        write_json(
            &unknown_board.join("nodu.json"),
            &json!({"kind": "stm32-hal", "target": {"mcu": "STM32F103C8Tx", "board": "future-board@99"}, "flash": {"reserveTailKiB": 1}}),
        ).unwrap();
        assert!(Project::open(&unknown_board, &service.inner.catalog).is_err());
        let journal = service.inner.dacir_device("flashImage", &flash_args('6', &full_image, Some(&unknown_board)), &toolkit).unwrap();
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
                    service.inner.dacir_device("flashImage", &flash_args('7', &full_image, Some(&dir)), &toolkit).unwrap_err().code,
                    "badManifest",
                    "{board}: {bad_flash}",
                );
            }
        }

        // Without `projectPath`, existing behaviour is preserved and the journal marks `reserveChecked: false`.
        let unchecked = service.inner.dacir_device("flashImage", &flash_args('8', &full_image, None), &toolkit).unwrap();
        assert_eq!(unchecked["reserveChecked"], false);
        assert_eq!(unchecked["error"]["code"], "badProbe", "passed reserve check and stopped on invalid probe selector");

        // `upgradeProject` requires a trusted project, matching `build`.
        let p_dir = temp.path().join("untrusted-upgrade");
        fs::create_dir_all(p_dir.join("cmake")).unwrap();
        fs::write(p_dir.join("cmake/nodu.cmake"), "# v1\n").unwrap();
        write_json(&p_dir.join("nodu.json"), &json!({"kind": "stm32-hal", "target": {"mcu": "STM32F103C8Tx", "board": "chip-f103c8@1"}})).unwrap();
        assert_eq!(
            service.inner.quick("upgradeProject", &json!({"path": p_dir.display().to_string(), "apply": false})).unwrap_err().code,
            "untrusted",
        );
        service.inner.quick("trustProject", &json!({"path": p_dir.display().to_string()})).unwrap();
        assert!(service.inner.quick("upgradeProject", &json!({"path": p_dir.display().to_string(), "apply": false})).is_ok());

        // `addComponent` allows preview on untrusted projects, but `apply: true` requires trust.
        let c_dir = temp.path().join("untrusted-component");
        fs::create_dir_all(&c_dir).unwrap();
        write_json(&c_dir.join("nodu.json"), &json!({"kind": "stm32-hal", "target": {"mcu": "STM32F103C8Tx", "board": "chip-f103c8@1"}})).unwrap();
        let preview = service.inner.quick("addComponent", &json!({"path": c_dir.display().to_string(), "id": "rtt", "apply": false})).unwrap();
        assert_eq!(preview["applied"], false);
        assert_eq!(
            service.inner.quick("addComponent", &json!({"path": c_dir.display().to_string(), "id": "rtt", "apply": true})).unwrap_err().code,
            "untrusted",
        );
        assert!(!c_dir.join("App/nodu_rtt.c").exists());
        service.inner.quick("trustProject", &json!({"path": c_dir.display().to_string()})).unwrap();
        let applied = service.inner.quick("addComponent", &json!({"path": c_dir.display().to_string(), "id": "rtt", "apply": true})).unwrap();
        assert_eq!(applied["applied"], true);
    }
}
