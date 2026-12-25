// SPDX-License-Identifier: MIT
//! Content digests (`coreDigest`, `fileHash`, `treeHash`), canonical JSON, and atomic file helpers.

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::error::CoordinatorError;

/// Exact ordered list of `embedded-core` files hashed by `client.cjs:11` `coreDigest()`.
pub const CORE_DIGEST_FILES: [&str; 12] = [
    "client.cjs",
    "service.cjs",
    "hardware.cjs",
    "legacy.cjs",
    "encoding.cjs",
    "transport.cjs",
    "command.cjs",
    "python-transport.cjs",
    "runtime-config.cjs",
    "profiles.json",
    "protocol.json",
    "protocol.d.ts",
];

/// Formats raw bytes as lowercase hexadecimal.
#[must_use]
pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Computes the lowercase SHA-256 hex digest of an in-memory byte slice.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex_encode(&hasher.finalize())
}

/// Computes the lowercase SHA-256 hex digest of a file on disk (`service.cjs:15` `fileHash`).
///
/// # Errors
///
/// Returns [`CoordinatorError::Io`] if the file cannot be opened or read.
pub fn file_hash(path: &Path) -> Result<String, CoordinatorError> {
    let mut file = File::open(path).map_err(|e| CoordinatorError::io("open file for sha256", e))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0_u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buf)
            .map_err(|e| CoordinatorError::io("read file for sha256", e))?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(hex_encode(&hasher.finalize()))
}

/// Compares two strings in JavaScript UTF-16 code unit order (`Array.prototype.sort()`).
pub(crate) fn cmp_utf16(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// Computes the deterministic directory digest matching `service.cjs:16` `treeHash`.
///
/// Rejects symbolic links anywhere inside `folder` with [`CoordinatorError::ResourceSymlink`].
/// Preserves Node's exact hashing contract (`h.update(relative).update(fileHash(file))`).
///
/// # Errors
///
/// Returns [`CoordinatorError::ResourceSymlink`] if any entry (including `folder` itself) is a
/// symbolic link, or [`CoordinatorError::Io`] if directory traversal or file reading fails.
pub fn tree_hash(folder: &Path) -> Result<String, CoordinatorError> {
    let mut hasher = Sha256::new();
    walk_tree_hash(folder, "", &mut hasher)?;
    Ok(hex_encode(&hasher.finalize()))
}

fn walk_tree_hash(
    folder: &Path,
    relative: &str,
    hasher: &mut Sha256,
) -> Result<(), CoordinatorError> {
    let current = if relative.is_empty() {
        folder.to_path_buf()
    } else {
        folder.join(relative)
    };
    let meta = fs::symlink_metadata(&current)
        .map_err(|e| CoordinatorError::io("stat resource entry", e))?;
    if meta.file_type().is_symlink() {
        return Err(CoordinatorError::ResourceSymlink { path: current });
    }
    if meta.is_dir() {
        let mut names = Vec::new();
        for entry in
            fs::read_dir(&current).map_err(|e| CoordinatorError::io("read resource dir", e))?
        {
            let entry = entry.map_err(|e| CoordinatorError::io("read resource dir entry", e))?;
            let name = entry.file_name().into_string().map_err(|_| {
                CoordinatorError::io(
                    "non-utf8 resource filename",
                    std::io::Error::new(std::io::ErrorKind::InvalidData, "non-utf8 filename"),
                )
            })?;
            names.push(name);
        }
        names.sort_by(|a, b| cmp_utf16(a, b));
        for name in names {
            let next_rel = if relative.is_empty() {
                name
            } else {
                format!("{relative}{}{name}", std::path::MAIN_SEPARATOR)
            };
            walk_tree_hash(folder, &next_rel, hasher)?;
        }
    } else if meta.is_file() {
        let digest = file_hash(&current)?;
        hasher.update(relative.as_bytes());
        hasher.update(digest.as_bytes());
    }
    Ok(())
}

/// Computes the `embedded-core` bundle digest matching `client.cjs:11` `coreDigest(root)`.
///
/// # Errors
///
/// Returns [`CoordinatorError::Io`] if any of the 12 core protocol files cannot be read.
pub fn core_digest(core_root: &Path) -> Result<String, CoordinatorError> {
    let mut hasher = Sha256::new();
    for name in CORE_DIGEST_FILES {
        let bytes = fs::read(core_root.join(name))
            .map_err(|e| CoordinatorError::io("read embedded-core file", e))?;
        hasher.update(name.as_bytes());
        hasher.update(&bytes);
    }
    Ok(hex_encode(&hasher.finalize()))
}

/// Generates a random RFC 4122 v4 UUID string (`xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx`).
#[must_use]
pub(crate) fn uuid_v4() -> String {
    let mut bytes = fastrand::u128(..).to_le_bytes();
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    )
}

