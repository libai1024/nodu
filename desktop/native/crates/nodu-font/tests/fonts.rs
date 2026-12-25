// SPDX-License-Identifier: MIT
mod common;

use common::{art, read_fixture};
use nodu_font::font::{Font, Glyph};
use nodu_font::{bdf, hex, pack};

fn test_font() -> Font {
    bdf::parse(&read_fixture("test.bdf")).unwrap()
}

#[test]
fn bdf_metadata_and_glyph_set() {
    let font = test_font();
    assert_eq!(
        (
            font.family.as_str(),
            font.version.as_str(),
            font.ascent,
            font.descent,
            font.height()
        ),
        ("Nodu Test", "1.0", 7, 1, 8)
    );
    assert_eq!(font.notices, ["Copyright (c) 2026 Nodu \"fixture\""]);
    let codes: Vec<u32> = font.glyphs.iter().map(|g| g.code).collect();
    assert_eq!(codes, [0x41, 0x67, 0xB0, 0x2191, 0x4E2D, 0x6587, 0x1F600]);
    assert_eq!(
        font.get(0x41).unwrap().rows,
        [0x60, 0x90, 0xF0, 0x90, 0x90],
        "first of duplicated encodings wins"
    );
    assert_eq!(
        font.default_glyph.as_ref().map(|g| (g.code, g.advance)),
        Some((0xFFFE, 6))
    );
    let zhong = font.get(0x4E2D).unwrap();
    assert_eq!(
        (
            zhong.advance,
            zhong.width,
            zhong.height,
            zhong.x_offset,
            zhong.y_offset,
            zhong.stride()
        ),
        (10, 9, 8, 0, -1, 2)
    );
    assert_eq!(
        font.get(0x6587).unwrap().rows,
        [0x10, 0xFE, 0x44, 0x28, 0x10, 0x28, 0xC6],
        "long rows are truncated to the box width"
    );
}

#[test]
fn cells_place_boxes_by_baseline_and_offsets() {
    let font = test_font();
    let cell = |code: u32| font.cell(font.get(code).unwrap());
    assert_eq!(
        cell(0x41).ascii_art(),
        art(&[
            ".....", ".....", ".##..", "#..#.", "####.", "#..#.", "#..#.", "....."
        ])
    );
    assert_eq!(
        cell(0x67).ascii_art(),
        art(&[
            ".....", ".....", ".###.", "#..#.", "#..#.", ".###.", "...#.", ".##.."
        ])
    );
    assert_eq!(
        cell(0xB0).ascii_art(),
        art(&[
            "..#.", ".#.#", "..#.", "....", "....", "....", "....", "...."
        ])
    );
    let zhong = cell(0x4E2D);
    assert_eq!((zhong.width, zhong.advance, zhong.clipped), (10, 10, false));
    assert_eq!(zhong.ascii_art().lines().nth(3), Some("#...#...#."));
    let arrow = cell(0x2191);
    assert!(arrow.clipped, "a 9-row box in an 8-row cell is clipped");
    assert_eq!(arrow.ascii_art().lines().next(), Some("###"));
}

#[test]
fn placeholder_uses_default_glyph_or_a_box() {
    let font = test_font();
    let cell = font.placeholder(0x7F3A);
    assert!(cell.placeholder && cell.code == 0x7F3A);
    assert_eq!(
        cell.ascii_art(),
        art(&[
            "#####.", "#...#.", "#...#.", "#...#.", "#...#.", "#...#.", "#####.", "......"
        ])
    );
    let boxed = Font {
        default_glyph: None,
        ..font
    }
    .placeholder(0x7F3A);
    assert_eq!(
        (boxed.width, boxed.advance),
        (10, 10),
        "box width follows the CJK advance"
    );
    assert_eq!(boxed.ascii_art().lines().nth(1), Some("#########."));
}

#[test]
fn bdf_errors_name_the_line() {
    let text = read_fixture("test.bdf");
    let broken = text.replacen("0800\n0800\nFF80", "0800\nZZ00\nFF80", 1);
    let error = bdf::parse(&broken).unwrap_err();
    assert_eq!(error.code, "fontInvalid");
    assert!(
        error.message.contains("第 ") && error.message.contains("ZZ00"),
        "{}",
        error.message
    );
    assert_eq!(
        bdf::parse(text.trim_end().trim_end_matches("ENDFONT"))
            .unwrap_err()
            .code,
        "fontInvalid"
    );
    assert_eq!(bdf::parse("hello").unwrap_err().code, "fontInvalid");
    let gb = text
        .replace(
            "CHARSET_REGISTRY \"ISO10646\"",
            "CHARSET_REGISTRY \"GB2312.1980\"",
        )
        .replace("CHARSET_ENCODING \"1\"", "CHARSET_ENCODING \"0\"");
    assert_eq!(bdf::parse(&gb).unwrap_err().code, "fontUnsupported");
    let short = text.replacen(
        "BBX 4 5 0 0\nBITMAP\n60\n90\nF0\n90\n90\n",
        "BBX 4 5 0 0\nBITMAP\n60\n90\nF0\n90\n",
        1,
    );
    assert!(bdf::parse(&short).is_err());
}

