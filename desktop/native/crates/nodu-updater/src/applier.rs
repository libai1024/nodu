// SPDX-License-Identifier: MIT
//! Transactional file-swap applier, cross-platform process/lock waiting, macOS ad-hoc re-signing,
//! and automatic reverse journal rollback.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use fs2::FileExt;
use serde::{Deserialize, Serialize};

use crate::crypto::{TrustRoot, encode_hex_lower};
use crate::error::UpdateError;
use crate::manifest::{
    MANIFEST_SCHEMA_VERSION, MAX_DIRECTORY_DEPTH, ManifestEntry, ReleaseManifest, RemovedEntry,
    SemVer, classify_apply_strategy, diff_tree_against_manifest, scan_app_tree, sha256_file,
};
use crate::paths::{
    ApplyStrategy, BundleSignatureMode, ExecutableMode, PayloadLayer, UPDATE_STATE_DIR_NAME,
    VersionPolicy, classify_layer, resolve_contained_path,
};
use crate::repo::write_file_atomic;
use crate::stager::{
    MAX_MANIFEST_CAP_BYTES, MAX_SIGNATURE_BYTES, STAGED_MANIFEST_FILE_NAME,
    STAGED_MANIFEST_SIG_FILE_NAME, StagePlan, apply_executable_mode, verify_payload_mode,
};

/// Default timeout (`20s`) when waiting for parent PID exit, external lock release, or `apply.lock`.
pub const DEFAULT_WAIT_TIMEOUT: Duration = Duration::from_secs(20);

const POLL_INTERVAL: Duration = Duration::from_millis(40);

/// Detached relaunch command spawned without blocking after a successful out-of-process update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelaunchCommand {
    /// Executable path to spawn.
    pub program: PathBuf,
    /// Command-line arguments forwarded to `program`.
    pub args: Vec<String>,
}

/// Configuration for [`apply_plan`].
#[derive(Debug, Clone)]
pub struct ApplyOptions {
    /// Path to `stage-plan.json` produced by [`crate::stage_update`].
    pub plan_path: PathBuf,
    /// Optional caller-asserted `app_root` that must canonically match `plan.app_root`.
    pub expected_app_root: Option<PathBuf>,
    /// Pinned Ed25519 trust root used to re-verify `<staging_tx_dir>/manifest.json.sig` at apply time.
    pub trust_root: TrustRoot,
    /// Version policy enforced against installed `build-info.json` / `package.json` metadata.
    pub version_policy: VersionPolicy,
    /// Optional maintenance sentinel file removed best-effort once commit or rollback finishes.
    pub cleanup_sentinel: Option<PathBuf>,
    /// Optional parent process PID to await exit before acquiring `apply.lock`.
    pub wait_pid: Option<u32>,
    /// Optional exclusive lock file held by the parent process; polled until lockable.
    pub wait_lock_file: Option<PathBuf>,
    /// Maximum total wait budget for `wait_lock_file`, `wait_pid`, and `apply.lock`.
    pub wait_timeout: Duration,
    /// Optional outer `.app` bundle directory on macOS for ad-hoc re-signing.
    pub bundle_root: Option<PathBuf>,
    /// Only existing ad-hoc Mac installations allow a local signature refresh.
    pub signature_mode: BundleSignatureMode,
    /// Optional command spawned detached after commit or clean rollback completes.
    pub relaunch: Option<RelaunchCommand>,
    /// Deterministic fault-injection hook: abort swap after `N` completed file mutations to test rollback.
    pub fault_after_ops: Option<usize>,
    /// Optional override for the `codesign` binary path (used in cross-platform rollback tests).
    pub codesign_bin_override: Option<PathBuf>,
}

impl ApplyOptions {
    /// Creates default [`ApplyOptions`] targeting `plan_path` with [`DEFAULT_WAIT_TIMEOUT`],
    /// [`TrustRoot::production_default`], and [`VersionPolicy::UpgradeOnly`].
    #[must_use]
    pub fn new(plan_path: PathBuf) -> Self {
        Self {
            plan_path,
            expected_app_root: None,
            trust_root: TrustRoot::production_default(),
            version_policy: VersionPolicy::UpgradeOnly,
            cleanup_sentinel: None,
            wait_pid: None,
            wait_lock_file: None,
            wait_timeout: DEFAULT_WAIT_TIMEOUT,
            bundle_root: None,
            signature_mode: BundleSignatureMode::Preserve,
            relaunch: None,
            fault_after_ops: None,
            codesign_bin_override: None,
        }
    }
}

/// Persisted `.nodu-update/last-result.json` outcome receipt written on commit or rollback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyReceipt {
    /// `true` when the transaction committed cleanly, `false` when rolled back or failed.
    pub ok: bool,
    /// Activated SemVer when `ok == true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_version: Option<SemVer>,
    /// Target SemVer attempted by the plan.
    pub target_version: SemVer,
    /// Previous installed SemVer recorded in the plan.
    pub previous_version: SemVer,
    /// Activation strategy executed (`frontend_reload` or `out_of_process_restart`).
    pub strategy: ApplyStrategy,
    /// `true` when a mid-swap failure occurred and all backed-up files were restored cleanly.
    pub rolled_back: bool,
    /// Count of files added or updated (0 when rolled back).
    pub applied_files: usize,
    /// Count of obsolete files removed (0 when rolled back).
    pub removed_files: usize,
    /// Machine-readable [`UpdateError::code`] when `ok == false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    /// Human-readable error message when `ok == false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Non-fatal warning when spawning the detached `relaunch` command failed after commit or rollback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relaunch_warning: Option<String>,
}

/// Summary returned by [`apply_plan`] on commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyReport {
    /// Newly activated SemVer.
    pub applied_version: SemVer,
    /// Previous SemVer prior to swap.
    pub previous_version: SemVer,
    /// Strategy from the executed [`StagePlan`].
    pub strategy: ApplyStrategy,
    /// Count of added/modified files moved into `app_root`.
    pub applied_files: usize,
    /// Count of obsolete files removed from `app_root`.
    pub removed_files: usize,
    /// Path to `.nodu-update/last-result.json`.
    pub receipt_path: PathBuf,
    /// Spawned detached relaunch PID, if `relaunch` was configured and succeeded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relaunched_pid: Option<u32>,
    /// Non-fatal warning when the swap committed cleanly but spawning `relaunch` failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relaunch_warning: Option<String>,
}

#[derive(Debug)]
enum JournalOp {
    CreatedDir {
        dir: PathBuf,
    },
    BackedUpOrigin {
        dest: PathBuf,
        backup: PathBuf,
    },
    InstalledTarget {
        dest: PathBuf,
        // Only a rename consumes the staged file. Cross-volume copies keep their source.
        moved_from: Option<PathBuf>,
    },
    SignatureSnapshot {
        path: PathBuf,
        backup: Option<PathBuf>,
    },
}

#[derive(Debug, PartialEq, Eq)]
enum RollbackStage {
    Restored,
    Incomplete,
}

