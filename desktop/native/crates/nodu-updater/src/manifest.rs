// SPDX-License-Identifier: MIT
//! SemVer ordering, signed release manifests, local payload scanning, and strategy classification.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};

use crate::crypto::{decode_hex_exact, encode_hex_lower};
use crate::delta::MAX_SINGLE_FILE_BYTES;
use crate::error::UpdateError;
use crate::paths::{
    ApplyStrategy, ExecutableMode, PayloadLayer, classify_layer, should_ignore_entry,
    validate_relative_path,
};

/// Schema version of [`ReleaseManifest`], [`LatestIndex`], and [`crate::StagePlan`].
pub const MANIFEST_SCHEMA_VERSION: u32 = 1;

/// Maximum nested subdirectory depth permitted when scanning `app_root`.
pub const MAX_DIRECTORY_DEPTH: usize = 64;

/// Single dot-separated identifier inside a SemVer prerelease suffix.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PrereleaseId {
    /// Purely numeric identifier without leading zeros (compared numerically).
    Numeric(u64),
    /// Alphanumeric/hyphen identifier containing at least one non-digit (compared lexically).
    AlphaNumeric(String),
}

impl Ord for PrereleaseId {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Numeric(lhs), Self::Numeric(rhs)) => lhs.cmp(rhs),
            // SemVer 2.0.0 §11.4.1: numeric identifiers always have lower precedence than non-numeric.
            (Self::Numeric(_), Self::AlphaNumeric(_)) => Ordering::Less,
            (Self::AlphaNumeric(_), Self::Numeric(_)) => Ordering::Greater,
            (Self::AlphaNumeric(lhs), Self::AlphaNumeric(rhs)) => lhs.cmp(rhs),
        }
    }
}

impl PartialOrd for PrereleaseId {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for PrereleaseId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Numeric(val) => write!(f, "{val}"),
            Self::AlphaNumeric(val) => f.write_str(val),
        }
    }
}

/// Strict SemVer 2.0.0 version (`major.minor.patch` with optional `-prerelease`).
///
/// Equality, hashing, and total ordering compare `(major, minor, patch, prerelease)` consistently,
/// with normal releases ordering strictly above prereleases of the same `major.minor.patch` tuple.
#[derive(Debug, Clone)]
pub struct SemVer {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Vec<PrereleaseId>,
}

impl SemVer {
    /// Constructs a stable `major.minor.patch` version without a prerelease tag.
    #[must_use]
    pub const fn new(major: u64, minor: u64, patch: u64) -> Self {
        Self {
            major,
            minor,
            patch,
            prerelease: Vec::new(),
        }
    }

    /// Major version component.
    #[must_use]
    pub const fn major(&self) -> u64 {
        self.major
    }

    /// Minor version component.
    #[must_use]
    pub const fn minor(&self) -> u64 {
        self.minor
    }

    /// Patch version component.
    #[must_use]
    pub const fn patch(&self) -> u64 {
        self.patch
    }

    /// Optional dot-separated prerelease identifiers (empty slice for normal releases).
    #[must_use]
    pub fn prerelease(&self) -> &[PrereleaseId] {
        &self.prerelease
    }
}

impl PartialEq for SemVer {
    fn eq(&self, other: &Self) -> bool {
        self.major == other.major
            && self.minor == other.minor
            && self.patch == other.patch
            && self.prerelease == other.prerelease
    }
}

impl Eq for SemVer {}

