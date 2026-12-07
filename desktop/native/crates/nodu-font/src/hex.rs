// SPDX-License-Identifier: MIT
//! GNU Unifont `.hex` reader: `CODE:BITMAP` lines, 16 rows, 8/16/24/32 pixels wide.

use crate::error::FontError;
use crate::font::{Font, Glyph};

const ROWS: usize = 16;

fn fail(line: usize, message: impl std::fmt::Display) -> FontError {
    FontError::invalid(format!("HEX 第 {line} 行：{message}"))
}

/// Parses Unifont HEX text. Every glyph is a full 16-pixel cell with 2 pixels below the baseline.
pub fn parse(text: &str) -> Result<Font, FontError> {
    let mut glyphs = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (code, data) = line.split_once(':').ok_or_else(|| fail(n, "缺少冒号，应为“码点:位图”"))?;
        let code = u32::from_str_radix(code.trim(), 16).map_err(|_| fail(n, format!("码点不是十六进制：{code}")))?;
        let data = data.trim();
        if data.is_empty() || data.len() % (ROWS * 2) != 0 || !data.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(fail(n, "位图长度应为 32、64、96 或 128 个十六进制数字"));
        }
        let stride = data.len() / (ROWS * 2);
        if stride > 4 {
            return Err(fail(n, "字形宽度超过 32 像素"));
        }
        let rows: Vec<u8> = (0..data.len() / 2).map(|k| u8::from_str_radix(&data[k * 2..k * 2 + 2], 16).unwrap_or(0)).collect();
        if char::from_u32(code).is_none() || matches!(code, 0xFFFE | 0xFFFF) {
            continue;
        }
        let width = (stride * 8) as u8;
        glyphs.push(Glyph { code, advance: width, width, height: ROWS as u8, x_offset: 0, y_offset: -2, rows });
    }
    if glyphs.is_empty() {
        return Err(FontError::invalid("HEX 字体中没有字形。"));
    }
    glyphs.sort_by_key(|g| g.code);
    glyphs.dedup_by_key(|g| g.code);
    Ok(Font { family: String::new(), version: String::new(), pixel_size: ROWS as u8, ascent: 14, descent: 2, license: None, notices: Vec::new(), default_glyph: None, glyphs })
}
