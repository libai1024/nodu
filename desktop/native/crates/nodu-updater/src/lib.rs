// SPDX-License-Identifier: MIT
//! Cryptographically signed content-addressed and binary-delta incremental updater for Nodu.
//!
//! `nodu-updater` implements the complete offline signing, binary delta compression, zero-download
//! unchanged-file skipping, staging, and transactional out-of-process / hot-reload swap pipeline:
//!
//! - **Ed25519 Offline Trust Root**: [`keygen`], [`SigningKey`], and [`TrustRoot`] verify raw
//!   `latest-<platform>.json` and `manifest-<ver>-<platform>.json` bytes before parsing JSON.
//! - **Containment & Layer Routing**: [`SemVer`], [`validate_relative_path`], [`resolve_contained_path`],
//!   and [`classify_layer`] protect `<InstallRoot>/Data` and classify [`ApplyStrategy::FrontendReload`]
//!   versus [`ApplyStrategy::OutOfProcessRestart`].
//! - **`NoduPatch v1` Delta Codec**: [`pack_delta`], [`unpack_delta`], and [`PatchArchive`] encode
//!   shifted edits on multi-megabyte bundles into kilobyte patches with bounded zip-bomb defenses.
//! - **Repository, Stager & Applier**: [`build_release`], [`check_update`], [`stage_update`], and
//!   [`apply_plan`] stage changed files and commit atomic fresh-inode swaps with automatic rollback.
//!
//! # Examples
//!
//! ```
//! use nodu_updater::{SemVer, SigningKey, TrustRoot, keygen, pack_delta, unpack_delta};
//!
//! # fn main() -> Result<(), nodu_updater::UpdateError> {
//! let pair = keygen()?;
//! let signer = SigningKey::from_pkcs8_hex(&pair.secret_pkcs8_hex)?;
//! let trust = TrustRoot::from_public_key_hex(&pair.public_key_hex)?;
//!
//! let payload = b"{\"schema\":1}";
//! let sig = signer.sign_detached_hex(payload);
//! trust.verify_detached_hex(payload, &sig, "example.json")?;
//!
//! let base = b"const label = \"Upload Code\"; console.log(label);";
//! let target = b"const label = \"Flash Firmware!\"; console.log(label);";
//! let patch = pack_delta(base, target)?;
//! let restored = unpack_delta(base, &patch)?;
//! assert_eq!(restored, target);
//!
//! let v200: SemVer = "2.0.0".parse()?;
//! let v201: SemVer = "2.0.1".parse()?;
//! assert!(v201 > v200);
//! # Ok(())
//! # }
//! ```

#![warn(
    missing_docs,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::needless_pass_by_value,
    clippy::struct_excessive_bools
)]

mod applier;
mod crypto;
mod delta;
mod error;
mod installation;
mod manifest;
mod paths;
mod profile;
mod repo;
mod stager;

pub use applier::{
    ApplyOptions, ApplyReceipt, ApplyReport, DEFAULT_WAIT_TIMEOUT, RelaunchCommand, apply_plan,
};
pub use crypto::{
    DEFAULT_TRUST_PUBLIC_KEY_HEX, GeneratedKeyPair, SIGNING_KEY_ENV_VAR, SigningKey, TrustRoot,
    keygen,
};
pub use delta::{
    DeltaHeader, MAX_PATCH_ARCHIVE_BYTES, MAX_SINGLE_FILE_BYTES, NDP1_MAGIC, NDP1_VERSION,
    PatchArchive, PatchEntry, compress_zblob, decompress_zblob, pack_delta, unpack_delta,
};
pub use error::UpdateError;
pub use manifest::{
    LatestIndex, MANIFEST_SCHEMA_VERSION, MAX_DIRECTORY_DEPTH, ManifestEntry, PatchDescriptor,
    PrereleaseId, ReleaseManifest, RemovedEntry, ScannedFile, SemVer, TreeDiff,
    classify_apply_strategy, diff_tree_against_manifest, scan_app_tree, sha256_bytes, sha256_file,
    sha256_hex,
};
pub use paths::{
    ApplyStrategy, BundleSignatureMode, ExecutableMode, OutputFormat, PROTECTED_DATA_DIR_NAME,
    PayloadLayer, UPDATE_STATE_DIR_NAME, VersionPolicy, classify_layer, resolve_contained_path,
    validate_relative_path,
};
pub use repo::{BuildReleaseOptions, BuildReleaseReport, PreviousRelease, build_release};
pub use stager::{
    CheckOptions, CheckReport, CheckStatus, StageOptions, StagePlan, StageReport, StagedWriteOp,
    TransferMode, check_update, stage_update,
};