impl Hash for SemVer {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.major.hash(state);
        self.minor.hash(state);
        self.patch.hash(state);
        self.prerelease.hash(state);
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        self.major
            .cmp(&other.major)
            .then_with(|| self.minor.cmp(&other.minor))
            .then_with(|| self.patch.cmp(&other.patch))
            .then_with(|| {
                match (self.prerelease.is_empty(), other.prerelease.is_empty()) {
                    (true, true) => Ordering::Equal,
                    // Normal release has higher precedence than a prerelease.
                    (true, false) => Ordering::Greater,
                    (false, true) => Ordering::Less,
                    (false, false) => self.prerelease.cmp(&other.prerelease),
                }
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for SemVer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.prerelease.is_empty() {
            f.write_str("-")?;
            for (idx, part) in self.prerelease.iter().enumerate() {
                if idx > 0 {
                    f.write_str(".")?;
                }
                write!(f, "{part}")?;
            }
        }
        Ok(())
    }
}

impl FromStr for SemVer {
    type Err = UpdateError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        if raw.is_empty() || raw.contains('+') {
            return Err(UpdateError::InvalidArgument {
                message: format!("invalid semver '{raw}': expected MAJOR.MINOR.PATCH[-PRERELEASE]"),
            });
        }
        let (core, pre_opt) = match raw.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (raw, None),
        };
        let mut core_parts = core.split('.');
        let major_str = core_parts.next().ok_or_else(|| invalid_semver(raw))?;
        let minor_str = core_parts.next().ok_or_else(|| invalid_semver(raw))?;
        let patch_str = core_parts.next().ok_or_else(|| invalid_semver(raw))?;
        if core_parts.next().is_some() {
            return Err(invalid_semver(raw));
        }
        let major = parse_semver_u64(major_str).ok_or_else(|| invalid_semver(raw))?;
        let minor = parse_semver_u64(minor_str).ok_or_else(|| invalid_semver(raw))?;
        let patch = parse_semver_u64(patch_str).ok_or_else(|| invalid_semver(raw))?;

        let mut prerelease = Vec::new();
        if let Some(pre) = pre_opt {
            if pre.is_empty() {
                return Err(invalid_semver(raw));
            }
            for ident in pre.split('.') {
                if ident.is_empty()
                    || !ident
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                {
                    return Err(invalid_semver(raw));
                }
                if ident.bytes().all(|b| b.is_ascii_digit()) {
                    let num = parse_semver_u64(ident).ok_or_else(|| invalid_semver(raw))?;
                    prerelease.push(PrereleaseId::Numeric(num));
                } else {
                    prerelease.push(PrereleaseId::AlphaNumeric(ident.to_owned()));
                }
            }
        }

        Ok(Self {
            major,
            minor,
            patch,
            prerelease,
        })
    }
}

fn parse_semver_u64(part: &str) -> Option<u64> {
    if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if part.len() > 1 && part.starts_with('0') {
        return None;
    }
    part.parse::<u64>().ok()
}

fn invalid_semver(raw: &str) -> UpdateError {
    UpdateError::InvalidArgument {
        message: format!("invalid semver '{raw}'"),
    }
}

impl Serialize for SemVer {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for SemVer {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        s.parse::<Self>().map_err(serde::de::Error::custom)
    }
}

/// Top-level `latest-<platform>.json` pointer authenticating the current head release manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LatestIndex {
    /// Wire schema version (must equal [`MANIFEST_SCHEMA_VERSION`]).
    pub schema: u32,
    /// Latest available SemVer on this channel/platform.
    pub version: SemVer,
    /// Target OS/architecture tuple (e.g., `"darwin-arm64"`, `"win32-x64"`).
    pub platform: String,
    /// Release channel name (e.g., `"stable"`).
    pub channel: String,
    /// ISO-8601 / RFC-3339 publication timestamp or build stamp.
    pub published_at: String,
    /// Feed-relative path to the signed `ReleaseManifest` JSON file.
    pub manifest_url: String,
    /// Expected 64-character lowercase hex SHA-256 of the raw `ReleaseManifest` bytes.
    pub manifest_sha256: String,
    /// Expected byte length of the raw `ReleaseManifest` document.
    pub manifest_size: u64,
    /// Optional minimum host Electron/runtime SemVer required by this release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_runtime_version: Option<SemVer>,
    /// Optional short release notes summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

