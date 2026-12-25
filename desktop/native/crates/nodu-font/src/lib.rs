// SPDX-License-Identifier: MIT
//! Nodu bitmap font generator: scans C sources for the non-ASCII characters used in string and
//! character literals and writes a C glyph table for them from a BDF, Unifont HEX or builtin font.
//!
//! The sidecar calls [`generate_fonts`] with the project root, the bundled font directory and the
//! `fonts` entries of `nodu.json`; each result matches contracts §3.3 `generateFonts`.

pub mod bdf;
pub mod config;
pub mod emit;
pub mod error;
pub mod font;
pub mod hex;
pub mod pack;
pub mod paths;
pub mod scan;

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use config::{FontConfig, FontSource, parse_manifest, parse_value, validate_all};
pub use emit::Layout;
pub use error::{FontError, Warning};
pub use font::{Cell, Font, Glyph};

const MAX_SOURCE_BYTES: u64 = 8 << 20;
const MAX_FONT_BYTES: u64 = 64 << 20;
const MARKER: &str = "由 Nodu 生成";
const LISTED_LOCATIONS: usize = 10;
/// Name of the catalog file inside the bundled font directory.
pub const CATALOG: &str = "fonts.json";

/// One `generateFonts` result item (contracts §3.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FontResult {
    pub name: String,
    /// Glyphs in the table, placeholders for missing characters included.
    pub glyphs: usize,
    /// Size of the generated constant arrays (index and bitmaps) in firmware.
    pub bytes: usize,
    /// Project-relative path of the generated `.c` file.
    pub output: String,
    /// `false` when both files already had exactly this content and were left untouched.
    pub changed: bool,
}

/// A result plus the warnings for that font (missing glyphs, skipped sources, clipping).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FontOutcome {
    #[serde(flatten)]
    pub result: FontResult,
    pub warnings: Vec<Warning>,
}

/// Where a collected character came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Origin {
    Source { file: String, line: u32 },
    Extra,
    Ascii,
}

/// Characters collected for one font, sorted by code point.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Collected {
    pub chars: BTreeMap<char, Origin>,
    pub files: Vec<String>,
    pub warnings: Vec<Warning>,
}

#[derive(Debug, Deserialize)]
struct Catalog {
    fonts: Vec<CatalogEntry>,
}

/// One bundled font as listed in `fonts.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    pub id: String,
    pub file: String,
    pub sha256: String,
    #[serde(default)]
    pub glyphs: u32,
    #[serde(default)]
    pub pixel_size: u8,
}

/// A loaded font with the text used to describe it in generated files.
#[derive(Debug)]
pub struct LoadedFont {
    pub font: Font,
    pub label: String,
    pub sha256: String,
}

fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(digest.len() * 2);
    for &b in &digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Lists the fonts in a bundled font directory.
///
/// # Errors
///
/// Returns [`FontError`] if [`CATALOG`] under `fonts_dir` cannot be read or contains
/// invalid JSON.
pub fn builtin_fonts(fonts_dir: &Path) -> Result<Vec<CatalogEntry>, FontError> {
    let path = fonts_dir.join(CATALOG);
    let text = fs::read_to_string(&path).map_err(|e| {
        FontError::new(
            "fontNotFound",
            format!("找不到内置字体目录 {}：{e}", path.display()),
        )
    })?;
    let catalog: Catalog = serde_json::from_str(&text)
        .map_err(|e| FontError::new("fontCorrupt", format!("内置字体目录 {CATALOG} 无效：{e}")))?;
    Ok(catalog.fonts)
}

