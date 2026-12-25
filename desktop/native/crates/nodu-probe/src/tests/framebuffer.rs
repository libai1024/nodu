// SPDX-License-Identifier: MIT
//! Known display bytes to known pixels, and a stable PNG digest.

use std::fmt::Write as _;
use std::io::Read;

use sha2::{Digest, Sha256};

use crate::framebuffer::{Bitmap, Format, Frame, FramebufferSpec, Pixels};
use crate::png::{crc32_for_test, zlib_compress};

fn inflate(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(data)
        .read_to_end(&mut out)
        .expect("valid zlib");
    out
}

/// Minimal PNG reader for the encoder's own output: returns (width, height, bit depth, color type, raw rows).
fn read_png(png: &[u8]) -> (u32, u32, u8, u8, Vec<u8>) {
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    let mut at = 8;
    let (mut width, mut height, mut depth, mut color, mut idat) = (0, 0, 0, 0, Vec::new());
    while at < png.len() {
        let len = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
        let kind = &png[at + 4..at + 8];
        let data = &png[at + 8..at + 8 + len];
        let crc = u32::from_be_bytes(png[at + 8 + len..at + 12 + len].try_into().unwrap());
        assert_eq!(crc, crc32_for_test(&png[at + 4..at + 8 + len]), "chunk CRC");
        match kind {
            b"IHDR" => {
                width = u32::from_be_bytes(data[0..4].try_into().unwrap());
                height = u32::from_be_bytes(data[4..8].try_into().unwrap());
                depth = data[8];
                color = data[9];
            }
            b"IDAT" => idat.extend_from_slice(data),
            _ => {}
        }
        at += 12 + len;
    }
    let filtered = inflate(&idat);
    let bpp = if color == 2 { 3 } else { 1 };
    let row_bytes = if color == 2 {
        width as usize * 3
    } else {
        (width as usize).div_ceil(8)
    };
    let mut rows = vec![0u8; row_bytes * height as usize];
    for y in 0..height as usize {
        let filter = filtered[y * (row_bytes + 1)];
        for x in 0..row_bytes {
            let raw = filtered[y * (row_bytes + 1) + 1 + x];
            let left = if x >= bpp {
                rows[y * row_bytes + x - bpp]
            } else {
                0
            };
            let up = if y > 0 {
                rows[(y - 1) * row_bytes + x]
            } else {
                0
            };
            rows[y * row_bytes + x] = match filter {
                0 => raw,
                1 => raw.wrapping_add(left),
                2 => raw.wrapping_add(up),
                other => panic!("unexpected filter {other}"),
            };
        }
    }
    (width, height, depth, color, rows)
}

#[test]
fn zlib_stream_round_trips() {
    for data in [
        Vec::new(),
        vec![7u8; 1000],
        (0..=255u8).cycle().take(5000).collect::<Vec<_>>(),
        b"aaab".repeat(300),
    ] {
        assert_eq!(inflate(&zlib_compress(&data)), data);
    }
    assert!(zlib_compress(&[0u8; 4096]).len() < 64, "runs compress");
}

#[test]
fn ssd1306_pages_map_to_pixels() {
    let spec = FramebufferSpec::new(128, 64, Format::Ssd1306).unwrap();
    assert_eq!(spec.byte_len().unwrap(), 1024);
    let mut bytes = vec![0u8; 1024];
    bytes[0] = 0b0000_0001;
    bytes[127] = 0b1000_0000;
    bytes[128 + 5] = 0b0000_0100;
    bytes[7 * 128 + 127] = 0b1000_0000;
    let bitmap = Bitmap::decode(&spec, &bytes).unwrap();
    let Pixels::Mono(bits) = &bitmap.pixels else {
        panic!("mono")
    };
    let on: Vec<(usize, usize)> = bits
        .iter()
        .enumerate()
        .filter(|(_, b)| **b)
        .map(|(i, _)| (i % 128, i / 128))
        .collect();
    assert_eq!(on, [(0, 0), (127, 7), (5, 10), (127, 63)]);
    assert_eq!(bitmap.pixel(5, 10), [255; 3]);
    assert_eq!(bitmap.pixel(6, 10), [0; 3]);
    let png = bitmap.to_png();
    let (w, h, depth, color, rows) = read_png(&png);
    assert_eq!((w, h, depth, color), (128, 64, 1, 0));
    assert_eq!(rows[0], 0x80);
    assert_eq!(rows[16 * 10], 0b0000_0100);
    assert_eq!(rows[16 * 63 + 15], 0x01);
    let frame = Frame::from_bytes(&spec, 0x2000_0000, &bytes).unwrap();
    assert_eq!(
        frame.sha256,
        Sha256::digest(&png)
            .iter()
            .fold(String::with_capacity(64), |mut acc, b| {
                let _ = write!(acc, "{b:02x}");
                acc
            })
    );
    assert_eq!(
        frame.sha256,
        "001af0adfed70886e401fbc46b95e49d49500d45d7fa1bfc0f0a9aa71b4ea84a"
    );
}