impl LatestIndex {
    /// Validates structural invariants, platform match, relative URL containment, and digest format.
    ///
    /// # Errors
    ///
    /// Returns [`UpdateError::InvalidArgument`], [`UpdateError::PlatformMismatch`], or [`UpdateError::PathEscape`].
    pub fn validate(&self, expected_platform: &str) -> Result<(), UpdateError> {
        if self.schema != MANIFEST_SCHEMA_VERSION {
            return Err(UpdateError::InvalidArgument {
                message: format!(
                    "unsupported latest index schema {}; expected {MANIFEST_SCHEMA_VERSION}",
                    self.schema
                ),
            });
        }
        if self.platform != expected_platform {
            return Err(UpdateError::PlatformMismatch {
                expected: expected_platform.to_owned(),
                actual: self.platform.clone(),
            });
        }
        validate_relative_path(&self.manifest_url)?;
        if self.manifest_url.contains("://") {
            return Err(UpdateError::PathEscape {
                path: self.manifest_url.clone(),
                reason: "manifestUrl must be relative to feed root".to_owned(),
            });
        }
        validate_sha256_hex(&self.manifest_sha256, "latestIndex.manifestSha256")?;
        Ok(())
    }
}

/// Content-addressed metadata entry for a single managed file inside `app_root`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestEntry {
    /// Normalized forward-slash path relative to `app_root`.
    pub path: String,
    /// Uncompressed file size in bytes.
    pub size: u64,
    /// 64-character lowercase hex SHA-256 of the uncompressed file bytes.
    pub sha256: String,
    /// Optional compressed `.zblob` byte size for accurate download estimation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob_size: Option<u64>,
    /// Executable permission mode (`regular` vs `executable`).
    pub exec: ExecutableMode,
    /// Architectural layer used for `FrontendReload` vs `OutOfProcessRestart` routing.
    pub layer: PayloadLayer,
}

/// Direct multi-file `.pak` delta bundle descriptor mapping `from_version -> target_version`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchDescriptor {
    /// Base installed SemVer from which this patch archive was generated.
    pub from_version: SemVer,
    /// Feed-relative URL to `patches/patch-<from>-to-<to>-<platform>.pak`.
    pub url: String,
    /// Exact byte size of the `.pak` archive.
    pub size: u64,
    /// 64-character lowercase hex SHA-256 of the `.pak` archive.
    pub sha256: String,
}

/// Signed content-addressed release manifest listing all managed files and available `.pak` patches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseManifest {
    /// Wire schema version (must equal [`MANIFEST_SCHEMA_VERSION`]).
    pub schema: u32,
    /// Release SemVer described by this manifest.
    pub version: SemVer,
    /// Target OS/architecture tuple.
    pub platform: String,
    /// Release channel name.
    pub channel: String,
    /// ISO-8601 / RFC-3339 publication timestamp.
    pub published_at: String,
    /// Optional minimum compatible Electron/host runtime SemVer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_runtime_version: Option<SemVer>,
    /// Optional release notes text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// Deterministically sorted file inventory for `app_root`.
    pub files: Vec<ManifestEntry>,
    /// Direct `.pak` patch descriptors keyed by source SemVer string.
    #[serde(default)]
    pub patches: BTreeMap<String, PatchDescriptor>,
}

