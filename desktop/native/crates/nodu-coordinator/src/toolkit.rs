// SPDX-License-Identifier: MIT
//! Toolkit digest caching, integrity verification, project selection, and maintenance leases.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::Deserialize;
use serde_json::Value;

use crate::config::CoordinatorConfig;
use crate::digest::{
    SymlinkPolicy, copy_tree, core_digest, file_hash, is_lower_hex, read_json, tree_hash, uuid_v4,
};
use crate::error::{CoordinatorError, RpcFailure};

const MAX_TOOLKIT_FILES: usize = 100_000;
const MAX_TOOLKIT_TOTAL_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const MAX_SAFE_JS_INTEGER: u64 = 9_007_199_254_740_991;

/// Five-tuple startup digests verified during `hello` (`service.cjs:17, 452`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ServiceIdentity {
    pub(crate) core: String,
    pub(crate) binary: String,
    pub(crate) resources: String,
    pub(crate) toolkit: String,
}

impl ServiceIdentity {
    pub(crate) fn compute(config: &CoordinatorConfig) -> Result<Self, CoordinatorError> {
        Ok(Self {
            core: core_digest(&config.core_root)?,
            binary: file_hash(&config.binary)?,
            resources: tree_hash(&config.resources)?,
            toolkit: file_hash(&config.toolkit.join("toolkit.json"))?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStamp {
    size: u64,
    mtime_nanos: u128,
    ctime_nanos: i128,
}

impl FileStamp {
    fn from_metadata(meta: &fs::Metadata) -> Self {
        let mtime_nanos = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        #[cfg(unix)]
        let ctime_nanos = {
            use std::os::unix::fs::MetadataExt as _;
            i128::from(meta.ctime()) * 1_000_000_000 + i128::from(meta.ctime_nsec())
        };
        #[cfg(not(unix))]
        let ctime_nanos = 0;
        Self {
            size: meta.len(),
            mtime_nanos,
            ctime_nanos,
        }
    }
}

#[derive(Debug, Deserialize)]
struct SeedToolkitManifest {
    files: Vec<SeedToolkitFile>,
}

#[derive(Debug, Deserialize)]
struct SeedToolkitFile {
    path: String,
    size: u64,
    sha256: String,
}

#[derive(Debug, Deserialize)]
struct ProjectToolkitSelection {
    #[serde(default)]
    digest: Option<String>,
}

/// Exclusive 60-second maintenance lease held by a desktop client (`service.cjs:460-473`).
#[derive(Debug, Clone)]
pub(crate) struct ToolkitMaintenanceLease {
    pub(crate) token: String,
    pub(crate) owner: String,
    pub(crate) expires_at: u64,
}

/// Active toolkit cache and integrity verification state (`service.cjs:22-44`).
#[derive(Debug)]
pub(crate) struct ToolkitRuntime {
    pub(crate) builtin_toolkit: PathBuf,
    pub(crate) current_toolkit: PathBuf,
    pub(crate) active_digest: String,
    pub(crate) ready: bool,
    checked: HashMap<String, FileStamp>,
}

impl ToolkitRuntime {
    pub(crate) fn new(seed_toolkit: PathBuf, seed_digest: String) -> Self {
        Self {
            builtin_toolkit: seed_toolkit.clone(),
            current_toolkit: seed_toolkit,
            active_digest: seed_digest,
            ready: false,
            checked: HashMap::new(),
        }
    }

    pub(crate) fn invalidate_ready(&mut self) {
        self.ready = false;
        self.checked.clear();
    }

    /// Populates `<root>/toolkits/<digest>` on first use and verifies member stamps (`service.cjs:28-44`).
    pub(crate) fn ensure_shared_toolkit(&mut self, root: &Path) -> Result<(), RpcFailure> {
        if self.ready {
            return self.verify_ready_stamps();
        }
        let manifest_path = self.current_toolkit.join("toolkit.json");
        let manifest: SeedToolkitManifest = read_json(&manifest_path).map_err(RpcFailure::from)?;
        let digest = file_hash(&manifest_path).map_err(RpcFailure::from)?;
        if digest != self.active_digest {
            return Err(RpcFailure::internal("工具包版本已变化。"));
        }
        let cache = root.join("toolkits").join(&digest);
        if !cache.join("toolkit.json").exists() {
            let toolkits_dir = root.join("toolkits");
            fs::create_dir_all(&toolkits_dir).map_err(|e| RpcFailure::internal(e.to_string()))?;
            let staging = toolkits_dir.join(format!("{digest}.{}.tmp", uuid_v4()));
            if let Err(err) = copy_tree(&self.current_toolkit, &staging, SymlinkPolicy::Dereference)
                .and_then(|()| {
                    fs::rename(&staging, &cache)
                        .map_err(|e| CoordinatorError::io("rename toolkit cache", e))
                })
            {
                let _ = fs::remove_dir_all(&staging);
                if !cache.join("toolkit.json").exists() {
                    return Err(RpcFailure::from(err));
                }
            }
        }
        for item in &manifest.files {
            if is_unsafe_seed_member_path(&item.path) {
                return Err(RpcFailure::internal(
                    "共同工具包校验失败；请修复资源后继续。",
                ));
            }
            let file = cache.join(&item.path);
            let Ok(meta) = fs::metadata(&file) else {
                return Err(RpcFailure::internal(
                    "共同工具包校验失败；请修复资源后继续。",
                ));
            };
            let Ok(actual_hash) = file_hash(&file) else {
                return Err(RpcFailure::internal(
                    "共同工具包校验失败；请修复资源后继续。",
                ));
            };
            if meta.len() != item.size || actual_hash != item.sha256 {
                return Err(RpcFailure::internal(
                    "共同工具包校验失败；请修复资源后继续。",
                ));
            }
        }
        self.current_toolkit = cache;
        self.ready = true;
        self.verify_ready_stamps()
    }

    fn verify_ready_stamps(&mut self) -> Result<(), RpcFailure> {
        let manifest_path = self.current_toolkit.join("toolkit.json");
        let manifest: SeedToolkitManifest = read_json(&manifest_path).map_err(RpcFailure::from)?;
        let current_digest = file_hash(&manifest_path).map_err(RpcFailure::from)?;
        if current_digest != self.active_digest {
            return Err(RpcFailure::internal("工具包锁已改变，请重新连接匹配版本。"));
        }
        for item in manifest.files {
            let file = self.current_toolkit.join(&item.path);
            let meta = fs::metadata(&file)
                .map_err(|_| RpcFailure::internal("共同工具包已被修改，操作停止。"))?;
            let stamp = FileStamp::from_metadata(&meta);
            if self.checked.get(&item.path) != Some(&stamp) {
                let actual_hash = file_hash(&file).map_err(RpcFailure::from)?;
                if meta.len() != item.size || actual_hash != item.sha256 {
                    return Err(RpcFailure::internal("共同工具包已被修改，操作停止。"));
                }
                self.checked.insert(item.path, stamp);
            }
        }
        Ok(())
    }
}

fn is_unsafe_seed_member_path(path: &str) -> bool {
    Path::new(path).is_absolute()
        || path.starts_with('/')
        || path.starts_with('\\')
        || path.split(['/', '\\']).any(|seg| seg == "..")
}

/// Maps the current Rust target OS to Node.js `process.platform`.
#[must_use]
pub(crate) const fn host_node_platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "windows") {
        "win32"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        std::env::consts::OS
    }
}

/// Maps the current Rust target architecture to Node.js `process.arch`.
#[must_use]
pub(crate) const fn host_node_arch() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm64"
    } else if cfg!(target_arch = "x86_64") {
        "x64"
    } else if cfg!(target_arch = "x86") {
        "ia32"
    } else {
        std::env::consts::ARCH
    }
}

