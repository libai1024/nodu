// SPDX-License-Identifier: MIT
//! C source generation. Output is C90-compatible, uses `\n` line endings and carries no
//! timestamps or absolute paths, so identical input gives identical bytes on every platform.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::font::Cell;

/// Standard SIL OFL 1.1 terms, appended to files whose glyphs are OFL-licensed.
pub const OFL_TEXT: &str = include_str!("OFL-1.1.txt");

/// Bitmap scan order and bit order inside each byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Layout {
    /// Row-major, `(width + 7) / 8` bytes per row, most significant bit is the leftmost pixel.
    #[default]
    #[serde(rename = "rows-msb")]
    RowsMsb,
    /// Row-major, least significant bit is the leftmost pixel (XBM order).
    #[serde(rename = "rows-lsb")]
    RowsLsb,
    /// SSD1306 pages: 8-row bands top to bottom, one byte per column, least significant bit on top.
    #[serde(rename = "columns-lsb", alias = "ssd1306")]
    ColumnsLsb,
    /// Like `ColumnsLsb` with the most significant bit on top.
    #[serde(rename = "columns-msb")]
    ColumnsMsb,
}

impl Layout {
    pub fn name(self) -> &'static str {
        match self {
            Self::RowsMsb => "rows-msb",
            Self::RowsLsb => "rows-lsb",
            Self::ColumnsLsb => "columns-lsb",
            Self::ColumnsMsb => "columns-msb",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "rows-msb" => Self::RowsMsb,
            "rows-lsb" => Self::RowsLsb,
            "columns-lsb" | "ssd1306" => Self::ColumnsLsb,
            "columns-msb" => Self::ColumnsMsb,
            _ => return None,
        })
    }

    fn macro_name(self) -> &'static str {
        match self {
            Self::RowsMsb => "NODU_FONT_ROWS_MSB",
            Self::RowsLsb => "NODU_FONT_ROWS_LSB",
            Self::ColumnsLsb => "NODU_FONT_COLUMNS_LSB",
            Self::ColumnsMsb => "NODU_FONT_COLUMNS_MSB",
        }
    }

    fn describe(self) -> &'static str {
        match self {
            Self::RowsMsb => "行优先，每行 (width + 7) / 8 字节，字节最高位是最左侧像素",
            Self::RowsLsb => "行优先，每行 (width + 7) / 8 字节，字节最低位是最左侧像素",
            Self::ColumnsLsb => {
                "列优先按页（SSD1306），每 8 行一页、每页 width 字节，字节最低位是最上方像素"
            }
            Self::ColumnsMsb => "列优先按页，每 8 行一页、每页 width 字节，字节最高位是最上方像素",
        }
    }

    /// Bytes of one cell in this layout.
    pub fn encode(self, cell: &Cell) -> Vec<u8> {
        let (w, h) = (usize::from(cell.width), usize::from(cell.height));
        let mut out = Vec::new();
        match self {
            Self::RowsMsb | Self::RowsLsb => {
                for y in 0..h {
                    for byte in 0..w.div_ceil(8) {
                        let mut v = 0u8;
                        for k in 0..8 {
                            if cell.pixel(byte * 8 + k, y) {
                                v |= if self == Self::RowsMsb {
                                    0x80 >> k
                                } else {
                                    1 << k
                                };
                            }
                        }
                        out.push(v);
                    }
                }
            }
            Self::ColumnsLsb | Self::ColumnsMsb => {
                for page in 0..h.div_ceil(8) {
                    for x in 0..w {
                        let mut v = 0u8;
                        for k in 0..8 {
                            if cell.pixel(x, page * 8 + k) {
                                v |= if self == Self::ColumnsLsb {
                                    1 << k
                                } else {
                                    0x80 >> k
                                };
                            }
                        }
                        out.push(v);
                    }
                }
            }
        }
        out
    }
}