/// Loads a builtin font by id (`builtin:12`), verifying the file digest recorded in `fonts.json`.
///
/// # Errors
///
/// Returns [`FontError`] if the catalog cannot be read, `id` is unknown, the cataloged
/// filename or SHA-256 digest is invalid, or the `.nfnt` container fails [`pack::decode`].
pub fn load_builtin(fonts_dir: &Path, id: &str) -> Result<LoadedFont, FontError> {
    let entries = builtin_fonts(fonts_dir)?;
    let Some(entry) = entries.iter().find(|e| e.id == id) else {
        let known: Vec<&str> = entries.iter().map(|e| e.id.as_str()).collect();
        return Err(FontError::new(
            "fontNotFound",
            format!("没有内置字体 {id}，可选：{}。", known.join("、")),
        ));
    };
    if entry.file.is_empty() || entry.file.contains(['/', '\\']) || entry.file.starts_with('.') {
        return Err(FontError::new(
            "fontCorrupt",
            format!("内置字体 {id} 的文件名无效。"),
        ));
    }
    let data = fs::read(fonts_dir.join(&entry.file))
        .map_err(|e| FontError::new("fontNotFound", format!("无法读取内置字体 {id}：{e}")))?;
    let sha256 = sha256_hex(&data);
    if sha256 != entry.sha256 {
        return Err(FontError::new(
            "fontCorrupt",
            format!("内置字体 {id} 的摘要与 {CATALOG} 不一致，请重新安装 Nodu。"),
        ));
    }
    let font = pack::decode(&data)?;
    let label = labelled(id, &font);
    Ok(LoadedFont {
        font,
        label,
        sha256,
    })
}

fn labelled(name: &str, font: &Font) -> String {
    let detail = [font.family.as_str(), font.version.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if detail.is_empty() {
        name.to_owned()
    } else {
        format!("{name}（{detail}）")
    }
}

fn decode_text(data: &[u8]) -> String {
    match std::str::from_utf8(data) {
        Ok(text) => text.to_owned(),
        Err(_) => data.iter().map(|&b| char::from(b)).collect(),
    }
}

/// On-disk syntax of a project-relative font file loaded via [`load_file`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontFileFormat {
    Bdf,
    Hex,
}

/// Whether [`collect`] includes the printable ASCII range (`' '..='~'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsciiSet {
    Exclude,
    Printable,
}

/// Loads a project font file (`.bdf` / `.hex`), refusing links that leave the project.
///
/// # Errors
///
/// Returns [`FontError`] if `root` or `relative` cannot be resolved, the file escapes
/// `root`, exceeds 64 MiB, cannot be read, or fails format parsing.
pub fn load_file(
    root: &Path,
    relative: &str,
    format: FontFileFormat,
) -> Result<LoadedFont, FontError> {
    let real_root = fs::canonicalize(root).map_err(|e| FontError::io("无法打开工程目录", &e))?;
    let path = root.join(relative);
    let real = fs::canonicalize(&path)
        .map_err(|e| FontError::new("fontNotFound", format!("找不到字体文件 {relative}：{e}")))?;
    if !real.starts_with(&real_root) {
        return Err(FontError::manifest(format!(
            "字体文件 {relative} 指向工程目录之外。"
        )));
    }
    let meta = fs::metadata(&real)
        .map_err(|e| FontError::io(&format!("无法读取字体文件 {relative}"), &e))?;
    if !meta.is_file() || meta.len() > MAX_FONT_BYTES {
        return Err(FontError::invalid(format!(
            "字体文件 {relative} 不是普通文件或超过 64 MiB。"
        )));
    }
    let data =
        fs::read(&real).map_err(|e| FontError::io(&format!("无法读取字体文件 {relative}"), &e))?;
    let text = decode_text(&data);
    let font = match format {
        FontFileFormat::Hex => hex::parse(&text),
        FontFileFormat::Bdf => bdf::parse(&text),
    }
    .map_err(|e| FontError::new(e.code, format!("{relative}：{}", e.message)))?;
    let label = labelled(relative, &font);
    Ok(LoadedFont {
        font,
        label,
        sha256: sha256_hex(text.replace("\r\n", "\n").as_bytes()),
    })
}

