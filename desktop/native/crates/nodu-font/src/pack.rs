// SPDX-License-Identifier: MIT
//! Compact builtin font container (`.nfnt`).
//!
//! Layout: magic `NODUFNT1`, little-endian `u32` header length, UTF-8 JSON header, payload.
//! The payload is one adaptive binary range-coder stream (LZMA-style 11-bit probabilities):
//! optional default glyph, then every glyph in code-point order. Each glyph codes its code-point
//! gap as a LEB128 varint, five metrics with "same as previous" flags, then its box pixels
//! row by row with a 12-neighbour context. Integer-only arithmetic keeps the output identical
//! on every platform.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::FontError;
use crate::font::{Font, Glyph};

const MAGIC: &[u8; 8] = b"NODUFNT1";
const FORMAT: u32 = 1;
const PROB_BITS: u32 = 11;
const PROB_ONE: u16 = 1 << PROB_BITS;
const PROB_INIT: u16 = PROB_ONE / 2;
const MOVE_BITS: u32 = 5;
const TOP: u32 = 1 << 24;
const PIXEL_CONTEXTS: usize = 1 << 12;
const FIELDS: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PackHeader {
    pub format: u32,
    pub family: String,
    pub version: String,
    pub pixel_size: u8,
    pub ascent: u8,
    pub descent: u8,
    pub glyphs: u32,
    pub default_char: Option<u32>,
    pub license: Option<String>,
    pub notices: Vec<String>,
    pub payload_sha256: String,
}

struct Encoder {
    low: u64,
    range: u32,
    cache: u8,
    pending: u64,
    out: Vec<u8>,
}

impl Encoder {
    fn new() -> Self {
        Self {
            low: 0,
            range: u32::MAX,
            cache: 0,
            pending: 1,
            out: Vec::new(),
        }
    }

    fn bit(&mut self, prob: &mut u16, bit: bool) {
        let bound = (self.range >> PROB_BITS) * u32::from(*prob);
        if bit {
            self.low += u64::from(bound);
            self.range -= bound;
            *prob -= *prob >> MOVE_BITS;
        } else {
            self.range = bound;
            *prob += (PROB_ONE - *prob) >> MOVE_BITS;
        }
        while self.range < TOP {
            self.range <<= 8;
            self.shift_low();
        }
    }

    fn shift_low(&mut self) {
        if self.low < 0xFF00_0000 || self.low >> 32 != 0 {
            let low_bytes = self.low.to_le_bytes();
            let carry = low_bytes[4];
            let mut byte = self.cache;
            loop {
                self.out.push(byte.wrapping_add(carry));
                byte = 0xFF;
                self.pending -= 1;
                if self.pending == 0 {
                    break;
                }
            }
            self.cache = low_bytes[3];
        }
        self.pending += 1;
        self.low = (self.low & 0x00FF_FFFF) << 8;
    }

    fn finish(mut self) -> Vec<u8> {
        for _ in 0..5 {
            self.shift_low();
        }
        self.out
    }
}

struct Decoder<'a> {
    data: &'a [u8],
    pos: usize,
    range: u32,
    code: u32,
}

impl<'a> Decoder<'a> {
    fn new(data: &'a [u8]) -> Result<Self, FontError> {
        if data.len() < 5 || data[0] != 0 {
            return Err(corrupt("数据流头无效"));
        }
        let code = u32::from_be_bytes([data[1], data[2], data[3], data[4]]);
        Ok(Self {
            data,
            pos: 5,
            range: u32::MAX,
            code,
        })
    }

    fn bit(&mut self, prob: &mut u16) -> bool {
        let bound = (self.range >> PROB_BITS) * u32::from(*prob);
        let bit = if self.code < bound {
            self.range = bound;
            *prob += (PROB_ONE - *prob) >> MOVE_BITS;
            false
        } else {
            self.code -= bound;
            self.range -= bound;
            *prob -= *prob >> MOVE_BITS;
            true
        };
        while self.range < TOP {
            self.range <<= 8;
            let next = self.data.get(self.pos).copied().unwrap_or(0);
            self.pos += 1;
            self.code = (self.code << 8) | u32::from(next);
        }
        bit
    }
}

trait Coder {
    fn bit(&mut self, prob: &mut u16, bit: bool) -> bool;
}

impl Coder for Encoder {
    fn bit(&mut self, prob: &mut u16, bit: bool) -> bool {
        Encoder::bit(self, prob, bit);
        bit
    }
}