/// Everything the generated files describe.
#[derive(Debug)]
pub struct Source<'a> {
    pub name: &'a str,
    pub symbol: &'a str,
    pub font_label: String,
    pub layout: Layout,
    pub height: u8,
    pub ascent: u8,
    pub cells: &'a [Cell],
    pub header_file: Option<String>,
    pub scan: &'a [String],
    pub exclude: &'a [String],
    pub extra: &'a str,
    pub ascii: bool,
    pub digest: &'a str,
    pub license: Option<&'a str>,
    pub notices: &'a [String],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Emitted {
    pub c: String,
    pub h: Option<String>,
    /// Size of the generated constant arrays in firmware.
    pub bytes: usize,
}

fn comment_line(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let clean = clean.replace("*/", "* /").replace("/*", "/ *");
    let clean = clean.trim_end();
    if clean.is_empty() {
        " *\n".to_owned()
    } else {
        format!(" * {clean}\n")
    }
}

fn comment_json(value: &impl Serialize) -> String {
    serde_json::to_string(value)
        .unwrap_or_default()
        .replace('*', "\\u002a")
}

fn shown(code: u32) -> String {
    match char::from_u32(code) {
        Some(c)
            if !c.is_whitespace()
                && !c.is_control()
                && !matches!(c, '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}') =>
        {
            format!(" {c}")
        }
        _ => String::new(),
    }
}

