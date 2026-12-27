// SPDX-License-Identifier: MIT
//! Configure, build and the artifact store (FUNCTIONAL-DESIGN §5).
//!
//! The current-build pointer is removed when a build starts, so a failed or
//! interrupted build never leaves an older artifact looking current (B7).
//! The input digest is taken before and after; a mismatch marks the result
//! stale and it is not stored as current.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use fs2::FileExt;
use regex::Regex;
use serde_json::{Value, json};

use crate::diag::{self, Context, Parser, Rules};
use crate::process::{self, Control};
use crate::project::Project;
use crate::proto::{Failure, Outcome, Output};
use crate::toolkit::Toolkit;
use crate::util::{
    external_tool_path, iso_now, millis_now, read_json, sha256_file, sha256_hex, write_json,
};

const CONFIGURE_TIMEOUT: Duration = Duration::from_secs(120);
const BUILD_TIMEOUT: Duration = Duration::from_secs(600);
const KEEP_ARTIFACTS: usize = 5;
pub const FILES: [&str; 4] = [
    "firmware.bin",
    "firmware.elf",
    "firmware.hex",
    "firmware.map",
];

#[derive(Debug)]
pub struct Env<'a> {
    pub toolkit: &'a Toolkit,
    pub rules: &'a Rules,
    pub out: &'a Output,
    pub cancel: &'a AtomicBool,
    /// Bundled bitmap fonts (`resources/fonts`) for `fonts` entries.
    pub fonts: &'a Path,
    /// Client PATH for resolving bare hook program names (`None` uses the sidecar's `PATH`).
    pub host_path: Option<&'a str>,
}

/// Held for the duration of a configure or build; released on drop.
#[derive(Debug)]
pub struct BuildLock(fs::File);

impl Drop for BuildLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Acquires an exclusive `.nodu/build.lock` file lock for `project`.
///
/// # Errors
///
/// Returns `badPath` if `.nodu/build.lock` escapes the canonical project root, `buildBusy` if
/// another build already holds the lock, or an I/O error if opening the project or lock file
/// fails.
pub fn lock_build(project: &Project) -> Outcome<BuildLock> {
    let real_root = fs::canonicalize(&project.root)
        .map_err(|e| Failure::io(&format!("打开工程目录 {}", project.root.display()), &e))?;
    let lock_file = real_root.join(".nodu").join("build.lock");
    crate::util::ensure_parent_in_project(&real_root, &lock_file, ".nodu/build.lock", "badPath")?;
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_file)
        .map_err(|e| Failure::io("打开编译锁", &e))?;
    file.try_lock_exclusive()
        .map_err(|_| Failure::new("buildBusy", "这个工程正在另一个窗口中编译。"))?;
    Ok(BuildLock(file))
}

// The registered DACIR project files are immutable inputs. Ask GNU ld for the
// same region table as native templates without editing the linked workspace.
fn initial_linker_flags(project: &Project) -> Option<&'static str> {
    (project.is_external()
        && project
            .manifest
            .pointer("/build/adapter")
            .and_then(Value::as_str)
            == Some("dacir-directory-v1"))
    .then_some("-Wl,--print-memory-usage")
}

fn configure_stamp(project: &Project, toolkit: &Toolkit) -> Value {
    let mut stamp = json!({"toolkit": toolkit.root.display().to_string(), "version": toolkit.version(),
           "preset": project.preset(), "printfFloat": project.printf_float()});
    // CMake consumes *_INIT only when creating the cache. Refresh existing
    // DACIR build directories once and leave other projects' stamps unchanged.
    if let Some(flags) = initial_linker_flags(project) {
        stamp["linkerFlagsInit"] = json!(flags);
    }
    stamp
}

fn diag_context(project: &Project, toolkit: &Toolkit) -> Context {
    let series_lower = project.chip.series().to_lowercase();
    let conf_name = format!("{series_lower}_hal_conf.h");
    let conf =
        fs::read_to_string(project.root.join("Core/Inc").join(&conf_name)).unwrap_or_default();
    let sdk = toolkit.sdk(project.chip.sdk_dir());
    let template = fs::read_to_string(sdk.join(format!(
        "Drivers/{}_HAL_Driver/Inc/{series_lower}_hal_conf_template.h",
        project.chip.series()
    )))
    .unwrap_or_default();
    Context {
        project: project.root.clone(),
        build_dir: project.build_dir(),
        sdk: fs::canonicalize(&sdk).unwrap_or(sdk),
        hal_conf_name: conf_name,
        enabled_modules: diag::modules_in(&conf, diag::ModuleScope::EnabledOnly),
        known_modules: diag::modules_in(&template, diag::ModuleScope::AllDeclared),
    }
}

fn run_tool(
    env: &Env<'_>,
    project: &Project,
    args: &[String],
    timeout: Duration,
    parser: &mut Parser,
    phase: &str,
    build_id: &str,
) -> Outcome<process::Finished> {
    let progress = Regex::new(r"^\[(\d+)/(\d+)\] (.*)$").expect("regex");
    let out = env.out;
    // preBuild hooks already ran in the sidecar; the nodu_prebuild target skips them.
    let mut child_env = env.toolkit.child_env();
    child_env.insert("NODU_HOOKS_DONE".into(), "1".into());
    process::run(
        &env.toolkit.cmake(),
        args,
        &project.root,
        &child_env,
        timeout,
        &|| env.cancel.load(Ordering::Relaxed),
        &mut |line| {
            parser.line(line);
            if let Some(c) = progress.captures(line) {
                let file = c[3]
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or_default()
                    .trim_end_matches(".obj")
                    .to_string();
                out.event("build.progress", json!({"buildId": build_id, "phase": phase,
                    "done": c[1].parse::<u64>().unwrap_or(0), "total": c[2].parse::<u64>().unwrap_or(0), "file": file}));
            }
            out.event("build.output", json!({"buildId": build_id, "line": line}));
            Control::Continue
        },
    )
}

#[derive(Debug, Default, Clone, Copy)]
struct EnsureConfiguredOptions {
    clean: bool,
    refresh: bool,
}

