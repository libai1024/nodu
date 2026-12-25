// SPDX-License-Identifier: MIT
//! In-memory bitmap font: BDF-style glyph boxes and fixed-height cells for output.

/// One glyph as stored in a BDF file: a tight box positioned relative to the baseline origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Glyph {
    pub code: u32,
    /// Horizontal cursor advance in pixels (BDF `DWIDTH`).
    pub advance: u8,
    /// Box size and offset from the origin; `y_offset` is the box bottom, positive upwards (BDF `BBX`).
    pub width: u8,
    pub height: u8,
    pub x_offset: i8,
    pub y_offset: i8,
    /// Row-major bits, `(width + 7) / 8` bytes per row, most significant bit leftmost.
    pub rows: Vec<u8>,
}

impl Glyph {
    pub fn stride(&self) -> usize {
        usize::from(self.width).div_ceil(8)
    }

    pub fn pixel(&self, x: usize, y: usize) -> bool {
        x < usize::from(self.width)
            && y < usize::from(self.height)
            && self.rows[y * self.stride() + x / 8] & (0x80 >> (x % 8)) != 0
    }

    pub fn from_pixels(
        code: u32,
        advance: u8,
        bbx: (u8, u8, i8, i8),
        pixel: impl Fn(usize, usize) -> bool,
    ) -> Self {
        let (width, height, x_offset, y_offset) = bbx;
        let stride = usize::from(width).div_ceil(8);
        let mut rows = vec![0u8; stride * usize::from(height)];
        for y in 0..usize::from(height) {
            for x in 0..usize::from(width) {
                if pixel(x, y) {
                    rows[y * stride + x / 8] |= 0x80 >> (x % 8);
                }
            }
        }
        Self {
            code,
            advance,
            width,
            height,
            x_offset,
            y_offset,
            rows,
        }
    }
}

/// A complete font after parsing or unpacking. `glyphs` is sorted by code point without duplicates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Font {
    pub family: String,
    pub version: String,
    pub pixel_size: u8,
    pub ascent: u8,
    pub descent: u8,
    /// SPDX identifier of the glyph license, when known.
    pub license: Option<String>,
    /// Copyright and license statements that must travel with the glyphs.
    pub notices: Vec<String>,
    /// Glyph the font designates for missing characters (BDF `DEFAULT_CHAR`).
    pub default_glyph: Option<Glyph>,
    pub glyphs: Vec<Glyph>,
}

impl Font {
    pub fn height(&self) -> u8 {
        self.ascent.saturating_add(self.descent)
    }

    pub fn get(&self, code: u32) -> Option<&Glyph> {
        self.glyphs
            .binary_search_by_key(&code, |g| g.code)
            .ok()
            .map(|i| &self.glyphs[i])
    }

    /// Glyphs whose code point lies in one of the inclusive ranges; the default glyph is kept.
    #[must_use]
    pub fn subset(&self, ranges: &[(u32, u32)]) -> Self {
        let glyphs = self
            .glyphs
            .iter()
            .filter(|g| ranges.iter().any(|&(a, b)| (a..=b).contains(&g.code)))
            .cloned()
            .collect();
        Self {
            glyphs,
            ..self.clone()
        }
    }

    /// Renders a glyph into a cell of the font height, top row first.
    pub fn cell(&self, glyph: &Glyph) -> Cell {
        let height = usize::from(self.height());
        let x0 = i32::from(glyph.x_offset);
        let right = x0 + i32::from(glyph.width);
        let cell_width = u8::try_from(i32::from(glyph.advance).max(right).clamp(0, 255))
            .expect("clamped to 0..=255");
        let width = usize::from(cell_width);
        let top = i32::from(self.ascent) - i32::from(glyph.y_offset) - i32::from(glyph.height);
        let mut cell = Cell {
            code: glyph.code,
            width: cell_width,
            advance: glyph.advance,
            height: self.height(),
            pixels: vec![false; width * height],
            clipped: false,
            placeholder: false,
        };
        for y in 0..glyph.height {
            for x in 0..glyph.width {
                if !glyph.pixel(usize::from(x), usize::from(y)) {
                    continue;
                }
                let (cx, cy) = (x0 + i32::from(x), top + i32::from(y));
                if let (Ok(cx), Ok(cy)) = (usize::try_from(cx), usize::try_from(cy))
                    && cx < width
                    && cy < height
                {
                    cell.pixels[cy * width + cx] = true;
                } else {
                    cell.clipped = true;
                }
            }
        }
        cell
    }

    /// Cell drawn for a character the font lacks: the font's default glyph, else a hollow box.
    pub fn placeholder(&self, code: u32) -> Cell {
        let mut cell = if let Some(glyph) = &self.default_glyph {
            self.cell(glyph)
        } else {
            let height = self.height();
            let first_in = |a: u32, b: u32| {
                self.glyphs
                    .get(self.glyphs.partition_point(|g| g.code < a))
                    .filter(|g| g.code <= b)
            };
            let width = first_in(0x4E00, 0x9FFF)
                .or_else(|| first_in(0x3000, 0x303F))
                .or_else(|| first_in(0xFF01, 0xFF5E))
                .map_or(height, |g| g.advance)
                .max(3);
            let (w, h) = (usize::from(width), usize::from(height));
            let mut pixels = vec![false; w * h];
            if h >= 3 {
                for y in 1..h - 1 {
                    for x in 0..w - 1 {
                        pixels[y * w + x] = y == 1 || y == h - 2 || x == 0 || x == w - 2;
                    }
                }
            }
            Cell {
                code,
                width,
                advance: width,
                height,
                pixels,
                clipped: false,
                placeholder: true,
            }
        };
        cell.code = code;
        cell.placeholder = true;
        cell.clipped = false;
        cell
    }
}

/// A glyph rendered at fixed height: `width` columns by `height` rows, top-left origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    pub code: u32,
    pub width: u8,
    pub advance: u8,
    pub height: u8,
    pub pixels: Vec<bool>,
    pub clipped: bool,
    pub placeholder: bool,
}

impl Cell {
    pub fn pixel(&self, x: usize, y: usize) -> bool {
        x < usize::from(self.width)
            && y < usize::from(self.height)
            && self.pixels[y * usize::from(self.width) + x]
    }

    /// Text preview with `#` for set pixels, one line per row.
    pub fn ascii_art(&self) -> String {
        let mut out = String::new();
        for y in 0..usize::from(self.height) {
            for x in 0..usize::from(self.width) {
                out.push(if self.pixel(x, y) { '#' } else { '.' });
            }
            out.push('\n');
        }
        out
    }
}