/// Collects the characters for one font: literals in matching sources, `extra`, and optional ASCII.
/// `skip` lists project-relative files that are never scanned (the generated outputs).
///
/// # Errors
///
/// Returns [`FontError`] if glob expansion under `root` fails or a matched source file
/// cannot be read.
pub fn collect(
    root: &Path,
    scan: &[String],
    exclude: &[String],
    extra: &str,
    ascii: AsciiSet,
    skip: &[String],
) -> Result<Collected, FontError> {
    let mut out = Collected::default();
    if !scan.is_empty() {
        let (files, warnings) = paths::expand(root, scan, exclude)?;
        out.warnings = warnings;
        if files.is_empty() {
            out.warnings.push(Warning::new(
                "noSourceFiles",
                format!("scan {} 没有匹配到任何文件。", scan.join("、")),
            ));
        }
        for file in files
            .into_iter()
            .filter(|f| !skip.iter().any(|s| s.eq_ignore_ascii_case(f)))
        {
            let path = root.join(&file);
            if fs::metadata(&path).is_ok_and(|m| m.len() > MAX_SOURCE_BYTES) {
                out.warnings.push(
                    Warning::new("sourceSkipped", format!("{file} 超过 8 MiB，已跳过。"))
                        .in_file(file.clone()),
                );
                continue;
            }
            let data =
                fs::read(&path).map_err(|e| FontError::io(&format!("无法读取 {file}"), &e))?;
            let Ok(text) = std::str::from_utf8(&data) else {
                out.warnings.push(Warning::new("nonUtf8Source", format!("{file} 不是 UTF-8 编码（可能是 GBK），已跳过；请把它转换为 UTF-8 后重新构建。")).in_file(file.clone()));
                continue;
            };
            for found in scan::scan_source(text) {
                out.chars.entry(found.ch).or_insert_with(|| Origin::Source {
                    file: file.clone(),
                    line: found.line,
                });
            }
            out.files.push(file);
        }
    }
    for ch in extra.chars().filter(|c| !c.is_control()) {
        out.chars.entry(ch).or_insert(Origin::Extra);
    }
    if ascii == AsciiSet::Printable {
        for ch in ' '..='~' {
            out.chars.entry(ch).or_insert(Origin::Ascii);
        }
    }
    Ok(out)
}

fn location(origin: &Origin) -> String {
    match origin {
        Origin::Source { file, line } => format!("{file}:{line}"),
        Origin::Extra => "extra".to_owned(),
        Origin::Ascii => "ascii".to_owned(),
    }
}

fn listed(chars: &[(char, String)]) -> String {
    let mut text = chars
        .iter()
        .take(LISTED_LOCATIONS)
        .map(|(c, at)| format!("“{c}”（{at}）"))
        .collect::<Vec<_>>()
        .join("、");
    if chars.len() > LISTED_LOCATIONS {
        let _ = write!(text, " 等 {} 个", chars.len());
    }
    text
}

fn check_output(
    root: &Path,
    real_root: &Path,
    relative: &str,
    content: &str,
) -> Result<bool, FontError> {
    let path = root.join(relative);
    let parent = path.parent().unwrap_or(root);
    let mut existing = parent;
    while !existing.exists() {
        existing = existing.parent().unwrap_or(root);
    }
    let inside = |p: &Path| fs::canonicalize(p).is_ok_and(|real| real.starts_with(real_root));
    if !inside(existing) {
        return Err(FontError::manifest(format!(
            "输出文件 {relative} 位于工程目录之外。"
        )));
    }
    match fs::symlink_metadata(&path) {
        Err(_) => Ok(true),
        Ok(meta) if meta.file_type().is_symlink() => Err(FontError::manifest(format!(
            "输出文件 {relative} 是符号链接，Nodu 不会写入它。"
        ))),
        Ok(meta) if !meta.is_file() => Err(FontError::manifest(format!(
            "输出路径 {relative} 已被目录占用。"
        ))),
        Ok(_) => {
            let current =
                fs::read(&path).map_err(|e| FontError::io(&format!("无法读取 {relative}"), &e))?;
            if current == content.as_bytes() {
                return Ok(false);
            }
            let head = String::from_utf8_lossy(&current[..current.len().min(256)]).into_owned();
            if !head.contains(MARKER) {
                return Err(FontError::new(
                    "outputConflict",
                    format!(
                        "{relative} 已存在且不是 Nodu 生成的文件；为避免覆盖，请换一个 output 路径或先移走该文件。"
                    ),
                ));
            }
            Ok(true)
        }
    }
}