/// Executes a verified [`StagePlan`] transactionally after cryptographically re-verifying the staged
/// [`ReleaseManifest`] against `options.trust_root`, enforcing downgrade/replay policy, recomputing
/// removals from the live tree, performing fresh-inode `fs::rename` swaps, optionally re-signing
/// macOS bundles, and executing automatic reverse journal rollback on any failure.
///
/// Never modifies `<app_root>/Data/**` or `.nodu-update/**` payload-protected paths.
///
/// # Errors
///
/// Returns [`UpdateError::SignatureInvalid`], [`UpdateError::DowngradeRejected`],
/// [`UpdateError::LockTimeout`], [`UpdateError::PathEscape`], [`UpdateError::DigestMismatch`],
/// [`UpdateError::PermissionDenied`], [`UpdateError::SwapRolledBack`], or [`UpdateError::RollbackFailed`].
pub fn apply_plan(options: &ApplyOptions) -> Result<ApplyReport, UpdateError> {
    let canon_plan_path = fs::canonicalize(&options.plan_path).map_err(|err| {
        UpdateError::from_io("canonicalizing stage-plan.json", &options.plan_path, err)
    })?;
    if canon_plan_path.file_name() != Some(OsStr::new("stage-plan.json")) {
        return Err(UpdateError::PathEscape {
            path: options.plan_path.display().to_string(),
            reason: "plan_path must point to a 'stage-plan.json' file".to_owned(),
        });
    }
    let Some(canon_plan_parent) = canon_plan_path.parent() else {
        return Err(UpdateError::PathEscape {
            path: options.plan_path.display().to_string(),
            reason: "plan_path has no parent staging transaction directory".to_owned(),
        });
    };

    // 1. Read raw staged manifest + detached signature and verify Ed25519 signature BEFORE parsing
    //    or trusting any write/remove operations from `stage-plan.json`.
    let (raw_manifest, raw_manifest_sig) = read_staged_manifest_and_sig(canon_plan_parent)?;
    options.trust_root.verify_detached_hex(
        &raw_manifest,
        &raw_manifest_sig,
        STAGED_MANIFEST_FILE_NAME,
    )?;

    // 2. Parse `stage-plan.json` and validate directory containment against `plan_path` & `expected_app_root`.
    let raw_plan = read_bounded_file(&canon_plan_path, MAX_MANIFEST_CAP_BYTES, "stage-plan.json")?;
    let plan: StagePlan =
        serde_json::from_slice(&raw_plan).map_err(|source| UpdateError::Json {
            context: options.plan_path.display().to_string(),
            source,
        })?;

    if plan.schema != MANIFEST_SCHEMA_VERSION {
        return Err(UpdateError::InvalidArgument {
            message: format!(
                "unsupported stage-plan schema {}; expected {MANIFEST_SCHEMA_VERSION}",
                plan.schema
            ),
        });
    }
    if plan.strategy == ApplyStrategy::RequiresFullInstaller {
        return Err(UpdateError::InvalidArgument {
            message:
                "stage-plan with strategy 'requires_full_installer' cannot be applied in-place"
                    .to_owned(),
        });
    }

    let canon_staging_tx_dir =
        fs::canonicalize(&plan.staging_tx_dir).map_err(|err| UpdateError::PathEscape {
            path: plan.staging_tx_dir.display().to_string(),
            reason: format!("staging_tx_dir could not be canonicalized: {err}"),
        })?;
    if canon_staging_tx_dir != canon_plan_parent {
        return Err(UpdateError::PathEscape {
            path: plan.staging_tx_dir.display().to_string(),
            reason: format!(
                "plan stagingTxDir '{}' does not match plan_path parent '{}'",
                canon_staging_tx_dir.display(),
                canon_plan_parent.display()
            ),
        });
    }

    let canon_app_root = fs::canonicalize(&plan.app_root)
        .map_err(|err| UpdateError::from_io("canonicalizing plan.app_root", &plan.app_root, err))?;
    if let Some(expected_root) = &options.expected_app_root {
        let canon_expected = fs::canonicalize(expected_root).map_err(|err| {
            UpdateError::from_io("canonicalizing expected_app_root", expected_root, err)
        })?;
        if canon_app_root != canon_expected {
            return Err(UpdateError::PathEscape {
                path: plan.app_root.display().to_string(),
                reason: format!(
                    "plan appRoot '{}' does not match expected appRoot '{}'",
                    canon_app_root.display(),
                    canon_expected.display()
                ),
            });
        }
    }

    // 3. Parse and validate the cryptographically verified `ReleaseManifest`.
    let manifest: ReleaseManifest =
        serde_json::from_slice(&raw_manifest).map_err(|source| UpdateError::Json {
            context: canon_plan_parent
                .join(STAGED_MANIFEST_FILE_NAME)
                .display()
                .to_string(),
            source,
        })?;
    if manifest.schema != MANIFEST_SCHEMA_VERSION {
        return Err(UpdateError::InvalidArgument {
            message: format!(
                "unsupported manifest schema {}; expected {MANIFEST_SCHEMA_VERSION}",
                manifest.schema
            ),
        });
    }
    manifest.validate(&plan.platform)?;
    crate::profile::verify_platform(&canon_app_root, &manifest.platform)?;
    if manifest.version != plan.target_version {
        return Err(UpdateError::InvalidArgument {
            message: format!(
                "stage-plan targetVersion '{}' does not match signed manifest version '{}'",
                plan.target_version, manifest.version
            ),
        });
    }

    validate_plan_location(
        &canon_plan_path,
        &canon_staging_tx_dir,
        &canon_app_root,
        &manifest.version,
    )?;

    // 4. Re-validate containment and symlink safety for every path in writes, removes, and manifest BEFORE touching disk.
    for write_op in &plan.writes {
        resolve_contained_path(&plan.app_root, &write_op.path)?;
    }
    for remove_op in &plan.removes {
        resolve_contained_path(&plan.app_root, &remove_op.path)?;
    }
    for entry in &manifest.files {
        resolve_contained_path(&plan.app_root, &entry.path)?;
    }

    // 5. Enforce apply-time downgrade/replay policy against installed `build-info.json` / `package.json`.
    verify_installed_version(&plan.app_root, &plan, options.version_policy)?;

    // 6. Validate every `StagedWriteOp` 1:1 against the signed `ReleaseManifest` and verify staged file digests.
    let staged_files_root = canon_staging_tx_dir.join("files");
    let planned_write_paths =
        verify_writes_against_signed_manifest(&plan, &manifest, &staged_files_root)?;

    // 7. Scan `app_root`, verify all non-written manifest entries already match on disk, and
    //    recompute removals & activation strategy against the signed `ReleaseManifest`.
    let mut verified_removes =
        verify_tree_and_recompute_removes(&plan.app_root, &plan, &manifest, &planned_write_paths)?;

    let deadline = Instant::now() + options.wait_timeout;
    let timeout_ms = u64::try_from(options.wait_timeout.as_millis()).unwrap_or(u64::MAX);

    let waited_on_external = options.wait_lock_file.is_some() || options.wait_pid.is_some();
    if let Some(lock_path) = &options.wait_lock_file {
        wait_for_external_lock_file(lock_path, deadline, timeout_ms)?;
    }
    if let Some(pid) = options.wait_pid {
        wait_for_pid_exit(pid, deadline, timeout_ms)?;
    }

    let state_dir = crate::installation::writable_state(if cfg!(target_os = "macos") {
        &canon_app_root
    } else {
        &plan.app_root
    })?;
    let apply_lock_path = state_dir.join("apply.lock");
    let (_apply_lock, lock_contended) =
        acquire_exclusive_lock(&apply_lock_path, deadline, timeout_ms)?;

    if waited_on_external || lock_contended {
        crate::profile::verify_platform(&canon_app_root, &manifest.platform)?;
        if let Err(err) = verify_installed_version(&plan.app_root, &plan, options.version_policy) {
            remove_cleanup_sentinel(options.cleanup_sentinel.as_deref());
            return Err(err);
        }
        // The parent process or another update could have changed the payload while we waited.
        if let Err(err) =
            verify_writes_against_signed_manifest(&plan, &manifest, &staged_files_root)
        {
            remove_cleanup_sentinel(options.cleanup_sentinel.as_deref());
            return Err(err);
        }
        verified_removes = match verify_tree_and_recompute_removes(
            &plan.app_root,
            &plan,
            &manifest,
            &planned_write_paths,
        ) {
            Ok(removes) => removes,
            Err(err) => {
                remove_cleanup_sentinel(options.cleanup_sentinel.as_deref());
                return Err(err);
            }
        };
    }

    let mut transaction = options.clone();
    if let Err(err) = prepare_bundle(&canon_app_root, &mut transaction) {
        remove_cleanup_sentinel(options.cleanup_sentinel.as_deref());
        return Err(err);
    }
    let tx_nonce = fastrand::u32(..);
    let rollback_dir = state_dir
        .join("rollback")
        .join(format!("tx-{}-{tx_nonce:08x}", plan.target_version));
    let swap_tmp_dir = state_dir.join("swap-tmp");
    crate::installation::ensure_directory(&state_dir.join("rollback"))?;
    crate::installation::ensure_directory(&swap_tmp_dir)?;
    fs::create_dir(&rollback_dir).map_err(|err| {
        remove_cleanup_sentinel(options.cleanup_sentinel.as_deref());
        UpdateError::from_io(
            "creating rollback transaction directory",
            &rollback_dir,
            err,
        )
    })?;

    let receipt_path = state_dir.join("last-result.json");
    let mut journal = Vec::new();

    if let Err(mut swap_reason) = execute_swap_transaction(
        &plan,
        &verified_removes,
        &staged_files_root,
        &rollback_dir,
        &swap_tmp_dir,
        &transaction,
        &mut journal,
    ) {
        let _ = fs::remove_dir_all(&swap_tmp_dir);
        match rollback_journal(&journal) {
            Ok(stage) => {
                if stage == RollbackStage::Incomplete {
                    // Leave foreign files alone. Invalidate only the exact plan we read.
                    if fs::canonicalize(&canon_plan_path).as_deref().ok() == Some(&canon_plan_path)
                        && read_bounded_file(
                            &canon_plan_path,
                            MAX_MANIFEST_CAP_BYTES,
                            "stage-plan.json",
                        )
                        .is_ok_and(|bytes| bytes == raw_plan)
                    {
                        let _ = fs::remove_file(&canon_plan_path);
                    }
                    swap_reason.push_str(
                        ". Could not restore the staged update. Stage it again before retrying.",
                    );
                }
                let _ = fs::remove_dir_all(&rollback_dir);
                remove_cleanup_sentinel(options.cleanup_sentinel.as_deref());
                let mut receipt = ApplyReceipt {
                    ok: false,
                    applied_version: None,
                    target_version: plan.target_version.clone(),
                    previous_version: plan.source_version.clone(),
                    strategy: plan.strategy,
                    rolled_back: true,
                    applied_files: 0,
                    removed_files: 0,
                    error_code: Some("swap_rolled_back".to_owned()),
                    error: Some(swap_reason.clone()),
                    relaunch_warning: None,
                };
                let _ = write_receipt(&receipt_path, &receipt);
                let (_pid, relaunch_warning) = try_spawn_relaunch(options.relaunch.as_ref());
                if relaunch_warning.is_some() {
                    receipt.relaunch_warning = relaunch_warning;
                    let _ = write_receipt(&receipt_path, &receipt);
                }
                return Err(UpdateError::SwapRolledBack {
                    reason: swap_reason,
                });
            }
            Err(rollback_reason) => {
                remove_cleanup_sentinel(options.cleanup_sentinel.as_deref());
                let receipt = ApplyReceipt {
                    ok: false,
                    applied_version: None,
                    target_version: plan.target_version.clone(),
                    previous_version: plan.source_version.clone(),
                    strategy: plan.strategy,
                    rolled_back: false,
                    applied_files: 0,
                    removed_files: 0,
                    error_code: Some("rollback_failed".to_owned()),
                    error: Some(format!(
                        "swap failed ({swap_reason}); rollback failed ({rollback_reason})"
                    )),
                    relaunch_warning: None,
                };
                let _ = write_receipt(&receipt_path, &receipt);
                return Err(UpdateError::RollbackFailed {
                    swap_reason,
                    rollback_reason,
                });
            }
        }
    }

    let _ = fs::remove_dir_all(&swap_tmp_dir);
    let _ = fs::remove_dir_all(&rollback_dir);
    cleanup_stale_staging_transactions(&state_dir, &canon_staging_tx_dir);
    remove_cleanup_sentinel(options.cleanup_sentinel.as_deref());

    let mut receipt = ApplyReceipt {
        ok: true,
        applied_version: Some(plan.target_version.clone()),
        target_version: plan.target_version.clone(),
        previous_version: plan.source_version.clone(),
        strategy: plan.strategy,
        rolled_back: false,
        applied_files: plan.writes.len(),
        removed_files: verified_removes.len(),
        error_code: None,
        error: None,
        relaunch_warning: None,
    };
    write_receipt(&receipt_path, &receipt)?;

    let (relaunched_pid, relaunch_warning) = try_spawn_relaunch(options.relaunch.as_ref());
    if relaunch_warning.is_some() {
        receipt.relaunch_warning.clone_from(&relaunch_warning);
        write_receipt(&receipt_path, &receipt)?;
    }

    Ok(ApplyReport {
        applied_version: plan.target_version,
        previous_version: plan.source_version,
        strategy: plan.strategy,
        applied_files: plan.writes.len(),
        removed_files: verified_removes.len(),
        receipt_path,
        relaunched_pid,
        relaunch_warning,
    })
}