/// Run `cmake --preset` when the build directory is missing or was
/// configured with a different toolkit or options. Returns whether it ran.
/// `options.refresh` reruns CMake on an unchanged configuration so new sources (from hooks) reach `compile_commands.json`.
fn ensure_configured(
    env: &Env<'_>,
    project: &Project,
    options: EnsureConfiguredOptions,
    parser: &mut Parser,
    build_id: &str,
) -> Outcome<Option<process::Finished>> {
    let EnsureConfiguredOptions { clean, refresh } = options;
    if project
        .manifest
        .pointer("/build/sourceOnly")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Err(Failure::new(
            "sourceOnly",
            "当前工程仅记录芯片型号。请先补充 CMake 构建配置，再重新选择芯片或打开完整工程。",
        ));
    }
    let build_dir = project.build_dir();
    let stamp_path = project.state_dir().join("configure.json");
    let stamp = configure_stamp(project, env.toolkit);
    let current = read_json(&stamp_path).ok();
    let configured =
        build_dir.join("CMakeCache.txt").is_file() && build_dir.join("build.ninja").is_file();
    if clean {
        let _ = fs::remove_dir_all(&build_dir);
    } else if configured && current.as_ref() == Some(&stamp) {
        if !refresh {
            return Ok(None);
        }
    } else {
        // A cache from another toolkit location holds stale compiler paths.
        let _ = fs::remove_file(build_dir.join("CMakeCache.txt"));
        let _ = fs::remove_dir_all(build_dir.join("CMakeFiles"));
    }
    env.out.event(
        "build.progress",
        json!({"buildId": build_id, "phase": "configure", "done": 0, "total": 0, "file": ""}),
    );
    let mut args = vec![
        "--preset".to_string(),
        project.preset().to_string(),
        format!(
            "-DNODU_PRINTF_FLOAT={}",
            if project.printf_float() { "ON" } else { "OFF" }
        ),
    ];
    if project.is_external() {
        let own_toolchain = project.root.join("cmake/gcc-arm-none-eabi.cmake");
        let toolchain = if own_toolchain.is_file() {
            own_toolchain
        } else {
            let path = project.state_dir().join("arm-gcc.cmake");
            fs::write(&path, include_str!("../../../../scope-extension/resources/stm32/templates/common/cmake/arm-gcc.cmake"))
                .map_err(|e| Failure::io("准备外部工程工具链", &e))?;
            path
        };
        args = vec![
            "-S".into(),
            external_tool_path(&project.root),
            "-B".into(),
            external_tool_path(&build_dir),
            "-G".into(),
            "Ninja".into(),
            format!("-DCMAKE_TOOLCHAIN_FILE={}", external_tool_path(&toolchain)),
            format!(
                "-DCMAKE_BUILD_TYPE={}",
                if project.preset() == "release" {
                    "Release"
                } else {
                    "Debug"
                }
            ),
            "-DCMAKE_EXPORT_COMPILE_COMMANDS=ON".into(),
        ];
        if let Some(flags) = initial_linker_flags(project) {
            args.push(format!("-DCMAKE_EXE_LINKER_FLAGS_INIT={flags}"));
        }
    }
    let done = run_tool(
        env,
        project,
        &args,
        CONFIGURE_TIMEOUT,
        parser,
        "configure",
        build_id,
    )?;
    if done.ok() {
        write_json(&stamp_path, &stamp)?;
    } else {
        let _ = fs::remove_file(&stamp_path);
    }
    Ok(Some(done))
}

/// Options of one `configure` request.
#[derive(Debug, Default, Clone, Copy)]
pub struct ConfigureRequest {
    pub force: bool,
    pub invalidate_current: bool,
    pub prepare: bool,
    pub clean: bool,
}

/// Configure only (for the clangd compilation database).
/// `prepare` runs the preparation phase first, so a Keil check sees what hooks generate;
/// `clean` wipes the build directory beforehand so hook/font outputs in it survive.
///
/// # Errors
///
/// Returns an error if the build lock cannot be acquired, if `project` manifest validation
/// fails, if `sourceOnly` is set, if CMake configuration fails to start, becomes cancelled, or
/// times out, or if writing the configure stamp fails.
pub fn configure(env: &Env<'_>, project: &Project, request: &ConfigureRequest) -> Outcome<Value> {
    let ConfigureRequest {
        force,
        invalidate_current,
        prepare,
        clean,
    } = *request;
    let _lock = lock_build(project)?;
    check_manifest(project)?;
    if invalidate_current {
        let _ = fs::remove_file(project.state_dir().join("current-build.json"));
    }
    // Refresh CMake's source/define list for IDE interoperability without deleting outputs unless `clean` is set.
    if force || clean {
        let _ = fs::remove_file(project.state_dir().join("configure.json"));
    }
    if clean {
        let _ = fs::remove_dir_all(project.build_dir());
    }
    let rules = if prepare {
        env.rules.clone()
    } else {
        Rules::default()
    };
    let mut parser = Parser::new(diag_context(project, env.toolkit), rules);
    let mut prepared = Prepared::default();
    if prepare {
        let mut output = String::new();
        match self::prepare(env, project, "configure", &mut output)? {
            Ok(done) => prepared = done,
            Err(stopped) => {
                parser.add(stopped.diagnostic);
                return Ok(
                    json!({"ok": false, "ran": false, "phase": stopped.phase, "code": stopped.code, "message": stopped.message,
                    "hooks": stopped.results, "diagnostics": parser.finish(), "output": process::tail(&output, 16_000)}),
                );
            }
        }
        for diagnostic in std::mem::take(&mut prepared.diagnostics) {
            parser.add(diagnostic);
        }
    }
    let refresh =
        clean || !prepared.hooks.is_empty() || prepared.fonts.iter().any(|f| f["changed"] == true);
    let ran = ensure_configured(
        env,
        project,
        EnsureConfiguredOptions {
            clean: false,
            refresh,
        },
        &mut parser,
        "configure",
    )?;
    let ok = ran.as_ref().is_none_or(process::Finished::ok);
    let mut result = json!({"ok": ok, "ran": ran.is_some(), "compileCommands": external_tool_path(&project.build_dir().join("compile_commands.json")),
              "diagnostics": parser.finish(), "inputDigest": project.input_digest(env.toolkit)?});
    if prepare {
        result["hooks"] = json!(prepared.hooks);
        result["fonts"] = json!(prepared.fonts);
    }
    Ok(result)
}

/// Output of the preparation phase.
#[derive(Debug, Default)]
pub struct Prepared {
    pub hooks: Vec<Value>,
    /// Generated font tables (`generateFonts` items).
    pub fonts: Vec<Value>,
    /// Warnings for the build log (declared hook outputs that are missing, missing glyphs).
    pub diagnostics: Vec<Value>,
}

