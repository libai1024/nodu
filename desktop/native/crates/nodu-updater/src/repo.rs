// SPDX-License-Identifier: MIT
//! Offline release repository builder (`manifests/`, `blobs/`, `patches/`, `latest-<platform>.json`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::crypto::SigningKey;
use crate::delta::{PatchArchive, PatchEntry, compress_zblob, pack_delta};
use crate::error::UpdateError;
use crate::manifest::{
    LatestIndex, MANIFEST_SCHEMA_VERSION, ManifestEntry, PatchDescriptor, ReleaseManifest, SemVer,
    scan_app_tree, sha256_hex,
};

/// Baseline previous release tree used to compute a direct `.pak` delta bundle.
#[derive(Debug, Clone)]
pub struct PreviousRelease {
    /// Filesystem path to the previous version's `app_root`.
    pub app_root: PathBuf,
    /// SemVer of the previous version.
    pub version: SemVer,
}

/// Configuration for [`build_release`].
#[derive(Debug)]
pub struct BuildReleaseOptions<'a> {
    /// Target release payload directory (`app_root`).
    pub app_root: &'a Path,
    /// SemVer of the release being published.
    pub version: SemVer,
    /// Target OS/architecture tuple (e.g., `"darwin-arm64"`, `"win32-x64"`).
    pub platform: String,
    /// Output static feed directory where `manifests/`, `blobs/`, `patches/`, and `latest-*` are written.
    pub out_dir: &'a Path,
    /// Optional previous release payload used to emit `patches/patch-<prev>-to-<ver>-<platform>.pak`.
    pub previous: Option<PreviousRelease>,
    /// Offline Ed25519 signing key used to produce `.sig` files.
    pub signing_key: &'a SigningKey,
    /// Release channel name (defaults to `"stable"` when empty).
    pub channel: String,
    /// Optional release notes summary.
    pub notes: Option<String>,
    /// Optional minimum compatible host Electron/runtime SemVer.
    pub min_runtime_version: Option<SemVer>,
    /// Optional deterministic timestamp override (defaults to current UTC epoch stamp).
    pub published_at: Option<String>,
}

/// Summary of artifacts emitted by [`build_release`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildReleaseReport {
    /// Published release SemVer.
    pub version: SemVer,
    /// Target OS/architecture tuple.
    pub platform: String,
    /// Release channel.
    pub channel: String,
    /// Total number of managed files recorded in the manifest.
    pub file_count: usize,
    /// Number of newly compressed `.zblob` files written to `blobs/`.
    pub blobs_written: usize,
    /// Number of existing `.zblob` files reused in `blobs/`.
    pub blobs_reused: usize,
    /// Path to the written `manifests/manifest-<ver>-<platform>.json` file.
    pub manifest_path: PathBuf,
    /// Path to the written `latest-<platform>.json` file.
    pub latest_path: PathBuf,
    /// Path to the optional `patches/patch-<prev>-to-<ver>-<platform>.pak` file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch_path: Option<PathBuf>,
    /// Byte size of the generated `.pak` patch bundle, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch_size: Option<u64>,
    /// 64-character lowercase hex Ed25519 public key that signed this release.
    pub public_key_hex: String,
}

