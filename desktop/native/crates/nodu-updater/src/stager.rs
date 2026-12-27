// SPDX-License-Identifier: MIT
//! Signed remote/local feed checking, zero-download unchanged file skipping, and delta/CAS staging.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::crypto::{TrustRoot, encode_hex_lower};
use crate::delta::{
    DeltaHeader, MAX_PATCH_ARCHIVE_BYTES, MAX_SINGLE_FILE_BYTES, PatchEntry, decompress_zblob,
    stream_pak_entries, unpack_delta,
};
use crate::error::UpdateError;
use crate::manifest::{
    LatestIndex, MANIFEST_SCHEMA_VERSION, ManifestEntry, ReleaseManifest, RemovedEntry,
    ScannedFile, SemVer, TreeDiff, classify_apply_strategy, diff_tree_against_manifest,
    scan_app_tree, sha256_file, sha256_hex,
};
use crate::paths::{
    ApplyStrategy, ExecutableMode, PayloadLayer, VersionPolicy, resolve_contained_path,
    validate_relative_path,
};
use crate::repo::write_file_atomic;

const MAX_INDEX_BYTES: u64 = 1024 * 1024;
pub(crate) const MAX_SIGNATURE_BYTES: u64 = 4096;
pub(crate) const MAX_MANIFEST_CAP_BYTES: u64 = 32 * 1024 * 1024;
pub(crate) const STAGED_MANIFEST_FILE_NAME: &str = "manifest.json";
pub(crate) const STAGED_MANIFEST_SIG_FILE_NAME: &str = "manifest.json.sig";
const TEMP_PAK_FILE_NAME: &str = ".patch-download.pak";
const HTTP_TIMEOUT_SECS: u64 = 60;

/// Outcome status of [`check_update`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    /// Installed version is already newer than or equal to the remote version under [`VersionPolicy::UpgradeOnly`].
    NotNeeded,
    /// Target version is eligible for staging and application.
    UpdateAvailable,
}

/// Transfer mechanism used (or estimated) to reconstruct changed files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferMode {
    /// No update needed (`updateAvailable: false`).
    NotNeeded,
    /// All target files already match local files on disk (0 network bytes).
    LocalOnly,
    /// Single multi-file `.pak` patch archive covers the version transition.
    PatchArchive,
    /// Content-addressed `.zblob` chunks fetched per changed/added file.
    CasBlobs,
    /// Primary `.pak` archive plus `.zblob` fallback for locally drifted base files.
    HybridPatchAndBlobs,
}

/// Configuration for [`check_update`].
#[derive(Debug, Clone)]
pub struct CheckOptions {
    /// Installed managed payload directory (`app_root`).
    pub app_root: PathBuf,
    /// Currently installed application SemVer.
    pub current_version: SemVer,
    /// Target OS/architecture tuple (e.g., `"darwin-arm64"`, `"win32-x64"`).
    pub platform: String,
    /// Base feed URL (`https://...`, `http://...`, `file://...`, or local directory path).
    pub feed_url: String,
    /// Optional host Electron/runtime SemVer used to detect `RequiresFullInstaller`.
    pub current_runtime_version: Option<SemVer>,
    /// Pinned Ed25519 trust root used to verify `.sig` detached signatures.
    pub trust_root: TrustRoot,
    /// Upgrade-only vs explicit target/downgrade policy.
    pub version_policy: VersionPolicy,
}

/// Structured result returned by [`check_update`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckReport {
    /// Whether an eligible update is available or not needed.
    pub status: CheckStatus,
    /// Convenience boolean wire field (`false` when `status == CheckStatus::NotNeeded`).
    pub update_available: bool,
    /// Installed SemVer supplied by the caller.
    pub current_version: SemVer,
    /// Remote latest SemVer authenticated by `latest-<platform>.json.sig`.
    pub latest_version: SemVer,
    /// Platform tuple verified against remote metadata.
    pub platform: String,
    /// Remote release channel name.
    pub channel: String,
    /// Publication timestamp from the signed release index.
    pub published_at: String,
    /// Classified activation strategy when an update is available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strategy: Option<ApplyStrategy>,
    /// Expected payload transfer mode.
    pub transfer_mode: TransferMode,
    /// Estimated network download size in bytes (`0` when up-to-date).
    pub estimated_download_bytes: u64,
    /// Count of newly added files in the target release.
    pub added_files: usize,
    /// Count of modified files in the target release.
    pub modified_files: usize,
    /// Count of obsolete managed files to be removed.
    pub removed_files: usize,
    /// Count of unchanged local files skipped with 0 network bytes.
    pub unchanged_files: usize,
    /// Optional minimum compatible host runtime SemVer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_runtime_version: Option<SemVer>,
    /// Optional release notes summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