/// Generates a 32-character lowercase hexadecimal identifier (`crypto.randomUUID().replaceAll('-', '')`).
#[must_use]
pub(crate) fn hex_id_32() -> String {
    let mut bytes = fastrand::u128(..).to_le_bytes();
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    hex_encode(&bytes)
}

/// Current wall-clock timestamp in milliseconds since the Unix epoch (`Date.now()`).
#[must_use]
pub(crate) fn now_ms() -> u64 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    u64::try_from(millis).unwrap_or(u64::MAX)
}

/// Recursively sorts all JSON object keys in UTF-16 code unit order (`service.cjs:312` `canonicalJSON`).
#[must_use]
pub(crate) fn canonical_json(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(canonical_json).collect()),
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_by(|a, b| cmp_utf16(a, b));
            let mut sorted = Map::with_capacity(keys.len());
            for key in keys {
                if let Some(val) = map.get(key) {
                    sorted.insert(key.clone(), canonical_json(val));
                }
            }
            Value::Object(sorted)
        }
        other => other.clone(),
    }
}

/// Checks whether a string consists solely of lowercase ASCII hex digits of exact `expected_len`.
#[must_use]
pub(crate) fn is_lower_hex(s: &str, expected_len: usize) -> bool {
    s.len() == expected_len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Creates a directory (and parents) with mode `0o700` on Unix.
pub(crate) fn create_private_dir_all(path: &Path) -> Result<(), CoordinatorError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder
            .create(path)
            .map_err(|e| CoordinatorError::io("create private directory", e))
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(path).map_err(|e| CoordinatorError::io("create directory", e))
    }
}

/// Writes JSON atomically via a sibling `.tmp` file with mode `0o600` (`service.cjs:46` `atomic`).
pub(crate) fn atomic_write_json<T: Serialize>(
    path: &Path,
    data: &T,
) -> Result<(), CoordinatorError> {
    if let Some(parent) = path.parent() {
        create_private_dir_all(parent)?;
    }
    let bytes =
        serde_json::to_vec(data).map_err(|e| CoordinatorError::json("serialize atomic json", e))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("state.json");
    let tmp_path = path.with_file_name(format!("{file_name}.{}.tmp", uuid_v4()));
    let write_res = (|| -> Result<(), std::io::Error> {
        #[cfg(unix)]
        let mut file = {
            use std::os::unix::fs::OpenOptionsExt as _;
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp_path)?
        };
        #[cfg(not(unix))]
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(CoordinatorError::io("atomic write json", err));
    }
    Ok(())
}

/// Reads and deserializes a UTF-8 JSON file from `path`.
pub(crate) fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T, CoordinatorError> {
    let bytes = fs::read(path).map_err(|e| CoordinatorError::io("read json file", e))?;
    serde_json::from_slice(&bytes).map_err(|e| CoordinatorError::json("parse json file", e))
}

/// Policy for handling symbolic links when copying a directory tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SymlinkPolicy {
    /// Follow symbolic links and materialize real directories/files in the destination (`dereference: true`).
    Dereference,
    /// Refuse symbolic links with [`CoordinatorError::ResourceSymlink`].
    Reject,
}

/// Recursively copies `src` to `dst` using `policy` for symbolic links.
pub(crate) fn copy_tree(
    src: &Path,
    dst: &Path,
    policy: SymlinkPolicy,
) -> Result<(), CoordinatorError> {
    copy_tree_depth(src, dst, policy, 0)
}

fn copy_tree_depth(
    src: &Path,
    dst: &Path,
    policy: SymlinkPolicy,
    depth: usize,
) -> Result<(), CoordinatorError> {
    if depth > 64 {
        return Err(CoordinatorError::io(
            "directory nesting or symlink cycle limit exceeded",
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "max depth exceeded"),
        ));
    }
    let meta = match policy {
        SymlinkPolicy::Dereference => {
            fs::metadata(src).map_err(|e| CoordinatorError::io("stat source entry", e))?
        }
        SymlinkPolicy::Reject => {
            let m = fs::symlink_metadata(src)
                .map_err(|e| CoordinatorError::io("lstat source entry", e))?;
            if m.file_type().is_symlink() {
                return Err(CoordinatorError::ResourceSymlink {
                    path: src.to_path_buf(),
                });
            }
            m
        }
    };
    if meta.is_dir() {
        fs::create_dir_all(dst).map_err(|e| CoordinatorError::io("create target dir", e))?;
        for entry in fs::read_dir(src).map_err(|e| CoordinatorError::io("read source dir", e))? {
            let entry = entry.map_err(|e| CoordinatorError::io("read source dir entry", e))?;
            let child_src = entry.path();
            let child_dst = dst.join(entry.file_name());
            copy_tree_depth(&child_src, &child_dst, policy, depth + 1)?;
        }
    } else if meta.is_file() {
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).map_err(|e| CoordinatorError::io("create parent dir", e))?;
        }
        fs::copy(src, dst).map_err(|e| CoordinatorError::io("copy file", e))?;
        let _ = fs::set_permissions(dst, meta.permissions());
    }
    Ok(())
}