/// Preparation phase before CMake configures (contracts §2): preBuild hooks, then generated
/// sources such as fonts. Runs once per build: inside `build`, or in `configure {prepare}`
/// when the following `build {prepared, expectedInputDigest}` skips it.
///
/// # Errors
///
/// Returns an error if parsing `preBuild` hooks fails, if creating the build directory fails,
/// or if preparation is cancelled via `env`.
pub fn prepare(
    env: &Env<'_>,
    project: &Project,
    build_id: &str,
    log: &mut String,
) -> Outcome<Result<Prepared, crate::hooks::Failed>> {
    let hooks = match crate::hooks::run(env, project, build_id, log)? {
        Ok(hooks) => hooks,
        Err(stopped) => return Ok(Err(stopped)),
    };
    let mut diagnostics = crate::hooks::warnings(&hooks);
    if env.cancel.load(Ordering::Relaxed) {
        return Err(Failure::cancelled());
    }
    let fonts = match crate::fonts::generate(project, env.fonts) {
        Ok(fonts) => fonts,
        Err(error) => {
            use std::fmt::Write as _;
            let _ = writeln!(log, "{}", error.message);
            let diagnostic = json!({"source": "font", "severity": "error", "file": null, "code": error.code, "message": error.message});
            return Ok(Err(crate::hooks::Failed {
                phase: "font",
                code: error.code,
                message: format!("字模生成失败：{}", error.message),
                diagnostic,
                results: hooks,
            }));
        }
    };
    diagnostics.extend(crate::fonts::diagnostics(&fonts));
    Ok(Ok(Prepared {
        hooks,
        fonts,
        diagnostics,
    }))
}

/// Options of one `build` request.
#[derive(Debug, Default, Clone, Copy)]
pub struct BuildRequest<'a> {
    pub clean: bool,
    /// Input digest a Keil check approved; the build refuses to start when inputs moved since.
    pub expected_input: Option<&'a str>,
    /// Attach the size report even below the Flash threshold.
    pub size: bool,
    /// `configure {prepare: true}` already ran the preparation phase. Honoured only together with
    /// `expected_input`, so a caller cannot skip hooks without pinning the inputs it prepared.
    pub prepared: bool,
}

/// New manifest fields are valid and the project's build files support them.
///
/// # Errors
///
/// Returns an error if `nodu.json` fields are invalid, if the project requires a build-files
/// upgrade, or if declared library paths are invalid or duplicated.
pub fn check_manifest(project: &Project) -> Outcome<()> {
    crate::manifest::validate(&project.manifest, &project.chip)?;
    crate::upgrade::require(project, &project.manifest)?;
    if !project.is_external() {
        crate::manifest::libraries(&project.root, &project.manifest)?;
    }
    Ok(())
}

/// Flash at or above this share of usable space adds the largest symbols and files to the result.
const SIZE_HINT_PERCENT: f64 = 80.0;

