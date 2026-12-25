// SPDX-License-Identifier: MIT
//! Path containment validation, symlink escape prevention, and payload layer classification.

use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::UpdateError;

/// Internal transaction and receipt directory created inside `app_root`.
pub const UPDATE_STATE_DIR_NAME: &str = ".nodu-update";

/// Protected portable user data directory inside Windows installations (`<InstallRoot>/Data`).
pub const PROTECTED_DATA_DIR_NAME: &str = "Data";

/// Policy controlling whether versions older than or equal to the installed release may be staged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionPolicy {
    /// Only versions strictly newer than `current_version` are accepted.
    #[default]
    UpgradeOnly,
    /// Explicit operator-authorized downgrade or same-version repair is permitted.
    AllowExplicitTarget,
}

/// POSIX executable bit mode recorded per manifest entry.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ExecutableMode {
    /// Regular non-executable file (`0o644` on Unix).
    #[default]
    Regular,
    /// Executable binary or script (`0o755` on Unix).
    Executable,
}

/// Logical architecture layer of an installed file, used to decide hot-reload vs process restart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PayloadLayer {
    /// Renderer bundles, CSS, and display-only version metadata (`lib/frontend/**`, `build-info.json`).
    Frontend,
    /// Node/Electron main-process scripts, `package.json`, plugins, CLI bundles, and `node_modules` JS assets.
    Backend,
    /// Native Rust sidecars, helper binaries, and `.node`/`.dylib`/`.dll`/`.exe` artifacts.
    NativeSidecar,
    /// Embedded cross-compilers, WASI toolchains, board templates, fonts, models, and examples.
    Toolkit,
    /// Outer Electron/Chromium runtime shell requiring a full installer when incompatible.
    Runtime,
}

/// Activation strategy selected from a release diff and runtime compatibility check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplyStrategy {
    /// Only [`PayloadLayer::Frontend`] files changed; safe to swap in-place via fresh inodes and reload windows.
    FrontendReload,
    /// Backend, sidecar, or toolkit files changed; requires out-of-process transactional swap after exit.
    OutOfProcessRestart,
    /// Host Electron runtime is older than `minRuntimeVersion`; user must run the full installer.
    RequiresFullInstaller,
}

impl fmt::Display for ApplyStrategy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FrontendReload => f.write_str("frontend_reload"),
            Self::OutOfProcessRestart => f.write_str("out_of_process_restart"),
            Self::RequiresFullInstaller => f.write_str("requires_full_installer"),
        }
    }
}

/// macOS outer `.app` bundle code-signature handling mode after file swap.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum BundleSignatureMode {
    /// Refresh ad-hoc code signature via `/usr/bin/codesign --force --deep --sign - <bundle_root>`.
    AdHoc,
    /// Do not invoke `codesign` (non-bundle layout, unsigned Windows/Linux tree, or externally signed).
    #[default]
    Preserve,
}

impl fmt::Display for BundleSignatureMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AdHoc => f.write_str("ad-hoc"),
            Self::Preserve => f.write_str("preserve"),
        }
    }
}

impl FromStr for BundleSignatureMode {
    type Err = UpdateError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim() {
            "ad-hoc" | "ad_hoc" | "adhoc" => Ok(Self::AdHoc),
            "preserve" | "none" => Ok(Self::Preserve),
            other => Err(UpdateError::InvalidArgument {
                message: format!(
                    "unsupported signature mode '{other}'; expected 'ad-hoc' or 'preserve'"
                ),
            }),
        }
    }
}

/// CLI output formatting mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OutputFormat {
    /// Human-readable single-screen summary lines.
    #[default]
    Human,
    /// Deterministic machine-readable JSON document on stdout.
    Json,
}