fn read_bounded_file(path: &Path, max_bytes: u64, context: &str) -> Result<Vec<u8>, UpdateError> {
    let file = File::open(path).map_err(|err| UpdateError::from_io(context, path, err))?;
    let mut out = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut out)
        .map_err(|err| UpdateError::from_io(context, path, err))?;
    if out.len() as u64 > max_bytes {
        return Err(UpdateError::SizeLimitExceeded {
            context: path.display().to_string(),
            size: out.len() as u64,
            max: max_bytes,
        });
    }
    Ok(out)
}

fn read_staged_manifest_and_sig(staging_tx_dir: &Path) -> Result<(Vec<u8>, String), UpdateError> {
    let manifest_path = staging_tx_dir.join(STAGED_MANIFEST_FILE_NAME);
    let sig_path = staging_tx_dir.join(STAGED_MANIFEST_SIG_FILE_NAME);

    let raw_manifest = match read_bounded_file(
        &manifest_path,
        MAX_MANIFEST_CAP_BYTES,
        "reading staged manifest.json",
    ) {
        Ok(bytes) => bytes,
        Err(UpdateError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
            return Err(UpdateError::SignatureInvalid {
                context: manifest_path.display().to_string(),
            });
        }
        Err(other) => return Err(other),
    };

    let raw_sig_bytes = match read_bounded_file(
        &sig_path,
        MAX_SIGNATURE_BYTES,
        "reading staged manifest.json.sig",
    ) {
        Ok(bytes) => bytes,
        Err(UpdateError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
            return Err(UpdateError::SignatureInvalid {
                context: sig_path.display().to_string(),
            });
        }
        Err(other) => return Err(other),
    };

    let sig_text = String::from_utf8(raw_sig_bytes).map_err(|_| UpdateError::SignatureInvalid {
        context: sig_path.display().to_string(),
    })?;
    Ok((raw_manifest, sig_text))
}