fn write_atomic(root: &Path, relative: &str, content: &str) -> Result<(), FontError> {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| FontError::io(&format!("无法创建 {relative} 的目录"), &e))?;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temp = path.with_file_name(format!(".{name}.nodu-tmp"));
    fs::write(&temp, content).map_err(|e| FontError::io(&format!("无法写入 {relative}"), &e))?;
    fs::rename(&temp, &path).map_err(|e| {
        let _ = fs::remove_file(&temp);
        FontError::io(&format!("无法写入 {relative}"), &e)
    })
}

fn load(
    root: &Path,
    fonts_dir: &Path,
    source: &FontSource,
    cache: &mut HashMap<String, Arc<LoadedFont>>,
) -> Result<Arc<LoadedFont>, FontError> {
    let key = match source {
        FontSource::Builtin(id) => id.clone(),
        FontSource::Bdf(p) | FontSource::Hex(p) => format!("file:{p}"),
    };
    if let Some(found) = cache.get(&key) {
        return Ok(Arc::clone(found));
    }
    let loaded = Arc::new(match source {
        FontSource::Builtin(id) => load_builtin(fonts_dir, id)?,
        FontSource::Bdf(p) => load_file(root, p, FontFileFormat::Bdf)?,
        FontSource::Hex(p) => load_file(root, p, FontFileFormat::Hex)?,
    });
    cache.insert(key, Arc::clone(&loaded));
    Ok(loaded)
}