/// Strictly validates a cached external toolkit directory (`service.cjs:74-95` `validateSelectedToolkit`).
pub(crate) fn validate_selected_toolkit(
    folder: &Path,
    expected_digest: &str,
) -> Result<(), RpcFailure> {
    let manifest_file = folder.join("toolkit.json");
    let folder_lstat = fs::symlink_metadata(folder)
        .map_err(|e| RpcFailure::internal(format!("读取工具包目录失败：{e}")))?;
    let manifest_lstat = fs::symlink_metadata(&manifest_file)
        .map_err(|e| RpcFailure::internal(format!("读取工具包清单失败：{e}")))?;
    if folder_lstat.file_type().is_symlink() || manifest_lstat.file_type().is_symlink() {
        return Err(RpcFailure::new(
            "toolkitPath",
            "工具包目录和清单不能为符号链接。",
        ));
    }
    let actual_manifest_digest = file_hash(&manifest_file).map_err(RpcFailure::from)?;
    if actual_manifest_digest != expected_digest {
        return Err(RpcFailure::new("toolkitDigest", "工具包清单摘要不匹配。"));
    }
    let manifest: Value = read_json(&manifest_file).map_err(RpcFailure::from)?;
    let schema_ok = manifest.get("schema").and_then(Value::as_u64) == Some(1);
    let id_ok = manifest.get("id").and_then(Value::as_str) == Some("nodu-stm32-toolkit");
    let version_ok = manifest.get("version").and_then(Value::as_str).is_some();
    let node_platform = host_node_platform();
    let node_arch = host_node_arch();
    let combined_platform = format!("{node_platform}-{node_arch}");
    let platform_ok = manifest
        .get("platform")
        .and_then(Value::as_str)
        .is_some_and(|p| p == node_platform || p == combined_platform);
    let arch_ok = match manifest.get("hostArch") {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) if s.is_empty() => true,
        Some(Value::String(s)) => s == node_arch,
        Some(_) => false,
    };
    let Some(files) = manifest.get("files").and_then(Value::as_array) else {
        return Err(RpcFailure::new(
            "toolkitManifest",
            "所选工具包清单格式或平台无效。",
        ));
    };
    if !schema_ok
        || !id_ok
        || !version_ok
        || !platform_ok
        || !arch_ok
        || files.is_empty()
        || files.len() > MAX_TOOLKIT_FILES
    {
        return Err(RpcFailure::new(
            "toolkitManifest",
            "所选工具包清单格式或平台无效。",
        ));
    }

    let base = fs::canonicalize(folder)
        .map_err(|e| RpcFailure::internal(format!("解析工具包路径失败：{e}")))?;
    let mut names = HashSet::with_capacity(files.len());
    let mut total_size: u64 = 0;

    for item in files {
        let Some(rel_path) = item.get("path").and_then(Value::as_str) else {
            return Err(RpcFailure::new("toolkitManifest", "工具包文件清单无效。"));
        };
        let Some(item_size) = item.get("size").and_then(Value::as_u64) else {
            return Err(RpcFailure::new("toolkitManifest", "工具包文件清单无效。"));
        };
        let Some(item_sha) = item.get("sha256").and_then(Value::as_str) else {
            return Err(RpcFailure::new("toolkitManifest", "工具包文件清单无效。"));
        };
        if rel_path.is_empty()
            || rel_path.contains(['\\', '\0', ':'])
            || Path::new(rel_path).is_absolute()
            || rel_path.starts_with('/')
            || rel_path
                .split('/')
                .any(|part| part.is_empty() || part == "." || part == "..")
            || rel_path == "toolkit.json"
            || item_size > MAX_SAFE_JS_INTEGER
            || !is_lower_hex(item_sha, 64)
            || !names.insert(rel_path.to_lowercase())
        {
            return Err(RpcFailure::new("toolkitManifest", "工具包文件清单无效。"));
        }
        total_size = total_size.saturating_add(item_size);

        let mut cursor = base.clone();
        for part in rel_path.split('/') {
            cursor.push(part);
            let lstat = fs::symlink_metadata(&cursor)
                .map_err(|_| RpcFailure::new("toolkitDigest", "工具包文件校验失败。"))?;
            if lstat.file_type().is_symlink() {
                return Err(RpcFailure::new("toolkitPath", "工具包成员不能为符号链接。"));
            }
        }
        let canon_file = fs::canonicalize(&cursor)
            .map_err(|_| RpcFailure::new("toolkitDigest", "工具包文件校验失败。"))?;
        let meta = fs::metadata(&cursor)
            .map_err(|_| RpcFailure::new("toolkitDigest", "工具包文件校验失败。"))?;
        if !canon_file.starts_with(&base)
            || canon_file == base
            || !meta.is_file()
            || meta.len() != item_size
            || file_hash(&cursor).map_err(RpcFailure::from)? != item_sha
        {
            return Err(RpcFailure::new("toolkitDigest", "工具包文件校验失败。"));
        }
    }

    if total_size > MAX_TOOLKIT_TOTAL_BYTES {
        return Err(RpcFailure::new("toolkitManifest", "工具包超过大小限制。"));
    }
    Ok(())
}

