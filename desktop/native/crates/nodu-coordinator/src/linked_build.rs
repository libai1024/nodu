// SPDX-License-Identifier: MIT
//! DACIR linked Studio project input canonicalization, recipe verification, snapshot builds, and handoff.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Condvar, Mutex, OnceLock};

use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::digest::{canonical_json, cmp_utf16, read_json, sha256_hex};
use crate::error::RpcFailure;

const MAX_LINKED_INPUT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_LINKED_INPUT_FILES: usize = 10_000;
const MAX_SAFE_JS_INTEGER: i64 = 9_007_199_254_740_991;

const SOURCE_DIRS: [&str; 11] = [
    "src",
    "include",
    "drivers",
    "nodu-support",
    "cmake",
    "Core",
    "App",
    "Board",
    "Drivers",
    "Startup",
    "Linker",
];

const SOURCE_FILES: [&str; 3] = ["CMakeLists.txt", "CMakePresets.json", "nodu.lock.json"];

#[derive(Debug, Deserialize)]
struct ProfilesCatalog {
    profiles: Vec<ProfileRecipe>,
    hal72: BTreeMap<String, Hal72Expected>,
}

#[derive(Debug, Deserialize)]
struct ProfileRecipe {
    #[serde(rename = "cmakeSHA256")]
    cmake_sha256: String,
    #[serde(rename = "toolchainSHA256")]
    toolchain_sha256: String,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Hal72Expected {
    Single(String),
    Multiple(Vec<String>),
}

impl Hal72Expected {
    fn contains(&self, digest: &str) -> bool {
        match self {
            Self::Single(s) => s == digest,
            Self::Multiple(list) => list.iter().any(|s| s == digest),
        }
    }
}

/// Collected deterministic snapshot inputs and hashes for a linked Studio project (`service.cjs:330-363`).
#[derive(Debug)]
pub(crate) struct LinkedInputs {
    pub(crate) files: BTreeMap<String, Vec<u8>>,
    pub(crate) hashes: BTreeMap<String, String>,
    pub(crate) digest: String,
}

/// Canonicalizes `nodu.json` or `studio.project.json` for deterministic linked input hashing
/// (`service.cjs:313-323` `canonicalInput`).
pub(crate) fn canonical_input(name: &str, raw_bytes: &[u8]) -> Result<Vec<u8>, RpcFailure> {
    if name == "nodu.json" {
        let value: Value =
            serde_json::from_slice(raw_bytes).map_err(|e| RpcFailure::internal(e.to_string()))?;
        let Some(obj) = value.as_object() else {
            return Err(RpcFailure::internal("nodu.json 格式无效。"));
        };
        let mut kept = Map::new();
        for key in ["schema", "kind", "target", "sdk", "build"] {
            if let Some(val) = obj.get(key) {
                kept.insert(key.to_owned(), val.clone());
            }
        }
        if let Some(reserve) = obj
            .get("flash")
            .and_then(Value::as_object)
            .and_then(|f| f.get("reserveTailKiB"))
            .and_then(Value::as_i64)
            && reserve > 0
            && reserve <= MAX_SAFE_JS_INTEGER
        {
            kept.insert("flash".to_owned(), json!({ "reserveTailKiB": reserve }));
        }
        let sorted = canonical_json(&Value::Object(kept));
        return serde_json::to_vec(&sorted).map_err(|e| RpcFailure::internal(e.to_string()));
    }

    if name == "studio.project.json" {
        let value: Value =
            serde_json::from_slice(raw_bytes).map_err(|e| RpcFailure::internal(e.to_string()))?;
        let mcu = non_empty_str(value.get("mcu"))
            .or_else(|| non_empty_str(value.get("target").and_then(|t| t.get("mcu"))))
            .unwrap_or("STM32F103C8T6");
        let clock_hz = non_zero_value(value.get("clockHz"))
            .or_else(|| non_zero_value(value.get("target").and_then(|t| t.get("clockHz"))))
            .unwrap_or_else(|| json!(72_000_000));
        let config_header = non_empty_str(value.get("build").and_then(|b| b.get("configHeader")))
            .unwrap_or("include/config.h");
        let normalized = json!({
            "mcu": mcu,
            "clockHz": clock_hz,
            "build": {
                "configHeader": config_header,
            },
        });
        let sorted = canonical_json(&normalized);
        return serde_json::to_vec(&sorted).map_err(|e| RpcFailure::internal(e.to_string()));
    }

    Ok(raw_bytes.to_vec())
}

fn non_empty_str(val: Option<&Value>) -> Option<&str> {
    val.and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn non_zero_value(val: Option<&Value>) -> Option<Value> {
    match val {
        None | Some(Value::Null | Value::Bool(false)) => None,
        Some(Value::Number(n)) if n.as_i64() == Some(0) || n.as_f64() == Some(0.0) => None,
        Some(Value::String(s)) if s.is_empty() => None,
        Some(other) => Some(other.clone()),
    }
}

/// Rejects `build.hooks` and `fonts` in linked snapshot builds (`service.cjs:327-329`).
pub(crate) fn refuse_linked_preparation(manifest: &Value) -> Result<(), RpcFailure> {
    let hooks_val = manifest.get("build").and_then(|b| b.get("hooks"));
    let has_hooks = match hooks_val {
        Some(Value::Array(arr)) => !arr.is_empty(),
        Some(Value::Object(obj)) => obj
            .get("preBuild")
            .and_then(Value::as_array)
            .is_some_and(|arr| !arr.is_empty()),
        _ => false,
    };
    let has_fonts = manifest
        .get("fonts")
        .and_then(Value::as_array)
        .is_some_and(|arr| !arr.is_empty());
    if has_hooks || has_fonts {
        return Err(RpcFailure::new(
            "linkedPrepareUnsupported",
            "联动工程在共同服务的快照目录中编译，不会执行 build.hooks 编译前钩子，也不会生成 fonts 字模。请从 nodu.json 移除这两项（生成的文件可以保留在工程中）。",
        ));
    }
    Ok(())
}

/// Collects and validates all source files, manifests, and recipe digests for a linked Studio project
/// (`service.cjs:330-363` `inputs`).
pub(crate) fn collect_linked_inputs(
    project: &Path,
    core_root: &Path,
) -> Result<LinkedInputs, RpcFailure> {
    let manifest_path = project.join("nodu.json");
    let manifest: Value = read_json(&manifest_path).map_err(RpcFailure::from)?;
    refuse_linked_preparation(&manifest)?;

    let mut extra: Vec<Value> = Vec::new();
    if let Some(libs) = manifest
        .get("build")
        .and_then(|b| b.get("libraries"))
        .and_then(Value::as_object)
    {
        if let Some(scan) = libs.get("scan").and_then(Value::as_array) {
            extra.extend(scan.iter().cloned());
        }
        if let Some(items) = libs.get("items").and_then(Value::as_array) {
            for item in items {
                extra.push(item.get("path").cloned().unwrap_or(Value::Null));
            }
        }
    }
    if let Some(inc) = manifest
        .get("build")
        .and_then(|b| b.get("includeDirs"))
        .and_then(Value::as_array)
    {
        extra.extend(inc.iter().cloned());
    }

    let mut extra_dirs = Vec::with_capacity(extra.len());
    for raw_dir in &extra {
        let Some(dir_str) = raw_dir.as_str() else {
            return Err(RpcFailure::new(
                "badManifest",
                format!("nodu.json 中的库或头文件目录无效：{raw_dir}"),
            ));
        };
        if !is_valid_extra_dir(dir_str) {
            return Err(RpcFailure::new(
                "badManifest",
                format!("nodu.json 中的库或头文件目录无效：{dir_str}"),
            ));
        }
        extra_dirs.push(dir_str.to_owned());
    }

    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut total_bytes: u64 = 0;
    let mut walked: Vec<String> = Vec::new();

    let mut roots: Vec<String> = SOURCE_DIRS
        .iter()
        .chain(SOURCE_FILES.iter())
        .map(|&s| s.to_owned())
        .collect();
    roots.extend(extra_dirs);

    for name in roots {
        let already_covered = walked
            .iter()
            .any(|done| name == *done || name.starts_with(&format!("{done}/")));
        if already_covered {
            continue;
        }
        let candidate = project.join(&name);
        if fs::symlink_metadata(&candidate).is_err() {
            continue;
        }
        walked.push(name.clone());
        walk_project_entry(project, &name, &mut files, &mut total_bytes)?;
    }

    let manifest_raw = fs::read(&manifest_path)
        .map_err(|e| RpcFailure::internal(format!("读取 nodu.json 失败：{e}")))?;
    files.insert(
        "nodu.json".to_owned(),
        canonical_input("nodu.json", &manifest_raw)?,
    );

    let studio_path = project.join("studio.project.json");
    let studio_raw = fs::read(&studio_path)
        .map_err(|e| RpcFailure::internal(format!("读取 studio.project.json 失败：{e}")))?;
    let studio: Value = serde_json::from_slice(&studio_raw)
        .map_err(|e| RpcFailure::internal(format!("解析 studio.project.json 失败：{e}")))?;
    files.insert(
        "studio.project.json".to_owned(),
        canonical_input("studio.project.json", &studio_raw)?,
    );

    let studio_mcu = non_empty_str(studio.get("mcu"))
        .or_else(|| non_empty_str(studio.get("target").and_then(|t| t.get("mcu"))));
    let studio_clock = non_zero_value(studio.get("clockHz"))
        .or_else(|| non_zero_value(studio.get("target").and_then(|t| t.get("clockHz"))))
        .and_then(|v| v.as_u64());
    if studio_mcu != Some("STM32F103C8T6") || studio_clock != Some(72_000_000) {
        return Err(RpcFailure::new(
            "unsupportedTarget",
            "Studio 目标须为 STM32F103C8T6 / 72 MHz。",
        ));
    }
    let nodu_mcu = manifest
        .get("target")
        .and_then(|t| t.get("mcu"))
        .and_then(Value::as_str);
    if nodu_mcu != Some("STM32F103C8Tx") {
        return Err(RpcFailure::new(
            "unsupportedTarget",
            "联动仅支持 STM32F103C8。",
        ));
    }
    let adapter = manifest
        .get("build")
        .and_then(|b| b.get("adapter"))
        .and_then(Value::as_str);
    let build_clock = match manifest.get("build").and_then(|b| b.get("clockHz")) {
        None | Some(Value::Null) => Some(72_000_000_u64),
        Some(v) => v.as_u64(),
    };
    if !matches!(
        adapter,
        Some("dacir-directory-v1" | "nodu-hal-f103-72mhz-v1")
    ) || build_clock != Some(72_000_000)
    {
        return Err(RpcFailure::new(
            "migrationRequired",
            "请先启用 STM32F103 / 72 MHz 联动配置。",
        ));
    }

    verify_linked_recipe(adapter, &files, core_root)?;

    // Compute `hashes` and `digest` in exact UTF-16 key order (`service.cjs:361-362`).
    let mut sorted_names: Vec<&String> = files.keys().collect();
    sorted_names.sort_by(|a, b| cmp_utf16(a, b));
    let mut hashes_map = Map::with_capacity(sorted_names.len());
    let mut hashes = BTreeMap::new();
    for name in sorted_names {
        if let Some(bytes) = files.get(name) {
            let file_sha = sha256_hex(bytes);
            hashes_map.insert(name.clone(), Value::String(file_sha.clone()));
            hashes.insert(name.clone(), file_sha);
        }
    }
    let hashes_json = serde_json::to_string(&Value::Object(hashes_map))
        .map_err(|e| RpcFailure::internal(e.to_string()))?;
    let digest = sha256_hex(hashes_json.as_bytes());

    Ok(LinkedInputs {
        files,
        hashes,
        digest,
    })
}

fn is_valid_extra_dir(dir: &str) -> bool {
    !dir.is_empty()
        && dir.len() <= 512
        && !Path::new(dir).is_absolute()
        && !dir.starts_with('/')
        && !dir.contains(['\\', ':', '\0', '\r', '\n', ';'])
        && !dir.contains("$<")
        && dir
            .split('/')
            .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

fn walk_project_entry(
    project: &Path,
    relative: &str,
    files: &mut BTreeMap<String, Vec<u8>>,
    total_bytes: &mut u64,
) -> Result<(), RpcFailure> {
    let full = project.join(relative);
    let st = fs::symlink_metadata(&full)
        .map_err(|e| RpcFailure::internal(format!("读取构建输入失败：{e}")))?;
    if st.file_type().is_symlink() {
        return Err(RpcFailure::new(
            "inputSymlink",
            format!("构建输入不能为符号链接：{relative}"),
        ));
    }
    if st.is_dir() {
        let mut names = Vec::new();
        for entry in fs::read_dir(&full)
            .map_err(|e| RpcFailure::internal(format!("读取工程目录失败：{e}")))?
        {
            let entry =
                entry.map_err(|e| RpcFailure::internal(format!("读取工程目录项失败：{e}")))?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| RpcFailure::internal("工程包含非 UTF-8 文件名。"))?;
            names.push(name);
        }
        names.sort_by(|a, b| cmp_utf16(a, b));
        for name in names {
            let next_rel = format!("{relative}/{name}");
            walk_project_entry(project, &next_rel, files, total_bytes)?;
        }
    } else if st.is_file() {
        *total_bytes = total_bytes.saturating_add(st.len());
        if *total_bytes > MAX_LINKED_INPUT_BYTES || files.len() >= MAX_LINKED_INPUT_FILES {
            return Err(RpcFailure::new("inputLimit", "工程输入超过限制。"));
        }
        let data =
            fs::read(&full).map_err(|e| RpcFailure::internal(format!("读取源文件失败：{e}")))?;
        files.insert(relative.replace('\\', "/"), data);
    }
    Ok(())
}

fn verify_linked_recipe(
    adapter: Option<&str>,
    files: &BTreeMap<String, Vec<u8>>,
    core_root: &Path,
) -> Result<(), RpcFailure> {
    static HAL72_CMAKE_RE: OnceLock<Regex> = OnceLock::new();
    let cmake_re = HAL72_CMAKE_RE.get_or_init(|| {
        Regex::new(
            r"(?s)^cmake_minimum_required\(VERSION 3\.24\)\s+include\(cmake/nodu-target\.cmake\)\s+project\([A-Za-z0-9_]+ LANGUAGES C ASM\)\s+include\(cmake/nodu\.cmake\)$",
        )
        .expect("static hal72 cmake regex is valid")
    });

    let catalog: ProfilesCatalog =
        read_json(&core_root.join("profiles.json")).map_err(RpcFailure::from)?;
    let cmake_bytes = files.get("CMakeLists.txt").map_or(&[][..], Vec::as_slice);
    let stripped_cmake = String::from_utf8_lossy(cmake_bytes)
        .split('\n')
        .filter(|line| !line.trim().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");

    let is_hal72 = adapter == Some("nodu-hal-f103-72mhz-v1")
        && catalog.hal72.iter().all(|(name, expected)| {
            let content = files.get(name).map_or(&[][..], Vec::as_slice);
            expected.contains(&sha256_hex(content))
        })
        && cmake_re.is_match(stripped_cmake.trim());

    let cmake_sha = sha256_hex(cmake_bytes);
    let toolchain_sha = sha256_hex(
        files
            .get("cmake/gcc-arm-none-eabi.cmake")
            .map_or(&[][..], Vec::as_slice),
    );
    let matches_profile = catalog
        .profiles
        .iter()
        .any(|p| p.cmake_sha256 == cmake_sha && p.toolchain_sha256 == toolchain_sha);

    if !is_hal72 && !matches_profile {
        return Err(RpcFailure::new(
            "unsupportedRecipe",
            "构建配方不是已登记的联动配置；保留现有脚本，请显式迁移或审查配方。",
        ));
    }
    Ok(())
}

/// Condvar-backed result cell allowing concurrent identical linked `build` calls to await
/// a single deduplicated snapshot build (`service.cjs:399, 448` `jobs`).
#[derive(Debug, Default)]
pub(crate) struct SharedBuildJob {
    outcome: Mutex<Option<Result<Value, RpcFailure>>>,
    ready: Condvar,
}

impl SharedBuildJob {
    pub(crate) fn complete(&self, res: Result<Value, RpcFailure>) {
        let mut guard = self.outcome.lock().expect("shared build job lock poisoned");
        *guard = Some(res);
        self.ready.notify_all();
    }

    pub(crate) fn wait(&self) -> Result<Value, RpcFailure> {
        let mut guard = self.outcome.lock().expect("shared build job lock poisoned");
        while guard.is_none() {
            guard = self
                .ready
                .wait(guard)
                .expect("shared build job lock poisoned");
        }
        guard
            .as_ref()
            .expect("outcome populated after loop")
            .clone()
    }
}

/// Tracks subscribers, cancellation, and build output log file for an active linked build (`service.cjs:403`).
#[derive(Debug)]
pub(crate) struct ActiveLinkedBuildRequest {
    pub(crate) owner: String,
    pub(crate) subscribers: BTreeSet<String>,
    pub(crate) cancelled: bool,
    pub(crate) native_build_id: Option<String>,
    pub(crate) log_path: Option<PathBuf>,
}

#[derive(Debug, Deserialize)]
struct LauncherRecord {
    executable: String,
    #[serde(default)]
    args: Vec<String>,
}

/// Launches the peer desktop application (`nodu` or `dacir`) during `linkOpen` (`service.cjs:504-516`).
pub(crate) fn launch_peer_application(root: &Path, target: &str) -> Result<(), RpcFailure> {
    let launcher_file = root.join("launchers").join(format!("{target}.json"));
    let launcher: Option<LauncherRecord> = read_json(&launcher_file).ok();
    let env_override = if target == "nodu" {
        std::env::var("NODU_APP_PATH")
            .ok()
            .filter(|s| !s.is_empty())
    } else {
        std::env::var("DACIR_APP_PATH")
            .ok()
            .filter(|s| !s.is_empty())
    };

    if cfg!(target_os = "macos") {
        let selected = env_override
            .or_else(|| launcher.as_ref().map(|l| l.executable.clone()))
            .unwrap_or_else(|| {
                if target == "nodu" {
                    "Nodu".to_owned()
                } else {
                    "DACIR".to_owned()
                }
            });
        let app_bundle = extract_macos_app_bundle(&selected);
        let mut cmd = Command::new("/usr/bin/open");
        cmd.arg("-a").arg(&app_bundle);
        if let Some(l) = &launcher
            && !l.args.is_empty()
        {
            cmd.arg("--args").args(&l.args);
        }
        cmd.env_remove("ELECTRON_RUN_AS_NODE")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let status = cmd
            .status()
            .map_err(|e| RpcFailure::internal(e.to_string()))?;
        if !status.success() {
            return Err(RpcFailure::new(
                "appUnavailable",
                "目标应用未安装或无法启动，请先打开对应桌面应用。",
            ));
        }
        Ok(())
    } else {
        let executable = env_override.or_else(|| launcher.as_ref().map(|l| l.executable.clone()));
        let Some(exe) = executable else {
            return Err(RpcFailure::new(
                "appUnavailable",
                "目标应用尚未登记，请先打开一次对应桌面应用。",
            ));
        };
        let exe_path = Path::new(&exe);
        if !exe_path.is_absolute() || !exe_path.exists() {
            return Err(RpcFailure::new(
                "appUnavailable",
                "目标应用尚未登记，请先打开一次对应桌面应用。",
            ));
        }
        let mut cmd = Command::new(exe_path);
        if let Some(l) = &launcher {
            cmd.args(&l.args);
        }
        cmd.env("ELECTRON_RUN_AS_NODE", "")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let _child = cmd.spawn().map_err(|_| {
            RpcFailure::new(
                "appUnavailable",
                "目标应用未安装或无法启动，请先打开对应桌面应用。",
            )
        })?;
        Ok(())
    }
}

fn extract_macos_app_bundle(selected: &str) -> String {
    if let Some(idx) = selected.find(".app/") {
        selected[..idx + 4].to_owned()
    } else {
        selected.to_owned()
    }
}