/// Validates a manifest or patch relative path without touching the filesystem.
///
/// Rejects empty paths, NUL bytes, URL query/fragment/percent-encoding characters (`%`, `?`, `#`),
/// leading or trailing slashes, backslashes, Windows drive prefixes (`C:`), `.` or `..` segments,
/// and reserved top-level `.nodu-update` or `Data` prefixes (case-insensitive so Windows portable
/// `Data` directories are strictly untouchable).
///
/// # Errors
///
/// Returns [`UpdateError::PathEscape`] if `rel_path` violates any containment invariant.
pub fn validate_relative_path(rel_path: &str) -> Result<&str, UpdateError> {
    if rel_path.is_empty() {
        return Err(UpdateError::PathEscape {
            path: String::new(),
            reason: "path must not be empty".to_owned(),
        });
    }
    if rel_path.contains('\0') {
        return Err(UpdateError::PathEscape {
            path: rel_path.replace('\0', "\\0"),
            reason: "path must not contain NUL bytes".to_owned(),
        });
    }
    if rel_path.contains(['%', '?', '#']) {
        return Err(UpdateError::PathEscape {
            path: rel_path.to_owned(),
            reason:
                "URL query, fragment, and percent-encoding characters ('%', '?', '#') are forbidden"
                    .to_owned(),
        });
    }
    if rel_path.starts_with('/') || rel_path.starts_with('\\') {
        return Err(UpdateError::PathEscape {
            path: rel_path.to_owned(),
            reason: "absolute paths are forbidden".to_owned(),
        });
    }
    if rel_path.ends_with('/') || rel_path.ends_with('\\') {
        return Err(UpdateError::PathEscape {
            path: rel_path.to_owned(),
            reason: "trailing directory slash is forbidden".to_owned(),
        });
    }
    if rel_path.contains('\\') {
        return Err(UpdateError::PathEscape {
            path: rel_path.to_owned(),
            reason: "backslash path separators are forbidden; use forward slashes".to_owned(),
        });
    }
    let bytes = rel_path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(UpdateError::PathEscape {
            path: rel_path.to_owned(),
            reason: "windows drive prefixes are forbidden".to_owned(),
        });
    }

    for (idx, segment) in rel_path.split('/').enumerate() {
        if segment.is_empty() {
            return Err(UpdateError::PathEscape {
                path: rel_path.to_owned(),
                reason: "empty path segment is forbidden".to_owned(),
            });
        }
        if segment == "." || segment == ".." {
            return Err(UpdateError::PathEscape {
                path: rel_path.to_owned(),
                reason: "dot and parent ('..') traversal segments are forbidden".to_owned(),
            });
        }
        if idx == 0 && segment.contains(':') {
            return Err(UpdateError::PathEscape {
                path: rel_path.to_owned(),
                reason: "colon prefix in root segment is forbidden".to_owned(),
            });
        }
        if idx == 0 && segment.eq_ignore_ascii_case(UPDATE_STATE_DIR_NAME) {
            return Err(UpdateError::PathEscape {
                path: rel_path.to_owned(),
                reason: "reserved '.nodu-update' state directory cannot be modified by payload"
                    .to_owned(),
            });
        }
        if idx == 0 && segment.eq_ignore_ascii_case(PROTECTED_DATA_DIR_NAME) {
            return Err(UpdateError::PathEscape {
                path: rel_path.to_owned(),
                reason: "protected user 'Data' directory cannot be modified by payload".to_owned(),
            });
        }
    }

    Ok(rel_path)
}

/// Validates `rel_path` and verifies on disk that no existing ancestor or leaf inside `app_root`
/// is a symlink escaping `app_root`.
///
/// # Errors
///
/// Returns [`UpdateError::PathEscape`] if `rel_path` is syntactically invalid or if any on-disk
/// component resolves (including dangling symlinks) outside the canonical `app_root`, or
/// [`UpdateError::Io`] / [`UpdateError::PermissionDenied`] if `app_root` cannot be inspected.
pub fn resolve_contained_path(app_root: &Path, rel_path: &str) -> Result<PathBuf, UpdateError> {
    validate_relative_path(rel_path)?;
    let canon_root = fs::canonicalize(app_root)
        .map_err(|err| UpdateError::from_io("canonicalizing app_root", app_root, err))?;

    let mut cursor = app_root.to_path_buf();
    let mut last_canon_dir = canon_root.clone();
    let segments: Vec<&str> = rel_path.split('/').collect();

    for (idx, segment) in segments.iter().enumerate() {
        cursor.push(segment);
        let is_leaf = idx + 1 == segments.len();
        match fs::symlink_metadata(&cursor) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    let link_target = fs::read_link(&cursor).map_err(|err| {
                        UpdateError::from_io("reading symlink target", &cursor, err)
                    })?;
                    if !is_leaf {
                        return Err(UpdateError::PathEscape {
                            path: rel_path.to_owned(),
                            reason: format!(
                                "ancestor component '{}' is a symbolic link",
                                cursor.display()
                            ),
                        });
                    }
                    // Even for a leaf symlink, verify its target does not point outside `canon_root`.
                    let resolved_lexical = normalize_lexical(&last_canon_dir, &link_target);
                    if !resolved_lexical.starts_with(&canon_root) {
                        return Err(UpdateError::PathEscape {
                            path: rel_path.to_owned(),
                            reason: format!(
                                "leaf symlink '{}' points outside app_root to '{}'",
                                rel_path,
                                link_target.display()
                            ),
                        });
                    }
                    if let Ok(canon_leaf) = fs::canonicalize(&cursor)
                        && !canon_leaf.starts_with(&canon_root)
                    {
                        return Err(UpdateError::PathEscape {
                            path: rel_path.to_owned(),
                            reason: format!("leaf symlink '{rel_path}' resolves outside app_root"),
                        });
                    }
                } else {
                    let canon_cur = fs::canonicalize(&cursor).map_err(|err| {
                        UpdateError::from_io("canonicalizing path component", &cursor, err)
                    })?;
                    if !canon_cur.starts_with(&canon_root) {
                        return Err(UpdateError::PathEscape {
                            path: rel_path.to_owned(),
                            reason: format!(
                                "component '{}' resolves outside app_root",
                                cursor.display()
                            ),
                        });
                    }
                    if !is_leaf && !meta.is_dir() {
                        return Err(UpdateError::PathEscape {
                            path: rel_path.to_owned(),
                            reason: format!(
                                "ancestor component '{}' is not a directory",
                                cursor.display()
                            ),
                        });
                    }
                    last_canon_dir = canon_cur;
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                break;
            }
            Err(err) => {
                return Err(UpdateError::from_io(
                    "inspecting path component",
                    &cursor,
                    err,
                ));
            }
        }
    }

    let mut joined = app_root.to_path_buf();
    for segment in segments {
        joined.push(segment);
    }
    Ok(joined)
}

