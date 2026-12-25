// SPDX-License-Identifier: MIT
//! `nodu.json` fields introduced with build files version 2 (contracts §1).
//! The same rules are enforced by `cmake/nodu.cmake`; the sidecar checks them
//! first so the GUI, the CLI and project options report `badManifest`.

use std::fs;
use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use crate::catalog::Chip;
use crate::proto::{Failure, Outcome};

/// Convention directories for new projects.
pub const DEFAULT_SCAN: [&str; 2] = ["ThirdParty", "Lib"];
const MAX_LIST: usize = 64;

fn bad(message: impl Into<String>) -> Failure {
    Failure::new("badManifest", message)
}

/// Project-relative path with forward slashes: no `..`, drive, `[`, `]`, `$<`, newline or semicolon.
///
/// # Errors
///
/// Returns `badManifest` if `value` is empty, exceeds 1024 bytes, is absolute, or contains
/// parent segments, drive letters, backslashes, brackets, `$<`, control characters, or
/// semicolons.
pub fn check_path(value: &str, what: &str) -> Outcome<()> {
    let invalid = value.is_empty()
        || value.len() > 1024
        || value.starts_with('/')
        || value.split('/').any(|segment| segment == "..")
        || value.as_bytes().get(1) == Some(&b':')
        || value.contains(['\\', ';', '[', ']', '\n', '\r', '\0'])
        || value.contains("$<");
    if invalid {
        return Err(bad(format!(
            "nodu.json：{what} 的 “{value}” 不是工程内的相对路径（使用正斜线，不含 ..、盘符、[、]、$<、换行和分号）。"
        )));
    }
    Ok(())
}

/// Globs use `*`, `**` and `?` over a conservative character set (CMake turns them into regexes).
///
/// # Errors
///
/// Returns `badManifest` if `value` fails `check_path` or contains characters outside ASCII
/// alphanumerics and `_`, `-`, `.`, `/`, `*`, `?`.
pub fn check_glob(value: &str, what: &str) -> Outcome<()> {
    check_path(value, what)?;
    if !value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "_./*?-".contains(c))
    {
        return Err(bad(format!(
            "nodu.json：{what} 的 “{value}” 只能包含字母、数字、_ - . / 与通配符 * ** ?。"
        )));
    }
    Ok(())
}

/// `**` crosses directories, `*` and `?` stay within one path segment.
pub fn glob_matches(glob: &str, path: &str) -> bool {
    fn walk(glob: &[u8], path: &[u8]) -> bool {
        match glob {
            [] => path.is_empty(),
            [b'*', b'*', b'/', rest @ ..] => {
                walk(rest, path)
                    || path
                        .iter()
                        .enumerate()
                        .any(|(i, c)| *c == b'/' && walk(rest, &path[i + 1..]))
            }
            [b'*', b'*', rest @ ..] => (0..=path.len()).any(|i| walk(rest, &path[i..])),
            [b'*', rest @ ..] => (0..=path.len())
                .take_while(|i| *i == 0 || path[i - 1] != b'/')
                .any(|i| walk(rest, &path[i..])),
            [b'?', rest @ ..] => path.first().is_some_and(|c| *c != b'/') && walk(rest, &path[1..]),
            [c, rest @ ..] => path.first() == Some(c) && walk(rest, &path[1..]),
        }
    }
    walk(glob.as_bytes(), path.as_bytes())
}

fn is_identifier(value: &str, extra: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
}

/// `string(MAKE_C_IDENTIFIER)`: every non-alphanumeric byte becomes `_`, a leading digit gets `_`.
pub fn c_identifier(name: &str) -> String {
    let mut out: String = name
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() {
                b as char
            } else {
                '_'
            }
        })
        .collect();
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Path,
    Glob,
    Define,
    Arg,
    Text,
}