/// Configuration for [`stage_update`].
#[derive(Debug, Clone)]
pub struct StageOptions {
    /// Installed managed payload directory (`app_root`).
    pub app_root: PathBuf,
    /// Currently installed application SemVer.
    pub current_version: SemVer,
    /// Target OS/architecture tuple.
    pub platform: String,
    /// Base feed URL (`https://...`, `http://...`, `file://...`, or local directory path).
    pub feed_url: String,
    /// Optional staging directory. The default is under the installation's private update state.
    pub staging_root: Option<PathBuf>,
    /// Optional host Electron/runtime SemVer checked against `minRuntimeVersion`.
    pub current_runtime_version: Option<SemVer>,
    /// Pinned Ed25519 trust root used to verify `.sig` detached signatures.
    pub trust_root: TrustRoot,
    /// Upgrade-only vs explicit target/downgrade policy.
    pub version_policy: VersionPolicy,
}

/// Single verified staged file ready to be moved into `app_root` by [`crate::apply_plan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedWriteOp {
    /// Normalized forward-slash path relative to `app_root`.
    pub path: String,
    /// Verified byte size of the staged file.
    pub target_size: u64,
    /// Verified 64-char lowercase hex SHA-256 of the staged file.
    pub target_sha256: String,
    /// Executable mode applied to the staged file.
    pub exec: ExecutableMode,
    /// Classified payload layer.
    pub layer: PayloadLayer,
    /// Previous local SHA-256 at stage time (`None` for newly added files).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_sha256: Option<String>,
}

/// Persisted `<staging_root>/tx-<target_ver>/stage-plan.json` consumed by [`crate::apply_plan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagePlan {
    /// Schema version (must equal [`MANIFEST_SCHEMA_VERSION`]).
    pub schema: u32,
    /// Target `app_root` directory to update.
    pub app_root: PathBuf,
    /// Transaction directory holding `files/` and `stage-plan.json`.
    pub staging_tx_dir: PathBuf,
    /// Installed SemVer against which staging ran.
    pub source_version: SemVer,
    /// Authenticated target SemVer to activate.
    pub target_version: SemVer,
    /// Verified OS/architecture platform tuple.
    pub platform: String,
    /// Classified activation strategy (`FrontendReload` vs `OutOfProcessRestart`).
    pub strategy: ApplyStrategy,
    /// Added and modified files staged under `<staging_tx_dir>/files/<path>`.
    pub writes: Vec<StagedWriteOp>,
    /// Obsolete managed files to back up and remove during apply.
    pub removes: Vec<RemovedEntry>,
    /// Number of unchanged managed files left untouched on disk.
    pub unchanged_files: usize,
}

/// Summary returned after [`stage_update`] verifies all staged files and writes `stage-plan.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StageReport {
    /// Installed SemVer prior to apply.
    pub source_version: SemVer,
    /// Staged target SemVer ready to apply.
    pub target_version: SemVer,
    /// Verified platform tuple.
    pub platform: String,
    /// Activation strategy (`FrontendReload` or `OutOfProcessRestart`).
    pub strategy: ApplyStrategy,
    /// Transfer mode actually used during staging.
    pub transfer_mode: TransferMode,
    /// Path to `<staging_root>/tx-<target_ver>/stage-plan.json`.
    pub plan_path: PathBuf,
    /// Path to `<staging_root>/tx-<target_ver>`.
    pub staging_tx_dir: PathBuf,
    /// Total payload bytes downloaded over `.pak` + `.zblob` fetches.
    pub downloaded_bytes: u64,
    /// Number of `.pak` archive fetches performed (`0` or `1`).
    pub pak_requests: usize,
    /// Number of individual `.zblob` CAS fetches performed (`0` for unchanged files and clean `.pak` updates).
    pub blob_requests: usize,
    /// Count of files reconstructed via `NoduPatch v1` binary delta against local base files.
    pub delta_reconstructed_files: usize,
    /// Count of files staged (`added + modified`).
    pub staged_files: usize,
    /// Count of obsolete files scheduled for removal.
    pub removed_files: usize,
    /// Count of unchanged local files skipped with 0 network bytes.
    pub unchanged_files: usize,
}

