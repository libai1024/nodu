// SPDX-License-Identifier: MIT
//! Display memory formats (contracts §1 `framebuffers[].format`) to bitmaps and PNG.

use std::fmt::{self, Write as _};
use std::str::FromStr;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::error::{ProbeError, Result, code};
use crate::png::{self, ColorKind};

const MAX_SIDE: u32 = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// Pages of 8 rows; byte `page * width + x`, bit 0 is the top row of the page.
    Ssd1306,
    /// Columns of pages (`GRAM[x][page]`, as in `uint8_t OLED_GRAM[128][8]`);
    /// byte `x * pages + page`, bit 0 is the top row of the page.
    Ssd1306Col,
    /// Row-major, `ceil(width / 8)` bytes per row, MSB is the leftmost pixel.
    MonoHmsb,
    /// 16-bit RGB565 pixels stored little-endian (as the CPU writes `uint16_t`).
    Rgb565,
    /// 16-bit RGB565 pixels stored big-endian (pre-swapped for SPI displays).
    Rgb565Be,
}

impl Format {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ssd1306 => "ssd1306",
            Self::Ssd1306Col => "ssd1306-col",
            Self::MonoHmsb => "mono-hmsb",
            Self::Rgb565 => "rgb565",
            Self::Rgb565Be => "rgb565-be",
        }
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Format {
    type Err = ProbeError;

    fn from_str(text: &str) -> Result<Self> {
        match text {
            "ssd1306" => Ok(Self::Ssd1306),
            "ssd1306-col" => Ok(Self::Ssd1306Col),
            "mono-hmsb" => Ok(Self::MonoHmsb),
            "rgb565" => Ok(Self::Rgb565),
            "rgb565-be" => Ok(Self::Rgb565Be),
            other => Err(ProbeError::new(
                code::BAD_FRAMEBUFFER,
                format!(
                    "不支持的显存格式 {other}（可用：ssd1306、ssd1306-col、mono-hmsb、rgb565、rgb565-be）。"
                ),
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FramebufferSpec {
    pub width: u32,
    pub height: u32,
    pub format: Format,
}

impl FramebufferSpec {
    /// Validate `width`, `height` and `format` into a framebuffer geometry.
    ///
    /// # Errors
    ///
    /// Returns [`code::BAD_FRAMEBUFFER`] when dimensions are zero, exceed `2048`, or violate
    /// format alignment rules.
    pub fn new(width: u32, height: u32, format: Format) -> Result<Self> {
        let spec = Self {
            width,
            height,
            format,
        };
        spec.byte_len()?;
        Ok(spec)
    }

    /// Bytes of display memory for this geometry.
    ///
    /// # Errors
    ///
    /// Returns [`code::BAD_FRAMEBUFFER`] when `width` or `height` is invalid for `format`.
    pub fn byte_len(&self) -> Result<u32> {
        if self.width == 0 || self.height == 0 || self.width > MAX_SIDE || self.height > MAX_SIDE {
            return Err(ProbeError::new(
                code::BAD_FRAMEBUFFER,
                format!("显存尺寸 {}×{} 无效。", self.width, self.height),
            ));
        }
        match self.format {
            Format::Ssd1306 | Format::Ssd1306Col if !self.height.is_multiple_of(8) => {
                Err(ProbeError::new(
                    code::BAD_FRAMEBUFFER,
                    format!(
                        "{} 格式的高度必须是 8 的倍数，收到 {}。",
                        self.format, self.height
                    ),
                ))
            }
            Format::Ssd1306 | Format::Ssd1306Col => Ok(self.width * self.height / 8),
            Format::MonoHmsb => Ok(self.width.div_ceil(8) * self.height),
            Format::Rgb565 | Format::Rgb565Be => Ok(self.width * self.height * 2),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pixels {
    Mono(Vec<bool>),
    Rgb(Vec<[u8; 3]>),
}

/// Decoded image, row-major from the top-left corner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub pixels: Pixels,
}

fn expand565(value: u16) -> [u8; 3] {
    let r = ((value >> 11) & 0x1f) as u8;
    let g = ((value >> 5) & 0x3f) as u8;
    let b = (value & 0x1f) as u8;
    [
        (r << 3) | (r >> 2),
        (g << 2) | (g >> 4),
        (b << 3) | (b >> 2),
    ]
}

impl Bitmap {
    /// Decode display memory; `bytes` must hold at least `spec.byte_len()` bytes.
    ///
    /// # Errors
    ///
    /// Returns [`code::BAD_FRAMEBUFFER`] when `spec` is invalid or `bytes` is too short.
    pub fn decode(spec: &FramebufferSpec, bytes: &[u8]) -> Result<Self> {
        let need = spec.byte_len()? as usize;
        if bytes.len() < need {
            return Err(ProbeError::new(
                code::BAD_FRAMEBUFFER,
                format!("显存数据只有 {} 字节，需要 {need} 字节。", bytes.len()),
            ));
        }
        let (w, h) = (spec.width as usize, spec.height as usize);
        let pixels = match spec.format {
            Format::Ssd1306 => Pixels::Mono(
                (0..w * h)
                    .map(|i| (i / w, i % w))
                    .map(|(y, x)| (bytes[(y / 8) * w + x] >> (y % 8)) & 1 == 1)
                    .collect(),
            ),
            Format::Ssd1306Col => {
                let pages = h / 8;
                Pixels::Mono(
                    (0..w * h)
                        .map(|i| (i / w, i % w))
                        .map(|(y, x)| (bytes[x * pages + y / 8] >> (y % 8)) & 1 == 1)
                        .collect(),
                )
            }
            Format::MonoHmsb => {
                let stride = w.div_ceil(8);
                Pixels::Mono(
                    (0..w * h)
                        .map(|i| (i / w, i % w))
                        .map(|(y, x)| (bytes[y * stride + x / 8] >> (7 - x % 8)) & 1 == 1)
                        .collect(),
                )
            }
            Format::Rgb565 | Format::Rgb565Be => Pixels::Rgb(
                bytes[..need]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| {
                        expand565(if spec.format == Format::Rgb565 {
                            u16::from_le_bytes([p[0], p[1]])
                        } else {
                            u16::from_be_bytes([p[0], p[1]])
                        })
                    })
                    .collect(),
            ),
        };
        Ok(Self {
            width: spec.width,
            height: spec.height,
            pixels,
        })
    }

    /// RGB of the pixel at `(x, y)`; mono pixels are white when set.
    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 3] {
        let index = (y * self.width + x) as usize;
        match &self.pixels {
            Pixels::Mono(bits) => {
                if bits.get(index).copied().unwrap_or(false) {
                    [255; 3]
                } else {
                    [0; 3]
                }
            }
            Pixels::Rgb(rgb) => rgb.get(index).copied().unwrap_or([0; 3]),
        }
    }

    #[must_use]
    pub fn to_png(&self) -> Vec<u8> {
        match &self.pixels {
            Pixels::Mono(bits) => {
                let stride = self.width.div_ceil(8) as usize;
                let mut rows = vec![0u8; stride * self.height as usize];
                for (index, on) in bits.iter().enumerate() {
                    if *on {
                        let (y, x) = (index / self.width as usize, index % self.width as usize);
                        rows[y * stride + x / 8] |= 0x80 >> (x % 8);
                    }
                }
                png::encode(self.width, self.height, ColorKind::Gray1, &rows)
            }
            Pixels::Rgb(rgb) => {
                png::encode(self.width, self.height, ColorKind::Rgb8, &rgb.concat())
            }
        }
    }
}

/// A captured frame (contracts §3.2 `readFramebuffer`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub format: Format,
    pub address: u32,
    pub png: Vec<u8>,
    /// SHA-256 of `png`, lowercase hex. Equal frames have equal digests.
    pub sha256: String,
}

impl Frame {
    /// Decode `bytes` according to `spec`, encode deterministic PNG and compute SHA-256.
    ///
    /// # Errors
    ///
    /// Propagates errors from [`Bitmap::decode`].
    pub fn from_bytes(spec: &FramebufferSpec, address: u32, bytes: &[u8]) -> Result<Self> {
        let png = Bitmap::decode(spec, bytes)?.to_png();
        let sha256 = Sha256::digest(&png)
            .iter()
            .fold(String::with_capacity(64), |mut acc, b| {
                let _ = write!(acc, "{b:02x}");
                acc
            });
        Ok(Self {
            width: spec.width,
            height: spec.height,
            format: spec.format,
            address,
            png,
            sha256,
        })
    }

    /// `{width, height, format, address, png (base64), sha256}`.
    #[must_use]
    pub fn to_json(&self) -> Value {
        use base64::Engine;
        let png_base64 = base64::engine::general_purpose::STANDARD.encode(&self.png);
        json!({
            "width": self.width,
            "height": self.height,
            "format": self.format.as_str(),
            "address": self.address,
            "png": png_base64,
            "sha256": self.sha256,
        })
    }
}