impl ReleaseManifest {
    /// Validates manifest schema, platform, path containment, size bounds, unique paths, and digests.
    ///
    /// # Errors
    ///
    /// Returns [`UpdateError`] if any structural, security, or platform invariant is violated.
    pub fn validate(&self, expected_platform: &str) -> Result<(), UpdateError> {
        if self.schema != MANIFEST_SCHEMA_VERSION {
            return Err(UpdateError::InvalidArgument {
                message: format!(
                    "unsupported manifest schema {}; expected {MANIFEST_SCHEMA_VERSION}",
                    self.schema
                ),
            });
        }
        if self.platform != expected_platform {
            return Err(UpdateError::PlatformMismatch {
                expected: expected_platform.to_owned(),
                actual: self.platform.clone(),
            });
        }
        let mut seen = BTreeSet::new();
        for entry in &self.files {
            validate_relative_path(&entry.path)?;
            if !seen.insert(entry.path.as_str()) {
                return Err(UpdateError::InvalidArgument {
                    message: format!("duplicate manifest entry path '{}'", entry.path),
                });
            }
            if entry.size > MAX_SINGLE_FILE_BYTES {
                return Err(UpdateError::SizeLimitExceeded {
                    context: entry.path.clone(),
                    size: entry.size,
                    max: MAX_SINGLE_FILE_BYTES,
                });
            }
            validate_sha256_hex(&entry.sha256, &entry.path)?;
        }

        for (from_key, patch) in &self.patches {
            let parsed_key: SemVer = from_key.parse()?;
            if parsed_key != patch.from_version {
                return Err(UpdateError::InvalidArgument {
                    message: format!(
                        "patch key '{from_key}' does not match descriptor fromVersion '{}'",
                        patch.from_version
                    ),
                });
            }
            validate_relative_path(&patch.url)?;
            if patch.url.contains("://") {
                return Err(UpdateError::PathEscape {
                    path: patch.url.clone(),
                    reason: "patch url must be relative to feed root".to_owned(),
                });
            }
            if patch.size > MAX_SINGLE_FILE_BYTES * 2 {
                return Err(UpdateError::SizeLimitExceeded {
                    context: patch.url.clone(),
                    size: patch.size,
                    max: MAX_SINGLE_FILE_BYTES * 2,
                });
            }
            validate_sha256_hex(&patch.sha256, &patch.url)?;
        }
        Ok(())
    }

    /// Returns the feed-relative CAS blob URL `blobs/<sha256[0..2]>/<sha256>.zblob` for a digest.
    #[must_use]
    pub fn blob_relative_url(sha256_hex_str: &str) -> String {
        let lower = sha256_hex_str.to_ascii_lowercase();
        let prefix = &lower[..2.min(lower.len())];
        format!("blobs/{prefix}/{lower}.zblob")
    }
}

pub(crate) fn validate_sha256_hex(hex: &str, context: &str) -> Result<[u8; 32], UpdateError> {
    decode_hex_exact::<32>(hex).map_err(|reason| UpdateError::InvalidArgument {
        message: format!("invalid sha256 digest for '{context}': {reason}"),
    })
}

/// Locally scanned managed file inside `app_root`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedFile {
    /// Normalized forward-slash relative path.
    pub path: String,
    /// Byte length on disk.
    pub size: u64,
    /// Lowercase 64-char hex SHA-256 digest.
    pub sha256: String,
    /// Detected executable mode.
    pub exec: ExecutableMode,
    /// Classified payload layer.
    pub layer: PayloadLayer,
}

/// Obsolete local file scheduled for removal during an upgrade.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovedEntry {
    /// Normalized forward-slash relative path.
    pub path: String,
    /// SHA-256 digest observed at scan time.
    pub sha256: String,
    /// Classified payload layer of the removed file.
    pub layer: PayloadLayer,
}

/// Comparison between a scanned local `app_root` and a target [`ReleaseManifest`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeDiff {
    /// Files present in the target manifest that do not exist locally.
    pub added: Vec<ManifestEntry>,
    /// Files present locally whose content digest (or Unix executable mode) differs from target.
    pub modified: Vec<ManifestEntry>,
    /// Managed local files absent from the target manifest (never includes `Data/**` or `.nodu-update/**`).
    pub removed: Vec<RemovedEntry>,
    /// Managed files already matching the target SHA-256 and executable mode (0 bytes downloaded).
    pub unchanged: Vec<ManifestEntry>,
}

impl TreeDiff {
    /// Returns `true` when there are no added, modified, or removed managed files.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.modified.is_empty() && self.removed.is_empty()
    }
}