/// Configures, compiles, validates, and stores the firmware artifact for `project`.
///
/// # Errors
///
/// Returns an error if the build lock is busy, if manifest validation fails, if
/// `keilInputsChanged` is detected against `request.expected_input`, if running CMake/Ninja is
/// cancelled, times out, or fails to spawn, or if artifact layout/vector validation or storage
/// fails.
pub fn build(
    env: &Env<'_>,
    project: &Project,
    build_id: &str,
    request: &BuildRequest<'_>,
) -> Outcome<Value> {
    let BuildRequest {
        clean,
        expected_input,
        size,
        prepared,
    } = *request;
    let _lock = lock_build(project)?;
    let started = Instant::now();
    let current_path = project.state_dir().join("current-build.json");
    let _ = fs::remove_file(&current_path);
    check_manifest(project)?;
    let digest_initial = project.input_digest(env.toolkit)?;
    if expected_input.is_some_and(|expected| expected != digest_initial) {
        return Err(Failure::new(
            "keilInputsChanged",
            "Keil 检查后工程输入已变化，请重新编译。",
        ));
    }
    let mut parser = Parser::new(diag_context(project, env.toolkit), env.rules.clone());
    let mut output = String::new();

    let failed = |parser: Parser, output: &str, phase: &str| -> Value {
        let diagnostics = parser.finish();
        json!({"ok": false, "buildId": build_id, "phase": phase, "diagnostics": diagnostics,
               "errors": diagnostics.iter().filter(|d| d["severity"] == "error").count(),
               "warnings": diagnostics.iter().filter(|d| d["severity"] == "warning").count(),
               "output": process::tail(output, 16_000), "ms": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)})
    };

    // The preparation phase runs before configure so generated sources exist when CMake globs them.
    // When `prepared` is active, cleaning ran before `configure {prepare: true, clean: true}` so
    // hook/font outputs inside the build directory are preserved (contracts §2).
    let skip_prepare = prepared && expected_input.is_some();
    if clean && !skip_prepare {
        let _ = fs::remove_dir_all(project.build_dir());
    }
    let (hooks, fonts) = if skip_prepare {
        (Vec::new(), Vec::new())
    } else {
        match prepare(env, project, build_id, &mut output)? {
            Ok(done) => {
                for diagnostic in done.diagnostics {
                    parser.add(diagnostic);
                }
                (done.hooks, done.fonts)
            }
            Err(stopped) => {
                parser.add(stopped.diagnostic);
                let mut result = failed(parser, &output, stopped.phase);
                result["code"] = json!(stopped.code);
                result["message"] = json!(stopped.message);
                result["hooks"] = json!(stopped.results);
                return Ok(result);
            }
        }
    };
    let digest_before = if hooks.is_empty() && !fonts.iter().any(|f| f["changed"] == true) {
        digest_initial
    } else {
        project.input_digest(env.toolkit)?
    };

    if let Some(done) = ensure_configured(
        env,
        project,
        EnsureConfiguredOptions::default(),
        &mut parser,
        build_id,
    )? {
        output.push_str(&done.output);
        if !done.ok() {
            return Ok(failed(parser, &output, "configure"));
        }
    }
    if project.is_external() {
        // Never normalize an ELF left by an earlier, differently named target.
        for name in FILES {
            let _ = fs::remove_file(project.build_dir().join(name));
        }
    }
    let prior = crate::inputs::Inputs::read(project);
    let reuse = prior
        .as_ref()
        .is_some_and(|inputs| inputs.matches(&digest_before));
    let mut args = vec![
        "--build".to_string(),
        external_tool_path(&project.build_dir()),
    ];
    // A content change can leave Ninja's timestamp checks satisfied. Never
    // attribute those cached objects to new inputs. Keep incremental no-op builds.
    if !reuse && project.build_dir().join(".ninja_log").exists() {
        args.push("--clean-first".to_owned());
    }
    let done = run_tool(
        env,
        project,
        &args,
        BUILD_TIMEOUT,
        &mut parser,
        "build",
        build_id,
    )?;
    output.push_str(&done.output);
    if !done.ok() {
        return Ok(failed(parser, &output, "build"));
    }
    let mut inputs = crate::inputs::Inputs::capture(project, env.toolkit, &digest_before)?;
    let mut changed_during_build = reuse && prior.as_ref() != Some(&inputs);
    if !reuse && inputs.has_untracked_external(project, env.toolkit, prior.as_ref()) {
        // A newly discovered external dependency could have changed while GCC
        // was consuming it. Verify against a clean pass with a known baseline.
        if !args.iter().any(|flag| flag == "--clean-first") {
            args.push("--clean-first".to_owned());
        }
        let done = run_tool(
            env,
            project,
            &args,
            BUILD_TIMEOUT,
            &mut parser,
            "build",
            build_id,
        )?;
        output.push_str(&done.output);
        if !done.ok() {
            return Ok(failed(parser, &output, "build"));
        }
        let verified = crate::inputs::Inputs::capture(project, env.toolkit, &digest_before)?;
        changed_during_build = inputs != verified;
        inputs = verified;
    }
    let diagnostics = parser.finish();
    // Ninja prints the memory table only when it relinks; each preset keeps its own last table.
    let cached = project.state_dir().join(if project.preset() == "debug" {
        "capacity.json".to_string()
    } else {
        format!("capacity-{}.json", project.preset())
    });
    let mut capacity = diag::capacity(&output);
    if capacity.as_object().is_some_and(serde_json::Map::is_empty) {
        capacity = read_json(&cached).unwrap_or(capacity);
    } else {
        let _ = write_json(&cached, &capacity);
    }
    let capacity = crate::reserve::adjust_capacity(&capacity, crate::reserve::bytes(project));
    let digest_after = project.input_digest(env.toolkit)?;
    let stale = digest_after != digest_before || changed_during_build;
    if project.is_external() {
        normalize_external_artifacts(env.toolkit, project)?;
    }
    let artifact = store_artifact(env.toolkit, project, &digest_before, &capacity, build_id)?;
    let receipt = json!({
        "schema":1,"buildId":build_id,"project":project.root,"target":project.chip.id(),
        "configuration":project.preset(),"toolchain":env.toolkit.version(),
        "inputDigest":digest_before,"dependencyDigest":inputs.digest()?,
        "binarySha256":artifact["binarySha256"],"elfSha256":artifact["fileSha256"]["firmware.elf"],
        "bundle":artifact["bundleSha256"],"createdAt":iso_now()
    });
    if !stale {
        write_json(&crate::inputs::Inputs::path(project), &json!(inputs))?;
        write_json(
            &current_path,
            &json!({
                "bundle": artifact["bundleSha256"], "inputDigest": digest_before, "finishedAt": iso_now(),
                "binaryBytes": artifact["binaryBytes"], "capacity": capacity, "buildId": build_id,"receipt":receipt,
            }),
        )?;
    }
    prune_artifacts(project);
    let mut result = json!({
        "ok": true, "buildId": build_id, "stale": stale, "diagnostics": diagnostics,
        "errors": 0, "warnings": diagnostics.iter().filter(|d| d["severity"] == "warning").count(),
        "capacity": capacity, "artifact": artifact, "receipt":receipt, "ms": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        "output": process::tail(&output, 16_000), "hooks": hooks, "fonts": fonts, "prepared": skip_prepare,
    });
    let crowded = capacity
        .pointer("/FLASH/percent")
        .and_then(Value::as_f64)
        .is_some_and(|p| p >= SIZE_HINT_PERCENT);
    if size || crowded {
        let dir = project
            .state_dir()
            .join("artifacts")
            .join(artifact["bundleSha256"].as_str().unwrap_or_default());
        match crate::size::report(env.toolkit, project, &dir, Some(&capacity), 5) {
            Ok(report) => result["size"] = report,
            Err(error) => {
                result["sizeError"] = json!({"code": error.code, "message": error.message});
            }
        }
    }
    Ok(result)
}

// CubeMX names its ELF after the project. Normalize only generated output.
fn normalize_external_artifacts(toolkit: &Toolkit, project: &Project) -> Outcome<()> {
    let dir = project.build_dir();
    let elfs: Vec<PathBuf> = fs::read_dir(&dir)
        .map_err(|e| Failure::io("读取外部工程产物", &e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.extension().is_some_and(|e| e == "elf")
                && p.file_name().is_some_and(|n| n != "firmware.elf")
        })
        .collect();
    if elfs.len() > 1 {
        return Err(Failure::new(
            "ambiguousArtifact",
            "外部工程生成了多个 ELF，无法确定下载目标。",
        ));
    }
    let elf = elfs
        .first()
        .cloned()
        .unwrap_or_else(|| dir.join("firmware.elf"));
    if !elf.is_file() {
        return Err(Failure::new(
            "missingArtifact",
            "外部工程没有生成 ELF 文件。",
        ));
    }
    if elf != dir.join("firmware.elf") {
        fs::copy(&elf, dir.join("firmware.elf")).map_err(|e| Failure::io("复制 ELF", &e))?;
    }
    for (format, extension) in [("binary", "bin"), ("ihex", "hex")] {
        let result = std::process::Command::new(toolkit.gcc_tool("objcopy"))
            .arg("-O")
            .arg(format)
            .arg(external_tool_path(&elf))
            .arg(external_tool_path(
                &dir.join(format!("firmware.{extension}")),
            ))
            .env_clear()
            .envs(toolkit.child_env())
            .output()
            .map_err(|e| Failure::io("转换外部工程产物", &e))?;
        if !result.status.success() {
            return Err(Failure::new(
                "objcopy",
                String::from_utf8_lossy(&result.stderr).to_string(),
            ));
        }
    }
    let map = elf.with_extension("map");
    if map.is_file() && map != dir.join("firmware.map") {
        fs::copy(map, dir.join("firmware.map")).map_err(|e| Failure::io("复制 MAP", &e))?;
    }
    if !dir.join("firmware.map").is_file() {
        return Err(Failure::new(
            "missingArtifact",
            "请在外部工程链接选项中启用 -Wl,-Map=<工程名>.map 后重新编译。",
        ));
    }
    Ok(())
}