fn types_block() -> String {
    "#ifndef NODU_FONT_TYPES_V1
#define NODU_FONT_TYPES_V1
/* 位图布局（nodu_glyph_t.layout） */
#define NODU_FONT_ROWS_MSB 0u    /* 行优先，每行 (width + 7) / 8 字节，字节最高位是最左侧像素 */
#define NODU_FONT_ROWS_LSB 1u    /* 行优先，每行 (width + 7) / 8 字节，字节最低位是最左侧像素 */
#define NODU_FONT_COLUMNS_LSB 2u /* 列优先按页（SSD1306），每页 8 行、width 字节，字节最低位在上 */
#define NODU_FONT_COLUMNS_MSB 3u /* 列优先按页，每页 8 行、width 字节，字节最高位在上 */

typedef struct nodu_glyph {
    const uint8_t *bitmap; /* 位图首字节 */
    uint8_t width;         /* 位图宽度（像素） */
    uint8_t height;        /* 位图高度（像素），等于字体高度 */
    uint8_t advance;       /* 绘制后光标右移的像素数 */
    uint8_t layout;        /* 位图布局，NODU_FONT_* */
} nodu_glyph_t;

typedef struct nodu_font {
    uint8_t height;   /* 字体高度（像素） */
    uint8_t ascent;   /* 基线以上的像素数 */
    uint8_t layout;   /* 位图布局，NODU_FONT_* */
    uint8_t reserved;
    uint32_t count;   /* 字形数量 */
    int (*find)(uint32_t code, nodu_glyph_t *glyph); /* 按 Unicode 码点查找，找到返回 1 */
} nodu_font_t;
#endif /* NODU_FONT_TYPES_V1 */
"
    .to_owned()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NumberBase {
    Decimal,
    Hex16,
}

fn array(out: &mut String, ty: &str, name: &str, values: &[u32], base: NumberBase) {
    let _ = writeln!(out, "static const {ty} {name}[{}] = {{", values.len());
    for chunk in values.chunks(12) {
        out.push_str("    ");
        for (idx, v) in chunk.iter().enumerate() {
            if idx > 0 {
                out.push_str(", ");
            }
            match base {
                NumberBase::Hex16 => {
                    let _ = write!(out, "0x{v:04X}u");
                }
                NumberBase::Decimal => {
                    let _ = write!(out, "{v}u");
                }
            }
        }
        out.push_str(",\n");
    }
    out.push_str("};\n\n");
}

/// Generates the `.c` text (and the `.h` text when `header_file` is set).
pub fn emit(src: &Source<'_>) -> Emitted {
    let count = src.cells.len();
    let placeholders = src.cells.iter().filter(|c| c.placeholder).count();
    let mut head = String::from("/*\n");
    head.push_str(&comment_line(
        "由 Nodu 生成，请勿手动修改。构建时按 nodu.json 的 fonts 配置自动更新。",
    ));
    head.push_str(" *\n");
    head.push_str(&comment_line(&format!(
        "名称：{}，符号：{}",
        src.name, src.symbol
    )));
    head.push_str(&comment_line(&format!("字体：{}", src.font_label)));
    head.push_str(&comment_line(&format!(
        "字形：{count} 个（占位 {placeholders} 个），高 {} 像素，基线以上 {} 像素",
        src.height, src.ascent
    )));
    head.push_str(&comment_line(&format!(
        "位图：{}，{}",
        src.layout.name(),
        src.layout.describe()
    )));
    head.push_str(&comment_line(&format!(
        "扫描：{}，排除：{}",
        comment_json(&src.scan),
        comment_json(&src.exclude)
    )));
    head.push_str(&comment_line(&format!(
        "附加字符：{}，包含 ASCII 可打印字符：{}",
        comment_json(&src.extra),
        if src.ascii { "是" } else { "否" }
    )));
    head.push_str(&comment_line(&format!("输入摘要：sha256:{}", src.digest)));

    let mut c = head.clone();
    c.push_str(" *\n");
    match src.license {
        Some(license) => {
            c.push_str(&comment_line(&format!(
                "本文件中的字形数据来自上述字体，按 {license} 授权，随附以下声明："
            )));
            c.push_str(" *\n");
            for notice in src.notices {
                for line in notice.lines() {
                    c.push_str(&comment_line(line));
                }
                c.push_str(" *\n");
            }
            if license == "OFL-1.1" {
                for line in OFL_TEXT.lines() {
                    c.push_str(&comment_line(line));
                }
            }
        }
        None if src.notices.is_empty() => c.push_str(&comment_line(
            "字体文件没有版权或许可声明；字形数据的使用条件以字体提供者的声明为准。",
        )),
        None => {
            c.push_str(&comment_line(
                "字体文件中的声明（字形数据的使用条件以字体提供者的声明为准）：",
            ));
            for notice in src.notices {
                for line in notice.lines() {
                    c.push_str(&comment_line(line));
                }
            }
        }
    }
    c.push_str(" */\n");

    let symbol = src.symbol;
    if let Some(file) = &src.header_file {
        let _ = writeln!(c, "#include \"{file}\"\n");
    } else {
        c.push_str("#include <stdint.h>\n\n");
        c.push_str(&types_block());
        c.push('\n');
        let _ = write!(
            c,
            "extern const nodu_font_t {symbol};\nint {symbol}_find(uint32_t code, nodu_glyph_t *glyph);\n\n"
        );
    }

    let mut bytes = 0usize;
    let layout = src.layout;
    if count == 0 {
        let _ = write!(
            c,
            "int {symbol}_find(uint32_t code, nodu_glyph_t *glyph)\n{{\n    (void)code;\n    (void)glyph;\n    return 0;\n}}\n\n"
        );
    } else {
        let bitmaps: Vec<Vec<u8>> = src.cells.iter().map(|cell| layout.encode(cell)).collect();
        let total: usize = bitmaps.iter().map(Vec::len).sum();
        let codes: Vec<u32> = src.cells.iter().map(|cell| cell.code).collect();
        let wide_codes = codes.iter().any(|&code| code > 0xFFFF);
        let wide_offsets = total > 0xFFFF;
        let mut offsets = Vec::with_capacity(count);
        let mut at = 0u32;
        for bitmap in &bitmaps {
            offsets.push(at);
            at += u32::try_from(bitmap.len()).expect("cell bitmap length fits in u32");
        }
        let widths: Vec<u32> = src.cells.iter().map(|cell| u32::from(cell.width)).collect();
        let advances: Vec<u32> = src
            .cells
            .iter()
            .map(|cell| u32::from(cell.advance))
            .collect();
        let separate_advance = advances != widths;
        let code_ty = if wide_codes { "uint32_t" } else { "uint16_t" };
        let offset_ty = if wide_offsets { "uint32_t" } else { "uint16_t" };
        array(
            &mut c,
            code_ty,
            &format!("{symbol}_codes"),
            &codes,
            NumberBase::Hex16,
        );
        array(
            &mut c,
            offset_ty,
            &format!("{symbol}_offsets"),
            &offsets,
            NumberBase::Decimal,
        );
        array(
            &mut c,
            "uint8_t",
            &format!("{symbol}_widths"),
            &widths,
            NumberBase::Decimal,
        );
        if separate_advance {
            array(
                &mut c,
                "uint8_t",
                &format!("{symbol}_advances"),
                &advances,
                NumberBase::Decimal,
            );
        }
        bytes = count
            * (if wide_codes { 4 } else { 2 }
                + if wide_offsets { 4 } else { 2 }
                + 1
                + usize::from(separate_advance))
            + total;
        let _ = writeln!(c, "static const uint8_t {symbol}_bitmaps[{total}] = {{");
        for (cell, bitmap) in src.cells.iter().zip(&bitmaps) {
            let mut data = String::with_capacity(bitmap.len() * 5);
            for &b in bitmap {
                let _ = write!(data, "0x{b:02X},");
            }
            let mark = if cell.placeholder {
                " 缺字占位"
            } else {
                ""
            };
            let _ = writeln!(
                c,
                "    /* U+{:04X}{}{mark} */ {data}",
                cell.code,
                shown(cell.code)
            );
        }
        c.push_str("};\n\n");
        let advance = if separate_advance {
            format!("{symbol}_advances[mid]")
        } else {
            format!("{symbol}_widths[mid]")
        };
        let _ = write!(
            c,
            "int {symbol}_find(uint32_t code, nodu_glyph_t *glyph)
{{
    uint32_t lo = 0u;
    uint32_t hi = {count}u;
    while (lo < hi) {{
        uint32_t mid = lo + (hi - lo) / 2u;
        uint32_t found = {symbol}_codes[mid];
        if (found == code) {{
            if (glyph != 0) {{
                glyph->bitmap = &{symbol}_bitmaps[{symbol}_offsets[mid]];
                glyph->width = {symbol}_widths[mid];
                glyph->height = {height}u;
                glyph->advance = {advance};
                glyph->layout = {layout_macro};
            }}
            return 1;
        }}
        if (found < code) {{
            lo = mid + 1u;
        }} else {{
            hi = mid;
        }}
    }}
    return 0;
}}

",
            height = src.height,
            layout_macro = layout.macro_name(),
        );
    }
    let _ = writeln!(
        c,
        "const nodu_font_t {symbol} = {{ {}u, {}u, {}, 0u, {count}u, {symbol}_find }};",
        src.height,
        src.ascent,
        layout.macro_name()
    );

    let h = src.header_file.as_ref().map(|_| {
        let guard = format!("NODU_FONT_{}_H", symbol.to_ascii_uppercase());
        let mut h = head;
        h.push_str(" */\n");
        let _ = write!(
            h,
            "#ifndef {guard}\n#define {guard}\n\n#include <stdint.h>\n\n#ifdef __cplusplus\nextern \"C\" {{\n#endif\n\n"
        );
        h.push_str(&types_block());
        let _ = write!(
            h,
            "\n/* {name}：{count} 个字形，高 {height} 像素 */\nextern const nodu_font_t {symbol};\n\n/* 按 Unicode 码点查找字形：找到返回 1 并写入 *glyph（glyph 可为 0），否则返回 0 */\nint {symbol}_find(uint32_t code, nodu_glyph_t *glyph);\n\n#ifdef __cplusplus\n}}\n#endif\n\n#endif /* {guard} */\n",
            name = comment_json(&src.name).trim_matches('"'),
            height = src.height,
        );
        h
    });
    Emitted { c, h, bytes }
}