fn validate_plan_location(
    canon_plan_path: &Path,
    canon_staging_tx_dir: &Path,
    canon_app_root: &Path,
    manifest_version: &SemVer,
) -> Result<(), UpdateError> {
    if crate::installation::inside_bundle(canon_plan_path) {
        return Err(UpdateError::PathEscape {
            path: canon_plan_path.display().to_string(),
            reason: "stage-plan.json must be outside the signed application".to_owned(),
        });
    }
    // Every `--staging-root` directory must match `tx-<manifest.version>` verified by the signed manifest.
    let expected_tx_name = format!("tx-{manifest_version}");
    if canon_staging_tx_dir.file_name().and_then(OsStr::to_str) != Some(expected_tx_name.as_str()) {
        return Err(UpdateError::PathEscape {
            path: canon_staging_tx_dir.display().to_string(),
            reason: format!("staging transaction directory must be named '{expected_tx_name}'"),
        });
    }
    let state_dir_canon_prefix = crate::installation::state_dir(canon_app_root).join("staging");
    if canon_plan_path.starts_with(&state_dir_canon_prefix) {
        return Ok(());
    }

    // Reject plans placed inside `app_root` outside `<app_root>/.nodu-update/`.
    if canon_plan_path.starts_with(canon_app_root) {
        return Err(UpdateError::PathEscape {
            path: canon_plan_path.display().to_string(),
            reason: "stage-plan.json inside app_root must reside under .nodu-update/".to_owned(),
        });
    }

    // Reject cross-installation `.nodu-update` redirection (where `plan_path` lives inside a
    // different app's `.nodu-update/` directory while `plan.app_root` was tampered).
    let inside_other_state_dir = canon_plan_path.components().any(|comp| {
        matches!(comp, Component::Normal(part) if part.to_str().is_some_and(|s| s.eq_ignore_ascii_case(UPDATE_STATE_DIR_NAME)))
    });
    if inside_other_state_dir {
        return Err(UpdateError::PathEscape {
            path: canon_plan_path.display().to_string(),
            reason:
                "stage-plan.json resides under a different installation's .nodu-update directory"
                    .to_owned(),
        });
    }

    if canon_app_root.starts_with(canon_staging_tx_dir) {
        return Err(UpdateError::PathEscape {
            path: canon_staging_tx_dir.display().to_string(),
            reason: "staging_tx_dir must not contain app_root".to_owned(),
        });
    }
    Ok(())
}

fn detect_installed_version(app_root: &Path) -> Result<Option<SemVer>, UpdateError> {
    const MAX_VERSION_META_BYTES: u64 = 1024 * 1024;
    for rel in ["build-info.json", "package.json"] {
        let candidate = app_root.join(rel);
        let meta = match fs::symlink_metadata(&candidate) {
            Ok(m) => m,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => {
                return Err(UpdateError::from_io(
                    "inspecting installed version metadata",
                    &candidate,
                    err,
                ));
            }
        };
        if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_VERSION_META_BYTES {
            continue;
        }
        let raw = read_bounded_file(
            &candidate,
            MAX_VERSION_META_BYTES,
            "reading installed version metadata",
        )?;
        if let Ok(doc) = serde_json::from_slice::<serde_json::Value>(&raw)
            && let Some(ver_str) = doc.get("version").and_then(serde_json::Value::as_str)
            && let Ok(ver) = ver_str.trim().parse::<SemVer>()
        {
            return Ok(Some(ver));
        }
    }
    Ok(None)
}

fn verify_installed_version(
    app_root: &Path,
    plan: &StagePlan,
    version_policy: VersionPolicy,
) -> Result<(), UpdateError> {
    if let Some(installed) = detect_installed_version(app_root)? {
        if version_policy != VersionPolicy::AllowExplicitTarget && installed != plan.source_version
        {
            return Err(UpdateError::DowngradeRejected {
                current: installed.to_string(),
                target: plan.target_version.to_string(),
            });
        }
        if version_policy == VersionPolicy::UpgradeOnly && plan.target_version <= installed {
            return Err(UpdateError::DowngradeRejected {
                current: installed.to_string(),
                target: plan.target_version.to_string(),
            });
        }
    } else if version_policy == VersionPolicy::UpgradeOnly
        && plan.target_version <= plan.source_version
    {
        return Err(UpdateError::DowngradeRejected {
            current: plan.source_version.to_string(),
            target: plan.target_version.to_string(),
        });
    }
    Ok(())
}

fn verify_writes_against_signed_manifest<'a>(
    plan: &'a StagePlan,
    manifest: &ReleaseManifest,
    staged_files_root: &Path,
) -> Result<BTreeSet<&'a str>, UpdateError> {
    let manifest_by_path: BTreeMap<&str, &ManifestEntry> = manifest
        .files
        .iter()
        .map(|entry| (entry.path.as_str(), entry))
        .collect();

    let mut seen_writes = BTreeSet::new();
    for write_op in &plan.writes {
        if !seen_writes.insert(write_op.path.as_str()) {
            return Err(UpdateError::InvalidArgument {
                message: format!(
                    "duplicate write path '{}' in stage-plan.json",
                    write_op.path
                ),
            });
        }
        let Some(&manifest_entry) = manifest_by_path.get(write_op.path.as_str()) else {
            return Err(UpdateError::InvalidArgument {
                message: format!(
                    "staged write path '{}' is not present in signed release manifest",
                    write_op.path
                ),
            });
        };
        if write_op.target_size != manifest_entry.size {
            return Err(UpdateError::InvalidArgument {
                message: format!(
                    "staged write size {} for '{}' disagrees with signed manifest size {}",
                    write_op.target_size, write_op.path, manifest_entry.size
                ),
            });
        }
        if !write_op
            .target_sha256
            .eq_ignore_ascii_case(&manifest_entry.sha256)
        {
            return Err(UpdateError::DigestMismatch {
                context: write_op.path.clone(),
                expected: manifest_entry.sha256.clone(),
                actual: write_op.target_sha256.clone(),
            });
        }
        if write_op.exec != manifest_entry.exec {
            return Err(UpdateError::InvalidArgument {
                message: format!(
                    "staged write exec mode {:?} for '{}' disagrees with signed manifest {:?}",
                    write_op.exec, write_op.path, manifest_entry.exec
                ),
            });
        }
        let expected_layer = classify_layer(&manifest_entry.path);
        if write_op.layer != manifest_entry.layer || manifest_entry.layer != expected_layer {
            return Err(UpdateError::InvalidArgument {
                message: format!(
                    "staged write layer {:?} for '{}' disagrees with classified signed layer {:?}",
                    write_op.layer, write_op.path, expected_layer
                ),
            });
        }

        let staged_file = staged_files_root.join(&write_op.path);
        let staged_meta = fs::symlink_metadata(&staged_file).map_err(|err| {
            UpdateError::from_io("inspecting staged payload file", &staged_file, err)
        })?;
        if staged_meta.file_type().is_symlink()
            || !staged_meta.is_file()
            || !has_original_parent(&staged_file)
        {
            return Err(UpdateError::PathEscape {
                path: write_op.path.clone(),
                reason: "staged payload must be a regular file under its original directory"
                    .to_owned(),
            });
        }

        verify_payload_mode(&staged_file, write_op.exec, &plan.app_root)?;
        let (size, sha) = sha256_file(&staged_file)?;
        if size != manifest_entry.size {
            return Err(UpdateError::SizeLimitExceeded {
                context: write_op.path.clone(),
                size,
                max: manifest_entry.size,
            });
        }
        let actual_hex = encode_hex_lower(&sha);
        if !actual_hex.eq_ignore_ascii_case(&manifest_entry.sha256) {
            return Err(UpdateError::DigestMismatch {
                context: write_op.path.clone(),
                expected: manifest_entry.sha256.clone(),
                actual: actual_hex,
            });
        }
    }

    Ok(seen_writes)
}