/// Checks a remote or local update feed, verifies Ed25519 signatures on raw metadata bytes before
/// JSON parsing, enforces [`VersionPolicy`], and classifies [`ApplyStrategy`] + download size.
///
/// # Errors
///
/// Returns [`UpdateError`] on network failure, invalid signature, platform mismatch, path escape,
/// or malformed metadata.
pub async fn check_update(options: &CheckOptions) -> Result<CheckReport, UpdateError> {
    let platform = crate::profile::update_platform(&options.app_root, &options.platform)?;
    let feed = FeedClient::new(&options.feed_url)?;
    let latest = fetch_and_verify_latest(&feed, &platform, &options.trust_root).await?;

    if options.version_policy == VersionPolicy::UpgradeOnly
        && latest.version <= options.current_version
    {
        return Ok(CheckReport {
            status: CheckStatus::NotNeeded,
            update_available: false,
            current_version: options.current_version.clone(),
            latest_version: latest.version,
            platform,
            channel: latest.channel,
            published_at: latest.published_at,
            strategy: None,
            transfer_mode: TransferMode::NotNeeded,
            estimated_download_bytes: 0,
            added_files: 0,
            modified_files: 0,
            removed_files: 0,
            unchanged_files: 0,
            min_runtime_version: latest.min_runtime_version,
            notes: latest.notes,
        });
    }

    let verified =
        fetch_and_verify_manifest(&feed, &latest, &platform, &options.trust_root).await?;
    let manifest = verified.manifest;
    for entry in &manifest.files {
        resolve_contained_path(&options.app_root, &entry.path)?;
    }

    let local = scan_app_tree(&options.app_root)?;
    let diff = diff_tree_against_manifest(&local, &manifest);
    let strategy =
        classify_apply_strategy(&diff, &manifest, options.current_runtime_version.as_ref());

    let needs_remote_bytes = diff
        .added
        .iter()
        .chain(diff.modified.iter())
        .any(|entry| !local_has_matching_content(&local, entry));

    let (transfer_mode, estimated_download_bytes) = if !needs_remote_bytes {
        (TransferMode::LocalOnly, 0)
    } else if let Some(patch_desc) = manifest.patches.get(&options.current_version.to_string()) {
        (TransferMode::PatchArchive, patch_desc.size)
    } else {
        let sum = diff
            .added
            .iter()
            .chain(diff.modified.iter())
            .filter(|entry| !local_has_matching_content(&local, entry))
            .fold(0u64, |acc, entry| {
                acc.saturating_add(entry.blob_size.unwrap_or(entry.size))
            });
        (TransferMode::CasBlobs, sum)
    };

    Ok(CheckReport {
        status: CheckStatus::UpdateAvailable,
        update_available: true,
        current_version: options.current_version.clone(),
        latest_version: manifest.version,
        platform,
        channel: manifest.channel,
        published_at: manifest.published_at,
        strategy: Some(strategy),
        transfer_mode,
        estimated_download_bytes,
        added_files: diff.added.len(),
        modified_files: diff.modified.len(),
        removed_files: diff.removed.len(),
        unchanged_files: diff.unchanged.len(),
        min_runtime_version: manifest.min_runtime_version,
        notes: manifest.notes,
    })
}

/// Authenticates remote metadata, skips all unchanged local files with 0 blob requests, reconstructs
/// changed files via `.pak` binary deltas (falling back seamlessly to `.zblob` CAS blobs when needed),
/// verifies every staged file's SHA-256 and executable mode, and writes `stage-plan.json`.
///
/// # Errors
///
/// Returns [`UpdateError`] on signature failure, downgrade under [`VersionPolicy::UpgradeOnly`],
/// incompatible runtime, path escape, read-only `app_root`, corrupt delta, or digest mismatch.
pub async fn stage_update(options: &StageOptions) -> Result<StageReport, UpdateError> {
    let platform = crate::profile::update_platform(&options.app_root, &options.platform)?;
    let feed = FeedClient::new(&options.feed_url)?;
    let latest = fetch_and_verify_latest(&feed, &platform, &options.trust_root).await?;

    if options.version_policy == VersionPolicy::UpgradeOnly
        && latest.version <= options.current_version
    {
        return Err(UpdateError::DowngradeRejected {
            current: options.current_version.to_string(),
            target: latest.version.to_string(),
        });
    }

    let verified =
        fetch_and_verify_manifest(&feed, &latest, &platform, &options.trust_root).await?;

    // Validate every manifest path and check on-disk ancestors for escaping symlinks upfront.
    for entry in &verified.manifest.files {
        resolve_contained_path(&options.app_root, &entry.path)?;
    }

    let local = scan_app_tree(&options.app_root)?;
    let diff = diff_tree_against_manifest(&local, &verified.manifest);
    let strategy = classify_apply_strategy(
        &diff,
        &verified.manifest,
        options.current_runtime_version.as_ref(),
    );

    if strategy == ApplyStrategy::RequiresFullInstaller {
        let required = verified
            .manifest
            .min_runtime_version
            .as_ref()
            .map_or_else(|| "unknown".to_owned(), ToString::to_string);
        let current = options
            .current_runtime_version
            .as_ref()
            .map_or_else(|| "unknown".to_owned(), ToString::to_string);
        return Err(UpdateError::RuntimeIncompatible { current, required });
    }

    // Preserve native Windows paths in returned plans (canonicalize adds a verbatim prefix).
    let canonical = if cfg!(target_os = "macos") {
        fs::canonicalize(&options.app_root)
            .map_err(|err| UpdateError::from_io("resolving application", &options.app_root, err))?
    } else {
        options.app_root.clone()
    };
    let staging_root =
        crate::installation::staging_root(&canonical, options.staging_root.as_deref())?;

    let tx_dir = staging_root.join(format!("tx-{}", verified.manifest.version));
    if fs::symlink_metadata(&tx_dir).is_ok() {
        crate::installation::ensure_directory(&tx_dir)?;
        fs::remove_dir_all(&tx_dir)
            .map_err(|err| UpdateError::from_io("cleaning stale staging tx_dir", &tx_dir, err))?;
    }
    let tx_files_dir = tx_dir.join("files");
    fs::create_dir(&tx_dir)
        .map_err(|err| UpdateError::from_io("creating staging transaction", &tx_dir, err))?;
    let mut cleanup_guard = StagingCleanupGuard::new(tx_dir.clone());
    fs::create_dir(&tx_files_dir).map_err(|err| {
        UpdateError::from_io("creating staging files directory", &tx_files_dir, err)
    })?;

    let prepared = PreparedStage {
        verified,
        local,
        diff,
        strategy,
    };

    match stage_into_tx_dir(options, &feed, prepared, &tx_dir).await {
        Ok(report) => {
            cleanup_guard.disarm();
            Ok(report)
        }
        Err(err) => {
            cleanup_guard.cleanup_explicit();
            Err(err)
        }
    }
}

