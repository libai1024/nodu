// SPDX-License-Identifier: MIT
//! Small helpers: digests, JSON files, timestamps, identifiers.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::proto::{Failure, Outcome};

/// Canonical paths stay verbatim for authorization and filesystem operations.
/// MinGW tools do not reliably accept that namespace in their argv or cwd.
pub fn external_tool_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    #[cfg(windows)]
    {
        windows_tool_path(&text)
    }
    #[cfg(not(windows))]
    {
        text.into_owned()
    }
}

#[cfg(any(windows, test))]
fn windows_tool_path(text: &str) -> String {
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}");
    }
    if let Some(drive) = text.strip_prefix(r"\\?\") {
        let bytes = drive.as_bytes();
        if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1..3] == *b":\\" {
            return drive.to_owned();
        }
    }
    text.to_owned()
}

pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Computes the lowercase hexadecimal SHA-256 digest of the file at `path`.
///
/// # Errors
///
/// Returns an `std::io::Error` if opening or reading `path` fails.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(hex(&hasher.finalize()))
}

/// Reads and parses a UTF-8 JSON file at `path`.
///
/// # Errors
///
/// Returns `io` if `path` cannot be read, or `badFile` if its contents are not valid JSON.
pub fn read_json(path: &Path) -> Outcome<Value> {
    let text = fs::read_to_string(path)
        .map_err(|e| Failure::io(&format!("读取 {}", path.display()), &e))?;
    serde_json::from_str(&text).map_err(|e| {
        Failure::new(
            "badFile",
            format!("{} 不是有效的 JSON：{e}", path.display()),
        )
    })
}

/// Write pretty JSON through a temporary sibling so readers never see half a file.
///
/// # Errors
///
/// Returns `io` if creating parent directories, writing the temporary file, syncing, or renaming
/// onto `path` fails.
pub fn write_json(path: &Path, value: &Value) -> Outcome<()> {
    let mut text = serde_json::to_string_pretty(value).unwrap_or_default();
    text.push('\n');
    write_atomic(path, text.as_bytes())
}

fn rename_shard(path: &Path) -> &'static Mutex<()> {
    static SHARDS: OnceLock<[Mutex<()>; 16]> = OnceLock::new();
    let shards = SHARDS.get_or_init(Default::default);
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    &shards[usize::from(hasher.finish().to_le_bytes()[0]) % shards.len()]
}

struct UncommittedTemp<'a> {
    path: &'a Path,
    committed: bool,
}

impl Drop for UncommittedTemp<'_> {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_file(self.path);
        }
    }
}

/// Atomically writes `data` to `path` via a synced temporary sibling file and rename.
///
/// # Errors
///
/// Returns `io` if creating parent directories, creating, writing, or syncing the temporary file,
/// or renaming it onto `path` fails.
pub fn write_atomic(path: &Path, data: &[u8]) -> Outcome<()> {
    write_atomic_with_lock(path, data, rename_shard(path))
}

fn write_atomic_with_lock(path: &Path, bytes: &[u8], rename_lock: &Mutex<()>) -> Outcome<()> {
    static ATOMIC_SEQ: AtomicU64 = AtomicU64::new(0);
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
    if let Some(parent) = parent {
        fs::create_dir_all(parent)
            .map_err(|e| Failure::io(&format!("创建 {}", parent.display()), &e))?;
    }
    let dir = parent.unwrap_or_else(|| Path::new("."));
    let file_name = path.file_name().map_or_else(
        || "file".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    let seq = ATOMIC_SEQ.fetch_add(1, Ordering::Relaxed);
    let nonce = fastrand::u64(..);
    let tmp = dir.join(format!(
        ".{file_name}.tmp-{}-{seq}-{nonce:016x}",
        std::process::id()
    ));
    let mut cleanup = UncommittedTemp {
        path: &tmp,
        committed: false,
    };
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        let _guard = rename_lock
            .lock()
            .expect("write_atomic rename shard lock poisoned");
        fs::rename(&tmp, path)
    })();
    if let Err(e) = result {
        return Err(Failure::io(&format!("写入 {}", path.display()), &e));
    }
    cleanup.committed = true;
    Ok(())
}