fn verify_tree_and_recompute_removes(
    app_root: &Path,
    plan: &StagePlan,
    manifest: &ReleaseManifest,
    planned_write_paths: &BTreeSet<&str>,
) -> Result<Vec<RemovedEntry>, UpdateError> {
    let local_tree = scan_app_tree(app_root)?;

    // Every manifest file omitted from `plan.writes` MUST already exist in `app_root` with the
    // exact signed SHA-256 (and Unix executable mode) so required writes cannot be dropped.
    for entry in &manifest.files {
        if planned_write_paths.contains(entry.path.as_str()) {
            continue;
        }
        let Some(local_file) = local_tree.get(&entry.path) else {
            return Err(UpdateError::DigestMismatch {
                context: entry.path.clone(),
                expected: entry.sha256.clone(),
                actual: "missing".to_owned(),
            });
        };
        if local_file.size != entry.size || !local_file.sha256.eq_ignore_ascii_case(&entry.sha256) {
            return Err(UpdateError::DigestMismatch {
                context: entry.path.clone(),
                expected: entry.sha256.clone(),
                actual: local_file.sha256.clone(),
            });
        }
        #[cfg(unix)]
        if local_file.exec != entry.exec {
            return Err(UpdateError::InvalidArgument {
                message: format!(
                    "manifest entry '{}' omitted from stage-plan writes has mismatched Unix permissions",
                    entry.path
                ),
            });
        }
    }

    let live_diff = diff_tree_against_manifest(&local_tree, manifest);
    let recomputed_strategy = classify_apply_strategy(&live_diff, manifest, None);
    if recomputed_strategy != plan.strategy {
        return Err(UpdateError::InvalidArgument {
            message: format!(
                "stage-plan strategy '{}' does not match signed manifest diff strategy '{}'",
                plan.strategy, recomputed_strategy
            ),
        });
    }

    let mut plan_removes = BTreeMap::new();
    for rem in &plan.removes {
        if plan_removes.insert(rem.path.as_str(), rem.layer).is_some() {
            return Err(UpdateError::InvalidArgument {
                message: format!("duplicate removal path '{}' in stage-plan.json", rem.path),
            });
        }
    }
    let live_removes: BTreeMap<&str, PayloadLayer> = live_diff
        .removed
        .iter()
        .map(|rem| (rem.path.as_str(), rem.layer))
        .collect();
    if plan_removes != live_removes {
        return Err(UpdateError::InvalidArgument {
            message:
                "stage-plan removes do not match recomputed live app_root removals against signed manifest"
                    .to_owned(),
        });
    }

    for rem in &live_diff.removed {
        resolve_contained_path(app_root, &rem.path)?;
    }

    Ok(live_diff.removed)
}

fn remove_cleanup_sentinel(sentinel: Option<&Path>) {
    if let Some(path) = sentinel {
        let _ = fs::remove_file(path);
    }
}