/// Scans `app_root`, writes content-addressed `.zblob` files, builds an optional `.pak` delta bundle,
/// and signs both `manifest-<ver>-<platform>.json` and `latest-<platform>.json`.
///
/// # Errors
///
/// Returns [`UpdateError`] if scanning, delta compression, filesystem writes, or platform validation fails.
pub fn build_release(options: &BuildReleaseOptions<'_>) -> Result<BuildReleaseReport, UpdateError> {
    let platform = options.platform.trim();
    if platform.is_empty()
        || !platform
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(UpdateError::InvalidArgument {
            message: format!("invalid platform identifier '{platform}'"),
        });
    }
    let resolved = crate::profile::update_platform(options.app_root, platform)?;
    let platform = resolved.as_str();
    if let Some(prev) = &options.previous {
        crate::profile::verify_platform(&prev.app_root, platform)?;
    }
    let channel = if options.channel.trim().is_empty() {
        "stable".to_owned()
    } else {
        options.channel.trim().to_owned()
    };
    let published_at = options
        .published_at
        .clone()
        .unwrap_or_else(current_epoch_iso_timestamp);

    fs::create_dir_all(options.out_dir)
        .map_err(|err| UpdateError::from_io("creating release out_dir", options.out_dir, err))?;
    let manifests_dir = options.out_dir.join("manifests");
    fs::create_dir_all(&manifests_dir)
        .map_err(|err| UpdateError::from_io("creating manifests directory", &manifests_dir, err))?;

    let scanned = scan_app_tree(options.app_root)?;
    let mut files = Vec::with_capacity(scanned.len());
    let mut blobs_written = 0usize;
    let mut blobs_reused = 0usize;

    for file in scanned.values() {
        let blob_rel = ReleaseManifest::blob_relative_url(&file.sha256);
        let blob_disk_path = options.out_dir.join(&blob_rel);
        let blob_size = if blob_disk_path.exists() {
            let meta = fs::metadata(&blob_disk_path).map_err(|err| {
                UpdateError::from_io("reading existing zblob metadata", &blob_disk_path, err)
            })?;
            blobs_reused += 1;
            meta.len()
        } else {
            let src_path = options.app_root.join(&file.path);
            let raw_bytes = fs::read(&src_path).map_err(|err| {
                UpdateError::from_io("reading source file for zblob", &src_path, err)
            })?;
            let compressed = compress_zblob(&raw_bytes)?;
            let size = compressed.len() as u64;
            write_file_atomic(&blob_disk_path, &compressed)?;
            blobs_written += 1;
            size
        };

        files.push(ManifestEntry {
            path: file.path.clone(),
            size: file.size,
            sha256: file.sha256.clone(),
            blob_size: Some(blob_size),
            exec: file.exec,
            layer: file.layer,
        });
    }

    let mut patches = BTreeMap::new();
    let mut patch_path_out = None;
    let mut patch_size_out = None;

    if let Some(prev) = &options.previous {
        if prev.version == options.version {
            return Err(UpdateError::InvalidArgument {
                message: format!(
                    "previous version '{}' must differ from target version '{}'",
                    prev.version, options.version
                ),
            });
        }
        let prev_scanned = scan_app_tree(&prev.app_root)?;
        let mut archive = PatchArchive::new();

        for file in scanned.values() {
            match prev_scanned.get(&file.path) {
                Some(prev_file)
                    if prev_file.sha256 == file.sha256 && prev_file.size == file.size =>
                {
                    // Unchanged file: zero bytes included in .pak archive.
                }
                Some(prev_file) => {
                    let prev_bytes =
                        fs::read(prev.app_root.join(&prev_file.path)).map_err(|err| {
                            UpdateError::from_io(
                                "reading previous file for delta",
                                prev.app_root.join(&prev_file.path),
                                err,
                            )
                        })?;
                    let new_bytes = fs::read(options.app_root.join(&file.path)).map_err(|err| {
                        UpdateError::from_io(
                            "reading target file for delta",
                            options.app_root.join(&file.path),
                            err,
                        )
                    })?;
                    let ndp1 = pack_delta(&prev_bytes, &new_bytes)?;
                    let full_zlib = compress_zblob(&new_bytes)?;
                    if ndp1.len() <= full_zlib.len() {
                        archive.insert(PatchEntry::Delta {
                            path: file.path.clone(),
                            ndp1_bytes: ndp1,
                        })?;
                    } else {
                        archive.insert(PatchEntry::FullZlib {
                            path: file.path.clone(),
                            zlib_bytes: full_zlib,
                        })?;
                    }
                }
                None => {
                    let new_bytes = fs::read(options.app_root.join(&file.path)).map_err(|err| {
                        UpdateError::from_io(
                            "reading added file for pak",
                            options.app_root.join(&file.path),
                            err,
                        )
                    })?;
                    let full_zlib = compress_zblob(&new_bytes)?;
                    archive.insert(PatchEntry::FullZlib {
                        path: file.path.clone(),
                        zlib_bytes: full_zlib,
                    })?;
                }
            }
        }

        let pak_bytes = archive.to_bytes()?;
        let pak_rel = format!(
            "patches/patch-{}-to-{}-{platform}.pak",
            prev.version, options.version
        );
        let pak_disk_path = options.out_dir.join(&pak_rel);
        write_file_atomic(&pak_disk_path, &pak_bytes)?;

        let pak_size = pak_bytes.len() as u64;
        let pak_sha256 = sha256_hex(&pak_bytes);
        patches.insert(
            prev.version.to_string(),
            PatchDescriptor {
                from_version: prev.version.clone(),
                url: pak_rel,
                size: pak_size,
                sha256: pak_sha256,
            },
        );
        patch_path_out = Some(pak_disk_path);
        patch_size_out = Some(pak_size);
    }

    let manifest = ReleaseManifest {
        schema: MANIFEST_SCHEMA_VERSION,
        version: options.version.clone(),
        platform: platform.to_owned(),
        channel: channel.clone(),
        published_at: published_at.clone(),
        min_runtime_version: options.min_runtime_version.clone(),
        notes: options.notes.clone(),
        files,
        patches,
    };
    manifest.validate(platform)?;

    let manifest_rel = format!("manifests/manifest-{}-{platform}.json", options.version);
    let manifest_disk_path = options.out_dir.join(&manifest_rel);
    let mut manifest_bytes =
        serde_json::to_vec_pretty(&manifest).map_err(|source| UpdateError::Json {
            context: manifest_rel.clone(),
            source,
        })?;
    manifest_bytes.push(b'\n');
    let manifest_sig = format!(
        "{}\n",
        options.signing_key.sign_detached_hex(&manifest_bytes)
    );
    let manifest_sig_path = options.out_dir.join(format!("{manifest_rel}.sig"));
    write_file_atomic(&manifest_disk_path, &manifest_bytes)?;
    write_file_atomic(&manifest_sig_path, manifest_sig.as_bytes())?;

    let latest = LatestIndex {
        schema: MANIFEST_SCHEMA_VERSION,
        version: options.version.clone(),
        platform: platform.to_owned(),
        channel: channel.clone(),
        published_at,
        manifest_url: manifest_rel,
        manifest_sha256: sha256_hex(&manifest_bytes),
        manifest_size: manifest_bytes.len() as u64,
        min_runtime_version: options.min_runtime_version.clone(),
        notes: options.notes.clone(),
    };
    latest.validate(platform)?;

    let latest_rel = format!("latest-{platform}.json");
    let latest_disk_path = options.out_dir.join(&latest_rel);
    let mut latest_bytes =
        serde_json::to_vec_pretty(&latest).map_err(|source| UpdateError::Json {
            context: latest_rel.clone(),
            source,
        })?;
    latest_bytes.push(b'\n');
    let latest_sig = format!("{}\n", options.signing_key.sign_detached_hex(&latest_bytes));
    let latest_sig_path = options.out_dir.join(format!("{latest_rel}.sig"));
    write_file_atomic(&latest_disk_path, &latest_bytes)?;
    write_file_atomic(&latest_sig_path, latest_sig.as_bytes())?;

    Ok(BuildReleaseReport {
        version: options.version.clone(),
        platform: platform.to_owned(),
        channel,
        file_count: manifest.files.len(),
        blobs_written,
        blobs_reused,
        manifest_path: manifest_disk_path,
        latest_path: latest_disk_path,
        patch_path: patch_path_out,
        patch_size: patch_size_out,
        public_key_hex: options.signing_key.public_key_hex().to_owned(),
    })
}

pub(crate) fn write_file_atomic(dest: &Path, bytes: &[u8]) -> Result<(), UpdateError> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| UpdateError::from_io("creating parent directory", parent, err))?;
    }
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    let nonce = fastrand::u64(..);
    let file_name = dest
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("artifact");
    let tmp_path = parent.join(format!(".{file_name}.tmp-{nonce:016x}"));
    fs::write(&tmp_path, bytes)
        .map_err(|err| UpdateError::from_io("writing temporary artifact", &tmp_path, err))?;
    if let Err(err) = fs::rename(&tmp_path, dest) {
        let _ = fs::remove_file(&tmp_path);
        return Err(UpdateError::from_io(
            "renaming artifact into place",
            dest,
            err,
        ));
    }
    Ok(())
}

fn current_epoch_iso_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    format!("unix:{secs}")
}