/// Iteratively scans `app_root` into a deterministic `path -> ScannedFile` map with a hard depth
/// cap of [`MAX_DIRECTORY_DEPTH`].
///
/// Ignores top-level `.nodu-update` and `Data` (case-insensitive), `.DS_Store`, `._*` AppleDouble
/// files, and symbolic links.
///
/// # Errors
///
/// Returns [`UpdateError::Io`], [`UpdateError::PermissionDenied`], [`UpdateError::PathEscape`], or
/// [`UpdateError::SizeLimitExceeded`].
pub fn scan_app_tree(app_root: &Path) -> Result<BTreeMap<String, ScannedFile>, UpdateError> {
    if !app_root.exists() {
        return Err(UpdateError::InvalidArgument {
            message: format!("app_root '{}' does not exist", app_root.display()),
        });
    }
    let mut out = BTreeMap::new();
    let mut stack = vec![ScanDirFrame {
        dir: app_root.to_path_buf(),
        rel_prefix: String::new(),
        depth: 0,
    }];

    while let Some(frame) = stack.pop() {
        let entries = fs::read_dir(&frame.dir)
            .map_err(|err| UpdateError::from_io("reading directory", &frame.dir, err))?;
        let mut sorted_entries = Vec::new();
        for item in entries {
            let entry =
                item.map_err(|err| UpdateError::from_io("iterating directory", &frame.dir, err))?;
            sorted_entries.push(entry);
        }
        sorted_entries.sort_by_key(fs::DirEntry::file_name);

        let mut child_dirs = Vec::new();

        for entry in sorted_entries {
            let os_name = entry.file_name();
            let Some(name) = os_name.to_str() else {
                return Err(UpdateError::InvalidArgument {
                    message: format!(
                        "non-UTF-8 filename encountered under '{}'",
                        entry.path().display()
                    ),
                });
            };
            if should_ignore_entry(frame.depth, name) {
                continue;
            }
            let full_path = entry.path();
            let meta = fs::symlink_metadata(&full_path)
                .map_err(|err| UpdateError::from_io("reading symlink metadata", &full_path, err))?;
            if meta.file_type().is_symlink() {
                continue;
            }
            let rel_path = if frame.rel_prefix.is_empty() {
                name.to_owned()
            } else {
                format!("{}/{name}", frame.rel_prefix)
            };

            if meta.is_dir() {
                validate_relative_path(&rel_path)?;
                let next_depth = frame.depth + 1;
                if next_depth > MAX_DIRECTORY_DEPTH {
                    return Err(UpdateError::PathEscape {
                        path: rel_path,
                        reason: format!(
                            "directory nesting depth {next_depth} exceeds maximum limit of {MAX_DIRECTORY_DEPTH}"
                        ),
                    });
                }
                child_dirs.push(ScanDirFrame {
                    dir: full_path,
                    rel_prefix: rel_path,
                    depth: next_depth,
                });
            } else if meta.is_file() {
                validate_relative_path(&rel_path)?;
                if meta.len() > MAX_SINGLE_FILE_BYTES {
                    return Err(UpdateError::SizeLimitExceeded {
                        context: rel_path,
                        size: meta.len(),
                        max: MAX_SINGLE_FILE_BYTES,
                    });
                }
                let (size, digest) = sha256_file(&full_path)?;
                let exec = detect_executable_mode(&full_path, &meta);
                let layer = classify_layer(&rel_path);
                out.insert(
                    rel_path.clone(),
                    ScannedFile {
                        path: rel_path,
                        size,
                        sha256: encode_hex_lower(&digest),
                        exec,
                        layer,
                    },
                );
            }
        }

        for child in child_dirs.into_iter().rev() {
            stack.push(child);
        }
    }

    Ok(out)
}

struct ScanDirFrame {
    dir: PathBuf,
    rel_prefix: String,
    depth: usize,
}