fn cleanup_stale_staging_transactions(state_dir: &Path, active_tx_dir: &Path) {
    let _ = fs::remove_dir_all(active_tx_dir);
    let staging_dir = state_dir.join("staging");
    if !fs::symlink_metadata(&staging_dir).is_ok_and(|m| m.is_dir() && !m.is_symlink()) {
        return;
    }
    let Ok(entries) = fs::read_dir(&staging_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let os_name = entry.file_name();
        let Some(name) = os_name.to_str() else {
            continue;
        };
        if !name.starts_with("tx-") {
            continue;
        }
        let path = entry.path();
        if let Ok(meta) = fs::symlink_metadata(&path)
            && meta.is_dir()
            && !meta.file_type().is_symlink()
        {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

fn try_spawn_relaunch(relaunch: Option<&RelaunchCommand>) -> (Option<u32>, Option<String>) {
    let Some(cmd) = relaunch else {
        return (None, None);
    };
    let mut command = Command::new(&cmd.program);
    command
        .args(&cmd.args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    match command.spawn() {
        Ok(child) => (Some(child.id()), None),
        Err(err) => (
            None,
            Some(format!(
                "failed spawning detached relaunch binary '{}': {err}",
                cmd.program.display()
            )),
        ),
    }
}

fn prepare_bundle(app_root: &Path, options: &mut ApplyOptions) -> Result<(), UpdateError> {
    let Some(bundle) = crate::installation::bundle(app_root) else {
        if cfg!(target_os = "macos")
            && options.bundle_root.is_some()
            && options.signature_mode == BundleSignatureMode::AdHoc
            && options.codesign_bin_override.is_none()
        {
            return Err(UpdateError::InvalidArgument {
                message: "cannot sign a bundle outside the installed application".to_owned(),
            });
        }
        return Ok(());
    };
    let executable = bundle.join("Contents/MacOS/Nodu");
    for path in [bundle, &bundle.join("Contents/Info.plist"), &executable] {
        if fs::canonicalize(path).as_deref().ok() != Some(path) {
            return Err(UpdateError::PathEscape {
                path: path.display().to_string(),
                reason: "the Mac installation must not be redirected".to_owned(),
            });
        }
    }
    if let Some(target) = &options.bundle_root
        && fs::canonicalize(target).as_deref().ok() != Some(bundle)
    {
        return Err(UpdateError::PathEscape {
            path: target.display().to_string(),
            reason: "bundle-root does not match the installed application".to_owned(),
        });
    }
    let display = Command::new("/usr/bin/codesign")
        .arg("-dv")
        .arg(bundle)
        .output()
        .map_err(|err| UpdateError::from_io("examining Mac app signature", bundle, err))?;
    let properties = String::from_utf8_lossy(&display.stderr);
    let expected = format!("Executable={}", executable.display());
    if options.signature_mode != BundleSignatureMode::AdHoc
        || !display.status.success()
        || !properties.lines().any(|line| line == "Signature=adhoc")
        || !properties
            .lines()
            .any(|line| line == "Identifier=org.scope.studio")
        || !properties.lines().any(|line| line == expected)
    {
        return Err(UpdateError::InvalidArgument {
            message:
                "only ad-hoc Nodu bundles can be updated in place; use a full signed installer"
                    .to_owned(),
        });
    }
    // Never seal a pre-existing local modification into a trusted update.
    let verified = Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(bundle)
        .output()
        .map_err(|err| UpdateError::from_io("verifying installed Mac app", bundle, err))?;
    if !verified.status.success() {
        return Err(UpdateError::SignatureInvalid {
            context: bundle.display().to_string(),
        });
    }
    options.bundle_root = Some(bundle.to_owned());
    Ok(())
}

fn sign_and_verify(bin: &Path, bundle: &Path) -> Result<(), String> {
    // Re-sign only the outer executable. Recursively signing embedded binaries
    // can discard Electron helper entitlements or replace vendor signatures.
    let sign: &[&str] = &[
        "--force",
        "--sign",
        "-",
        "--preserve-metadata=identifier,entitlements,flags",
    ];
    let verify: &[&str] = &["--verify", "--deep", "--strict"];
    for args in [sign, verify] {
        let output = Command::new(bin)
            .args(args)
            .arg(bundle)
            .output()
            .map_err(|err| format!("failed invoking '{}': {err}", bin.display()))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!(
                "codesign {} exited with {}: {}",
                args[0],
                output.status,
                stderr.trim()
            ));
        }
    }
    Ok(())
}

fn execute_swap_transaction(
    plan: &StagePlan,
    removes: &[RemovedEntry],
    staged_files_root: &Path,
    rollback_dir: &Path,
    swap_tmp_dir: &Path,
    options: &ApplyOptions,
    journal: &mut Vec<JournalOp>,
) -> Result<(), String> {
    let mut completed_ops = 0usize;
    if options.fault_after_ops == Some(0) {
        return Err("injected fault after 0 operations".to_owned());
    }

    for write_op in &plan.writes {
        let dest = resolve_contained_path(&plan.app_root, &write_op.path)
            .map_err(|err| err.to_string())?;
        let staged = staged_files_root.join(&write_op.path);

        if let Some(parent) = dest.parent() {
            create_dirs_recorded(&plan.app_root, parent, journal)?;
        }

        if fs::symlink_metadata(&dest).is_ok() {
            let backup = rollback_dir.join("payload").join(&write_op.path);
            if let Some(backup_parent) = backup.parent() {
                fs::create_dir_all(backup_parent).map_err(|err| {
                    format!(
                        "failed creating rollback dir '{}': {err}",
                        backup_parent.display()
                    )
                })?;
            }
            fs::rename(&dest, &backup).map_err(|err| {
                format!(
                    "failed backing up '{}' to '{}': {err}",
                    dest.display(),
                    backup.display()
                )
            })?;
            journal.push(JournalOp::BackedUpOrigin {
                dest: dest.clone(),
                backup,
            });
        }

        let moved_from = move_staged_fresh_inode(
            &staged,
            &dest,
            write_op.exec,
            &write_op.target_sha256,
            swap_tmp_dir,
        )?;
        journal.push(JournalOp::InstalledTarget { dest, moved_from });

        completed_ops += 1;
        if options.fault_after_ops == Some(completed_ops) {
            return Err(format!(
                "injected fault after {completed_ops} file operation(s)"
            ));
        }
    }

    for remove_op in removes {
        let dest = resolve_contained_path(&plan.app_root, &remove_op.path)
            .map_err(|err| err.to_string())?;
        if fs::symlink_metadata(&dest).is_ok() {
            let backup = rollback_dir.join("payload").join(&remove_op.path);
            if let Some(backup_parent) = backup.parent() {
                fs::create_dir_all(backup_parent).map_err(|err| {
                    format!(
                        "failed creating rollback dir '{}': {err}",
                        backup_parent.display()
                    )
                })?;
            }
            fs::rename(&dest, &backup).map_err(|err| {
                format!(
                    "failed moving obsolete file '{}' to rollback: {err}",
                    dest.display()
                )
            })?;
            journal.push(JournalOp::BackedUpOrigin { dest, backup });

            completed_ops += 1;
            if options.fault_after_ops == Some(completed_ops) {
                return Err(format!(
                    "injected fault after {completed_ops} file operation(s)"
                ));
            }
        }
    }

    let should_run_codesign = options.signature_mode == BundleSignatureMode::AdHoc
        && (cfg!(target_os = "macos") || options.codesign_bin_override.is_some());
    if should_run_codesign && let Some(bundle_root) = &options.bundle_root {
        // codesign mutates both the resource seal and the Mach-O signature.
        for item in ["_CodeSignature", "MacOS/Nodu"] {
            let path = bundle_root.join("Contents").join(item);
            let backup = match fs::symlink_metadata(&path) {
                Ok(_) => {
                    let snap = rollback_dir.join("signature").join(item);
                    snapshot_path_iterative(&path, &snap)?;
                    Some(snap)
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
                Err(err) => return Err(format!("could not inspect '{}': {err}", path.display())),
            };
            journal.push(JournalOp::SignatureSnapshot { path, backup });
        }
        let bin = options
            .codesign_bin_override
            .as_deref()
            .unwrap_or_else(|| Path::new("/usr/bin/codesign"));
        sign_and_verify(bin, bundle_root)?;
    }

    Ok(())
}

fn create_dirs_recorded(
    app_root: &Path,
    target_dir: &Path,
    journal: &mut Vec<JournalOp>,
) -> Result<(), String> {
    let Ok(rel) = target_dir.strip_prefix(app_root) else {
        return Ok(());
    };
    let mut cur = app_root.to_path_buf();
    for comp in rel.components() {
        cur.push(comp.as_os_str());
        if !cur.exists() {
            fs::create_dir(&cur)
                .map_err(|err| format!("failed creating directory '{}': {err}", cur.display()))?;
            journal.push(JournalOp::CreatedDir { dir: cur.clone() });
        }
    }
    Ok(())
}

// Staged paths are rooted at the canonical transaction directory. Resolving a
// redirected ancestor must never allow reading, moving or restoring payloads there.
fn has_original_parent(path: &Path) -> bool {
    path.parent()
        .is_some_and(|parent| fs::canonicalize(parent).as_deref().ok() == Some(parent))
}

fn move_staged_fresh_inode(
    staged: &Path,
    dest: &Path,
    exec: ExecutableMode,
    expected_sha256: &str,
    swap_tmp_dir: &Path,
) -> Result<Option<PathBuf>, String> {
    if !has_original_parent(staged) {
        return Err(format!(
            "staged directory changed for '{}'",
            staged.display()
        ));
    }
    match fs::rename(staged, dest) {
        Ok(()) => Ok(Some(staged.to_owned())),
        Err(err) if is_cross_device_error(&err) => {
            copy_to_install_volume(staged, dest, exec, expected_sha256, swap_tmp_dir)?;
            Ok(None)
        }
        Err(err) => Err(format!(
            "failed moving staged file '{}' into '{}': {err}",
            staged.display(),
            dest.display()
        )),
    }
}

fn copy_to_install_volume(
    staged: &Path,
    dest: &Path,
    exec: ExecutableMode,
    expected_sha256: &str,
    swap_tmp_dir: &Path,
) -> Result<(), String> {
    let bounce = swap_tmp_dir.join(format!("inode-{:016x}", fastrand::u64(..)));
    fs::copy(staged, &bounce).map_err(|copy_err| {
        format!(
            "failed cross-device staging copy '{}' -> '{}': {copy_err}",
            staged.display(),
            bounce.display()
        )
    })?;
    apply_executable_mode(&bounce, exec).map_err(|perm_err| perm_err.to_string())?;
    verify_payload_mode(&bounce, exec, swap_tmp_dir).map_err(|err| err.to_string())?;
    let (_, copied_sha) = sha256_file(&bounce).map_err(|err| err.to_string())?;
    if !encode_hex_lower(&copied_sha).eq_ignore_ascii_case(expected_sha256) {
        return Err(format!(
            "cross-device copy digest mismatch for '{}'",
            dest.display()
        ));
    }
    if let Err(ren_err) = fs::rename(&bounce, dest) {
        let _ = fs::remove_file(&bounce);
        return Err(format!(
            "failed renaming cross-device bounce file into '{}': {ren_err}",
            dest.display()
        ));
    }
    // Keep the original until the whole transaction commits.
    Ok(())
}

fn is_cross_device_error(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::CrossesDevices
}

fn snapshot_path_iterative(src: &Path, dst: &Path) -> Result<(), String> {
    let root_meta = fs::symlink_metadata(src).map_err(|err| {
        format!(
            "failed inspecting _CodeSignature '{}': {err}",
            src.display()
        )
    })?;
    if root_meta.file_type().is_symlink() {
        return Err(format!(
            "refusing to snapshot symlinked _CodeSignature '{}'",
            src.display()
        ));
    }
    if root_meta.is_file() {
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).map_err(|err| {
                format!(
                    "failed creating snapshot parent '{}': {err}",
                    parent.display()
                )
            })?;
        }
        fs::copy(src, dst).map_err(|err| {
            format!(
                "failed copying _CodeSignature file '{}' -> '{}': {err}",
                src.display(),
                dst.display()
            )
        })?;
        return Ok(());
    }
    if !root_meta.is_dir() {
        return Ok(());
    }

    let mut stack = vec![(src.to_path_buf(), dst.to_path_buf(), 0usize)];
    while let Some((cur_src, cur_dst, depth)) = stack.pop() {
        fs::create_dir_all(&cur_dst).map_err(|err| {
            format!(
                "failed creating signature snapshot dir '{}': {err}",
                cur_dst.display()
            )
        })?;
        let entries = fs::read_dir(&cur_src).map_err(|err| {
            format!(
                "failed reading _CodeSignature dir '{}': {err}",
                cur_src.display()
            )
        })?;
        for item in entries {
            let entry = item.map_err(|err| {
                format!(
                    "failed iterating _CodeSignature dir '{}': {err}",
                    cur_src.display()
                )
            })?;
            let entry_src = entry.path();
            let entry_dst = cur_dst.join(entry.file_name());
            let meta = fs::symlink_metadata(&entry_src).map_err(|err| {
                format!(
                    "failed reading metadata in _CodeSignature '{}': {err}",
                    entry_src.display()
                )
            })?;
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                let next_depth = depth + 1;
                if next_depth > MAX_DIRECTORY_DEPTH {
                    return Err(format!(
                        "_CodeSignature directory depth {next_depth} exceeds limit {MAX_DIRECTORY_DEPTH}"
                    ));
                }
                stack.push((entry_src, entry_dst, next_depth));
            } else if meta.is_file() {
                fs::copy(&entry_src, &entry_dst).map_err(|err| {
                    format!(
                        "failed snapshotting '{}' -> '{}': {err}",
                        entry_src.display(),
                        entry_dst.display()
                    )
                })?;
                #[cfg(unix)]
                {
                    let _ = fs::set_permissions(&entry_dst, meta.permissions());
                }
            }
        }
    }
    Ok(())
}

