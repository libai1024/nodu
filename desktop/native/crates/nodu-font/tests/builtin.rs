// SPDX-License-Identifier: MIT
mod common;

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::Command;

use common::fonts_dir;
use nodu_font::{builtin_fonts, generate, load_builtin, pack};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn sha256(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(digest.len() * 2);
    for &b in &digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn catalog() -> Value {
    serde_json::from_str(&fs::read_to_string(fonts_dir().join("fonts.json")).unwrap()).unwrap()
}

#[test]
fn catalog_matches_bundled_files() {
    let dir = fonts_dir();
    let entries = builtin_fonts(&dir).unwrap();
    assert_eq!(
        entries.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        ["builtin:12", "builtin:16"]
    );
    for (entry, raw) in entries.iter().zip(catalog()["fonts"].as_array().unwrap()) {
        let data = fs::read(dir.join(&entry.file)).unwrap();
        assert_eq!(sha256(&data), entry.sha256, "{}", entry.id);
        let loaded = load_builtin(&dir, &entry.id).unwrap();
        let font = &loaded.font;
        assert_eq!(u32::try_from(font.glyphs.len()).unwrap(), entry.glyphs);
        assert_eq!(
            (font.height(), font.pixel_size),
            (entry.pixel_size, entry.pixel_size)
        );
        assert_eq!(raw["ascent"], u64::from(font.ascent));
        assert_eq!(font.license.as_deref(), Some("OFL-1.1"));
        assert!(!font.notices.is_empty());
        for file in raw["licenseFiles"].as_array().unwrap() {
            assert!(dir.join(file.as_str().unwrap()).is_file(), "{file}");
        }
        assert_eq!(
            pack::encode(font),
            data,
            "{}: re-encoding the decoded font reproduces the file",
            entry.id
        );
        for c in "中文温度湿度成熟果实称重，。：（）！？℃0Aa".chars() {
            assert!(font.get(c as u32).is_some(), "{} lacks {c}", entry.id);
        }
    }
}

#[test]
fn builtin_fonts_generate_with_license_notices() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("App")).unwrap();
    fs::write(
        dir.path().join("App/ui.c"),
        "const char *a = \"温度：25℃ 湿度≤60%\";\n",
    )
    .unwrap();
    for (font, notice, missing) in [
        ("builtin:12", "Copyright (c) 2022, TakWolf", Some("≤")),
        ("builtin:16", "Roman Czyborra", None),
    ] {
        let cfg = serde_json::from_value(json!({ "name": "f", "font": font, "scan": ["App/*.c"], "output": "App/f.c", "symbol": "g_f", "ascii": true })).unwrap();
        let outcome = generate(dir.path(), &fonts_dir(), &cfg).unwrap();
        let warned: Vec<&str> = outcome
            .warnings
            .iter()
            .filter(|w| w.code == "missingGlyphs")
            .flat_map(|w| w.chars.iter().map(String::as_str))
            .collect();
        assert_eq!(warned, missing.into_iter().collect::<Vec<_>>(), "{font}");
        assert_eq!(outcome.result.glyphs, 95 + 6);
        let text = fs::read_to_string(dir.path().join("App/f.c")).unwrap();
        assert!(
            text.contains(notice)
                && text.contains("SIL OPEN FONT LICENSE Version 1.1")
                && text.contains("按 OFL-1.1 授权"),
            "{font}"
        );
        assert!(
            !text.contains("/*\n * /") && text.matches("/*").count() == text.matches("*/").count(),
            "{font}: comments stay balanced"
        );
        if let Ok(out) = Command::new("cc")
            .args([
                "-std=c89",
                "-pedantic",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-c",
                "-o",
            ])
            .arg(dir.path().join("f.o"))
            .arg(dir.path().join("App/f.c"))
            .output()
        {
            assert!(
                out.status.success(),
                "{font}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}

#[test]
fn corrupted_builtin_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let src = fonts_dir();
    fs::copy(src.join("fonts.json"), dir.path().join("fonts.json")).unwrap();
    let mut data = fs::read(src.join("builtin-12.nfnt")).unwrap();
    let last = data.len() - 1;
    data[last] ^= 1;
    fs::write(dir.path().join("builtin-12.nfnt"), data).unwrap();
    assert_eq!(
        load_builtin(dir.path(), "builtin:12").unwrap_err().code,
        "fontCorrupt"
    );
    assert_eq!(
        load_builtin(dir.path(), "builtin:16").unwrap_err().code,
        "fontNotFound"
    );
    assert_eq!(
        load_builtin(Path::new("/nonexistent-nodu-fonts"), "builtin:12")
            .unwrap_err()
            .code,
        "fontNotFound"
    );
}

/// Rebuilds the bundled files from the upstream inputs listed in `fonts.json` when
/// `NODU_FONT_UPSTREAM_DIR` holds the extracted members (see the crate README).
#[test]
fn bundled_fonts_rebuild_from_upstream() {
    let Some(upstream) = std::env::var_os("NODU_FONT_UPSTREAM_DIR") else {
        eprintln!("跳过：未设置 NODU_FONT_UPSTREAM_DIR（上游字体文件目录）");
        return;
    };
    let out = tempfile::tempdir().unwrap();
    for entry in catalog()["fonts"].as_array().unwrap() {
        let member = Path::new(&upstream).join(entry["source"]["member"].as_str().unwrap());
        assert_eq!(
            sha256(&fs::read(&member).unwrap()),
            entry["source"]["memberSha256"].as_str().unwrap()
        );
        let mut args: Vec<String> = entry["convert"]
            .as_array()
            .unwrap()
            .iter()
            .skip(1)
            .map(|v| v.as_str().unwrap().to_owned())
            .collect();
        let input = args.iter().position(|a| a == "--input").unwrap() + 1;
        args[input] = member.to_string_lossy().into_owned();
        let output = args.iter().position(|a| a == "--output").unwrap() + 1;
        let target = out.path().join(&args[output]);
        args[output] = target.to_string_lossy().into_owned();
        let status = Command::new(env!("CARGO_BIN_EXE_nodu-font"))
            .args(&args)
            .current_dir(fonts_dir())
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(
            sha256(&fs::read(&target).unwrap()),
            entry["sha256"].as_str().unwrap(),
            "{}",
            entry["id"]
        );
    }
}