/// Check that every existing ancestor of `target` inside canonical `real_root` is a real
/// directory within `real_root` and `target` itself is not a symlink (does not create dirs).
///
/// # Errors
///
/// Returns `conflict_code` if `target` is outside `real_root`, traverses a symlink or
/// non-directory ancestor, or is itself a symlink, or returns `io` if directory inspection fails.
pub fn check_path_in_project(
    real_root: &Path,
    target: &Path,
    label: &str,
    conflict_code: &'static str,
) -> Outcome<()> {
    let rel = target
        .strip_prefix(real_root)
        .map_err(|_| Failure::new(conflict_code, format!("{label} 不在工程目录内。")))?;
    let mut cur = real_root.to_path_buf();
    if let Some(parent_rel) = rel.parent() {
        for comp in parent_rel.components() {
            cur.push(comp);
            match fs::symlink_metadata(&cur) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        return Err(Failure::new(
                            conflict_code,
                            format!("{label} 的父目录包含符号链接。"),
                        ));
                    }
                    let resolved = fs::canonicalize(&cur)
                        .map_err(|e| Failure::io(&format!("检查目录 {}", cur.display()), &e))?;
                    if !resolved.starts_with(real_root) || !meta.is_dir() || !resolved.is_dir() {
                        return Err(Failure::new(
                            conflict_code,
                            format!("{label} 指向工程之外。"),
                        ));
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                Err(e) => return Err(Failure::io(&format!("检查目录 {}", cur.display()), &e)),
            }
        }
    }
    if fs::symlink_metadata(target).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(Failure::new(conflict_code, format!("{label} 是符号链接。")));
    }
    Ok(())
}

/// Ensure every parent component of `target` inside canonical `real_root` exists as a real
/// directory within `real_root` (never following symlinks) and `target` is not a symlink.
///
/// # Errors
///
/// Returns `conflict_code` if `target` is outside `real_root`, any ancestor or `target` is a
/// symlink, or a parent resolves outside `real_root`, or returns `io` if inspecting or creating
/// directories fails.
pub fn ensure_parent_in_project(
    real_root: &Path,
    target: &Path,
    label: &str,
    conflict_code: &'static str,
) -> Outcome<()> {
    let rel = target
        .strip_prefix(real_root)
        .map_err(|_| Failure::new(conflict_code, format!("{label} 不在工程目录内，拒绝写入。")))?;
    let mut cur = real_root.to_path_buf();
    if let Some(parent_rel) = rel.parent() {
        for comp in parent_rel.components() {
            cur.push(comp);
            match fs::symlink_metadata(&cur) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        return Err(Failure::new(
                            conflict_code,
                            format!("{label} 的父目录包含符号链接，拒绝写入。"),
                        ));
                    }
                    let resolved = fs::canonicalize(&cur)
                        .map_err(|e| Failure::io(&format!("检查目录 {}", cur.display()), &e))?;
                    if !resolved.starts_with(real_root) || !meta.is_dir() || !resolved.is_dir() {
                        return Err(Failure::new(
                            conflict_code,
                            format!("{label} 的父目录指向工程外，拒绝写入。"),
                        ));
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    fs::create_dir(&cur)
                        .map_err(|err| Failure::io(&format!("创建目录 {}", cur.display()), &err))?;
                }
                Err(e) => return Err(Failure::io(&format!("检查目录 {}", cur.display()), &e)),
            }
        }
    }
    let parent = target.parent().unwrap_or(real_root);
    let canon_parent = fs::canonicalize(parent)
        .map_err(|e| Failure::io(&format!("检查目录 {}", parent.display()), &e))?;
    if !canon_parent.starts_with(real_root) {
        return Err(Failure::new(
            conflict_code,
            format!("{label} 的父目录指向工程外，拒绝写入。"),
        ));
    }
    if fs::symlink_metadata(target).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(Failure::new(
            conflict_code,
            format!("{label} 是符号链接，拒绝覆盖。"),
        ));
    }
    Ok(())
}

/// Verifies `target` stays inside canonical `real_root` without symlinks, then atomically writes `data`.
///
/// # Errors
///
/// Returns `conflict_code` if `target` or any ancestor escapes `real_root` or is a symlink, or
/// returns `io` if directory creation or atomic file writing fails.
pub fn write_in_project(
    real_root: &Path,
    target: &Path,
    label: &str,
    conflict_code: &'static str,
    data: &[u8],
) -> Outcome<()> {
    ensure_parent_in_project(real_root, target, label, conflict_code)?;
    write_atomic(target, data)
}

/// Verifies `target` stays inside canonical `real_root` without symlinks, then atomically writes `value` as pretty JSON.
///
/// # Errors
///
/// Returns `conflict_code` if `target` or any ancestor escapes `real_root` or is a symlink, or
/// returns `io` if directory creation or atomic JSON writing fails.
pub fn write_json_in_project(
    real_root: &Path,
    target: &Path,
    label: &str,
    conflict_code: &'static str,
    value: &Value,
) -> Outcome<()> {
    ensure_parent_in_project(real_root, target, label, conflict_code)?;
    write_json(target, value)
}

pub fn unix_now() -> (u64, u32) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    (now.as_secs(), now.subsec_millis())
}

pub fn millis_now() -> u64 {
    let (secs, millis) = unix_now();
    secs * 1000 + u64::from(millis)
}

/// Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = u32::try_from(z.rem_euclid(146_097)).unwrap_or(0);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = i64::from(yoe) + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

fn parts(secs: u64) -> (i64, u32, u32, u64, u64, u64) {
    let days = i64::try_from(secs / 86_400).unwrap_or(i64::MAX);
    let rem = secs % 86_400;
    let (y, m, d) = civil(days);
    (y, m, d, rem / 3600, rem / 60 % 60, rem % 60)
}