struct VerifiedManifest {
    manifest: ReleaseManifest,
    raw_bytes: Vec<u8>,
    raw_sig_bytes: Vec<u8>,
}

struct PreparedStage {
    verified: VerifiedManifest,
    local: BTreeMap<String, ScannedFile>,
    diff: TreeDiff,
    strategy: ApplyStrategy,
}

async fn stage_into_tx_dir(
    options: &StageOptions,
    feed: &FeedClient,
    prepared: PreparedStage,
    tx_dir: &Path,
) -> Result<StageReport, UpdateError> {
    let PreparedStage {
        verified,
        local,
        diff,
        strategy,
    } = prepared;
    let manifest = verified.manifest;
    let tx_files_dir = tx_dir.join("files");

    // Persist exact raw verified manifest bytes and detached signature so `apply_plan` can
    // cryptographically re-verify the entire transaction before trusting `stage-plan.json`.
    write_file_atomic(&tx_dir.join(STAGED_MANIFEST_FILE_NAME), &verified.raw_bytes)?;
    write_file_atomic(
        &tx_dir.join(STAGED_MANIFEST_SIG_FILE_NAME),
        &verified.raw_sig_bytes,
    )?;

    let needed: Vec<&ManifestEntry> = diff.added.iter().chain(diff.modified.iter()).collect();
    let needs_remote_bytes = needed
        .iter()
        .any(|entry| !local_has_matching_content(&local, entry));

    let mut downloaded_bytes = 0u64;
    let mut pak_requests = 0usize;
    let mut blob_requests = 0usize;
    let mut delta_reconstructed_files = 0usize;
    let mut staged_from_pak = BTreeSet::new();

    if needs_remote_bytes
        && let Some(patch_desc) = manifest.patches.get(&options.current_version.to_string())
    {
        let pak_temp_path = tx_dir.join(TEMP_PAK_FILE_NAME);
        let (pak_disk_len, actual_pak_sha) = feed
            .fetch_to_file(&patch_desc.url, &pak_temp_path, patch_desc.size)
            .await?;
        if pak_disk_len != patch_desc.size {
            let _ = fs::remove_file(&pak_temp_path);
            return Err(UpdateError::SizeLimitExceeded {
                context: patch_desc.url.clone(),
                size: pak_disk_len,
                max: patch_desc.size,
            });
        }
        if !actual_pak_sha.eq_ignore_ascii_case(&patch_desc.sha256) {
            let _ = fs::remove_file(&pak_temp_path);
            return Err(UpdateError::DigestMismatch {
                context: patch_desc.url.clone(),
                expected: patch_desc.sha256.clone(),
                actual: actual_pak_sha,
            });
        }
        downloaded_bytes = downloaded_bytes.saturating_add(pak_disk_len);
        pak_requests += 1;

        let needed_by_path: BTreeMap<&str, &ManifestEntry> = needed
            .iter()
            .copied()
            .map(|entry| (entry.path.as_str(), entry))
            .collect();

        let pak_file = File::open(&pak_temp_path).map_err(|err| {
            UpdateError::from_io("opening temporary .pak archive", &pak_temp_path, err)
        })?;
        let stream_res = stream_pak_entries(BufReader::new(pak_file), |pak_entry| {
            let Some(&manifest_entry) = needed_by_path.get(pak_entry.path()) else {
                return Ok(());
            };
            if local_has_matching_content(&local, manifest_entry) {
                return Ok(());
            }
            if let Some(reconstructed_bytes) = reconstruct_single_pak_entry(
                &pak_entry,
                manifest_entry,
                local.get(&manifest_entry.path),
                &options.app_root,
                &mut delta_reconstructed_files,
            )? {
                write_and_verify_staged_file(
                    &options.app_root,
                    &tx_files_dir,
                    manifest_entry,
                    &reconstructed_bytes,
                )?;
                staged_from_pak.insert(manifest_entry.path.clone());
            }
            Ok(())
        });
        let _ = fs::remove_file(&pak_temp_path);
        stream_res?;
    }

    let mut writes = Vec::with_capacity(needed.len());

    for entry in needed {
        let local_entry = local.get(&entry.path);
        if !staged_from_pak.contains(&entry.path) {
            let reconstructed_bytes = if local_has_matching_content(&local, entry) {
                let local_path = options.app_root.join(&entry.path);
                fs::read(&local_path).map_err(|err| {
                    UpdateError::from_io(
                        "reading local file for permission staging",
                        &local_path,
                        err,
                    )
                })?
            } else {
                let blob_rel = ReleaseManifest::blob_relative_url(&entry.sha256);
                let max_blob = entry
                    .blob_size
                    .unwrap_or(MAX_SINGLE_FILE_BYTES)
                    .min(MAX_SINGLE_FILE_BYTES);
                let blob_raw = feed.fetch_bytes(&blob_rel, max_blob).await?;
                downloaded_bytes = downloaded_bytes.saturating_add(blob_raw.len() as u64);
                blob_requests += 1;
                decompress_zblob(&blob_raw, entry.size, &entry.sha256, &entry.path)?
            };
            write_and_verify_staged_file(
                &options.app_root,
                &tx_files_dir,
                entry,
                &reconstructed_bytes,
            )?;
        }

        writes.push(StagedWriteOp {
            path: entry.path.clone(),
            target_size: entry.size,
            target_sha256: entry.sha256.clone(),
            exec: entry.exec,
            layer: entry.layer,
            previous_sha256: local_entry.map(|lf| lf.sha256.clone()),
        });
    }

    let transfer_mode = match (pak_requests > 0, blob_requests > 0) {
        (false, false) => TransferMode::LocalOnly,
        (true, false) => TransferMode::PatchArchive,
        (false, true) => TransferMode::CasBlobs,
        (true, true) => TransferMode::HybridPatchAndBlobs,
    };

    let plan = StagePlan {
        schema: MANIFEST_SCHEMA_VERSION,
        app_root: options.app_root.clone(),
        staging_tx_dir: tx_dir.to_path_buf(),
        source_version: options.current_version.clone(),
        target_version: manifest.version.clone(),
        platform: manifest.platform,
        strategy,
        writes,
        removes: diff.removed,
        unchanged_files: diff.unchanged.len(),
    };

    let plan_path = tx_dir.join("stage-plan.json");
    let mut plan_json = serde_json::to_vec_pretty(&plan).map_err(|source| UpdateError::Json {
        context: "stage-plan.json".to_owned(),
        source,
    })?;
    plan_json.push(b'\n');
    write_file_atomic(&plan_path, &plan_json)?;

    Ok(StageReport {
        source_version: plan.source_version,
        target_version: plan.target_version,
        platform: plan.platform,
        strategy: plan.strategy,
        transfer_mode,
        plan_path,
        staging_tx_dir: tx_dir.to_path_buf(),
        downloaded_bytes,
        pak_requests,
        blob_requests,
        delta_reconstructed_files,
        staged_files: plan.writes.len(),
        removed_files: plan.removes.len(),
        unchanged_files: plan.unchanged_files,
    })
}