/// Optional string array; `null` or absent is empty.
fn strings(value: Option<&Value>, what: &str, kind: Kind) -> Outcome<Vec<String>> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    let items = value
        .as_array()
        .ok_or_else(|| bad(format!("nodu.json：{what} 必须是字符串数组。")))?;
    if items.len() > MAX_LIST {
        return Err(bad(format!("nodu.json：{what} 最多 {MAX_LIST} 项。")));
    }
    let mut out = Vec::new();
    for item in items {
        let text = item
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 4096 && !s.contains([';', '\0']))
            .ok_or_else(|| {
                bad(format!(
                    "nodu.json：{what} 的每一项必须是不含分号的非空字符串。"
                ))
            })?;
        match kind {
            Kind::Path => check_path(text, what)?,
            Kind::Glob => check_glob(text, what)?,
            Kind::Define => {
                let (name, value) = text
                    .split_once('=')
                    .map_or((text, None), |(n, v)| (n, Some(v)));
                let name_ok = is_identifier(name, "_", 128)
                    && !name.starts_with(|c: char| c.is_ascii_digit());
                // Keil separates <Define> entries with commas, so a value cannot contain one.
                if !name_ok
                    || value
                        .is_some_and(|v| v.contains([' ', '\t', '"', '\\', '$', ',', '\n', '\r']))
                {
                    return Err(bad(format!(
                        "nodu.json：{what} 的 “{text}” 应写成 NAME 或 NAME=value（值中不能有空格、引号、反斜杠、$ 或逗号）。"
                    )));
                }
            }
            Kind::Arg => {
                if text.contains(['\n', '\r', '[', ']']) || text.contains("$<") {
                    return Err(bad(format!(
                        "nodu.json：{what} 的参数不能包含 [、]、$< 或换行。"
                    )));
                }
            }
            Kind::Text => {
                if text.len() > 256 || text.chars().any(char::is_control) {
                    return Err(bad(format!("nodu.json：{what} 的 “{text}” 无效。")));
                }
            }
        }
        out.push(text.to_string());
    }
    Ok(out)
}

fn object<'a>(
    value: Option<&'a Value>,
    what: &str,
) -> Outcome<Option<&'a serde_json::Map<String, Value>>> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(map)) => Ok(Some(map)),
        Some(_) => Err(bad(format!("nodu.json：{what} 必须是对象。"))),
    }
}

fn array<'a>(value: Option<&'a Value>, what: &str, max: usize) -> Outcome<&'a [Value]> {
    match value {
        None | Some(Value::Null) => Ok(&[]),
        Some(Value::Array(items)) if items.len() <= max => Ok(items),
        Some(Value::Array(_)) => Err(bad(format!("nodu.json：{what} 最多 {max} 项。"))),
        Some(_) => Err(bad(format!("nodu.json：{what} 必须是数组。"))),
    }
}

fn choice(value: Option<&Value>, what: &str, allowed: &[&str]) -> Outcome<()> {
    match value {
        None | Some(Value::Null) => Ok(()),
        Some(Value::String(s)) if allowed.contains(&s.as_str()) => Ok(()),
        Some(_) => Err(bad(format!(
            "nodu.json：{what} 只能是 {}。",
            allowed
                .iter()
                .map(|a| format!("\"{a}\""))
                .collect::<Vec<_>>()
                .join("、")
        ))),
    }
}

fn integer(
    value: Option<&Value>,
    what: &str,
    range: std::ops::RangeInclusive<u64>,
) -> Outcome<Option<u64>> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .filter(|n| range.contains(n))
            .map(Some)
            .ok_or_else(|| {
                bad(format!(
                    "nodu.json：{what} 必须是 {}–{} 的整数。",
                    range.start(),
                    range.end()
                ))
            }),
    }
}