/// `2026-10-22T08:30:12Z` (UTC).
pub fn iso_now() -> String {
    let (y, m, d, hh, mm, ss) = parts(unix_now().0);
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}

/// `20261022-083012` (UTC), safe in file names on every platform.
pub fn stamp_now() -> String {
    let (y, m, d, hh, mm, ss) = parts(unix_now().0);
    format!("{y:04}{m:02}{d:02}-{hh:02}{mm:02}{ss:02}")
}

/// Short unique identifier for builds and runs.
pub fn new_id(prefix: &str) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let (secs, millis) = unix_now();
    let seed = format!(
        "{secs}.{millis}.{}.{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    format!(
        "{prefix}-{}-{}",
        stamp_now(),
        &sha256_hex(seed.as_bytes())[..6]
    )
}

pub fn str_field<'a>(value: &'a Value, path: &[&str]) -> Option<&'a str> {
    let mut node = value;
    for key in path {
        node = node.get(*key)?;
    }
    node.as_str()
}

pub fn u64_field(value: &Value, path: &[&str]) -> Option<u64> {
    let mut node = value;
    for key in path {
        node = node.get(*key)?;
    }
    node.as_u64()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_tool_paths_preserve_drive_and_unc_identity() {
        assert_eq!(windows_tool_path(r"\\?\D:\工程\main.c"), r"D:\工程\main.c");
        assert_eq!(
            windows_tool_path(r"\\?\UNC\server\share\main.c"),
            r"\\server\share\main.c"
        );
        for path in [
            r"D:\main.c",
            r"\\server\share",
            r"\\?\Volume{abc}\main.c",
            r"\\.\COM3",
            "/tmp/file",
            r"\\?\D:relative",
        ] {
            assert_eq!(windows_tool_path(path), path);
        }
    }

    #[test]
    fn civil_dates() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(20_748), (2026, 10, 22));
        assert_eq!(civil(11_016), (2000, 2, 29));
    }

    #[test]
    fn write_atomic_concurrent_writers_never_corrupt_or_collide() {
        let dir = tempfile::tempdir().expect("tempdir");
        let shared = dir.path().join("journal.json");
        let stem_c = dir.path().join("module.c");
        let stem_h = dir.path().join("module.h");

        std::thread::scope(|scope| {
            for worker in 0..8usize {
                let shared = shared.clone();
                let stem_c = stem_c.clone();
                let stem_h = stem_h.clone();
                scope.spawn(move || {
                    for iter in 0..32usize {
                        let payload = serde_json::json!({
                            "worker": worker,
                            "iter": iter,
                            "padding": "x".repeat(512),
                        });
                        write_json(&shared, &payload).expect("concurrent write_json");
                        let text = fs::read_to_string(&shared).expect("read shared");
                        let parsed: Value =
                            serde_json::from_str(&text).expect("atomic JSON never torn");
                        assert!(parsed.get("worker").is_some());

                        if worker % 2 == 0 {
                            let c_body = format!("/* worker {worker} iter {iter} */\n");
                            write_atomic(&stem_c, c_body.as_bytes()).expect("write .c");
                        } else {
                            let h_body = format!("#pragma once /* {worker}:{iter} */\n");
                            write_atomic(&stem_h, h_body.as_bytes()).expect("write .h");
                        }
                    }
                });
            }
        });

        assert!(read_json(&shared).is_ok());
        assert!(
            fs::read_to_string(&stem_c)
                .expect("c")
                .starts_with("/* worker ")
        );
        assert!(
            fs::read_to_string(&stem_h)
                .expect("h")
                .starts_with("#pragma once")
        );
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .expect("read_dir")
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "temp files left behind: {leftovers:?}"
        );
    }

    #[test]
    fn write_atomic_panics_immediately_on_poisoned_rename_lock() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("state.json");
        let local_lock = std::sync::Arc::new(Mutex::new(()));

        let poisoner_lock = std::sync::Arc::clone(&local_lock);
        let poison_join = std::thread::spawn(move || {
            let _held = poisoner_lock.lock().expect("unpoisoned before panic");
            panic!("simulated crash inside rename critical section");
        })
        .join();
        assert!(poison_join.is_err(), "child thread must have panicked");
        assert!(
            local_lock.is_poisoned(),
            "local rename mutex must be poisoned"
        );

        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            write_atomic_with_lock(&target, br#"{"corrupt":false}"#, &local_lock)
        }));
        let panic_payload = caught.expect_err("poisoned rename lock must panic fail-fast");
        let message = panic_payload
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic_payload.downcast_ref::<&str>().copied())
            .unwrap_or_default();
        assert!(
            message.contains("write_atomic rename shard lock poisoned"),
            "unexpected panic message: {message}"
        );
        assert!(
            !target.exists(),
            "destination file must not be written when rename lock is poisoned"
        );
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .expect("read_dir")
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "uncommitted temp files must be cleaned up on unwind: {leftovers:?}"
        );
    }
}