impl Coder for Decoder<'_> {
    fn bit(&mut self, prob: &mut u16, _: bool) -> bool {
        Decoder::bit(self, prob)
    }
}

struct ByteModel([u16; 256]);

impl ByteModel {
    fn new() -> Self {
        Self([PROB_INIT; 256])
    }

    fn code(&mut self, coder: &mut impl Coder, value: u8) -> u8 {
        let mut node = 1usize;
        for i in (0..8).rev() {
            let bit = coder.bit(&mut self.0[node], (value >> i) & 1 != 0);
            node = (node << 1) | usize::from(bit);
        }
        u8::try_from(node - 256).expect("8-bit tree leaf index fits in u8")
    }
}

struct Models {
    gap_first: ByteModel,
    gap_more: ByteModel,
    same: [u16; FIELDS],
    fields: [ByteModel; FIELDS],
    previous: [u8; FIELDS],
    pixels: Vec<u16>,
}

impl Models {
    fn new() -> Self {
        Self {
            gap_first: ByteModel::new(),
            gap_more: ByteModel::new(),
            same: [PROB_INIT; FIELDS],
            fields: std::array::from_fn(|_| ByteModel::new()),
            previous: [0; FIELDS],
            pixels: vec![PROB_INIT; PIXEL_CONTEXTS],
        }
    }

    fn gap(&mut self, coder: &mut impl Coder, value: u32) -> u32 {
        let (mut rest, mut out, mut shift, mut first) = (value, 0u32, 0u32, true);
        loop {
            let model = if first {
                &mut self.gap_first
            } else {
                &mut self.gap_more
            };
            let byte = model.code(
                coder,
                (rest & 0x7F) as u8 | if rest >= 0x80 { 0x80 } else { 0 },
            );
            out |= u32::from(byte & 0x7F).checked_shl(shift).unwrap_or(0);
            rest >>= 7;
            shift += 7;
            first = false;
            if byte & 0x80 == 0 || shift > 35 {
                return out;
            }
        }
    }

    fn body(&mut self, coder: &mut impl Coder, glyph: &Glyph) -> Glyph {
        let input = [
            glyph.advance,
            glyph.width,
            glyph.height,
            glyph.x_offset.cast_unsigned(),
            glyph.y_offset.cast_unsigned(),
        ];
        let mut metrics = [0u8; FIELDS];
        for k in 0..FIELDS {
            let changed = coder.bit(&mut self.same[k], input[k] != self.previous[k]);
            metrics[k] = if changed {
                self.fields[k].code(coder, input[k])
            } else {
                self.previous[k]
            };
        }
        self.previous = metrics;
        let (w, h) = (usize::from(metrics[1]), usize::from(metrics[2]));
        let mut bits = vec![false; w * h];
        let at = |bits: &[bool], x: isize, y: isize| -> usize {
            match (usize::try_from(x), usize::try_from(y)) {
                (Ok(xu), Ok(yu)) if xu < w => usize::from(bits[yu * w + xu]),
                _ => 0,
            }
        };
        for y in 0..h {
            for x in 0..w {
                let (xi, yi) = (
                    isize::try_from(x).expect("u8 glyph x fits isize"),
                    isize::try_from(y).expect("u8 glyph y fits isize"),
                );
                let context = at(&bits, xi - 1, yi)
                    | at(&bits, xi - 2, yi) << 1
                    | at(&bits, xi - 3, yi) << 2
                    | at(&bits, xi - 4, yi) << 3
                    | at(&bits, xi - 2, yi - 1) << 4
                    | at(&bits, xi - 1, yi - 1) << 5
                    | at(&bits, xi, yi - 1) << 6
                    | at(&bits, xi + 1, yi - 1) << 7
                    | at(&bits, xi + 2, yi - 1) << 8
                    | at(&bits, xi - 1, yi - 2) << 9
                    | at(&bits, xi, yi - 2) << 10
                    | at(&bits, xi + 1, yi - 2) << 11;
                bits[y * w + x] = coder.bit(&mut self.pixels[context], glyph.pixel(x, y));
            }
        }
        Glyph::from_pixels(
            glyph.code,
            metrics[0],
            (
                metrics[1],
                metrics[2],
                metrics[3].cast_signed(),
                metrics[4].cast_signed(),
            ),
            |x, y| bits[y * w + x],
        )
    }
}

