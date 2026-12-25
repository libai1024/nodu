// SPDX-License-Identifier: MIT
//! Project-relative path rules (contracts §1) and glob expansion.

use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{FontError, Warning};

const MAX_MATCHES: usize = 10_000;
const MAX_VISITED: usize = 200_000;

/// Whether glob wildcards (`*`, `?`, `[...]`) are accepted in a project-relative path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WildcardPolicy {
    Disallowed,
    Allowed,
}

/// Checks a project-relative path: forward slashes, no `..`, drive, `$<`, `;` or line breaks.
///
/// # Errors
///
/// Returns [`FontError`] if `value` is empty, exceeds 260 bytes, uses backslashes, root
/// or drive prefixes, `.` or `..` segments, disallowed wildcards, control characters,
/// or Windows-unsafe segment names.
pub fn check_relative(
    field: &str,
    value: &str,
    wildcards: WildcardPolicy,
) -> Result<(), FontError> {
    let allow_wildcards = wildcards == WildcardPolicy::Allowed;
    let bad = |why: &str| {
        Err(FontError::manifest(format!(
            "{field} 的路径 “{}” 无效：{why}。",
            value.escape_debug()
        )))
    };
    if value.is_empty() {
        return bad("不能为空");
    }
    if value.len() > 260 {
        return bad("过长");
    }
    if value.chars().any(char::is_control) || value.contains(';') || value.contains("$<") {
        return bad("不能包含换行、控制字符、分号或 $<");
    }
    if value.contains('\\') {
        return bad("请使用正斜线 /");
    }
    if value.starts_with('/') || value.contains(':') {
        return bad("必须是工程内的相对路径");
    }
    if value
        .split('/')
        .any(|s| s.is_empty() || s == "." || s == "..")
    {
        return bad("不能包含 ..、. 或空的路径段");
    }
    if !allow_wildcards && value.contains(['*', '?', '[', ']']) {
        return bad("这里不能使用通配符");
    }
    if !allow_wildcards && value.split('/').any(windows_unsafe) {
        return bad("含有 Windows 保留的设备名，或路径段以点、空格结尾");
    }
    Ok(())
}

fn windows_unsafe(segment: &str) -> bool {
    let stem = segment
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    device || segment.ends_with(['.', ' ']) || segment.contains(['<', '>', '"', '|'])
}

fn class_match(class: &[char], c: char) -> bool {
    let (negate, body) = match class.first() {
        Some('!' | '^') => (true, &class[1..]),
        _ => (false, class),
    };
    let mut hit = false;
    let mut i = 0;
    while i < body.len() {
        if i + 2 < body.len() && body[i + 1] == '-' {
            hit |= (body[i]..=body[i + 2]).contains(&c);
            i += 3;
        } else {
            hit |= body[i] == c;
            i += 1;
        }
    }
    hit != negate
}

/// Matches one path segment against `*`, `?` and `[...]`.
fn segment_match(pattern: &[char], name: &[char]) -> bool {
    match pattern.first() {
        None => name.is_empty(),
        Some('*') => (0..=name.len()).any(|k| segment_match(&pattern[1..], &name[k..])),
        Some('?') => !name.is_empty() && segment_match(&pattern[1..], &name[1..]),
        Some('[') => match pattern.iter().skip(1).position(|&c| c == ']') {
            Some(end) if end > 0 => {
                !name.is_empty()
                    && class_match(&pattern[1..=end], name[0])
                    && segment_match(&pattern[end + 2..], &name[1..])
            }
            _ => name.first() == Some(&'[') && segment_match(&pattern[1..], &name[1..]),
        },
        Some(&p) => name.first() == Some(&p) && segment_match(&pattern[1..], &name[1..]),
    }
}

fn path_match(pattern: &[Vec<char>], path: &[Vec<char>]) -> bool {
    match pattern.first() {
        None => path.is_empty(),
        Some(p) if p.as_slice() == ['*', '*'] => {
            (0..=path.len()).any(|k| path_match(&pattern[1..], &path[k..]))
        }
        Some(p) => {
            !path.is_empty() && segment_match(p, &path[0]) && path_match(&pattern[1..], &path[1..])
        }
    }
}

fn split(value: &str) -> Vec<Vec<char>> {
    value.split('/').map(|s| s.chars().collect()).collect()
}