fn write_and_verify_staged_file(
    app_root: &Path,
    tx_files_dir: &Path,
    entry: &ManifestEntry,
    reconstructed_bytes: &[u8],
) -> Result<(), UpdateError> {
    let staged_file_path = tx_files_dir.join(&entry.path);
    if let Some(parent) = staged_file_path.parent() {
        fs::create_dir_all(parent).map_err(|err| {
            UpdateError::from_io("creating staged file parent directory", parent, err)
        })?;
    }
    fs::write(&staged_file_path, reconstructed_bytes).map_err(|err| {
        UpdateError::from_io("writing staged reconstructed file", &staged_file_path, err)
    })?;
    apply_executable_mode(&staged_file_path, entry.exec)?;

    // Verify written file digest, byte size, and Unix executable mode on disk.
    let (disk_size, disk_sha) = sha256_file(&staged_file_path)?;
    if disk_size != entry.size {
        return Err(UpdateError::SizeLimitExceeded {
            context: entry.path.clone(),
            size: disk_size,
            max: entry.size,
        });
    }
    let disk_sha_hex = encode_hex_lower(&disk_sha);
    if !disk_sha_hex.eq_ignore_ascii_case(&entry.sha256) {
        return Err(UpdateError::DigestMismatch {
            context: entry.path.clone(),
            expected: entry.sha256.clone(),
            actual: disk_sha_hex,
        });
    }
    verify_payload_mode(&staged_file_path, entry.exec, app_root)
}

/// A separate staging volume (e.g. exFAT) may expose only synthetic Unix
/// permissions. Those bytes cannot be renamed into the installation. The
/// cross-volume path must set and verify permissions again on the install disk.
pub(crate) fn verify_payload_mode(
    path: &Path,
    expected: ExecutableMode,
    install_volume: &Path,
) -> Result<(), UpdateError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = fs::symlink_metadata(path)
            .map_err(|err| UpdateError::from_io("verifying update file permissions", path, err))?;
        let actual = crate::manifest::detect_executable_mode(path, &meta);
        if actual != expected {
            let install = fs::metadata(install_volume).map_err(|err| {
                UpdateError::from_io("checking installation volume", install_volume, err)
            })?;
            if meta.dev() == install.dev() {
                return Err(UpdateError::InvalidArgument {
                    message: format!(
                        "executable mode mismatch for '{}': expected {expected:?}, got {actual:?}",
                        path.display()
                    ),
                });
            }
        }
    }
    #[cfg(not(unix))]
    let _ = (path, expected, install_volume);
    Ok(())
}

