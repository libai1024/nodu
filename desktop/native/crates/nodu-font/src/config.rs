// SPDX-License-Identifier: MIT
//! The `fonts` entries of `nodu.json` (contracts §1) and their validation.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::emit::Layout;
use crate::error::FontError;
use crate::paths::{WildcardPolicy, check_relative};

const C_KEYWORDS: &[&str] = &[
    "auto",
    "break",
    "case",
    "char",
    "const",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extern",
    "float",
    "for",
    "goto",
    "if",
    "inline",
    "int",
    "long",
    "register",
    "restrict",
    "return",
    "short",
    "signed",
    "sizeof",
    "static",
    "struct",
    "switch",
    "typedef",
    "union",
    "unsigned",
    "void",
    "volatile",
    "while",
    "bool",
    "true",
    "false",
    "nullptr",
    "alignas",
    "alignof",
    "constexpr",
    "static_assert",
    "thread_local",
    "typeof",
    "class",
    "new",
    "delete",
    "namespace",
    "template",
    "this",
    "operator",
];

/// One `fonts[]` item. Fields beyond contracts §1 are optional with the documented defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FontConfig {
    pub name: String,
    /// `builtin:12`, `builtin:16`, or a project-relative `.bdf` / `.hex` file.
    pub font: String,
    #[serde(default)]
    pub scan: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub extra: String,
    pub output: String,
    pub symbol: String,
    #[serde(default)]
    pub layout: Layout,
    #[serde(default)]
    pub ascii: bool,
    #[serde(default = "yes")]
    pub header: bool,
}

fn yes() -> bool {
    true
}

/// Where the glyphs come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FontSource {
    Builtin(String),
    Bdf(String),
    Hex(String),
}

impl FontConfig {
    /// Resolves `self.font` into a [`FontSource`].
    ///
    /// # Errors
    ///
    /// Returns [`FontError`] if a `builtin:` identifier is malformed, the relative path is
    /// invalid, or the file extension is neither `.bdf` nor `.hex`.
    pub fn source(&self) -> Result<FontSource, FontError> {
        if let Some(id) = self.font.strip_prefix("builtin:") {
            if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                return Err(FontError::manifest(format!(
                    "fonts 项 {} 的内置字体名 “{}” 无效。",
                    self.name,
                    self.font.escape_debug()
                )));
            }
            return Ok(FontSource::Builtin(self.font.clone()));
        }
        check_relative(
            &format!("fonts 项 {} 的 font", self.name),
            &self.font,
            WildcardPolicy::Disallowed,
        )?;
        let extension = std::path::Path::new(&self.font)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default();
        if extension.eq_ignore_ascii_case("bdf") {
            Ok(FontSource::Bdf(self.font.clone()))
        } else if extension.eq_ignore_ascii_case("hex") {
            Ok(FontSource::Hex(self.font.clone()))
        } else {
            Err(FontError::manifest(format!(
                "fonts 项 {} 的 font 应为 builtin:12、builtin:16，或工程内的 .bdf / .hex 字体文件。",
                self.name
            )))
        }
    }

    /// Project-relative path of the companion header.
    pub fn header_path(&self) -> Option<String> {
        self.header
            .then(|| format!("{}.h", &self.output[..self.output.len() - 2]))
    }

    /// Validates all fields of this font configuration entry.
    ///
    /// # Errors
    ///
    /// Returns [`FontError`] if `name` or `symbol` is invalid, [`Self::source`] fails, any
    /// path violates relative-path rules, `output` does not end in `.c`, or `extra` exceeds
    /// 4096 characters.
    pub fn validate(&self) -> Result<(), FontError> {
        let name_ok = !self.name.is_empty()
            && self.name.len() <= 64
            && self
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
        if !name_ok {
            return Err(FontError::manifest(format!(
                "fonts 项的 name “{}” 无效：只能使用 1–64 个字母、数字、_、- 或 .。",
                self.name.escape_debug()
            )));
        }
        let label = |field: &str| format!("fonts 项 {} 的 {field}", self.name);
        let symbol_ok = self.symbol.len() <= 63
            && self
                .symbol
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
            && self
                .symbol
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && !C_KEYWORDS.contains(&self.symbol.as_str());
        if !symbol_ok {
            return Err(FontError::manifest(format!(
                "{} “{}” 不是有效的 C 标识符。",
                label("symbol"),
                self.symbol.escape_debug()
            )));
        }
        self.source()?;
        for pattern in &self.scan {
            check_relative(&label("scan"), pattern, WildcardPolicy::Allowed)?;
        }
        for pattern in &self.exclude {
            check_relative(&label("exclude"), pattern, WildcardPolicy::Allowed)?;
        }
        check_relative(&label("output"), &self.output, WildcardPolicy::Disallowed)?;
        let file = self.output.rsplit('/').next().unwrap_or_default();
        if file.strip_suffix(".c").is_none_or(str::is_empty) {
            return Err(FontError::manifest(format!(
                "{} 应为 .c 文件，例如 App/oled_font12.c。",
                label("output")
            )));
        }
        if self.extra.chars().count() > 4096 {
            return Err(FontError::manifest(format!(
                "{} 超过 4096 个字符。",
                label("extra")
            )));
        }
        Ok(())
    }
}

/// Validates every entry plus uniqueness of names, symbols and output files.
///
/// # Errors
///
/// Returns [`FontError`] if any entry fails [`FontConfig::validate`] or if duplicate
/// `name`, `symbol`, or case-insensitive output paths are present.
pub fn validate_all(configs: &[FontConfig]) -> Result<(), FontError> {
    let (mut names, mut symbols, mut outputs) = (HashSet::new(), HashSet::new(), HashSet::new());
    for config in configs {
        config.validate()?;
        if !names.insert(config.name.as_str()) {
            return Err(FontError::manifest(format!(
                "fonts 中有重复的 name：{}。",
                config.name
            )));
        }
        if !symbols.insert(config.symbol.as_str()) {
            return Err(FontError::manifest(format!(
                "fonts 中有重复的 symbol：{}。",
                config.symbol
            )));
        }
        for path in std::iter::once(config.output.clone()).chain(config.header_path()) {
            if !outputs.insert(path.to_lowercase()) {
                return Err(FontError::manifest(format!(
                    "fonts 中有重复的输出文件：{path}。"
                )));
            }
        }
    }
    Ok(())
}

/// Reads and validates the `fonts` array of a parsed `nodu.json`; absent or `null` means none.
///
/// # Errors
///
/// Returns [`FontError`] if the `fonts` field cannot be deserialized via [`parse_value`]
/// or fails [`validate_all`].
pub fn parse_manifest(manifest: &Value) -> Result<Vec<FontConfig>, FontError> {
    let configs = parse_value(manifest.get("fonts").unwrap_or(&Value::Null))?;
    validate_all(&configs)?;
    Ok(configs)
}

/// Deserializes a `fonts` value without cross-entry validation.
///
/// # Errors
///
/// Returns [`FontError`] if `fonts` is neither `null` nor an array, or if any element
/// cannot be deserialized as a [`FontConfig`].
pub fn parse_value(fonts: &Value) -> Result<Vec<FontConfig>, FontError> {
    match fonts {
        Value::Null => Ok(Vec::new()),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                FontConfig::deserialize(item).map_err(|e| {
                    FontError::manifest(format!("nodu.json 的 fonts[{i}] 无效：{e}。"))
                })
            })
            .collect(),
        _ => Err(FontError::manifest("nodu.json 的 fonts 应为数组。")),
    }
}