/// A deterministic test picture: `on(x, y)` for every pixel.
fn picture(width: usize, height: usize, seed: u32) -> Vec<bool> {
    let mut state = seed;
    (0..width * height)
        .map(|_| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (state >> 16).is_multiple_of(4)
        })
        .collect()
}

/// Store `pixels` page-major (`ssd1306`) and column-major (`ssd1306-col`).
fn both_layouts(width: usize, height: usize, pixels: &[bool]) -> (Vec<u8>, Vec<u8>) {
    let pages = height / 8;
    let (mut page_major, mut column_major) = (vec![0u8; width * pages], vec![0u8; width * pages]);
    for (index, on) in pixels.iter().enumerate() {
        if *on {
            let (x, y) = (index % width, index / width);
            page_major[(y / 8) * width + x] |= 1 << (y % 8);
            column_major[x * pages + y / 8] |= 1 << (y % 8);
        }
    }
    (page_major, column_major)
}

#[test]
fn ssd1306_col_columns_map_to_pixels() {
    let spec = FramebufferSpec::new(128, 64, Format::Ssd1306Col).unwrap();
    assert_eq!(spec.byte_len().unwrap(), 1024);
    assert_eq!(spec.format.as_str(), "ssd1306-col");
    let mut bytes = vec![0u8; 1024];
    bytes[0] = 0b0000_0001;
    bytes[127 * 8] = 0b1000_0000;
    bytes[5 * 8 + 1] = 0b0000_0100;
    bytes[127 * 8 + 7] = 0b1000_0000;
    let bitmap = Bitmap::decode(&spec, &bytes).unwrap();
    let Pixels::Mono(bits) = &bitmap.pixels else {
        panic!("mono")
    };
    let on: Vec<(usize, usize)> = bits
        .iter()
        .enumerate()
        .filter(|(_, b)| **b)
        .map(|(i, _)| (i % 128, i / 128))
        .collect();
    assert_eq!(on, [(0, 0), (127, 7), (5, 10), (127, 63)]);
    let frame = Frame::from_bytes(&spec, 0x2000_0000, &bytes).unwrap();
    assert_eq!(
        frame.sha256, "001af0adfed70886e401fbc46b95e49d49500d45d7fa1bfc0f0a9aa71b4ea84a",
        "same picture as the ssd1306 case"
    );
    assert_eq!(frame.to_json()["format"], "ssd1306-col");
    let mut column = vec![0u8; 8];
    column[3] = 0b1010_0001;
    let narrow = FramebufferSpec::new(1, 64, Format::Ssd1306Col).unwrap();
    let Pixels::Mono(bits) = Bitmap::decode(&narrow, &column).unwrap().pixels else {
        panic!("mono")
    };
    let rows: Vec<usize> = bits
        .iter()
        .enumerate()
        .filter(|(_, b)| **b)
        .map(|(i, _)| i)
        .collect();
    assert_eq!(rows, [24, 29, 31]);
}

#[test]
fn ssd1306_layouts_agree_on_the_same_picture() {
    for (width, height, seed) in [
        (128u32, 64u32, 1),
        (128, 32, 2),
        (96, 16, 3),
        (72, 40, 4),
        (1, 8, 5),
    ] {
        let pixels = picture(width as usize, height as usize, seed);
        let (page_major, column_major) = both_layouts(width as usize, height as usize, &pixels);
        let page = FramebufferSpec::new(width, height, Format::Ssd1306).unwrap();
        let col = FramebufferSpec::new(width, height, Format::Ssd1306Col).unwrap();
        let a = Bitmap::decode(&page, &page_major).unwrap();
        let b = Bitmap::decode(&col, &column_major).unwrap();
        assert_eq!(
            a.pixels,
            Pixels::Mono(pixels.clone()),
            "{width}×{height} ssd1306"
        );
        assert_eq!(b.pixels, a.pixels, "{width}×{height} ssd1306-col");
        assert_eq!(
            Frame::from_bytes(&page, 0, &page_major).unwrap().sha256,
            Frame::from_bytes(&col, 0, &column_major).unwrap().sha256
        );
        if width > 1 && height > 8 {
            assert_ne!(
                Bitmap::decode(&col, &page_major).unwrap().pixels,
                a.pixels,
                "{width}×{height}: layouts differ"
            );
        }
    }
}

