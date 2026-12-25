// SPDX-License-Identifier: MIT
//! Glyph Bitmap Distribution Format 2.1/2.2 reader (Unicode-encoded fonts only).

use std::fmt::Write as _;

use crate::error::FontError;
use crate::font::{Font, Glyph};

fn fail(line: usize, message: impl std::fmt::Display) -> FontError {
    FontError::invalid(format!("BDF 第 {line} 行：{message}"))
}

fn numbers<const N: usize>(
    line: usize,
    keyword: &str,
    rest: &[&str],
) -> Result<[i32; N], FontError> {
    if rest.len() < N {
        return Err(fail(line, format!("{keyword} 需要 {N} 个数值")));
    }
    let mut out = [0; N];
    for (slot, token) in out.iter_mut().zip(rest) {
        *slot = token
            .parse()
            .map_err(|_| fail(line, format!("{keyword} 的数值无效：{token}")))?;
    }
    Ok(out)
}

fn property_value(raw: &str) -> String {
    let raw = raw.trim();
    match raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        Some(inner) => inner.replace("\"\"", "\""),
        None => raw.to_owned(),
    }
}

fn narrow<T: TryFrom<i32>>(line: usize, what: &str, value: i32) -> Result<T, FontError> {
    T::try_from(value).map_err(|_| fail(line, format!("{what} 超出支持范围：{value}")))
}

#[derive(Default)]
struct Pending {
    code: Option<i64>,
    advance: Option<i32>,
    bbx: Option<[i32; 4]>,
}

/// Parses BDF text. Glyphs with `ENCODING -1`, outside Unicode or duplicated are skipped.
///
/// # Errors
///
/// Returns [`FontError`] if `text` is empty, lacks required BDF headers or delimiters,
/// declares a non-Unicode charset, or contains malformed glyph metrics or bitmaps.
pub fn parse(text: &str) -> Result<Font, FontError> {
    let mut lines = text
        .lines()
        .enumerate()
        .map(|(i, l)| (i + 1, l.trim_end_matches('\r')));
    let mut started = false;
    let mut bounding: Option<[i32; 4]> = None;
    let mut font_advance: Option<i32> = None;
    let mut props: Vec<(String, String)> = Vec::new();
    let mut in_props = false;
    let mut glyph: Option<Pending> = None;
    let mut glyphs: Vec<Glyph> = Vec::new();
    let mut default_code: Option<i64> = None;
    let mut default_glyph = None;
    let mut ended = false;
    while let Some((n, line)) = lines.next() {
        let mut tokens = line.split_whitespace();
        let Some(keyword) = tokens.next() else {
            continue;
        };
        let rest: Vec<&str> = tokens.collect();
        if !started {
            if keyword == "STARTFONT" {
                started = true;
                continue;
            }
            return Err(fail(n, "文件不是以 STARTFONT 开头，不是 BDF 字体"));
        }
        if in_props {
            if keyword == "ENDPROPERTIES" {
                in_props = false;
            } else if keyword != "COMMENT" {
                props.push((
                    keyword.to_owned(),
                    property_value(line.trim_start()[keyword.len()..].trim_start()),
                ));
            }
            continue;
        }
        if let Some(pending) = glyph.as_mut() {
            match keyword {
                "ENCODING" => {
                    pending.code = Some(
                        rest.first()
                            .and_then(|t| t.parse().ok())
                            .ok_or_else(|| fail(n, "ENCODING 无效"))?,
                    );
                }
                "DWIDTH" => pending.advance = Some(numbers::<2>(n, keyword, &rest)?[0]),
                "BBX" => pending.bbx = Some(numbers::<4>(n, keyword, &rest)?),
                "BITMAP" => {
                    let pending = glyph.take().unwrap_or_default();
                    let [w, h, x, y] = pending
                        .bbx
                        .or(bounding)
                        .ok_or_else(|| fail(n, "字形缺少 BBX"))?;
                    let advance = pending.advance.or(font_advance).unwrap_or(w);
                    let (width, height): (u8, u8) =
                        (narrow(n, "BBX 宽度", w)?, narrow(n, "BBX 高度", h)?);
                    let stride = usize::from(width).div_ceil(8);
                    let mut rows = Vec::with_capacity(stride * usize::from(height));
                    for _ in 0..height {
                        let (rn, row) = lines.next().ok_or_else(|| fail(n, "位图行数不足"))?;
                        let row = row.trim();
                        if row.len() < stride * 2 || !row.is_ascii() {
                            return Err(fail(
                                rn,
                                format!("位图行应至少有 {} 个十六进制数字", stride * 2),
                            ));
                        }
                        for i in 0..stride {
                            rows.push(
                                u8::from_str_radix(&row[i * 2..i * 2 + 2], 16)
                                    .map_err(|_| fail(rn, format!("位图行不是十六进制：{row}")))?,
                            );
                        }
                        if width % 8 != 0 {
                            let last = rows.len() - 1;
                            rows[last] &= 0xFFu8 << (8 - width % 8);
                        }
                    }
                    let (en, end) = lines.next().ok_or_else(|| fail(n, "字形缺少 ENDCHAR"))?;
                    if end.trim() != "ENDCHAR" {
                        return Err(fail(en, "位图行数与 BBX 高度不一致"));
                    }
                    let code = pending.code.ok_or_else(|| fail(n, "字形缺少 ENCODING"))?;
                    let built = Glyph {
                        code: 0,
                        advance: narrow(n, "DWIDTH", advance)?,
                        width,
                        height,
                        x_offset: narrow(n, "BBX X 偏移", x)?,
                        y_offset: narrow(n, "BBX Y 偏移", y)?,
                        rows,
                    };
                    if Some(code) == default_code || (default_code.is_none() && code == 0xFFFE) {
                        default_glyph = Some(Glyph {
                            code: u32::try_from(code).unwrap_or(0),
                            ..built.clone()
                        });
                    }
                    if let Some(c) = u32::try_from(code)
                        .ok()
                        .and_then(char::from_u32)
                        .filter(|&c| !matches!(c as u32, 0xFFFE | 0xFFFF))
                    {
                        glyphs.push(Glyph {
                            code: c as u32,
                            ..built
                        });
                    }
                }
                "ENDCHAR" => return Err(fail(n, "字形缺少 BITMAP")),
                _ => {}
            }
            continue;
        }
        match keyword {
            "FONTBOUNDINGBOX" => bounding = Some(numbers::<4>(n, keyword, &rest)?),
            "DWIDTH" => font_advance = Some(numbers::<2>(n, keyword, &rest)?[0]),
            "STARTPROPERTIES" => {
                in_props = true;
            }
            "STARTCHAR" => {
                if default_code.is_none() {
                    default_code = props
                        .iter()
                        .find(|(k, _)| k == "DEFAULT_CHAR")
                        .and_then(|(_, v)| v.parse().ok());
                }
                glyph = Some(Pending::default());
            }
            "ENDFONT" => {
                ended = true;
                break;
            }
            _ => {}
        }
    }
    if !started {
        return Err(FontError::invalid("文件为空，不是 BDF 字体。"));
    }
    if !ended {
        return Err(FontError::invalid("BDF 字体缺少 ENDFONT，文件可能不完整。"));
    }
    let prop = |key: &str| {
        props
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };
    let registry = prop("CHARSET_REGISTRY")
        .unwrap_or("ISO10646")
        .to_ascii_uppercase();
    let encoding = prop("CHARSET_ENCODING").unwrap_or("1");
    if !(registry == "ISO10646" || (registry == "ISO8859" && encoding == "1")) {
        return Err(FontError::new(
            "fontUnsupported",
            format!("BDF 字体编码为 {registry}-{encoding}，只支持 ISO10646（Unicode）编码的字体。"),
        ));
    }
    let [_, bh, _, by] =
        bounding.ok_or_else(|| FontError::invalid("BDF 字体缺少 FONTBOUNDINGBOX。"))?;
    let int_prop = |key: &str| prop(key).and_then(|v| v.parse::<i32>().ok());
    let ascent = int_prop("FONT_ASCENT").unwrap_or(bh + by);
    let descent = int_prop("FONT_DESCENT").unwrap_or(-by);
    let (ascent, descent): (u8, u8) = (
        narrow(0, "FONT_ASCENT", ascent)?,
        narrow(0, "FONT_DESCENT", descent)?,
    );
    if ascent == 0 || ascent.checked_add(descent).is_none() {
        return Err(FontError::invalid(format!(
            "BDF 字体的高度无效：ascent {ascent}，descent {descent}。"
        )));
    }
    glyphs.sort_by_key(|g| g.code);
    glyphs.dedup_by_key(|g| g.code);
    let notices = ["COPYRIGHT", "NOTICE", "LICENSE"]
        .iter()
        .filter_map(|k| prop(k))
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .collect();
    Ok(Font {
        family: prop("FAMILY_NAME").unwrap_or("").to_owned(),
        version: prop("FONT_VERSION").unwrap_or("").to_owned(),
        pixel_size: int_prop("PIXEL_SIZE")
            .and_then(|v| u8::try_from(v).ok())
            .unwrap_or(ascent + descent),
        ascent,
        descent,
        license: None,
        notices,
        default_glyph,
        glyphs,
    })
}