fn corrupt(detail: &str) -> FontError {
    FontError::new(
        "fontCorrupt",
        format!("内置字体数据已损坏（{detail}），请重新安装 Nodu。"),
    )
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Serializes a font into the `.nfnt` container.
pub fn encode(font: &Font) -> Vec<u8> {
    let mut encoder = Encoder::new();
    let mut models = Models::new();
    if let Some(glyph) = &font.default_glyph {
        models.body(&mut encoder, glyph);
    }
    let mut next = 0u32;
    for glyph in &font.glyphs {
        models.gap(&mut encoder, glyph.code - next);
        models.body(&mut encoder, glyph);
        next = glyph.code + 1;
    }
    let payload = encoder.finish();
    let header = PackHeader {
        format: FORMAT,
        family: font.family.clone(),
        version: font.version.clone(),
        pixel_size: font.pixel_size,
        ascent: font.ascent,
        descent: font.descent,
        glyphs: u32::try_from(font.glyphs.len()).expect("Unicode glyph count fits in u32"),
        default_char: font.default_glyph.as_ref().map(|g| g.code),
        license: font.license.clone(),
        notices: font.notices.clone(),
        payload_sha256: hex(&Sha256::digest(&payload)),
    };
    let json = serde_json::to_vec(&header).unwrap_or_default();
    let json_len = u32::try_from(json.len()).expect("pack header JSON length fits in u32");
    let mut out = Vec::with_capacity(12 + json.len() + payload.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&json_len.to_le_bytes());
    out.extend_from_slice(&json);
    out.extend_from_slice(&payload);
    out
}

/// Reads only the JSON header of a `.nfnt` container.
///
/// # Errors
///
/// Returns [`FontError`] if `data` lacks the `NODUFNT1` magic, is truncated before the
/// declared header length, contains invalid header JSON, or declares an unsupported
/// format version.
pub fn header(data: &[u8]) -> Result<(PackHeader, &[u8]), FontError> {
    if data.len() < 12 || &data[..8] != MAGIC {
        return Err(corrupt("文件标识不符"));
    }
    let len = u32::from_le_bytes([data[8], data[9], data[10], data[11]]) as usize;
    let json = data
        .get(12..12 + len)
        .ok_or_else(|| corrupt("文件头不完整"))?;
    let header: PackHeader = serde_json::from_slice(json).map_err(|_| corrupt("文件头无效"))?;
    if header.format != FORMAT {
        return Err(corrupt("格式版本不受支持"));
    }
    Ok((header, &data[12 + len..]))
}

/// Restores a font from a `.nfnt` container, verifying the payload digest.
///
/// # Errors
///
/// Returns [`FontError`] if [`header`] fails, the payload SHA-256 digest does not match
/// the header, or the compressed glyph stream is malformed.
pub fn decode(data: &[u8]) -> Result<Font, FontError> {
    let (header, payload) = header(data)?;
    if hex(&Sha256::digest(payload)) != header.payload_sha256 {
        return Err(corrupt("摘要不符"));
    }
    let mut decoder = Decoder::new(payload)?;
    let mut models = Models::new();
    let blank = Glyph {
        code: 0,
        advance: 0,
        width: 0,
        height: 0,
        x_offset: 0,
        y_offset: 0,
        rows: Vec::new(),
    };
    let default_glyph = header.default_char.map(|code| Glyph {
        code,
        ..models.body(&mut decoder, &blank)
    });
    let mut glyphs = Vec::with_capacity(header.glyphs as usize);
    let mut next = 0u64;
    for _ in 0..header.glyphs {
        let code = next + u64::from(models.gap(&mut decoder, 0));
        let code = u32::try_from(code)
            .ok()
            .filter(|&c| char::from_u32(c).is_some())
            .ok_or_else(|| corrupt("码点越界"))?;
        glyphs.push(Glyph {
            code,
            ..models.body(&mut decoder, &blank)
        });
        next = u64::from(code) + 1;
    }
    if decoder.pos > payload.len() + 4 {
        return Err(corrupt("数据流长度不符"));
    }
    Ok(Font {
        family: header.family,
        version: header.version,
        pixel_size: header.pixel_size,
        ascent: header.ascent,
        descent: header.descent,
        license: header.license,
        notices: header.notices,
        default_glyph,
        glyphs,
    })
}