fn local_has_matching_content(
    local: &BTreeMap<String, ScannedFile>,
    entry: &ManifestEntry,
) -> bool {
    local
        .get(&entry.path)
        .is_some_and(|lf| lf.size == entry.size && lf.sha256.eq_ignore_ascii_case(&entry.sha256))
}

fn reconstruct_single_pak_entry(
    pak_entry: &PatchEntry,
    entry: &ManifestEntry,
    local_entry: Option<&ScannedFile>,
    app_root: &Path,
    delta_count: &mut usize,
) -> Result<Option<Vec<u8>>, UpdateError> {
    match pak_entry {
        PatchEntry::FullZlib { zlib_bytes, .. } => {
            let bytes = decompress_zblob(zlib_bytes, entry.size, &entry.sha256, &entry.path)?;
            Ok(Some(bytes))
        }
        PatchEntry::Delta { ndp1_bytes, .. } => {
            let header = DeltaHeader::parse(ndp1_bytes)?;
            let expected_base_hex = encode_hex_lower(&header.base_sha256);
            let Some(local_file) = local_entry else {
                // Local base file missing; fall back seamlessly to CAS .zblob download.
                return Ok(None);
            };
            if local_file.size != header.base_size
                || !local_file.sha256.eq_ignore_ascii_case(&expected_base_hex)
            {
                // Local base file drifted from `current_version`; fall back seamlessly to CAS .zblob.
                return Ok(None);
            }
            let base_path = app_root.join(&entry.path);
            let base_bytes = fs::read(&base_path).map_err(|err| {
                UpdateError::from_io("reading local base file for delta unpack", &base_path, err)
            })?;
            let out = unpack_delta(&base_bytes, ndp1_bytes)?;
            if out.len() as u64 != entry.size {
                return Err(UpdateError::DeltaCorrupt {
                    reason: format!(
                        "delta target size {} for '{}' disagrees with manifest size {}",
                        out.len(),
                        entry.path,
                        entry.size
                    ),
                });
            }
            let out_sha = sha256_hex(&out);
            if !out_sha.eq_ignore_ascii_case(&entry.sha256) {
                return Err(UpdateError::DigestMismatch {
                    context: entry.path.clone(),
                    expected: entry.sha256.clone(),
                    actual: out_sha,
                });
            }
            *delta_count += 1;
            Ok(Some(out))
        }
    }
}

pub(crate) fn apply_executable_mode(path: &Path, exec: ExecutableMode) -> Result<(), UpdateError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = match exec {
            ExecutableMode::Regular => 0o644,
            ExecutableMode::Executable => 0o755,
        };
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
            .map_err(|err| UpdateError::from_io("setting executable permissions", path, err))?;
    }
    #[cfg(not(unix))]
    {
        let _ = (path, exec);
    }
    Ok(())
}

struct StagingCleanupGuard {
    tx_dir: PathBuf,
    armed: bool,
}

impl StagingCleanupGuard {
    const fn new(tx_dir: PathBuf) -> Self {
        Self {
            tx_dir,
            armed: true,
        }
    }

    const fn disarm(&mut self) {
        self.armed = false;
    }

    /// Performs full recursive cleanup explicitly on normal error paths outside `Drop`.
    fn cleanup_explicit(&mut self) {
        if self.armed {
            self.armed = false;
            let _ = fs::remove_dir_all(&self.tx_dir);
        }
    }
}

impl Drop for StagingCleanupGuard {
    fn drop(&mut self) {
        // Minimal non-recursive best-effort cleanup if the future is cancelled or dropped mid-flight.
        if self.armed {
            let _ = fs::remove_file(self.tx_dir.join(TEMP_PAK_FILE_NAME));
            let _ = fs::remove_file(self.tx_dir.join("stage-plan.json"));
            let _ = fs::remove_file(self.tx_dir.join(STAGED_MANIFEST_FILE_NAME));
            let _ = fs::remove_file(self.tx_dir.join(STAGED_MANIFEST_SIG_FILE_NAME));
            let _ = fs::remove_dir(self.tx_dir.join("files"));
            let _ = fs::remove_dir(&self.tx_dir);
        }
    }
}

async fn fetch_and_verify_latest(
    feed: &FeedClient,
    platform: &str,
    trust_root: &TrustRoot,
) -> Result<LatestIndex, UpdateError> {
    let latest_rel = format!("latest-{platform}.json");
    let latest_sig_rel = format!("{latest_rel}.sig");

    let raw_bytes = feed.fetch_bytes(&latest_rel, MAX_INDEX_BYTES).await?;
    let sig_bytes = feed
        .fetch_bytes(&latest_sig_rel, MAX_SIGNATURE_BYTES)
        .await
        .map_err(|_| UpdateError::SignatureInvalid {
            context: latest_rel.clone(),
        })?;
    let sig_text = std::str::from_utf8(&sig_bytes).map_err(|_| UpdateError::SignatureInvalid {
        context: latest_rel.clone(),
    })?;

    // Verify detached Ed25519 signature over raw bytes BEFORE trusting or parsing JSON!
    trust_root.verify_detached_hex(&raw_bytes, sig_text, &latest_rel)?;

    let latest: LatestIndex =
        serde_json::from_slice(&raw_bytes).map_err(|source| UpdateError::Json {
            context: latest_rel,
            source,
        })?;
    latest.validate(platform)?;
    Ok(latest)
}