#[test]
fn bdf_crlf_and_font_level_metrics() {
    let crlf = read_fixture("test.bdf").replace('\n', "\r\n");
    assert_eq!(bdf::parse(&crlf).unwrap(), test_font());
    let minimal = "STARTFONT 2.2\nFONTBOUNDINGBOX 6 10 0 -2\nDWIDTH 6 0\nSTARTCHAR x\nENCODING 120\nBBX 4 4 1 0\nBITMAP\n90\n60\n60\n90\nENDCHAR\nENDFONT\n";
    let font = bdf::parse(minimal).unwrap();
    assert_eq!(
        (font.ascent, font.descent, font.glyphs[0].advance),
        (8, 2, 6)
    );
}

#[test]
fn bdf_writer_round_trips() {
    let font = test_font();
    let again = bdf::parse(&bdf::write(&font)).unwrap();
    assert_eq!(again.glyphs, font.glyphs);
    assert_eq!((again.ascent, again.descent), (font.ascent, font.descent));
}

#[test]
fn unifont_hex_widths() {
    let text = "# comment\n\n0041:0000000018242442427E424242420000\n4E2D:0100010001003FF8210821082108210821083FF8210801000100010001000100\n0010:00\n";
    let error = hex::parse(text).unwrap_err();
    assert!(error.message.contains("HEX 第 5 行"), "{}", error.message);
    let font =
        hex::parse(&text.replace("0010:00\n", "1F600:00000000000000000000000000000000\n")).unwrap();
    assert_eq!((font.ascent, font.descent, font.height()), (14, 2, 16));
    let widths: Vec<(u32, u8, u8)> = font
        .glyphs
        .iter()
        .map(|g| (g.code, g.width, g.advance))
        .collect();
    assert_eq!(widths, [(0x41, 8, 8), (0x4E2D, 16, 16), (0x1F600, 8, 8)]);
    let a = font.cell(font.get(0x41).unwrap());
    assert_eq!(a.ascii_art().lines().nth(4), Some("...##..."));
    assert_eq!(
        font.cell(font.get(0x4E2D).unwrap())
            .ascii_art()
            .lines()
            .nth(3),
        Some("..###########...")
    );
    assert!(hex::parse("0041:00ZZ000018242442427E424242420000\n").is_err());
    assert!(hex::parse("zz:0000000018242442427E424242420000\n").is_err());
}

#[test]
fn pack_round_trip_is_exact_and_deterministic() {
    let mut font = test_font();
    font.license = Some("OFL-1.1".into());
    font.glyphs.push(Glyph {
        code: 0x0010_FFFD,
        advance: 0,
        width: 0,
        height: 0,
        x_offset: 0,
        y_offset: 0,
        rows: Vec::new(),
    });
    font.glyphs.push(Glyph::from_pixels(
        0x0010_FFFE,
        255,
        (17, 3, -3, 5),
        |x, y| (x + y) % 3 == 0,
    ));
    font.glyphs.retain(|g| g.code != 0x0010_FFFE);
    let packed = pack::encode(&font);
    assert_eq!(pack::encode(&font), packed);
    assert_eq!(pack::decode(&packed).unwrap(), font);
    let no_default = Font {
        default_glyph: None,
        ..font.clone()
    };
    assert_eq!(
        pack::decode(&pack::encode(&no_default)).unwrap(),
        no_default
    );
    let empty = Font {
        glyphs: Vec::new(),
        ..no_default
    };
    assert_eq!(pack::decode(&pack::encode(&empty)).unwrap(), empty);
}

#[test]
fn pack_rejects_corruption() {
    let packed = pack::encode(&test_font());
    let mut flipped = packed.clone();
    let last = flipped.len() - 3;
    flipped[last] ^= 0x10;
    assert_eq!(pack::decode(&flipped).unwrap_err().code, "fontCorrupt");
    assert_eq!(pack::decode(&packed[..20]).unwrap_err().code, "fontCorrupt");
    assert_eq!(
        pack::decode(b"NOTAFONT....").unwrap_err().code,
        "fontCorrupt"
    );
}
