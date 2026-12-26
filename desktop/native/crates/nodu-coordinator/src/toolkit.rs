// SPDX-License-Identifier: MIT
//! Toolkit digest caching, integrity verification, project selection, and maintenance leases.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::Deserialize;
use serde_json::Value;

use crate::config::CoordinatorConfig;
use crate::digest::{
    SymlinkPolicy, copy_tree, core_digest, file_hash, is_lower_hex, read_json, sha256_hex,
    tree_hash,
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
#[serde(rename_all = "camelCase")]
struct ToolkitManifest {
    schema: Option<u64>,
    id: Option<String>,
    version: Option<String>,
    profile: Option<String>,
    platform: Option<String>,
    host_arch: Option<String>,
    builtin_storage: Option<String>,
    source_delivery: Option<String>,
    files: Vec<ToolkitFile>,
    #[serde(skip)]
    directories: Vec<PathBuf>,
}

#[derive(Debug, Deserialize)]
struct ToolkitFile {
    path: String,
    size: u64,
    sha256: String,
    #[serde(skip)]
    stamp: Option<FileStamp>,
}

fn damaged_toolkit() -> RpcFailure {
    RpcFailure::new("toolkitDigest", "工具包文件校验失败，请修复工具包后重试。")
}

fn invalid_manifest() -> RpcFailure {
    RpcFailure::new("toolkitManifest", "所选工具包清单格式或平台无效。")
}

fn reject_links(meta: fs::Metadata) -> Result<fs::Metadata, RpcFailure> {
    #[cfg(windows)]
    let linked = {
        use std::os::windows::fs::MetadataExt as _;
        // Include junctions, which need not have the symlink file type.
        meta.file_attributes() & 0x400 != 0
    };
    #[cfg(not(windows))]
    let linked = meta.file_type().is_symlink();
    if linked {
        return Err(RpcFailure::new("toolkitPath", "工具包路径不能包含链接。"));
    }
    Ok(meta)
}

fn checked_metadata(path: &Path) -> Result<fs::Metadata, RpcFailure> {
    reject_links(fs::symlink_metadata(path).map_err(|_| damaged_toolkit())?)
}

fn manifest_bytes(folder: &Path, digest: &str) -> Result<Vec<u8>, RpcFailure> {
    let path = folder.join("toolkit.json");
    if !checked_metadata(folder)?.is_dir() {
        return Err(invalid_manifest());
    }
    let metadata = checked_metadata(&path)?;
    if !metadata.is_file() || metadata.len() > 16 * 1024 * 1024 {
        return Err(invalid_manifest());
    }
    let bytes = fs::read(&path).map_err(|_| damaged_toolkit())?;
    if sha256_hex(&bytes) != digest {
        return Err(RpcFailure::new("toolkitDigest", "工具包清单摘要不匹配。"));
    }
    Ok(bytes)
}

impl ToolkitManifest {
    fn read(folder: &Path, digest: &str) -> Result<Self, RpcFailure> {
        let bytes = manifest_bytes(folder, digest)?;
        serde_json::from_slice(&bytes).map_err(|_| invalid_manifest())
    }

    fn packaged(&self) -> bool {
        self.builtin_storage.as_deref() == Some("in-place")
            && self.profile.as_deref() == Some("release")
            && self.source_delivery.as_deref() == Some("external-offer")
    }

    fn validate_host(&self) -> Result<(), RpcFailure> {
        let platform = host_node_platform();
        let arch = host_node_arch();
        let combined = format!("{platform}-{arch}");
        let arch_ok = match self.host_arch.as_deref() {
            None | Some("") => !self.packaged(),
            Some("universal") => platform == "darwin" && matches!(arch, "arm64" | "x64"),
            Some(value) => value == arch,
        };
        if self.schema != Some(1)
            || self.id.as_deref() != Some("nodu-stm32-toolkit")
            || self
                .version
                .as_deref()
                .is_none_or(|s| s.trim().is_empty() || s.len() > 100)
            || !self
                .platform
                .as_deref()
                .is_some_and(|p| p == platform || p == combined)
            || !arch_ok
            || self.files.is_empty()
        {
            return Err(invalid_manifest());
        }
        Ok(())
    }

    /// Check names once, then keep the directory list for link checks on every request.
    fn prepare(&mut self, origin: ToolkitOrigin) -> Result<(), RpcFailure> {
        if origin == ToolkitOrigin::Selected || self.packaged() {
            self.validate_host()?;
        }
        if self.files.len() > MAX_TOOLKIT_FILES {
            return Err(invalid_manifest());
        }
        let mut names = HashSet::with_capacity(self.files.len());
        let mut parents = HashSet::new();
        let mut total = 0_u64;
        for item in &self.files {
            let name = &item.path;
            if name.is_empty()
                || name.contains(['\\', '\0', ':'])
                || name
                    .split('/')
                    .any(|s| s.is_empty() || s == "." || s == "..")
                || name.eq_ignore_ascii_case("toolkit.json")
                || item.size > MAX_SAFE_JS_INTEGER
                || !is_lower_hex(&item.sha256, 64)
                || !names.insert(name.to_lowercase())
            {
                return Err(invalid_manifest());
            }
            total = total.saturating_add(item.size);
            for parent in Path::new(name).ancestors().skip(1) {
                if parent.as_os_str().is_empty() || !parents.insert(parent) {
                    break;
                }
            }
        }
        if total > MAX_TOOLKIT_TOTAL_BYTES {
            return Err(RpcFailure::new("toolkitManifest", "工具包超过大小限制。"));
        }
        // A parent must be checked before any of its descendants.
        self.directories = parents.into_iter().map(Path::to_owned).collect();
        self.directories.sort_unstable();
        Ok(())
    }

    fn check_members(&mut self, folder: &Path) -> Result<(), RpcFailure> {
        for dir in &self.directories {
            if !checked_metadata(&folder.join(dir))?.is_dir() {
                return Err(damaged_toolkit());
            }
        }
        for item in &mut self.files {
            let path = folder.join(&item.path);
            let meta = checked_metadata(&path)?;
            if !meta.is_file() || meta.len() != item.size {
                return Err(damaged_toolkit());
            }
            let stamp = FileStamp::from_metadata(&meta);
            if stamp.mtime_nanos == 0 || item.stamp.as_ref() != Some(&stamp) {
                if file_hash(&path).map_err(RpcFailure::from)? != item.sha256 {
                    return Err(damaged_toolkit());
                }
                item.stamp = Some(stamp);
            }
        }
        Ok(())
    }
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

/// The digest remains the cross-client identity, even when the same files are
/// read from an application installation or a previously repaired snapshot.
#[derive(Debug)]
pub(crate) struct ToolkitRuntime {
    builtin_toolkit: PathBuf,
    pub(crate) current_toolkit: PathBuf,
    pub(crate) active_digest: String,
    origin: ToolkitOrigin,
    checked: Option<ToolkitManifest>,
}

impl ToolkitRuntime {
    pub(crate) fn new(seed_toolkit: PathBuf, seed_digest: String) -> Self {
        Self {
            builtin_toolkit: seed_toolkit.clone(),
            current_toolkit: seed_toolkit,
            active_digest: seed_digest,
            origin: ToolkitOrigin::Builtin,
            checked: None,
        }
    }

    /// Prepare the replacement independently. A failure must not invalidate
    /// the old toolkit, its running sidecar or the initial client handshake.
    pub(crate) fn candidate(&self, digest: String, origin: ToolkitOrigin) -> Self {
        Self {
            origin,
            ..Self::new(self.builtin_toolkit.clone(), digest)
        }
    }

    pub(crate) fn invalidate_ready(&mut self) {
        self.checked = None;
    }

    pub(crate) fn ensure_shared_toolkit(&mut self, root: &Path) -> Result<(), RpcFailure> {
        // The legacy service reports builtin seed failures as a plain Error.
        // Keep the more specific codes for explicit project selections.
        self.verify(root).map_err(|error| match self.origin {
            ToolkitOrigin::Builtin => RpcFailure::internal(error.message()),
            ToolkitOrigin::Selected => error,
        })
    }

    fn verify(&mut self, root: &Path) -> Result<(), RpcFailure> {
        let digest = &self.active_digest;
        let snapshots = root.join("toolkits");
        match snapshots.symlink_metadata() {
            Ok(meta) => {
                if !reject_links(meta)?.is_dir() {
                    return Err(damaged_toolkit());
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(CoordinatorError::io("stat toolkit snapshots", e).into()),
        }
        if let Some(checked) = &mut self.checked {
            manifest_bytes(&self.current_toolkit, digest)?;
            return checked.check_members(&self.current_toolkit);
        }
        let cache = snapshots.join(digest);
        let cached = match fs::symlink_metadata(&cache) {
            Ok(_) => true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => return Err(CoordinatorError::io("stat toolkit snapshot", e).into()),
        };
        let (location, manifest) = if cached || self.origin == ToolkitOrigin::Selected {
            if self.origin == ToolkitOrigin::Builtin {
                manifest_bytes(&self.builtin_toolkit, digest)?;
            }
            let mut manifest = ToolkitManifest::read(&cache, digest)?;
            manifest.prepare(self.origin)?;
            manifest.check_members(&cache)?;
            (cache, manifest)
        } else {
            let mut manifest = ToolkitManifest::read(&self.builtin_toolkit, digest)?;
            manifest.prepare(self.origin)?;
            if manifest.packaged() {
                manifest.check_members(&self.builtin_toolkit)?;
                (self.builtin_toolkit.clone(), manifest)
            } else {
                self.snapshot(&snapshots, &cache, &mut manifest)?;
                (cache, manifest)
            }
        };
        self.current_toolkit = location;
        self.checked = Some(manifest);
        Ok(())
    }

    /// Older distributions and mutable development seeds keep their private
    /// snapshot. Only publish a fully verified directory on the same volume.
    fn snapshot(
        &self,
        snapshots: &Path,
        cache: &Path,
        manifest: &mut ToolkitManifest,
    ) -> Result<(), RpcFailure> {
        fs::create_dir_all(snapshots)
            .map_err(|e| CoordinatorError::io("create toolkit snapshots", e))?;
        let staging = tempfile::Builder::new()
            .prefix("toolkit-")
            .tempdir_in(snapshots)
            .map_err(|e| CoordinatorError::io("stage toolkit snapshot", e))?;
        copy_tree(
            &self.builtin_toolkit,
            staging.path(),
            SymlinkPolicy::Dereference,
        )?;
        manifest_bytes(staging.path(), &self.active_digest)?;
        manifest.check_members(staging.path())?;
        fs::rename(staging.path(), cache)
            .map_err(|e| CoordinatorError::io("publish toolkit snapshot", e))?;
        // The name no longer belongs to this operation after the rename.
        let _ = staging.keep();
        Ok(())
    }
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

#[cfg(test)]
mod tests;