/// Validates the optional `build.libraries` manifest object (`scan` and `items`).
///
/// # Errors
///
/// Returns `badManifest` if `value` is not an object (when present), if `scan` exceeds 16
/// directories, or if any library item has invalid `path`, `sources`, `exclude`, `includeDirs`,
/// `defines`, `warnings`, or `optimize` fields.
pub fn validate_libraries(value: Option<&Value>) -> Outcome<()> {
    let Some(libraries) = object(value, "build.libraries")? else {
        return Ok(());
    };
    let scan = strings(libraries.get("scan"), "build.libraries.scan", Kind::Path)?;
    if scan.len() > 16 {
        return Err(bad("nodu.json：build.libraries.scan 最多 16 个目录。"));
    }
    for (index, item) in array(libraries.get("items"), "build.libraries.items", MAX_LIST)?
        .iter()
        .enumerate()
    {
        let what = format!("build.libraries.items[{index}]");
        let item = item
            .as_object()
            .ok_or_else(|| bad(format!("nodu.json：{what} 必须是对象。")))?;
        let path = item
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| bad(format!("nodu.json：{what} 缺少 path。")))?;
        check_path(path, &format!("{what}.path"))?;
        strings(item.get("sources"), &format!("{what}.sources"), Kind::Glob)?;
        strings(item.get("exclude"), &format!("{what}.exclude"), Kind::Glob)?;
        strings(
            item.get("includeDirs"),
            &format!("{what}.includeDirs"),
            Kind::Path,
        )?;
        strings(
            item.get("defines"),
            &format!("{what}.defines"),
            Kind::Define,
        )?;
        choice(
            item.get("warnings"),
            &format!("{what}.warnings"),
            &["off", "on"],
        )?;
        choice(
            item.get("optimize"),
            &format!("{what}.optimize"),
            &["default", "s", "2", "g"],
        )?;
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct Hook {
    pub name: String,
    pub run: Vec<String>,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub timeout: Duration,
}

/// Parses and validates the optional `build.hooks` manifest object.
///
/// # Errors
///
/// Returns `badManifest` if `value` is malformed, exceeds 16 `preBuild` hooks, contains
/// invalid or duplicate hook names, has an empty or invalid `run` command array, or specifies
/// an out-of-range `timeoutSec` or invalid `inputs`/`outputs` globs.
pub fn parse_hooks(value: Option<&Value>) -> Outcome<Vec<Hook>> {
    let Some(hooks) = object(value, "build.hooks")? else {
        return Ok(Vec::new());
    };
    let mut out: Vec<Hook> = Vec::new();
    for (index, hook) in array(hooks.get("preBuild"), "build.hooks.preBuild", 16)?
        .iter()
        .enumerate()
    {
        let what = format!("build.hooks.preBuild[{index}]");
        let hook = hook
            .as_object()
            .ok_or_else(|| bad(format!("nodu.json：{what} 必须是对象。")))?;
        let name = hook
            .get("name")
            .and_then(Value::as_str)
            .filter(|n| is_identifier(n, "_.-", 64))
            .ok_or_else(|| {
                bad(format!(
                    "nodu.json：{what}.name 只能包含字母、数字、_ - .，最多 64 个字符。"
                ))
            })?;
        if out.iter().any(|h| h.name == name) {
            return Err(bad(format!("nodu.json：钩子名称 {name} 重复。")));
        }
        let run = strings(hook.get("run"), &format!("{what}.run"), Kind::Arg)?;
        let Some(program) = run.first() else {
            return Err(bad(format!(
                "nodu.json：{what}.run 必须是非空的参数数组（第一项是程序）。"
            )));
        };
        if program.contains('\\') {
            return Err(bad(format!(
                "nodu.json：{what}.run[0] 不能使用反斜线 “\\”，请改用正斜线 “/”（例如 tools/gen.py）。"
            )));
        }
        if program.contains('/') && !Path::new(program).is_absolute() {
            check_path(program, &format!("{what}.run[0]"))?;
        }
        let timeout = integer(
            hook.get("timeoutSec"),
            &format!("{what}.timeoutSec"),
            1..=600,
        )?
        .unwrap_or(60);
        out.push(Hook {
            name: name.to_string(),
            inputs: strings(hook.get("inputs"), &format!("{what}.inputs"), Kind::Glob)?,
            outputs: strings(hook.get("outputs"), &format!("{what}.outputs"), Kind::Glob)?,
            run,
            timeout: Duration::from_secs(timeout),
        });
    }
    Ok(out)
}

/// Extracts and validates `build.hooks.preBuild` entries from `manifest`.
///
/// # Errors
///
/// Returns `badManifest` if `/build/hooks` in `manifest` fails `parse_hooks` validation.
pub fn hooks(manifest: &Value) -> Outcome<Vec<Hook>> {
    parse_hooks(manifest.pointer("/build/hooks"))
}

/// Validates the optional `debug` manifest object (`watch` expressions and `framebuffers`).
///
/// # Errors
///
/// Returns `badManifest` if `debug` is not an object (when present) or if `debug.watch` or
/// `debug.framebuffers` entries are invalid.
pub fn validate_debug(debug: Option<&Value>) -> Outcome<()> {
    let Some(debug) = object(debug, "debug")? else {
        return Ok(());
    };
    strings(debug.get("watch"), "debug.watch", Kind::Text)?;
    validate_framebuffers(debug.get("framebuffers"))
}

/// Display formats supported by `nodu_probe::Format` (contracts §1 `debug.framebuffers[].format`).
pub const FRAMEBUFFER_FORMATS: [nodu_probe::Format; 5] = [
    nodu_probe::Format::Ssd1306,
    nodu_probe::Format::Ssd1306Col,
    nodu_probe::Format::MonoHmsb,
    nodu_probe::Format::Rgb565,
    nodu_probe::Format::Rgb565Be,
];

/// Validates the optional `debug.framebuffers` manifest array.
///
/// # Errors
///
/// Returns `badManifest` if `value` exceeds 8 entries, contains duplicate or invalid
/// framebuffer names, or has missing or out-of-range `symbol`, `width`, `height`, or `format`
/// fields.
pub fn validate_framebuffers(value: Option<&Value>) -> Outcome<()> {
    let mut names = Vec::new();
    for (index, item) in array(value, "debug.framebuffers", 8)?.iter().enumerate() {
        let what = format!("debug.framebuffers[{index}]");
        let item = item
            .as_object()
            .ok_or_else(|| bad(format!("nodu.json：{what} 必须是对象。")))?;
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .filter(|n| is_identifier(n, "_-", 64))
            .ok_or_else(|| bad(format!("nodu.json：{what}.name 只能包含字母、数字、_ -。")))?;
        if names.contains(&name) {
            return Err(bad(format!("nodu.json：显存名称 {name} 重复。")));
        }
        names.push(name);
        let symbol = item.get("symbol").cloned().map(|s| Value::Array(vec![s]));
        if strings(symbol.as_ref(), &format!("{what}.symbol"), Kind::Text)?.is_empty() {
            return Err(bad(format!("nodu.json：{what} 缺少 symbol。")));
        }
        for key in ["width", "height"] {
            integer(item.get(key), &format!("{what}.{key}"), 1..=4096)?
                .ok_or_else(|| bad(format!("nodu.json：{what} 缺少 {key}。")))?;
        }
        let format_str = match item.get("format") {
            None | Some(Value::Null) => {
                return Err(bad(format!("nodu.json：{what} 缺少 format。")));
            }
            Some(Value::String(s)) => s.as_str(),
            Some(_) => return Err(bad(format!("nodu.json：{what}.format 必须是字符串。"))),
        };
        if format_str.parse::<nodu_probe::Format>().is_err() {
            let allowed: Vec<String> = FRAMEBUFFER_FORMATS
                .iter()
                .map(|f| format!("\"{}\"", f.as_str()))
                .collect();
            return Err(bad(format!(
                "nodu.json：{what}.format 只能是 {}。",
                allowed.join("、")
            )));
        }
    }
    Ok(())
}

/// Same rules as generation (`nodu-font`), so a saved manifest never fails later on its `fonts`.
///
/// # Errors
///
/// Returns `badManifest` or a font validation error if `value` exceeds 16 font entries or fails
/// `nodu-font` configuration rules.
pub fn validate_fonts(value: Option<&Value>) -> Outcome<()> {
    crate::fonts::validate(value)
}

/// Every v2 field present in the manifest, checked against the chip where needed.
///
/// # Errors
///
/// Returns `badManifest` (or a reserve/font validation error) if any `build`, `flash`, `debug`,
/// or `fonts` field in `manifest` is invalid for `chip`.
pub fn validate(manifest: &Value, chip: &Chip) -> Outcome<()> {
    if let Some(build) = object(manifest.get("build"), "build")? {
        strings(build.get("includeDirs"), "build.includeDirs", Kind::Path)?;
        validate_libraries(build.get("libraries"))?;
        parse_hooks(build.get("hooks"))?;
    }
    if let Some(flash) = object(manifest.get("flash"), "flash")? {
        let kib = integer(
            flash.get("reserveTailKiB"),
            "flash.reserveTailKiB",
            0..=u64::from(u32::MAX),
        )?
        .unwrap_or(0);
        crate::reserve::check(chip, kib)?;
    }
    validate_debug(manifest.get("debug"))?;
    validate_fonts(manifest.get("fonts"))
}

/// Manifest fields that need `cmake/nodu.cmake` version 2.
pub fn v2_features(manifest: &Value) -> Vec<&'static str> {
    let non_empty = |pointer: &str| {
        manifest
            .pointer(pointer)
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
    };
    let mut out = Vec::new();
    if non_empty("/build/libraries/scan") || non_empty("/build/libraries/items") {
        out.push("build.libraries");
    }
    if non_empty("/build/includeDirs") {
        out.push("build.includeDirs");
    }
    if non_empty("/build/hooks/preBuild") {
        out.push("build.hooks");
    }
    if manifest
        .pointer("/flash/reserveTailKiB")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        > 0
    {
        out.push("flash.reserveTailKiB");
    }
    if manifest.pointer("/build/preset").and_then(Value::as_str) == Some("size-debug") {
        out.push("size-debug");
    }
    out
}