async fn fetch_and_verify_manifest(
    feed: &FeedClient,
    latest: &LatestIndex,
    platform: &str,
    trust_root: &TrustRoot,
) -> Result<VerifiedManifest, UpdateError> {
    if latest.manifest_size > MAX_MANIFEST_CAP_BYTES {
        return Err(UpdateError::SizeLimitExceeded {
            context: latest.manifest_url.clone(),
            size: latest.manifest_size,
            max: MAX_MANIFEST_CAP_BYTES,
        });
    }
    let sig_rel = format!("{}.sig", latest.manifest_url);
    let raw_bytes = feed
        .fetch_bytes(&latest.manifest_url, MAX_MANIFEST_CAP_BYTES)
        .await?;
    let sig_bytes = feed
        .fetch_bytes(&sig_rel, MAX_SIGNATURE_BYTES)
        .await
        .map_err(|_| UpdateError::SignatureInvalid {
            context: latest.manifest_url.clone(),
        })?;
    let sig_text = std::str::from_utf8(&sig_bytes).map_err(|_| UpdateError::SignatureInvalid {
        context: latest.manifest_url.clone(),
    })?;

    // Authenticate detached Ed25519 signature on raw manifest bytes BEFORE JSON deserialization!
    trust_root.verify_detached_hex(&raw_bytes, sig_text, &latest.manifest_url)?;

    let actual_sha = sha256_hex(&raw_bytes);
    if !actual_sha.eq_ignore_ascii_case(&latest.manifest_sha256)
        || raw_bytes.len() as u64 != latest.manifest_size
    {
        return Err(UpdateError::DigestMismatch {
            context: latest.manifest_url.clone(),
            expected: latest.manifest_sha256.clone(),
            actual: actual_sha,
        });
    }

    let manifest: ReleaseManifest =
        serde_json::from_slice(&raw_bytes).map_err(|source| UpdateError::Json {
            context: latest.manifest_url.clone(),
            source,
        })?;
    manifest.validate(platform)?;
    if manifest.version != latest.version {
        return Err(UpdateError::InvalidArgument {
            message: format!(
                "manifest version '{}' does not match latest index version '{}'",
                manifest.version, latest.version
            ),
        });
    }
    Ok(VerifiedManifest {
        manifest,
        raw_bytes,
        raw_sig_bytes: sig_bytes,
    })
}

enum FeedTransport {
    Http {
        base_url: String,
        client: reqwest::Client,
    },
    LocalDir(PathBuf),
}

struct FeedClient {
    transport: FeedTransport,
}

