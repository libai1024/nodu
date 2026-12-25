// SPDX-License-Identifier: MIT
//! Non-destructive migration of verified legacy STM32 backups and trusted project records (`legacy.cjs`).

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::digest::{atomic_write_json, create_private_dir_all, is_lower_hex, sha256_hex, uuid_v4};

const MAX_LEGACY_BACKUP_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct LegacyBackupMeta {
    uid: String,
    bytes: usize,
    #[serde(rename = "flashKiB")]
    flash_kib: usize,
    sha256: String,
}

#[derive(Debug, Default, Deserialize, Serialize)]
struct TrustedProjectsFile {
    #[serde(default = "default_schema")]
    schema: u32,
    #[serde(default)]
    projects: Vec<String>,
}

const fn default_schema() -> u32 {
    1
}

/// Validates `<3-hex>-<24-hex>` chip directory names (`^[a-f0-9]{3}-[a-f0-9]{24}$`).
fn is_valid_chip_dir_name(name: &str) -> bool {
    let Some((prefix, uid)) = name.split_once('-') else {
        return false;
    };
    is_lower_hex(prefix, 3) && is_lower_hex(uid, 24)
}

/// Validates `<8-digits>-<6-digits>` backup timestamp slot names (`^\d{8}-\d{6}$`).
fn is_valid_stamp_name(name: &str) -> bool {
    let Some((date, time)) = name.split_once('-') else {
        return false;
    };
    date.len() == 8
        && time.len() == 6
        && date.bytes().all(|b| b.is_ascii_digit())
        && time.bytes().all(|b| b.is_ascii_digit())
}

/// Copies verified STM32 flash backups and trusted project paths from `source` into
/// `target_native_dir` without modifying `source` (`legacy.cjs:5-30`).
pub(crate) fn migrate_legacy_store(source: &Path, target_native_dir: &Path) {
    if !source.is_absolute() || !source.exists() {
        return;
    }
    migrate_backups(source, target_native_dir);
    migrate_trusted_projects(source, target_native_dir);
}

fn migrate_backups(source: &Path, target_native_dir: &Path) {
    let original = source.join("stm32").join("backups");
    let destination = target_native_dir.join("stm32").join("backups");
    let Ok(orig_meta) = fs::symlink_metadata(&original) else {
        return;
    };
    if orig_meta.file_type().is_symlink() || !orig_meta.is_dir() {
        return;
    }
    let Ok(chips) = fs::read_dir(&original) else {
        return;
    };
    for chip_entry in chips.flatten() {
        let Ok(chip_name) = chip_entry.file_name().into_string() else {
            continue;
        };
        if !is_valid_chip_dir_name(&chip_name) {
            continue;
        }
        let chip_folder = original.join(&chip_name);
        let Ok(folder_meta) = fs::symlink_metadata(&chip_folder) else {
            continue;
        };
        if folder_meta.file_type().is_symlink() || !folder_meta.is_dir() {
            continue;
        }
        let Ok(stamps) = fs::read_dir(&chip_folder) else {
            continue;
        };
        for stamp_entry in stamps.flatten() {
            let Ok(stamp_name) = stamp_entry.file_name().into_string() else {
                continue;
            };
            if !is_valid_stamp_name(&stamp_name) {
                continue;
            }
            let slot = chip_folder.join(&stamp_name);
            let out = destination.join(&chip_name).join(&stamp_name);
            if out.exists() {
                continue;
            }
            let Ok(slot_meta) = fs::symlink_metadata(&slot) else {
                continue;
            };
            if slot_meta.file_type().is_symlink() || !slot_meta.is_dir() {
                continue;
            }
            let _ = copy_verified_backup_slot(&chip_name, &slot, &out);
        }
    }
}

fn copy_verified_backup_slot(chip_name: &str, slot: &Path, out: &Path) -> Option<()> {
    let image = slot.join("flash.bin");
    let meta_file = slot.join("backup.json");
    let image_lstat = fs::symlink_metadata(&image).ok()?;
    let meta_lstat = fs::symlink_metadata(&meta_file).ok()?;
    if image_lstat.file_type().is_symlink()
        || meta_lstat.file_type().is_symlink()
        || !image_lstat.is_file()
        || !meta_lstat.is_file()
        || image_lstat.len() > MAX_LEGACY_BACKUP_BYTES
    {
        return None;
    }
    let meta_bytes = fs::read(&meta_file).ok()?;
    let record: LegacyBackupMeta = serde_json::from_slice(&meta_bytes).ok()?;
    let bytes = fs::read(&image).ok()?;
    let expected_uid = chip_name.get(4..)?;
    if record.uid != expected_uid
        || record.bytes != bytes.len()
        || record.flash_kib.checked_mul(1024) != Some(bytes.len())
        || record.sha256 != sha256_hex(&bytes)
    {
        return None;
    }
    let slot_name = out.file_name()?.to_str()?;
    let staging = out.with_file_name(format!("{slot_name}.tmp-{}", uuid_v4()));
    create_private_dir_all(&staging).ok()?;
    let copied = fs::copy(&image, staging.join("flash.bin"))
        .and_then(|_| fs::copy(&meta_file, staging.join("backup.json")))
        .and_then(|_| fs::rename(&staging, out));
    if copied.is_err() {
        let _ = fs::remove_dir_all(&staging);
        return None;
    }
    Some(())
}

fn migrate_trusted_projects(source: &Path, target_native_dir: &Path) {
    let source_file = source.join("stm32").join("trusted-projects.json");
    let Ok(before_bytes) = fs::read(&source_file) else {
        return;
    };
    let Ok(before) = serde_json::from_slice::<TrustedProjectsFile>(&before_bytes) else {
        return;
    };
    let target_file = target_native_dir
        .join("stm32")
        .join("trusted-projects.json");
    let mut projects = BTreeSet::new();
    if target_file.exists()
        && let Ok(curr_bytes) = fs::read(&target_file)
        && let Ok(curr) = serde_json::from_slice::<TrustedProjectsFile>(&curr_bytes)
    {
        projects.extend(curr.projects);
    }
    for proj in before.projects {
        let p = Path::new(&proj);
        if p.is_absolute()
            && p.join("nodu.json").exists()
            && let Ok(canon) = fs::canonicalize(p)
            && let Some(canon_str) = canon.to_str()
        {
            projects.insert(canon_str.to_owned());
        }
    }
    let merged = TrustedProjectsFile {
        schema: 1,
        projects: projects.into_iter().collect(),
    };
    let _ = atomic_write_json(&target_file, &merged);
}