// Relink before unlinking the installed file. Unlike rename, hard_link fails
// atomically if an unrelated file has appeared at the old staging path.
fn restore_staged_payload(dest: &Path, staged: &Path) -> bool {
    if !has_original_parent(staged)
        || !fs::symlink_metadata(dest).is_ok_and(|meta| meta.is_file() && !meta.is_symlink())
    {
        return false;
    }
    match fs::hard_link(dest, staged) {
        Ok(()) => true,
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => false,
        // Some removable filesystems have no hard links. Never truncate a competing file.
        Err(_) => copy_without_replacing(dest, staged).is_ok(),
    }
}

fn copy_without_replacing(dest: &Path, staged: &Path) -> io::Result<()> {
    let mut source = File::open(dest)?;
    let mut target = File::create_new(staged)?;
    io::copy(&mut source, &mut target)?;
    target.set_permissions(source.metadata()?.permissions())
}

fn rollback_journal(journal: &[JournalOp]) -> Result<RollbackStage, String> {
    let mut errors = Vec::new();
    let mut stage = RollbackStage::Restored;
    for op in journal.iter().rev() {
        match op {
            JournalOp::SignatureSnapshot { path, backup } => {
                if let Ok(meta) = fs::symlink_metadata(path) {
                    let remove_res = if meta.is_dir() && !meta.file_type().is_symlink() {
                        fs::remove_dir_all(path)
                    } else {
                        fs::remove_file(path)
                    };
                    if let Err(err) = remove_res {
                        errors.push(format!(
                            "failed removing mutated signature item '{}': {err}",
                            path.display()
                        ));
                        continue;
                    }
                }
                if let Some(snap) = backup {
                    if let Some(parent) = path.parent()
                        && let Err(err) = fs::create_dir_all(parent)
                    {
                        errors.push(format!(
                            "failed recreating Contents dir '{}': {err}",
                            parent.display()
                        ));
                        continue;
                    }
                    if let Err(ren_err) = fs::rename(snap, path) {
                        if is_cross_device_error(&ren_err) {
                            if let Err(copy_err) = snapshot_path_iterative(snap, path) {
                                errors.push(copy_err);
                            }
                        } else {
                            errors.push(format!(
                                "failed restoring signature snapshot '{}' -> '{}': {ren_err}",
                                snap.display(),
                                path.display()
                            ));
                        }
                    }
                }
            }
            JournalOp::InstalledTarget { dest, moved_from } => {
                if let Some(staged) = moved_from
                    && !restore_staged_payload(dest, staged)
                {
                    // Recovery of the old application takes precedence over offline retry.
                    stage = RollbackStage::Incomplete;
                }
                if fs::symlink_metadata(dest).is_ok()
                    && let Err(err) = fs::remove_file(dest)
                {
                    errors.push(format!(
                        "failed removing newly installed '{}': {err}",
                        dest.display()
                    ));
                }
            }
            JournalOp::BackedUpOrigin { dest, backup } => {
                if let Some(parent) = dest.parent()
                    && let Err(err) = fs::create_dir_all(parent)
                {
                    errors.push(format!(
                        "failed recreating parent '{}': {err}",
                        parent.display()
                    ));
                    continue;
                }
                if let Err(err) = fs::rename(backup, dest) {
                    errors.push(format!(
                        "failed restoring backup '{}' -> '{}': {err}",
                        backup.display(),
                        dest.display()
                    ));
                }
            }
            JournalOp::CreatedDir { dir } => {
                let _ = fs::remove_dir(dir);
            }
        }
    }
    if errors.is_empty() {
        Ok(stage)
    } else {
        Err(errors.join("; "))
    }
}

