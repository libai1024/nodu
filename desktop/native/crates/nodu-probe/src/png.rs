// SPDX-License-Identifier: MIT
//! Minimal deterministic PNG encoder (8-bit RGB or 1-bit grayscale).
//!
//! Rows use the None, Sub or Up filter (smallest absolute sum wins) and the
//! zlib stream is a single fixed-Huffman DEFLATE block with run-length matches
//! (distance 1). The output depends only on the pixels, so the SHA-256 of a
//! frame is the same on every platform.

const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];

/// Pixel storage of a PNG image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorKind {
    /// One bit per pixel, MSB first, 1 = white.
    Gray1,
    /// Three bytes per pixel.
    Rgb8,
}

impl ColorKind {
    fn row_bytes(self, width: u32) -> usize {
        match self {
            Self::Gray1 => width.div_ceil(8) as usize,
            Self::Rgb8 => width as usize * 3,
        }
    }

    fn bpp(self) -> usize {
        match self {
            Self::Gray1 => 1,
            Self::Rgb8 => 3,
        }
    }
}

struct Bits {
    out: Vec<u8>,
    acc: u64,
    count: u32,
}

impl Bits {
    fn put(&mut self, value: u32, bits: u32) {
        self.acc |= u64::from(value) << self.count;
        self.count += bits;
        while self.count >= 8 {
            self.out.push(self.acc.to_le_bytes()[0]);
            self.acc >>= 8;
            self.count -= 8;
        }
    }

    fn code(&mut self, code: u32, bits: u32) {
        let reversed = code.reverse_bits() >> (32 - bits);
        self.put(reversed, bits);
    }

    fn literal(&mut self, symbol: u32) {
        match symbol {
            0..=143 => self.code(0x30 + symbol, 8),
            144..=255 => self.code(0x190 + symbol - 144, 9),
            256..=279 => self.code(symbol - 256, 7),
            _ => self.code(0xC0 + symbol - 280, 8),
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.count > 0 {
            self.out.push(self.acc.to_le_bytes()[0]);
        }
        self.out
    }
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for byte in chunk {
            a += u32::from(*byte);
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    (b << 16) | a
}

/// zlib stream: one fixed-Huffman block, literals plus distance-1 runs.
#[must_use]
pub fn zlib_compress(data: &[u8]) -> Vec<u8> {
    let mut bits = Bits {
        out: vec![0x78, 0x01],
        acc: 0,
        count: 0,
    };
    bits.put(1, 1);
    bits.put(1, 2);
    let mut i = 0;
    while i < data.len() {
        let mut run = 0u16;
        if i > 0 {
            let previous = data[i - 1];
            while run < 258
                && i + usize::from(run) < data.len()
                && data[i + usize::from(run)] == previous
            {
                run += 1;
            }
        }
        if run >= 3 {
            let index = LENGTH_BASE
                .iter()
                .rposition(|base| *base <= run)
                .unwrap_or(0);
            let index_u32 = u32::try_from(index).unwrap_or(0);
            bits.literal(257 + index_u32);
            let extra = u32::from(LENGTH_EXTRA[index]);
            if extra > 0 {
                bits.put(u32::from(run - LENGTH_BASE[index]), extra);
            }
            bits.code(0, 5);
            i += usize::from(run);
        } else {
            bits.literal(u32::from(data[i]));
            i += 1;
        }
    }
    bits.literal(256);
    let mut out = bits.finish();
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (n, entry) in (0u32..).zip(&mut table) {
        let mut c = n;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *entry = c;
    }
    !data.iter().fold(!0u32, |c, b| {
        table[((c ^ u32::from(*b)) & 0xff) as usize] ^ (c >> 8)
    })
}

fn chunk(out: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
    let len = u32::try_from(data.len()).expect("PNG chunk length fits in u32");
    out.extend_from_slice(&len.to_be_bytes());
    let mut body = kind.to_vec();
    body.extend_from_slice(data);
    out.extend_from_slice(&body);
    out.extend_from_slice(&crc32(&body).to_be_bytes());
}

fn filtered(rows: &[u8], row_bytes: usize, bpp: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(rows.len() + rows.len() / row_bytes.max(1) + 1);
    let zero = vec![0u8; row_bytes];
    for (index, row) in rows.chunks(row_bytes.max(1)).enumerate() {
        let prior = if index == 0 {
            &zero[..]
        } else {
            &rows[(index - 1) * row_bytes..index * row_bytes]
        };
        let sub: Vec<u8> = (0..row.len())
            .map(|i| row[i].wrapping_sub(if i >= bpp { row[i - bpp] } else { 0 }))
            .collect();
        let up: Vec<u8> = (0..row.len())
            .map(|i| row[i].wrapping_sub(prior[i]))
            .collect();
        let cost = |bytes: &[u8]| {
            bytes
                .iter()
                .map(|b| u32::from((*b).cast_signed().unsigned_abs()))
                .sum::<u32>()
        };
        let candidates = [(0u8, row.to_vec()), (1u8, sub), (2u8, up)];
        let (filter, data) = candidates
            .iter()
            .min_by_key(|(f, d)| (cost(d), *f))
            .cloned()
            .unwrap_or((0, row.to_vec()));
        out.push(filter);
        out.extend_from_slice(&data);
    }
    out
}

/// Encode packed rows (`ColorKind::row_bytes` per row, `height` rows) as PNG.
#[must_use]
pub fn encode(width: u32, height: u32, kind: ColorKind, rows: &[u8]) -> Vec<u8> {
    let row_bytes = kind.row_bytes(width);
    debug_assert_eq!(rows.len(), row_bytes * height as usize);
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(match kind {
        ColorKind::Gray1 => &[1, 0, 0, 0, 0],
        ColorKind::Rgb8 => &[8, 2, 0, 0, 0],
    });
    chunk(&mut out, *b"IHDR", &header);
    chunk(
        &mut out,
        *b"IDAT",
        &zlib_compress(&filtered(rows, row_bytes, kind.bpp())),
    );
    chunk(&mut out, *b"IEND", &[]);
    out
}

#[cfg(test)]
pub(crate) fn crc32_for_test(data: &[u8]) -> u32 {
    crc32(data)
}