/// Resolves the requested toolkit digest (`(canonical_project_path, target_digest, is_builtin)`)
/// for `args.path` (`service.cjs:96-105`). Returns `Ok(None)` if `args.path` is absent, relative,
/// or does not exist.
pub(crate) fn resolve_requested_project_toolkit(
    args: &Value,
    builtin_digest: &str,
) -> Result<Option<(PathBuf, String, ToolkitOrigin)>, RpcFailure> {
    let Some(raw_path) = args.get("path").and_then(Value::as_str) else {
        return Ok(None);
    };
    let path_obj = Path::new(raw_path);
    if raw_path.is_empty() || !path_obj.is_absolute() || !path_obj.exists() {
        return Ok(None);
    }
    let project = fs::canonicalize(path_obj).map_err(|e| RpcFailure::internal(e.to_string()))?;
    let selection = project.join(".nodu").join("toolkit-selection.json");
    let requested = if selection.exists() {
        let canon_sel = fs::canonicalize(&selection)
            .map_err(|_| RpcFailure::new("toolkitPath", "工具包选择记录必须位于工程内。"))?;
        if !canon_sel.starts_with(&project) || canon_sel == project {
            return Err(RpcFailure::new(
                "toolkitPath",
                "工具包选择记录必须位于工程内。",
            ));
        }
        let parsed: ProjectToolkitSelection = read_json(&selection).map_err(RpcFailure::from)?;
        parsed.digest.unwrap_or_default()
    } else {
        "builtin".to_owned()
    };

    if requested == "builtin" {
        Ok(Some((
            project,
            builtin_digest.to_owned(),
            ToolkitOrigin::Builtin,
        )))
    } else if is_lower_hex(&requested, 64) {
        Ok(Some((project, requested, ToolkitOrigin::Selected)))
    } else {
        Err(RpcFailure::new("toolkitDigest", "工具包选择摘要无效。"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolkitOrigin {
    Builtin,
    Selected,
}