impl FeedClient {
    fn new(feed_url: &str) -> Result<Self, UpdateError> {
        let trimmed = feed_url.trim();
        if trimmed.is_empty() {
            return Err(UpdateError::InvalidArgument {
                message: "feed_url must not be empty".to_owned(),
            });
        }

        if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(HTTP_TIMEOUT_SECS))
                .build()
                .map_err(|err| UpdateError::Network {
                    url: trimmed.to_owned(),
                    source: Box::new(err),
                })?;
            Ok(Self {
                transport: FeedTransport::Http {
                    base_url: trimmed.trim_end_matches('/').to_owned(),
                    client,
                },
            })
        } else if let Some(rest) = trimmed.strip_prefix("file://") {
            let local_path = parse_file_url_path(rest);
            Ok(Self {
                transport: FeedTransport::LocalDir(local_path),
            })
        } else {
            Ok(Self {
                transport: FeedTransport::LocalDir(PathBuf::from(trimmed)),
            })
        }
    }

    async fn fetch_bytes(&self, rel_url: &str, max_bytes: u64) -> Result<Vec<u8>, UpdateError> {
        validate_relative_path(rel_url)?;
        let hard_cap = max_bytes.min(MAX_PATCH_ARCHIVE_BYTES);
        match &self.transport {
            FeedTransport::Http { base_url, client } => {
                let url = format!("{base_url}/{rel_url}");
                let mut resp = client
                    .get(&url)
                    .send()
                    .await
                    .and_then(reqwest::Response::error_for_status)
                    .map_err(|err| UpdateError::Network {
                        url: url.clone(),
                        source: Box::new(err),
                    })?;

                if let Some(content_len) = resp.content_length()
                    && content_len > hard_cap
                {
                    return Err(UpdateError::SizeLimitExceeded {
                        context: url,
                        size: content_len,
                        max: hard_cap,
                    });
                }

                let mut buf = Vec::new();
                while let Some(chunk) = resp.chunk().await.map_err(|err| UpdateError::Network {
                    url: url.clone(),
                    source: Box::new(err),
                })? {
                    let next_len = (buf.len() as u64).saturating_add(chunk.len() as u64);
                    if next_len > hard_cap {
                        return Err(UpdateError::SizeLimitExceeded {
                            context: url,
                            size: next_len,
                            max: hard_cap,
                        });
                    }
                    buf.extend_from_slice(&chunk);
                }
                Ok(buf)
            }
            FeedTransport::LocalDir(root) => {
                let path = resolve_contained_path(root, rel_url)?;
                let file = File::open(&path).map_err(|err| UpdateError::Network {
                    url: format!("file://{}", path.display()),
                    source: Box::new(err),
                })?;
                let mut out = Vec::new();
                file.take(hard_cap + 1)
                    .read_to_end(&mut out)
                    .map_err(|err| UpdateError::Network {
                        url: format!("file://{}", path.display()),
                        source: Box::new(err),
                    })?;
                if out.len() as u64 > hard_cap {
                    return Err(UpdateError::SizeLimitExceeded {
                        context: path.display().to_string(),
                        size: out.len() as u64,
                        max: hard_cap,
                    });
                }
                Ok(out)
            }
        }
    }

    async fn fetch_to_file(
        &self,
        rel_url: &str,
        dest_path: &Path,
        max_bytes: u64,
    ) -> Result<(u64, String), UpdateError> {
        validate_relative_path(rel_url)?;
        let hard_cap = max_bytes.min(MAX_PATCH_ARCHIVE_BYTES);
        let dest_file = File::create(dest_path).map_err(|err| {
            UpdateError::from_io("creating temporary download file", dest_path, err)
        })?;
        let mut writer = BufWriter::new(dest_file);
        let mut hasher = Sha256::new();
        let mut written = 0u64;

        match &self.transport {
            FeedTransport::Http { base_url, client } => {
                let url = format!("{base_url}/{rel_url}");
                let mut resp = client
                    .get(&url)
                    .send()
                    .await
                    .and_then(reqwest::Response::error_for_status)
                    .map_err(|err| {
                        let _ = fs::remove_file(dest_path);
                        UpdateError::Network {
                            url: url.clone(),
                            source: Box::new(err),
                        }
                    })?;

                if let Some(content_len) = resp.content_length()
                    && content_len > hard_cap
                {
                    drop(writer);
                    let _ = fs::remove_file(dest_path);
                    return Err(UpdateError::SizeLimitExceeded {
                        context: url,
                        size: content_len,
                        max: hard_cap,
                    });
                }

                while let Some(chunk) = resp.chunk().await.map_err(|err| {
                    let _ = fs::remove_file(dest_path);
                    UpdateError::Network {
                        url: url.clone(),
                        source: Box::new(err),
                    }
                })? {
                    let next_len = written.saturating_add(chunk.len() as u64);
                    if next_len > hard_cap {
                        drop(writer);
                        let _ = fs::remove_file(dest_path);
                        return Err(UpdateError::SizeLimitExceeded {
                            context: url,
                            size: next_len,
                            max: hard_cap,
                        });
                    }
                    writer.write_all(&chunk).map_err(|err| {
                        let _ = fs::remove_file(dest_path);
                        UpdateError::from_io("writing temporary download chunk", dest_path, err)
                    })?;
                    hasher.update(&chunk);
                    written = next_len;
                }
            }
            FeedTransport::LocalDir(root) => {
                let path = match resolve_contained_path(root, rel_url) {
                    Ok(p) => p,
                    Err(err) => {
                        drop(writer);
                        let _ = fs::remove_file(dest_path);
                        return Err(err);
                    }
                };
                let mut src = File::open(&path).map_err(|err| {
                    let _ = fs::remove_file(dest_path);
                    UpdateError::Network {
                        url: format!("file://{}", path.display()),
                        source: Box::new(err),
                    }
                })?;
                let mut buf = [0u8; 8 * 1024];
                loop {
                    let n = src.read(&mut buf).map_err(|err| {
                        let _ = fs::remove_file(dest_path);
                        UpdateError::Network {
                            url: format!("file://{}", path.display()),
                            source: Box::new(err),
                        }
                    })?;
                    if n == 0 {
                        break;
                    }
                    let next_len = written.saturating_add(n as u64);
                    if next_len > hard_cap {
                        drop(writer);
                        let _ = fs::remove_file(dest_path);
                        return Err(UpdateError::SizeLimitExceeded {
                            context: path.display().to_string(),
                            size: next_len,
                            max: hard_cap,
                        });
                    }
                    writer.write_all(&buf[..n]).map_err(|err| {
                        let _ = fs::remove_file(dest_path);
                        UpdateError::from_io("writing temporary download chunk", dest_path, err)
                    })?;
                    hasher.update(&buf[..n]);
                    written = next_len;
                }
            }
        }

        writer.flush().map_err(|err| {
            let _ = fs::remove_file(dest_path);
            UpdateError::from_io("flushing temporary download file", dest_path, err)
        })?;
        let digest: [u8; 32] = hasher.finalize().into();
        Ok((written, encode_hex_lower(&digest)))
    }
}

fn parse_file_url_path(rest: &str) -> PathBuf {
    let bytes = rest.as_bytes();
    // Handle Windows `file:///D:/...` -> `D:/...`
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
        PathBuf::from(&rest[1..])
    } else {
        PathBuf::from(rest)
    }
}