fn write_receipt(path: &Path, receipt: &ApplyReceipt) -> Result<(), UpdateError> {
    let mut raw = serde_json::to_vec_pretty(receipt).map_err(|source| UpdateError::Json {
        context: path.display().to_string(),
        source,
    })?;
    raw.push(b'\n');
    write_file_atomic(path, &raw)
}

fn wait_for_external_lock_file(
    lock_path: &Path,
    deadline: Instant,
    timeout_ms: u64,
) -> Result<(), UpdateError> {
    let open_res = OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock_path)
        .or_else(|_| OpenOptions::new().read(true).open(lock_path));

    let file = match open_res {
        Ok(f) => f,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(UpdateError::from_io(
                "opening external wait-lock-file",
                lock_path,
                err,
            ));
        }
    };

    loop {
        if file.try_lock_exclusive().is_ok() {
            let _ = FileExt::unlock(&file);
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(UpdateError::LockTimeout {
                target: lock_path.display().to_string(),
                timeout_ms,
            });
        }
        thread::sleep(POLL_INTERVAL);
    }
}

fn wait_for_pid_exit(pid: u32, deadline: Instant, timeout_ms: u64) -> Result<(), UpdateError> {
    loop {
        if !is_process_alive(pid) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(UpdateError::LockTimeout {
                target: format!("pid:{pid}"),
                timeout_ms,
            });
        }
        thread::sleep(POLL_INTERVAL);
    }
}

fn is_process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        use nix::errno::Errno;
        use nix::sys::signal::kill;
        use nix::unistd::Pid;

        let Ok(raw_pid) = i32::try_from(pid) else {
            return false;
        };
        if raw_pid <= 0 {
            return false;
        }
        match kill(Pid::from_raw(raw_pid), None) {
            Ok(()) | Err(Errno::EPERM) => true,
            Err(Errno::ESRCH | _) => false,
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let filter = format!("PID eq {pid}");
        let Ok(output) = Command::new("tasklist")
            .args(["/FI", &filter, "/NH", "/FO", "CSV"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        else {
            return false;
        };
        let stdout = String::from_utf8_lossy(&output.stdout);
        let needle = format!(",\"{pid}\",");
        stdout.lines().any(|line| line.contains(&needle))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        false
    }
}

struct ExclusiveLockGuard {
    file: File,
}

impl Drop for ExclusiveLockGuard {
    fn drop(&mut self) {
        // Non-blocking immediate unlock on fd release (`C-DTOR-BLOCK`).
        let _ = FileExt::unlock(&self.file);
    }
}

fn acquire_exclusive_lock(
    lock_path: &Path,
    deadline: Instant,
    timeout_ms: u64,
) -> Result<(ExclusiveLockGuard, bool), UpdateError> {
    if fs::symlink_metadata(lock_path).is_ok_and(|meta| !meta.is_file() || meta.is_symlink()) {
        return Err(UpdateError::PathEscape {
            path: lock_path.display().to_string(),
            reason: "apply.lock must be a regular file".to_owned(),
        });
    }
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(lock_path)
        .map_err(|err| UpdateError::from_io("opening apply.lock", lock_path, err))?;

    let mut contended = false;
    loop {
        if file.try_lock_exclusive().is_ok() {
            return Ok((ExclusiveLockGuard { file }, contended));
        }
        contended = true;
        if Instant::now() >= deadline {
            return Err(UpdateError::LockTimeout {
                target: lock_path.display().to_string(),
                timeout_ms,
            });
        }
        thread::sleep(POLL_INTERVAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copied_payload_survives_rollback_without_replacing_its_source() {
        let dir = tempfile::tempdir().expect("temp");
        let staged = dir.path().join("stage");
        let dest = dir.path().join("destination");
        fs::write(&staged, b"payload").expect("stage");
        let digest = crate::manifest::sha256_hex(b"payload");
        let mismatch = crate::manifest::sha256_hex(b"wrong");
        assert!(
            copy_to_install_volume(
                &staged,
                &dest,
                ExecutableMode::Regular,
                &mismatch,
                dir.path()
            )
            .is_err()
        );
        assert!(!dest.exists());
        copy_to_install_volume(&staged, &dest, ExecutableMode::Regular, &digest, dir.path())
            .expect("copy");
        assert_eq!(fs::read(&dest).expect("copy"), b"payload");
        let op = JournalOp::InstalledTarget {
            dest: dest.clone(),
            moved_from: None,
        };
        assert_eq!(rollback_journal(&[op]).unwrap(), RollbackStage::Restored);
        assert!(!dest.exists());
        assert_eq!(fs::read(&staged).expect("source"), b"payload");
    }

    #[test]
    fn fallback_copy_is_exclusive_even_on_filesystems_without_hard_links() {
        let dir = tempfile::tempdir().expect("temp");
        let dest = dir.path().join("current");
        let staged = dir.path().join("staged");
        fs::write(&dest, b"patched").expect("content");
        copy_without_replacing(&dest, &staged).expect("copy");
        fs::write(&dest, b"other").expect("new content");
        let err = copy_without_replacing(&dest, &staged).expect_err("already occupied");
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(staged).expect("stored"), b"patched");
    }

    fn rollback_into_conflicting_path(staged: PathBuf) {
        let dir = tempfile::tempdir().expect("temp");
        let dest = dir.path().join("destination");
        let backup = dir.path().join("backup");
        fs::write(&dest, b"patched").expect("new");
        fs::write(&backup, b"original").expect("old");
        let ops = [
            JournalOp::BackedUpOrigin {
                dest: dest.clone(),
                backup,
            },
            JournalOp::InstalledTarget {
                dest: dest.clone(),
                moved_from: Some(staged),
            },
        ];
        assert_eq!(rollback_journal(&ops).unwrap(), RollbackStage::Incomplete);
        assert_eq!(fs::read(&dest).expect("original"), b"original");
    }

    #[test]
    fn recovery_prioritizes_the_installation_and_does_not_replace_foreign_files() {
        let dir = tempfile::tempdir().expect("temp");
        let staged = dir
            .path()
            .canonicalize()
            .expect("canonical")
            .join("foreign");
        fs::write(&staged, b"unrelated").expect("foreign");
        rollback_into_conflicting_path(staged.clone());
        assert_eq!(fs::read(&staged).expect("intact"), b"unrelated");
    }

    #[cfg(unix)]
    #[test]
    fn redirected_staging_parent_cannot_receive_or_supply_payloads() {
        let dir = tempfile::tempdir().expect("temp");
        let root = dir.path().canonicalize().expect("canonical");
        let outside = root.join("outside");
        fs::create_dir(&outside).expect("outside");
        std::os::unix::fs::symlink(&outside, root.join("stage")).expect("redirect");
        let staged = root.join("stage/file");
        rollback_into_conflicting_path(staged.clone());
        assert!(!outside.join("file").exists());
        fs::write(outside.join("file"), b"foreign").expect("foreign file");
        assert!(
            move_staged_fresh_inode(
                &staged,
                &root.join("dest"),
                ExecutableMode::Regular,
                "",
                &root
            )
            .is_err()
        );
        assert_eq!(fs::read(outside.join("file")).expect("intact"), b"foreign");
        assert!(!root.join("dest").exists());
    }
}