/// Same digest P0 used: SHA-256 of Python's `json.dumps(hashes, sort_keys=True)`.
pub fn bundle_digest(hashes: &[(String, String)]) -> String {
    let mut sorted = hashes.to_vec();
    sorted.sort();
    let body: Vec<String> = sorted
        .iter()
        .map(|(k, v)| format!("\"{k}\": \"{v}\""))
        .collect();
    sha256_hex(format!("{{{}}}", body.join(", ")).as_bytes())
}

fn tool_output(toolkit: &Toolkit, tool: &str, args: &[&str]) -> String {
    std::process::Command::new(toolkit.gcc_tool(tool))
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// objcopy's flat binary contains loadable section contents at their LMA, including
/// initialized RAM data whose VMA is in RAM but whose initial bytes live in Flash.
fn validate_flash_loads(
    sections: &str,
    flash_base: u64,
    flash_size: u64,
    binary_bytes: u64,
) -> Outcome<u64> {
    let invalid = |message: &str| Failure::new("flashLayout", message);
    let flash_end = flash_base
        .checked_add(flash_size)
        .ok_or_else(|| invalid("芯片 Flash 地址范围无效。"))?;
    if binary_bytes < 8 || binary_bytes > flash_size {
        return Err(invalid("BIN 大小超出当前芯片的可烧写范围。"));
    }
    let header = Regex::new(r"^\s*\d+\s+(\S+)\s+([0-9a-fA-F]+)\s+([0-9a-fA-F]+)\s+([0-9a-fA-F]+)\s+([0-9a-fA-F]+)\s+2\*\*\d+\s*$").expect("regex");
    let mut pending: Option<(String, u64, u64)> = None;
    let mut loads = Vec::new();
    for line in sections.lines() {
        if let Some(capture) = header.captures(line) {
            if pending.is_some() {
                return Err(invalid("ELF 段信息不完整，无法确认烧写地址。"));
            }
            let size =
                u64::from_str_radix(&capture[2], 16).map_err(|_| invalid("ELF 段大小无效。"))?;
            let lma =
                u64::from_str_radix(&capture[4], 16).map_err(|_| invalid("ELF 加载地址无效。"))?;
            pending = Some((capture[1].to_string(), size, lma));
            continue;
        }
        if let Some((name, size, lma)) = pending.take() {
            let flags: Vec<&str> = line.trim().split(',').map(str::trim).collect();
            if flags.first().is_none_or(|flag| flag.is_empty()) {
                return Err(invalid("ELF 段属性为空，无法确认烧写地址。"));
            }
            if size == 0 || !flags.contains(&"LOAD") {
                continue;
            }
            if !flags.contains(&"CONTENTS") || !flags.contains(&"ALLOC") {
                return Err(invalid(
                    "ELF 加载段缺少内容或分配属性，无法转换为当前烧写格式。",
                ));
            }
            let end = lma
                .checked_add(size)
                .ok_or_else(|| invalid("ELF 加载地址溢出。"))?;
            if lma < flash_base || end > flash_end {
                return Err(Failure::new(
                    "flashLayout",
                    format!(
                        "ELF 段 {name} 的加载范围 0x{lma:08x}–0x{end:08x} 超出当前芯片 Flash。检查链接脚本中的加载地址。"
                    ),
                ));
            }
            loads.push((lma, end));
        } else if line.split(',').any(|flag| flag.trim() == "LOAD") {
            return Err(invalid("无法解析 ELF 加载段，未使用默认地址继续烧写。"));
        }
    }
    if pending.is_some() || loads.is_empty() {
        return Err(invalid("ELF 没有完整的 Flash 加载段，无法生成可烧写产物。"));
    }
    loads.sort_unstable();
    let first = loads[0].0;
    if first != flash_base {
        return Err(Failure::new(
            "flashLayout",
            format!(
                "ELF 最低加载地址为 0x{first:08x}，当前 BIN 烧写地址固定为 0x{flash_base:08x}。请先适配 Bootloader 偏移布局，再重新编译。"
            ),
        ));
    }
    let mut end = first;
    for (start, next_end) in loads {
        if start < end {
            return Err(invalid("ELF 加载段互相重叠，无法确认平面 BIN 的地址映射。"));
        }
        end = next_end;
    }
    if end - first != binary_bytes {
        return Err(invalid(
            "BIN 长度与 ELF 加载地址跨度不一致，请检查 objcopy 和链接脚本设置。",
        ));
    }
    Ok(first)
}

fn check_flash_layout(
    toolkit: &Toolkit,
    elf: &Path,
    binary: &Path,
    project: &Project,
) -> Outcome<u64> {
    let bytes = fs::metadata(binary)
        .map_err(|error| Failure::io("读取 BIN 大小", &error))?
        .len();
    let file = external_tool_path(elf);
    let output = std::process::Command::new(toolkit.gcc_tool("objdump"))
        .args(["-h", &file])
        .env_clear()
        .envs(toolkit.child_env())
        .output()
        .map_err(|error| Failure::io("检查 ELF 加载地址", &error))?;
    if !output.status.success() {
        return Err(Failure::new("flashLayout", "无法读取 ELF 加载地址，请检查工具包后重新编译。")
            .with_detail(json!({"output": String::from_utf8_lossy(&output.stderr).chars().take(4000).collect::<String>()})));
    }
    validate_flash_loads(
        &String::from_utf8_lossy(&output.stdout),
        project.chip.flash_base(),
        project.chip.flash_size(),
        bytes,
    )
}

fn store_artifact(
    toolkit: &Toolkit,
    project: &Project,
    input_digest: &str,
    capacity: &Value,
    build_id: &str,
) -> Outcome<Value> {
    let build_dir = project.build_dir();
    let flash_start = check_flash_layout(
        toolkit,
        &build_dir.join("firmware.elf"),
        &build_dir.join("firmware.bin"),
        project,
    )?;
    crate::reserve::check_image(
        project,
        fs::metadata(build_dir.join("firmware.bin")).map_or(0, |m| m.len()),
    )?;
    let mut hashes = Vec::new();
    for name in FILES {
        let path = build_dir.join(name);
        let digest = sha256_file(&path).map_err(|e| Failure::io(&format!("读取 {name}"), &e))?;
        hashes.push((name.to_string(), digest));
    }
    let bundle = bundle_digest(&hashes);
    let dir = project.state_dir().join("artifacts").join(&bundle);
    let bin = fs::read(build_dir.join("firmware.bin"))
        .map_err(|e| Failure::io("读取 firmware.bin", &e))?;
    if bin.len() < 8 {
        return Err(Failure::new(
            "badArtifact",
            "firmware.bin 太小，不是有效的程序。",
        ));
    }
    let word = |i: usize| {
        u64::from(u32::from_le_bytes([
            bin[i],
            bin[i + 1],
            bin[i + 2],
            bin[i + 3],
        ]))
    };
    let (stack, reset) = (word(0), word(4));
    let chip = &project.chip;
    let elf = build_dir.join("firmware.elf");
    let elf_text = external_tool_path(&elf);
    let attributes = tool_output(toolkit, "readelf", &["-A", &elf_text]);
    let cpu = Regex::new(r#"Tag_CPU_name: "([^"]+)""#)
        .expect("regex")
        .captures(&attributes)
        .map(|c| c[1].to_string())
        .unwrap_or_default();
    let expected_cpu = chip.elf_cpu();
    if !expected_cpu.is_empty() && !cpu.eq_ignore_ascii_case(expected_cpu) {
        return Err(Failure::new(
            "archMismatch",
            format!(
                "程序是为 Arm {cpu} 编译的，但 nodu.json 的芯片 {} 需要 {expected_cpu}。检查 CMake 中的 -mcpu 是否被改过。",
                chip.name()
            ),
        ));
    }
    let stack_in_ram = chip
        .spec()
        .all_ram_regions()
        .any(|r| stack >= r.base() && stack <= r.end());
    if !stack_in_ram {
        return Err(Failure::new(
            "badArtifact",
            format!("初始栈指针 0x{stack:08x} 不在 RAM 内。检查链接脚本。"),
        ));
    }
    if reset & 1 == 0 || reset < chip.flash_base() || reset >= chip.flash_base() + chip.flash_size()
    {
        return Err(Failure::new(
            "badArtifact",
            format!("复位向量 0x{reset:08x} 不在 Flash 内。检查启动文件与链接脚本。"),
        ));
    }
    let symbols = tool_output(toolkit, "nm", &[&elf_text]);
    crate::reserve::check_symbol(project, &symbols)?;
    let tick = Regex::new(r"(?m)^([0-9a-fA-F]{8}) [bBdD] uwTick$")
        .expect("regex")
        .captures(&symbols)
        .and_then(|c| u64::from_str_radix(&c[1], 16).ok());
    let mut record = json!({
        "schema": 1, "bundleSha256": bundle, "buildId": build_id, "createdAt": iso_now(), "createdMs": millis_now(),
        "project": project.name(), "mcu": chip.id(), "board": project.board.reference(),
        "binaryBytes": bin.len(), "binarySha256": hashes.iter().find(|(k, _)| k == "firmware.bin").map(|(_, v)| v.clone()),
        "fileSha256": hashes.iter().map(|(k, v)| (k.clone(), json!(v))).collect::<serde_json::Map<_, _>>(),
        "initialStack": format!("0x{stack:08x}"), "resetVector": format!("0x{reset:08x}"), "flashStart": format!("0x{flash_start:08x}"),
        "elfCpu": cpu, "tickAddress": tick, "capacity": capacity, "inputDigest": input_digest,
        "toolkit": toolkit.version(), "sdk": project.manifest.get("sdk"),
        "erase": crate::reserve::erase_plan(project, bin.len() as u64),
    });
    let reserve = crate::reserve::status(project);
    if !reserve.is_null() {
        record["reserve"] = reserve;
    }
    // An existing bundle directory is reused only if every file still matches.
    let intact = dir.join("artifact.json").is_file()
        && hashes.iter().all(|(name, digest)| {
            sha256_file(&dir.join(name)).ok().as_deref() == Some(digest.as_str())
        });
    if !intact {
        if dir.exists() {
            make_writable(&dir);
            let _ = fs::remove_dir_all(&dir);
        }
        fs::create_dir_all(&dir).map_err(|e| Failure::io("创建产物目录", &e))?;
        for name in FILES {
            let target = dir.join(name);
            fs::copy(build_dir.join(name), &target)
                .map_err(|e| Failure::io(&format!("保存 {name}"), &e))?;
            if let Ok(meta) = fs::metadata(&target) {
                let mut perms = meta.permissions();
                perms.set_readonly(true);
                let _ = fs::set_permissions(&target, perms);
            }
        }
        write_json(&dir.join("artifact.json"), &record)?;
    }
    Ok(record)
}

fn prune_artifacts(project: &Project) {
    let root = project.state_dir().join("artifacts");
    let Ok(entries) = fs::read_dir(&root) else {
        return;
    };
    let mut all: Vec<(u64, PathBuf)> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| {
            let created = read_json(&e.path().join("artifact.json"))
                .ok()
                .and_then(|v| v.get("createdMs").and_then(Value::as_u64))
                .unwrap_or(0);
            (created, e.path())
        })
        .collect();
    all.sort_by_key(|(created, _)| std::cmp::Reverse(*created));
    let keep = read_json(&project.state_dir().join("current-build.json"))
        .ok()
        .and_then(|v| v.get("bundle").and_then(Value::as_str).map(str::to_string));
    for (_, path) in all.into_iter().skip(KEEP_ARTIFACTS) {
        if keep.as_deref() == path.file_name().and_then(|n| n.to_str()) {
            continue;
        }
        make_writable(&path);
        let _ = fs::remove_dir_all(&path);
    }
}

fn make_writable(dir: &Path) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if let Ok(meta) = entry.metadata() {
            let mut perms = meta.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            let _ = fs::set_permissions(entry.path(), perms);
        }
    }
}