fn normalize_lexical(base_dir: &Path, target: &Path) -> PathBuf {
    let combined = if target.is_absolute() {
        target.to_path_buf()
    } else {
        base_dir.join(target)
    };
    let mut normalized = PathBuf::new();
    for comp in combined.components() {
        match comp {
            Component::Prefix(p) => normalized.push(p.as_os_str()),
            Component::RootDir => normalized.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                let _ = normalized.pop();
            }
            Component::Normal(part) => normalized.push(part),
        }
    }
    normalized
}

/// Returns whether a directory entry should be skipped during release building and local scans.
#[must_use]
pub(crate) fn should_ignore_entry(depth: usize, file_name: &str) -> bool {
    if file_name == ".DS_Store" || file_name.starts_with("._") {
        return true;
    }
    if depth == 0
        && (file_name.eq_ignore_ascii_case(UPDATE_STATE_DIR_NAME)
            || file_name.eq_ignore_ascii_case(PROTECTED_DATA_DIR_NAME))
    {
        return true;
    }
    false
}

const TOOLKIT_RESOURCE_DIRS: &[&str] = &[
    "resources/toolkits",
    "resources/wasi",
    "resources/arduino",
    "resources/stm32",
    "resources/daxin",
    "resources/models",
    "resources/imaging",
    "resources/fonts",
    "resources/boards",
    "resources/nodu-resources",
    "resources/project-examples",
    "resources/licenses",
];

/// Classifies a normalized forward-slash relative path into its [`PayloadLayer`].
#[must_use]
pub fn classify_layer(rel_path: &str) -> PayloadLayer {
    if rel_path.starts_with("lib/frontend/")
        || matches!(
            rel_path,
            "build-info.json" | "LICENSE" | "THIRD-PARTY-NOTICES.md"
        )
    {
        return PayloadLayer::Frontend;
    }

    if matches_subpath_dir(rel_path, "resources/bin")
        || rel_path == "lib/backend/macos-trash"
        || rel_path.starts_with("lib/backend/native/")
        || has_ascii_extension(rel_path, "node")
        || has_ascii_extension(rel_path, "dylib")
        || has_ascii_extension(rel_path, "dll")
        || has_ascii_extension(rel_path, "exe")
    {
        return PayloadLayer::NativeSidecar;
    }

    if TOOLKIT_RESOURCE_DIRS
        .iter()
        .any(|dir| matches_subpath_dir(rel_path, dir))
    {
        return PayloadLayer::Toolkit;
    }

    PayloadLayer::Backend
}

fn matches_subpath_dir(rel_path: &str, dir: &str) -> bool {
    if let Some(rest) = rel_path.strip_prefix(dir)
        && rest.starts_with('/')
    {
        return true;
    }
    let needle = format!("/{dir}/");
    rel_path.contains(&needle)
}

fn has_ascii_extension(rel_path: &str, ext: &str) -> bool {
    let file_name = rel_path.rsplit('/').next().unwrap_or(rel_path);
    if let Some((_, candidate)) = file_name.rsplit_once('.') {
        candidate.eq_ignore_ascii_case(ext)
    } else {
        false
    }
}