fn run(
    root: &Path,
    fonts_dir: &Path,
    config: &FontConfig,
    cache: &mut HashMap<String, Arc<LoadedFont>>,
) -> Result<FontOutcome, FontError> {
    let real_root = fs::canonicalize(root).map_err(|e| FontError::io("无法打开工程目录", &e))?;
    let header_path = config.header_path();
    let outputs: Vec<String> = std::iter::once(config.output.clone())
        .chain(header_path.clone())
        .collect();
    let loaded = load(root, fonts_dir, &config.source()?, cache)?;
    let font = &loaded.font;
    let ascii = if config.ascii {
        AsciiSet::Printable
    } else {
        AsciiSet::Exclude
    };
    let collected = collect(
        root,
        &config.scan,
        &config.exclude,
        &config.extra,
        ascii,
        &outputs,
    )?;
    let mut warnings = collected.warnings;
    let (mut missing, mut clipped) = (Vec::new(), Vec::new());
    let cells: Vec<Cell> = collected
        .chars
        .iter()
        .map(|(&ch, origin)| {
            if let Some(glyph) = font.get(ch as u32) {
                let cell = font.cell(glyph);
                if cell.clipped {
                    clipped.push(ch);
                }
                cell
            } else {
                missing.push((ch, location(origin)));
                font.placeholder(ch as u32)
            }
        })
        .collect();
    if !missing.is_empty() {
        warnings.push(
            Warning::new(
                "missingGlyphs",
                format!(
                    "字体 {} 缺少 {} 个字符：{}；生成结果中已用占位字形代替。",
                    config.font,
                    missing.len(),
                    listed(&missing)
                ),
            )
            .with_chars(missing.iter().map(|m| m.0)),
        );
    }
    if !clipped.is_empty() {
        warnings.push(
            Warning::new(
                "glyphClipped",
                format!(
                    "{} 个字形超出 {} 像素高的字符单元，超出部分已裁掉。",
                    clipped.len(),
                    font.height()
                ),
            )
            .with_chars(clipped),
        );
    }
    let chars: String = collected.chars.keys().collect();
    let mut summary = format!(
        "nodu-font 1\nfont {}\nfont-sha256 {}\nname {}\nsymbol {}\nlayout {}\nascii {}\nheader {}\n",
        config.font,
        loaded.sha256,
        config.name,
        config.symbol,
        config.layout.name(),
        config.ascii,
        config.header
    );
    let _ = write!(
        summary,
        "scan {}\nexclude {}\nextra {}\nchars {chars}\n",
        serde_json::to_string(&config.scan).unwrap_or_default(),
        serde_json::to_string(&config.exclude).unwrap_or_default(),
        serde_json::to_string(&config.extra).unwrap_or_default()
    );
    let digest = sha256_hex(summary.as_bytes());
    let emitted = emit::emit(&emit::Source {
        name: &config.name,
        symbol: &config.symbol,
        font_label: loaded.label.clone(),
        layout: config.layout,
        height: font.height(),
        ascent: font.ascent,
        cells: &cells,
        header_file: header_path
            .as_ref()
            .map(|p| p.rsplit('/').next().unwrap_or(p).to_owned()),
        scan: &config.scan,
        exclude: &config.exclude,
        extra: &config.extra,
        ascii: config.ascii,
        digest: &digest,
        license: font.license.as_deref(),
        notices: &font.notices,
    });
    let mut writes = vec![(
        config.output.as_str(),
        emitted.c.as_str(),
        check_output(root, &real_root, &config.output, &emitted.c)?,
    )];
    if let (Some(path), Some(text)) = (header_path.as_deref(), emitted.h.as_deref()) {
        writes.push((path, text, check_output(root, &real_root, path, text)?));
    }
    let mut changed = false;
    for (path, text, needed) in writes {
        if needed {
            write_atomic(root, path, text)?;
            changed = true;
        }
    }
    Ok(FontOutcome {
        result: FontResult {
            name: config.name.clone(),
            glyphs: cells.len(),
            bytes: emitted.bytes,
            output: config.output.clone(),
            changed,
        },
        warnings,
    })
}

/// Generates every configured font in order; the first failure stops the run.
///
/// # Errors
///
/// Returns [`FontError`] if [`validate_all`] rejects `configs`, a configured font or
/// source file cannot be loaded, or writing an output file fails or conflicts with a
/// non-generated file.
pub fn generate_fonts(
    root: &Path,
    fonts_dir: &Path,
    configs: &[FontConfig],
) -> Result<Vec<FontOutcome>, FontError> {
    validate_all(configs)?;
    let mut cache = HashMap::new();
    configs
        .iter()
        .map(|config| run(root, fonts_dir, config, &mut cache))
        .collect()
}

/// Generates one font.
///
/// # Errors
///
/// Returns [`FontError`] if `config` fails [`FontConfig::validate`], the font or scanned
/// sources cannot be loaded, or writing the output files fails or conflicts with an
/// existing non-generated file.
pub fn generate(
    root: &Path,
    fonts_dir: &Path,
    config: &FontConfig,
) -> Result<FontOutcome, FontError> {
    config.validate()?;
    run(root, fonts_dir, config, &mut HashMap::new())
}

/// Reads `nodu.json` under `root` and generates its `fonts` entries.
///
/// # Errors
///
/// Returns [`FontError`] if `nodu.json` cannot be read or parsed, its `fonts` configuration
/// is invalid, or [`generate_fonts`] fails.
pub fn generate_project(root: &Path, fonts_dir: &Path) -> Result<Vec<FontOutcome>, FontError> {
    let path: PathBuf = root.join("nodu.json");
    let text = fs::read_to_string(&path).map_err(|e| FontError::io("无法读取 nodu.json", &e))?;
    let manifest: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| FontError::manifest(format!("nodu.json 不是有效的 JSON：{e}")))?;
    generate_fonts(root, fonts_dir, &parse_manifest(&manifest)?)
}