/// The artifact a download may use: current, not stale, files unmodified.
///
/// # Errors
///
/// Returns `noBuild` when no current build exists, `staleBuild` when inputs or `bundle` no
/// longer match `current-build.json`, `tampered` when artifact digests mismatch, or an error if
/// Flash layout, reserved-tail, or file I/O checks fail.
pub fn current_artifact(
    project: &Project,
    toolkit: &Toolkit,
    bundle: Option<&str>,
) -> Outcome<(Value, PathBuf)> {
    let current = read_json(&project.state_dir().join("current-build.json"))
        .map_err(|_| Failure::new("noBuild", "还没有成功编译的程序。先编译。"))?;
    let current_bundle = current
        .get("bundle")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if let Some(bundle) = bundle
        && bundle != current_bundle
    {
        return Err(Failure::new(
            "staleBuild",
            "要下载的程序不是最近一次编译的结果。重新编译后再下载。",
        ));
    }
    if !crate::inputs::fresh(project, &current, &project.input_digest(toolkit)?) {
        return Err(Failure::new(
            "staleBuild",
            "编译之后文件有修改。重新编译后再下载。",
        ));
    }
    let dir = project.state_dir().join("artifacts").join(&current_bundle);
    let mut record = read_json(&dir.join("artifact.json"))?;
    let mut hashes = Vec::new();
    for name in FILES {
        let digest =
            sha256_file(&dir.join(name)).map_err(|e| Failure::io(&format!("读取 {name}"), &e))?;
        if record
            .get("fileSha256")
            .and_then(|m| m.get(name))
            .and_then(Value::as_str)
            != Some(digest.as_str())
        {
            return Err(Failure::new(
                "tampered",
                format!("产物 {name} 在编译后被修改过，拒绝下载。重新编译。"),
            ));
        }
        hashes.push((name.to_string(), digest));
    }
    if bundle_digest(&hashes) != current_bundle
        || current["receipt"]["bundle"] != current_bundle
        || current["receipt"]["binarySha256"] != record["fileSha256"]["firmware.bin"]
        || current["receipt"]["elfSha256"] != record["fileSha256"]["firmware.elf"]
        || current["receipt"]["buildId"] != current["buildId"]
    {
        return Err(Failure::new(
            "tampered",
            "产物摘要不一致，拒绝下载。重新编译。",
        ));
    }
    // Revalidate older cached artifacts too. Their record may predate this check.
    check_flash_layout(
        toolkit,
        &dir.join("firmware.elf"),
        &dir.join("firmware.bin"),
        project,
    )?;
    crate::reserve::check_image(
        project,
        fs::metadata(dir.join("firmware.bin")).map_or(0, |m| m.len()),
    )?;
    // A byte-identical cached bundle can have been produced by several distinct builds.
    record["buildId"] = current["buildId"].clone();
    record["binarySha256"] = current["receipt"]["binarySha256"].clone();
    record["bundleSha256"] = current["bundle"].clone();
    Ok((record, dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dacir_memory_output_invalidates_only_its_old_configuration() {
        let root = tempfile::tempdir().unwrap();
        let catalog = crate::catalog::Catalog::new(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scope-extension/resources/stm32"),
        );
        let mut project = Project {
            root: root.path().to_owned(),
            manifest: json!({}),
            chip: catalog.chip("STM32F103C8Tx").unwrap(),
            board: crate::catalog::Board {
                value: json!({}),
                dir: root.path().to_owned(),
            },
        };
        let toolkit = Toolkit {
            root: root.path().join("tools"),
            manifest: json!({"version":"test"}),
        };
        let old_stamp = configure_stamp(&project, &toolkit);
        assert!(old_stamp.get("linkerFlagsInit").is_none());
        for build in [
            json!({"external":true}),
            json!({"external":true,"adapter":"nodu-hal-f103-72mhz-v1"}),
            json!({"external":false,"adapter":"dacir-directory-v1"}),
        ] {
            project.manifest["build"] = build;
            assert_eq!(configure_stamp(&project, &toolkit), old_stamp);
        }
        project.manifest["build"] = json!({"external":true,"adapter":"dacir-directory-v1"});
        let stamp = configure_stamp(&project, &toolkit);
        assert_ne!(stamp, old_stamp);
        assert_eq!(stamp["linkerFlagsInit"], "-Wl,--print-memory-usage");
        assert_eq!(configure_stamp(&project, &toolkit), stamp);
        project.manifest["build"]["preset"] = json!("release");
        let release = configure_stamp(&project, &toolkit);
        assert_ne!(release, stamp);
        assert_eq!(release["linkerFlagsInit"], stamp["linkerFlagsInit"]);
    }

    fn section(index: usize, name: &str, size: u64, vma: u64, lma: u64, flags: &str) -> String {
        format!(
            " {index} {name} {size:08x} {vma:08x} {lma:08x} 00001000 2**2\n                  {flags}\n"
        )
    }

    #[test]
    fn flash_loads_include_initialized_ram_lma_and_ignore_noload_sections() {
        let text = section(
            0,
            ".isr_vector",
            0x100,
            0x0800_0000,
            0x0800_0000,
            "CONTENTS, ALLOC, LOAD, READONLY, DATA",
        ) + &section(
            1,
            ".data",
            0x20,
            0x2000_0000,
            0x0800_0100,
            "CONTENTS, ALLOC, LOAD, DATA",
        ) + &section(2, ".bss", 0x500, 0x2000_0020, 0x0800_0120, "ALLOC")
            + &section(
                3,
                ".debug_info",
                0x300,
                0,
                0,
                "CONTENTS, READONLY, DEBUGGING, OCTETS",
            );
        assert_eq!(
            validate_flash_loads(&text, 0x0800_0000, 0x1_0000, 0x120).unwrap(),
            0x0800_0000
        );
        // A smaller application region can leave the top of the physical Flash untouched.
        assert_eq!(
            validate_flash_loads(&text, 0x0800_0000, 0xf800, 0x120).unwrap(),
            0x0800_0000
        );
    }

    #[test]
    fn flash_loads_reject_bootloader_offset_even_with_an_in_range_reset_vector() {
        let text = section(
            0,
            ".isr_vector",
            0x200,
            0x0800_4000,
            0x0800_4000,
            "CONTENTS, ALLOC, LOAD, READONLY, DATA",
        );
        let error = validate_flash_loads(&text, 0x0800_0000, 0x1_0000, 0x200).unwrap_err();
        assert_eq!(error.code, "flashLayout");
        assert!(error.message.contains("0x08004000"));
    }

    #[test]
    fn flash_loads_reject_out_of_range_data_and_overlapping_sections() {
        let first = section(
            0,
            ".text",
            0x100,
            0x0800_0000,
            0x0800_0000,
            "CONTENTS, ALLOC, LOAD, READONLY, CODE",
        );
        for data in [
            section(
                1,
                ".data",
                0x20,
                0x2000_0000,
                0x2000_0000,
                "CONTENTS, ALLOC, LOAD, DATA",
            ),
            section(
                1,
                ".data",
                0x20,
                0x2000_0000,
                0x0800_fff0,
                "CONTENTS, ALLOC, LOAD, DATA",
            ),
            section(
                1,
                ".data",
                0x20,
                0x2000_0000,
                0x0800_0080,
                "CONTENTS, ALLOC, LOAD, DATA",
            ),
        ] {
            assert_eq!(
                validate_flash_loads(&(first.clone() + &data), 0x0800_0000, 0x1_0000, 0x120)
                    .unwrap_err()
                    .code,
                "flashLayout"
            );
        }
    }

    #[test]
    fn flash_loads_reject_empty_malformed_and_inconsistent_binary_layouts() {
        for text in [
            "",
            "tool failed",
            " CONTENTS, ALLOC, LOAD",
            " 0 .text invalid 08000000 08000000 00001000 2**2\nCONTENTS, ALLOC, LOAD",
        ] {
            assert!(validate_flash_loads(text, 0x0800_0000, 0x1_0000, 0x100).is_err());
        }
        let text = section(
            0,
            ".text",
            0x100,
            0x0800_0000,
            0x0800_0000,
            "CONTENTS, ALLOC, LOAD, READONLY, CODE",
        );
        for size in [0, 7, 0x80, 0x200, 0x1_0001] {
            assert!(validate_flash_loads(&text, 0x0800_0000, 0x1_0000, size).is_err());
        }
    }

    #[test]
    fn flash_loads_accept_explicit_gaps_represented_by_binary_padding() {
        let text = section(
            0,
            ".isr_vector",
            0x100,
            0x0800_0000,
            0x0800_0000,
            "CONTENTS, ALLOC, LOAD, READONLY, DATA",
        ) + &section(
            1,
            ".text",
            0x100,
            0x0800_0200,
            0x0800_0200,
            "CONTENTS, ALLOC, LOAD, READONLY, CODE",
        );
        assert_eq!(
            validate_flash_loads(&text, 0x0800_0000, 0x1_0000, 0x300).unwrap(),
            0x0800_0000
        );
    }

    #[cfg(unix)]
    #[test]
    fn cached_artifact_rechecks_real_layout_and_rejects_objdump_failure() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        fs::create_dir(&root).unwrap();
        let catalog = crate::catalog::Catalog::new(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scope-extension/resources/stm32"),
        );
        let project = Project {
            root: root.clone(),
            manifest: json!({}),
            chip: catalog.chip("STM32F103C8Tx").unwrap(),
            board: crate::catalog::Board {
                value: json!({}),
                dir: root,
            },
        };
        let toolkit = Toolkit {
            root: temp.path().join("tools"),
            manifest: json!({"version": "test"}),
        };
        let executable = toolkit.gcc_tool("objdump");
        fs::create_dir_all(executable.parent().unwrap()).unwrap();
        let bytes = b"test-elf-or-bin!";
        let hashes: Vec<(String, String)> = FILES
            .iter()
            .map(|name| ((*name).to_string(), sha256_hex(bytes)))
            .collect();
        let bundle = bundle_digest(&hashes);
        let directory = project.state_dir().join("artifacts").join(&bundle);
        fs::create_dir_all(&directory).unwrap();
        for name in FILES {
            fs::write(directory.join(name), bytes).unwrap();
        }
        write_json(&directory.join("artifact.json"), &json!({"fileSha256": hashes.iter().map(|(name, hash)| (name.clone(), json!(hash))).collect::<serde_json::Map<_, _>>()})).unwrap();
        let source = project.input_digest(&toolkit).unwrap();
        let deps = crate::inputs::Inputs::path(&project);
        write_json(&deps, &json!({"source":source,"files":{}})).unwrap();
        let digest = crate::inputs::Inputs::read(&project)
            .unwrap()
            .digest()
            .unwrap();
        write_json(
            &project.state_dir().join("current-build.json"),
            &json!({"bundle":bundle, "inputDigest":source,"receipt":{"dependencyDigest":digest,"bundle":bundle,"binarySha256":sha256_hex(bytes),"elfSha256":sha256_hex(bytes)}}),
        )
        .unwrap();
        let output = |base| {
            format!(
                "#!/bin/sh\ncat <<'SECTIONS'\n{}SECTIONS\n",
                section(
                    0,
                    ".text",
                    bytes.len() as u64,
                    base,
                    base,
                    "CONTENTS, ALLOC, LOAD, READONLY, CODE"
                )
            )
        };
        fs::write(&executable, output(0x0800_0000)).unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(current_artifact(&project, &toolkit, None).is_ok());
        fs::write(&executable, output(0x0800_4000)).unwrap();
        assert_eq!(
            current_artifact(&project, &toolkit, None).unwrap_err().code,
            "flashLayout"
        );
        fs::write(&executable, "#!/bin/sh\nexit 3\n").unwrap();
        assert_eq!(
            current_artifact(&project, &toolkit, None).unwrap_err().code,
            "flashLayout"
        );
    }

    #[test]
    fn bundle_digest_matches_p0_record() {
        // tools/stm32-p0/evidence/f103c8-artifact.json
        let hashes = vec![
            (
                "firmware.elf".to_string(),
                "302271a39d0bf35a5c77270724e9dabb7147d075fc847c3ac333aa9efb36b36d".to_string(),
            ),
            (
                "firmware.bin".to_string(),
                "fa7b5878122e240ac4d058b93f94a6df554cec7c72ba090371a6672069b03f95".to_string(),
            ),
            (
                "firmware.hex".to_string(),
                "0018fd3746ce341048831921f7acfa619b1546b48cfc1afa3d961fa0cf1636fd".to_string(),
            ),
            (
                "firmware.map".to_string(),
                "0a96579b1781014d824c621ee8fa61b431f4cbf69696095e1d2fcae8e4695ea3".to_string(),
            ),
        ];
        assert_eq!(
            bundle_digest(&hashes),
            "5d11bde3208123c07be1f1365721d4e9c6cd0f6c12a106fd46306c98fce052e0"
        );
    }
}