/// Computes the file-level [`TreeDiff`] between a local scan and `manifest`.
#[must_use]
pub fn diff_tree_against_manifest(
    local: &BTreeMap<String, ScannedFile>,
    manifest: &ReleaseManifest,
) -> TreeDiff {
    let mut added = Vec::new();
    let mut modified = Vec::new();
    let mut unchanged = Vec::new();
    let mut target_paths = BTreeSet::new();

    for entry in &manifest.files {
        target_paths.insert(entry.path.as_str());
        match local.get(&entry.path) {
            None => added.push(entry.clone()),
            Some(local_file) => {
                let digest_matches = local_file.sha256.eq_ignore_ascii_case(&entry.sha256)
                    && local_file.size == entry.size;
                let mode_matches = if cfg!(unix) {
                    local_file.exec == entry.exec
                } else {
                    true
                };
                if digest_matches && mode_matches {
                    unchanged.push(entry.clone());
                } else {
                    modified.push(entry.clone());
                }
            }
        }
    }

    let mut removed = Vec::new();
    for (path, local_file) in local {
        if !target_paths.contains(path.as_str()) {
            removed.push(RemovedEntry {
                path: path.clone(),
                sha256: local_file.sha256.clone(),
                layer: local_file.layer,
            });
        }
    }

    TreeDiff {
        added,
        modified,
        removed,
        unchanged,
    }
}

/// Classifies the required [`ApplyStrategy`] from a [`TreeDiff`] and optional host runtime version.
#[must_use]
pub fn classify_apply_strategy(
    diff: &TreeDiff,
    manifest: &ReleaseManifest,
    current_runtime_version: Option<&SemVer>,
) -> ApplyStrategy {
    if let (Some(min_rt), Some(cur_rt)) = (
        manifest.min_runtime_version.as_ref(),
        current_runtime_version,
    ) && cur_rt < min_rt
    {
        return ApplyStrategy::RequiresFullInstaller;
    }

    let all_frontend = diff
        .added
        .iter()
        .all(|entry| entry.layer == PayloadLayer::Frontend)
        && diff
            .modified
            .iter()
            .all(|entry| entry.layer == PayloadLayer::Frontend)
        && diff
            .removed
            .iter()
            .all(|entry| entry.layer == PayloadLayer::Frontend);

    if all_frontend {
        ApplyStrategy::FrontendReload
    } else {
        ApplyStrategy::OutOfProcessRestart
    }
}

/// Computes the raw 32-byte SHA-256 digest of `bytes`.
#[must_use]
pub fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().into()
}

/// Computes the 64-character lowercase hex SHA-256 digest of `bytes`.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    encode_hex_lower(&sha256_bytes(bytes))
}

/// Streams `path` through SHA-256 and returns `(byte_len, digest)`.
///
/// # Errors
///
/// Returns [`UpdateError::Io`] or [`UpdateError::PermissionDenied`] on read failure.
pub fn sha256_file(path: &Path) -> Result<(u64, [u8; 32]), UpdateError> {
    let mut file = File::open(path)
        .map_err(|err| UpdateError::from_io("opening file for sha256", path, err))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 8 * 1024];
    let mut total = 0u64;
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|err| UpdateError::from_io("reading file for sha256", path, err))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
    }
    Ok((total, hasher.finalize().into()))
}

pub(crate) fn detect_executable_mode(path: &Path, meta: &fs::Metadata) -> ExecutableMode {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = path;
        if meta.permissions().mode() & 0o111 != 0 {
            ExecutableMode::Executable
        } else {
            ExecutableMode::Regular
        }
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        if ext.eq_ignore_ascii_case("exe")
            || ext.eq_ignore_ascii_case("bat")
            || ext.eq_ignore_ascii_case("cmd")
            || ext.eq_ignore_ascii_case("com")
        {
            ExecutableMode::Executable
        } else {
            ExecutableMode::Regular
        }
    }
}