/// Whether a project-relative path matches a glob (`**` spans directories).
pub fn glob_match(pattern: &str, path: &str) -> bool {
    path_match(&split(pattern), &split(path))
}

fn has_wildcard(segment: &str) -> bool {
    segment.contains(['*', '?', '['])
}

struct Walk<'a> {
    root: &'a Path,
    real_root: PathBuf,
    patterns: Vec<Vec<Vec<char>>>,
    excludes: Vec<Vec<Vec<char>>>,
    found: Vec<String>,
    warnings: Vec<Warning>,
    visited: usize,
}

impl Walk<'_> {
    fn visit(&mut self, relative: &str, depth_left: usize) -> Result<(), FontError> {
        let dir = if relative.is_empty() {
            self.root.to_path_buf()
        } else {
            self.root.join(relative)
        };
        let Ok(entries) = fs::read_dir(&dir) else {
            return Ok(());
        };
        let mut names: Vec<(String, fs::FileType)> = entries
            .filter_map(Result::ok)
            .filter_map(|e| Some((e.file_name().into_string().ok()?, e.file_type().ok()?)))
            .collect();
        names.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, kind) in names {
            self.visited += 1;
            if self.visited > MAX_VISITED {
                return Err(FontError::manifest(
                    "字模扫描遍历的文件过多，请缩小 scan 范围。",
                ));
            }
            let child = if relative.is_empty() {
                name.clone()
            } else {
                format!("{relative}/{name}")
            };
            let segments = split(&child);
            if kind.is_dir() {
                if depth_left > 0 && !name.starts_with('.') {
                    self.visit(&child, depth_left - 1)?;
                }
                continue;
            }
            if !self.patterns.iter().any(|p| path_match(p, &segments))
                || self.excludes.iter().any(|p| path_match(p, &segments))
            {
                continue;
            }
            if kind.is_symlink() {
                match fs::canonicalize(self.root.join(&child)) {
                    Ok(target) if target.starts_with(&self.real_root) => {
                        if !target.is_file() {
                            continue;
                        }
                    }
                    _ => {
                        self.warnings.push(
                            Warning::new(
                                "sourceSkipped",
                                format!("{child} 是指向工程外或无效位置的链接，已跳过。"),
                            )
                            .in_file(child.clone()),
                        );
                        continue;
                    }
                }
            }
            self.found.push(child);
            if self.found.len() > MAX_MATCHES {
                return Err(FontError::manifest(
                    "字模扫描匹配的文件过多，请缩小 scan 范围。",
                ));
            }
        }
        Ok(())
    }
}

/// Expands glob patterns under `root` into sorted, unique project-relative file paths.
/// Hidden directories are not entered; symbolic links to directories are not followed.
///
/// # Errors
///
/// Returns [`FontError`] if `root` cannot be canonicalized or if directory traversal
/// exceeds the visited-entry or matched-file safety limits.
pub fn expand(
    root: &Path,
    patterns: &[String],
    excludes: &[String],
) -> Result<(Vec<String>, Vec<Warning>), FontError> {
    let real_root = fs::canonicalize(root).map_err(|e| FontError::io("无法打开工程目录", &e))?;
    let mut walk = Walk {
        root,
        real_root,
        patterns: patterns.iter().map(|p| split(p)).collect(),
        excludes: excludes.iter().map(|p| split(p)).collect(),
        found: Vec::new(),
        warnings: Vec::new(),
        visited: 0,
    };
    let mut bases: Vec<(String, usize)> = Vec::new();
    for pattern in patterns {
        let segments: Vec<&str> = pattern.split('/').collect();
        let fixed = segments
            .iter()
            .take_while(|s| !has_wildcard(s))
            .count()
            .min(segments.len() - 1);
        let depth = if pattern.contains("**") {
            usize::MAX
        } else {
            segments.len() - fixed - 1
        };
        bases.push((segments[..fixed].join("/"), depth));
    }
    bases.sort();
    bases.dedup();
    for (base, depth) in bases {
        let dir = if base.is_empty() {
            root.to_path_buf()
        } else {
            root.join(&base)
        };
        let inside = fs::canonicalize(&dir).is_ok_and(|p| p.starts_with(&walk.real_root));
        if inside && fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
            walk.visit(&base, depth)?;
        }
    }
    let Walk {
        mut found,
        warnings,
        ..
    } = walk;
    found.sort();
    found.dedup();
    Ok((found, warnings))
}