/// Writes a font as BDF 2.1 (used by tests and for inspecting unpacked builtin data).
pub fn write(font: &Font) -> String {
    let height = i32::from(font.height());
    let max_width = font.glyphs.iter().map(|g| g.advance).max().unwrap_or(0);
    let mut out = format!(
        "STARTFONT 2.1\nFONT -nodu-{family}-Medium-R-Normal--{px}-{pt}-75-75-C-0-ISO10646-1\nSIZE {px} 75 75\nFONTBOUNDINGBOX {max_width} {height} 0 {d}\nSTARTPROPERTIES 4\nFAMILY_NAME \"{family}\"\nFONT_ASCENT {a}\nFONT_DESCENT {de}\nPIXEL_SIZE {px}\nENDPROPERTIES\nCHARS {n}\n",
        family = font.family.replace('"', "\"\""),
        px = font.pixel_size,
        pt = u32::from(font.pixel_size) * 10,
        d = -i32::from(font.descent),
        a = font.ascent,
        de = font.descent,
        n = font.glyphs.len(),
    );
    for g in &font.glyphs {
        let _ = write!(
            out,
            "STARTCHAR U+{:04X}\nENCODING {}\nSWIDTH {} 0\nDWIDTH {} 0\nBBX {} {} {} {}\nBITMAP\n",
            g.code,
            g.code,
            u32::from(g.advance) * 1000 / u32::from(font.pixel_size.max(1)),
            g.advance,
            g.width,
            g.height,
            g.x_offset,
            g.y_offset
        );
        for row in g.rows.chunks(g.stride().max(1)) {
            if g.stride() > 0 {
                for &b in row {
                    let _ = write!(out, "{b:02X}");
                }
                out.push('\n');
            }
        }
        out.push_str("ENDCHAR\n");
    }
    out.push_str("ENDFONT\n");
    out
}