#[test]
fn mono_hmsb_rows_are_msb_first() {
    let spec = FramebufferSpec::new(10, 2, Format::MonoHmsb).unwrap();
    assert_eq!(spec.byte_len().unwrap(), 4);
    let bitmap = Bitmap::decode(&spec, &[0b1000_0001, 0b0100_0000, 0, 0b1100_0000]).unwrap();
    let Pixels::Mono(bits) = &bitmap.pixels else {
        panic!("mono")
    };
    let on: Vec<usize> = bits
        .iter()
        .enumerate()
        .filter(|(_, b)| **b)
        .map(|(i, _)| i)
        .collect();
    assert_eq!(on, [0, 7, 9, 18, 19]);
    let (_, _, _, _, rows) = read_png(&bitmap.to_png());
    assert_eq!(rows, [0b1000_0001, 0b0100_0000, 0, 0b1100_0000]);
}

#[test]
fn rgb565_byte_orders() {
    let spec = FramebufferSpec::new(2, 2, Format::Rgb565).unwrap();
    let pixels = [0xF800u16, 0x07E0, 0x001F, 0xFFFF];
    let le: Vec<u8> = pixels.iter().flat_map(|p| p.to_le_bytes()).collect();
    let be: Vec<u8> = pixels.iter().flat_map(|p| p.to_be_bytes()).collect();
    let a = Bitmap::decode(&spec, &le).unwrap();
    let b = Bitmap::decode(&FramebufferSpec::new(2, 2, Format::Rgb565Be).unwrap(), &be).unwrap();
    assert_eq!(a.pixels, b.pixels);
    assert_eq!(
        [a.pixel(0, 0), a.pixel(1, 0), a.pixel(0, 1), a.pixel(1, 1)],
        [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]]
    );
    let (w, h, depth, color, rows) = read_png(&a.to_png());
    assert_eq!((w, h, depth, color), (2, 2, 8, 2));
    assert_eq!(rows, [255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255]);
    let gradient: Vec<u8> = (0..64u16 * 48)
        .flat_map(|i| (i.wrapping_mul(37)).to_le_bytes())
        .collect();
    let spec = FramebufferSpec::new(64, 48, Format::Rgb565).unwrap();
    let bitmap = Bitmap::decode(&spec, &gradient).unwrap();
    let frame = Frame::from_bytes(&spec, 0, &gradient).unwrap();
    assert_eq!(
        frame.sha256,
        "76f38995feb81e6371d6db1d197c364607e4252ef75f412f7764f778f304b976"
    );
    let (_, _, _, _, rows) = read_png(&bitmap.to_png());
    for (i, rgb) in (0u32..).zip(rows.chunks(3)) {
        assert_eq!(rgb, bitmap.pixel(i % 64, i / 64));
    }
}

#[test]
fn rejects_bad_geometry() {
    assert!(FramebufferSpec::new(128, 60, Format::Ssd1306).is_err());
    let error = FramebufferSpec::new(128, 60, Format::Ssd1306Col).unwrap_err();
    assert!(error.message.contains("ssd1306-col"), "{}", error.message);
    assert_eq!("ssd1306-col".parse::<Format>().unwrap(), Format::Ssd1306Col);
    assert!(
        "bgr888"
            .parse::<Format>()
            .unwrap_err()
            .message
            .contains("ssd1306-col")
    );
    assert!(FramebufferSpec::new(0, 8, Format::MonoHmsb).is_err());
    assert!(FramebufferSpec::new(4096, 8, Format::Rgb565).is_err());
    assert!("bgr888".parse::<Format>().is_err());
    assert_eq!("rgb565-be".parse::<Format>().unwrap(), Format::Rgb565Be);
    let spec = FramebufferSpec::new(8, 8, Format::Ssd1306).unwrap();
    assert!(Bitmap::decode(&spec, &[0; 7]).is_err());
}