/// A library as `cmake/nodu.cmake` resolves it: target `nodu_lib_<key>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Library {
    pub key: String,
    pub name: String,
    pub path: String,
    pub declared: bool,
}

/// Scanned convention directories first (sorted), then `items` overriding or appending.
///
/// # Errors
///
/// Returns `badManifest` if `build.libraries` is invalid, if scanned or declared paths fail
/// `check_path`, if two distinct directories collide on the same C target identifier, or if an
/// explicit `items` directory does not exist under `root`.
pub fn libraries(root: &Path, manifest: &Value) -> Outcome<Vec<Library>> {
    let libraries = manifest.pointer("/build/libraries");
    validate_libraries(libraries)?;
    let mut out: Vec<Library> = Vec::new();
    let mut declare = |path: String, declared: bool| -> Outcome<()> {
        let name = path.rsplit('/').next().unwrap_or_default().to_string();
        let key = c_identifier(&name);
        match out.iter_mut().find(|l| l.key == key) {
            Some(existing) if existing.path != path => Err(bad(format!(
                "nodu.json：库 {} 与 {path} 的名称相同（{key}），请重命名其中一个目录。",
                existing.path
            ))),
            Some(existing) => {
                existing.declared |= declared;
                Ok(())
            }
            None => {
                out.push(Library {
                    key,
                    name,
                    path,
                    declared,
                });
                Ok(())
            }
        }
    };
    for dir in strings(
        libraries.and_then(|l| l.get("scan")),
        "build.libraries.scan",
        Kind::Path,
    )? {
        let mut children: Vec<String> = fs::read_dir(root.join(&dir))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with('.'))
            .collect();
        children.sort();
        for child in children {
            let path = format!("{dir}/{child}");
            check_path(&path, "build.libraries.scan")?;
            declare(path, false)?;
        }
    }
    for item in array(
        libraries.and_then(|l| l.get("items")),
        "build.libraries.items",
        MAX_LIST,
    )? {
        let path = item["path"].as_str().unwrap_or_default().to_string();
        if !root.join(&path).is_dir() {
            return Err(bad(format!("nodu.json：库目录 {path} 不存在。")));
        }
        declare(path, true)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn chip(id: &str) -> Chip {
        crate::catalog::Catalog::new(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scope-extension/resources/stm32"),
        )
        .chip(id)
        .unwrap()
    }

    #[test]
    fn paths_reject_escape_drive_genex_and_separators() {
        for good in [
            "ThirdParty",
            "Lib/MQTT Packet",
            "App/gen.c",
            "a/.b/c",
            "中文/库",
        ] {
            assert!(check_path(good, "x").is_ok(), "{good}");
        }
        for bad in [
            "",
            "..",
            "../x",
            "a/../b",
            "a/..",
            "[a/../../outside]",
            "x[/../../y",
            "a/[b]/c",
            "/abs",
            "C:/x",
            "c:x",
            "a\\b",
            "a;b",
            "a\nb",
            "$<CONFIG>",
            "a\0b",
        ] {
            assert_eq!(
                check_path(bad, "x").unwrap_err().code,
                "badManifest",
                "{bad:?}"
            );
        }
        assert!(check_glob("src/**/*.c", "x").is_ok());
        assert!(check_glob("src/(x).c", "x").is_err());
        assert!(check_glob("src/a b.c", "x").is_err());
    }

    #[test]
    fn globs_follow_cmake_semantics() {
        for (glob, path, expected) in [
            ("**/*.c", "a.c", true),
            ("**/*.c", "x/y/a.c", true),
            ("**/*.c", "a.h", false),
            ("src/*.c", "src/a.c", true),
            ("src/*.c", "src/x/a.c", false),
            ("samples/**", "samples/a/b.c", true),
            ("samples/**", "other/a.c", false),
            ("a?.c", "ab.c", true),
            ("a?.c", "a/.c", false),
            ("*.c", "dir/a.c", false),
        ] {
            assert_eq!(glob_matches(glob, path), expected, "{glob} {path}");
        }
    }

    #[test]
    fn c_identifiers_match_cmake() {
        assert_eq!(c_identifier("MQTTPacket"), "MQTTPacket");
        assert_eq!(c_identifier("lwip-2.1"), "lwip_2_1");
        assert_eq!(c_identifier("8051lib"), "_8051lib");
        assert_eq!(c_identifier("库"), "___");
    }

    #[test]
    fn manifest_fields_are_validated() {
        let f103 = chip("STM32F103C8Tx");
        let good = json!({"build": {"includeDirs": ["Config"], "libraries": {"scan": ["ThirdParty"], "items": [
            {"path": "ThirdParty/MQTTPacket", "sources": ["src/*.c"], "exclude": ["samples/**"], "includeDirs": ["src"],
             "defines": ["MQTT_CLIENT", "LEVEL=2"], "warnings": "off", "optimize": "s"}]},
            "hooks": {"preBuild": [{"name": "font", "run": ["python3", "tools/gen.py"], "inputs": ["App/*.c"], "outputs": ["App/font.c"], "timeoutSec": 60}]}},
            "flash": {"method": "stlink", "reserveTailKiB": 1},
            "debug": {"watch": ["g_cs", "g_scale.raw"], "framebuffers": [{"name": "oled", "symbol": "g_fb", "width": 128, "height": 64, "format": "ssd1306"}]},
            "fonts": [{"name": "font12", "font": "builtin:12", "scan": ["App/*.c"], "extra": "℃", "output": "App/oled_font12.c", "symbol": "g_font12"}]});
        validate(&good, &f103).unwrap();
        assert_eq!(
            v2_features(&good),
            [
                "build.libraries",
                "build.includeDirs",
                "build.hooks",
                "flash.reserveTailKiB"
            ]
        );
        let cases = [
            json!({"build": {"includeDirs": ["../x"]}}),
            json!({"build": {"libraries": {"items": [{"sources": ["*.c"]}]}}}),
            json!({"build": {"libraries": {"items": [{"path": "L", "warnings": "loud"}]}}}),
            json!({"build": {"libraries": {"items": [{"path": "L", "optimize": "3"}]}}}),
            json!({"build": {"libraries": {"items": [{"path": "L", "defines": ["1BAD"]}]}}}),
            json!({"build": {"libraries": {"items": [{"path": "L", "defines": ["A=\"x\""]}]}}}),
            json!({"build": {"libraries": {"items": [{"path": "L", "defines": ["PINS=1,2"]}]}}}),
            json!({"build": {"libraries": "ThirdParty"}}),
            json!({"build": {"hooks": {"preBuild": [{"name": "a", "run": []}]}}}),
            json!({"build": {"hooks": {"preBuild": [{"name": "a b", "run": ["x"]}]}}}),
            json!({"build": {"hooks": {"preBuild": [{"name": "a", "run": ["../x.sh"]}]}}}),
            json!({"build": {"hooks": {"preBuild": [{"name": "a", "run": ["tools\\gen.bat"]}]}}}),
            json!({"build": {"hooks": {"preBuild": [{"name": "a", "run": ["x", ""]}]}}}),
            json!({"build": {"hooks": {"preBuild": [{"name": "a", "run": ["x", "[a"]}]}}}),
            json!({"build": {"hooks": {"preBuild": [{"name": "a", "run": ["x", "b]"]}]}}}),
            json!({"build": {"hooks": {"preBuild": [{"name": "a", "run": ["x", "a;b"]}]}}}),
            json!({"build": {"hooks": {"preBuild": [{"name": "a", "run": ["x"], "timeoutSec": 601}]}}}),
            json!({"build": {"hooks": {"preBuild": [{"name": "a", "run": ["x"]}, {"name": "a", "run": ["y"]}]}}}),
            json!({"flash": {"reserveTailKiB": 1.5}}),
            json!({"flash": {"reserveTailKiB": 64}}),
            json!({"debug": {"framebuffers": [{"name": "oled", "symbol": "g_fb", "width": 128, "height": 64, "format": "bmp"}]}}),
            json!({"fonts": [{"name": "f", "font": "builtin:12", "output": "/abs.c", "symbol": "g"}]}),
            json!({"fonts": [{"name": "f", "font": "builtin:12", "output": "a.c", "symbol": "1g"}]}),
        ];
        for case in cases {
            assert_eq!(
                validate(&case, &f103).unwrap_err().code,
                "badManifest",
                "{case}"
            );
        }
        assert!(
            v2_features(&json!({"build": {"libraries": {"scan": []}, "preset": "debug"}}))
                .is_empty()
        );
        assert_eq!(
            v2_features(&json!({"build": {"preset": "size-debug"}})),
            ["size-debug"]
        );
        let hook = &hooks(&good).unwrap()[0];
        assert_eq!(
            (
                hook.name.as_str(),
                hook.timeout.as_secs(),
                hook.outputs.len()
            ),
            ("font", 60, 1)
        );
    }

    #[test]
    fn framebuffer_formats_match_nodu_probe_bidirectionally() {
        use nodu_probe::Format;
        for format in FRAMEBUFFER_FORMATS {
            // Exhaustive match keeps `FRAMEBUFFER_FORMATS` aligned whenever `nodu_probe::Format` changes.
            let expected = match format {
                Format::Ssd1306 => "ssd1306",
                Format::Ssd1306Col => "ssd1306-col",
                Format::MonoHmsb => "mono-hmsb",
                Format::Rgb565 => "rgb565",
                Format::Rgb565Be => "rgb565-be",
            };
            assert_eq!(format.as_str(), expected);
            assert_eq!(expected.parse::<Format>().unwrap(), format);
            let spec = json!([{"name": "oled", "symbol": "g_fb", "width": 128, "height": 64, "format": expected}]);
            validate_framebuffers(Some(&spec)).unwrap();
        }
        for rejected in ["", "bmp", "ssd1306_col", "rgba8888", "SSD1306"] {
            assert!(rejected.parse::<Format>().is_err());
            let spec = json!([{"name": "oled", "symbol": "g_fb", "width": 128, "height": 64, "format": rejected}]);
            assert_eq!(
                validate_framebuffers(Some(&spec)).unwrap_err().code,
                "badManifest"
            );
        }
    }

    #[test]
    fn libraries_scan_then_override_and_reject_duplicate_names() {
        let temp = tempfile::tempdir().unwrap();
        for dir in [
            "ThirdParty/MQTTPacket",
            "ThirdParty/.hidden",
            "ThirdParty/lwip-2.1",
            "Lib/hdr",
            "Vendor/extra",
        ] {
            fs::create_dir_all(temp.path().join(dir)).unwrap();
        }
        fs::write(temp.path().join("ThirdParty/readme.txt"), "not a library").unwrap();
        let manifest = json!({"build": {"libraries": {"scan": ["ThirdParty", "Lib", "Missing"],
            "items": [{"path": "ThirdParty/MQTTPacket", "warnings": "on"}, {"path": "Vendor/extra"}]}}});
        let libs = libraries(temp.path(), &manifest).unwrap();
        let summary: Vec<(&str, &str, bool)> = libs
            .iter()
            .map(|l| (l.key.as_str(), l.path.as_str(), l.declared))
            .collect();
        assert_eq!(
            summary,
            [
                ("MQTTPacket", "ThirdParty/MQTTPacket", true),
                ("lwip_2_1", "ThirdParty/lwip-2.1", false),
                ("hdr", "Lib/hdr", false),
                ("extra", "Vendor/extra", true)
            ]
        );
        assert!(libraries(temp.path(), &json!({})).unwrap().is_empty());
        fs::create_dir_all(temp.path().join("Lib/MQTTPacket")).unwrap();
        assert_eq!(
            libraries(temp.path(), &manifest).unwrap_err().code,
            "badManifest"
        );
        let missing = json!({"build": {"libraries": {"items": [{"path": "Nope"}]}}});
        assert_eq!(
            libraries(temp.path(), &missing).unwrap_err().code,
            "badManifest"
        );
    }
}
