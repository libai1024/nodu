// SPDX-License-Identifier: MIT
mod common;

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::Command;

use common::{fixture, fonts_dir, read_fixture};
use nodu_font::{
    FontConfig, Layout, bdf, collect, generate, generate_fonts, generate_project, parse_manifest,
};
use serde_json::json;
use tempfile::TempDir;

#[allow(clippy::needless_pass_by_value)]
fn config(value: serde_json::Value) -> FontConfig {
    let mut base = json!({ "name": "test", "font": "fonts/test.bdf", "scan": ["App/*.c"], "extra": "Ag°", "output": "App/font_test.c", "symbol": "g_test" });
    for (k, v) in value.as_object().unwrap() {
        base[k] = v.clone();
    }
    serde_json::from_value(base).unwrap()
}

fn project() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("App")).unwrap();
    fs::create_dir_all(dir.path().join("fonts")).unwrap();
    fs::copy(fixture("ui.c"), dir.path().join("App/ui.c")).unwrap();
    fs::copy(fixture("test.bdf"), dir.path().join("fonts/test.bdf")).unwrap();
    dir
}

fn read(dir: &TempDir, rel: &str) -> String {
    fs::read_to_string(dir.path().join(rel)).unwrap()
}

fn snapshot(name: &str, actual: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/snapshots")
        .join(name);
    if std::env::var_os("NODU_FONT_UPDATE_SNAPSHOTS").is_some() {
        fs::write(&path, actual).unwrap();
    }
    let expected = fs::read_to_string(&path).unwrap_or_else(|_| {
        panic!("missing snapshot {name}; rerun with NODU_FONT_UPDATE_SNAPSHOTS=1")
    });
    assert!(
        expected == actual,
        "{name} differs from the snapshot; rerun with NODU_FONT_UPDATE_SNAPSHOTS=1 after reviewing"
    );
}

#[test]
fn generated_files_match_snapshots() {
    let dir = project();
    let outcome = generate(dir.path(), &fonts_dir(), &config(json!({}))).unwrap();
    let r = &outcome.result;
    assert_eq!(
        (r.name.as_str(), r.glyphs, r.output.as_str(), r.changed),
        ("test", 8, "App/font_test.c", true)
    );
    assert_eq!(
        r.bytes,
        8 * (4 + 2 + 1) + 7 * 8 + 16,
        "uint32 codes, uint16 offsets, widths, one byte per row except the 10-pixel 中"
    );
    let codes: Vec<(&str, Vec<String>)> = outcome
        .warnings
        .iter()
        .map(|w| (w.code, w.chars.clone()))
        .collect();
    assert_eq!(
        codes,
        [
            ("missingGlyphs", vec!["缺".to_owned()]),
            ("glyphClipped", vec!["↑".to_owned()])
        ]
    );
    assert!(
        outcome.warnings[0].message.contains("App/ui.c:10"),
        "{}",
        outcome.warnings[0].message
    );
    let (c, h) = (read(&dir, "App/font_test.c"), read(&dir, "App/font_test.h"));
    for text in [&c, &h] {
        assert!(!text.contains('\r'));
        assert!(!text.contains(dir.path().to_str().unwrap()));
        assert!(text.starts_with("/*\n * 由 Nodu 生成"));
    }
    snapshot("basic.c", &c);
    snapshot("basic.h", &h);
    let rows_lsb = project();
    generate(
        rows_lsb.path(),
        &fonts_dir(),
        &config(json!({ "layout": "ssd1306", "header": false })),
    )
    .unwrap();
    snapshot(
        "columns-lsb-no-header.c",
        &read(&rows_lsb, "App/font_test.c"),
    );
    assert!(!rows_lsb.path().join("App/font_test.h").exists());
}

#[test]
fn unchanged_input_is_not_rewritten() {
    let dir = project();
    let cfg = config(json!({}));
    assert!(
        generate(dir.path(), &fonts_dir(), &cfg)
            .unwrap()
            .result
            .changed
    );
    let stamp = |rel: &str| {
        fs::metadata(dir.path().join(rel))
            .unwrap()
            .modified()
            .unwrap()
    };
    let before = (stamp("App/font_test.c"), stamp("App/font_test.h"));
    std::thread::sleep(std::time::Duration::from_millis(20));
    let again = generate(dir.path(), &fonts_dir(), &cfg).unwrap();
    assert!(!again.result.changed);
    assert_eq!((stamp("App/font_test.c"), stamp("App/font_test.h")), before);
    fs::write(dir.path().join("App/more.c"), "const char *s = \"文中\";\n").unwrap();
    assert!(
        !generate(dir.path(), &fonts_dir(), &cfg)
            .unwrap()
            .result
            .changed,
        "a new file with known characters changes nothing"
    );
    fs::write(
        dir.path().join("App/more.c"),
        "const char *s = \"\\u00B0\";\n",
    )
    .unwrap();
    fs::remove_file(dir.path().join("App/font_test.h")).unwrap();
    let restored = generate(dir.path(), &fonts_dir(), &cfg).unwrap();
    assert!(restored.result.changed && dir.path().join("App/font_test.h").exists());
    fs::write(
        dir.path().join("App/more.c"),
        "const char *s = \"文\";\nconst char *t = \"😀😀\";\n",
    )
    .unwrap();
    assert!(
        !generate(dir.path(), &fonts_dir(), &cfg)
            .unwrap()
            .result
            .changed
    );
}

#[test]
fn new_characters_regenerate() {
    let dir = project();
    let cfg = config(json!({}));
    generate(dir.path(), &fonts_dir(), &cfg).unwrap();
    fs::write(dir.path().join("App/z.c"), "int z;\n").unwrap();
    assert!(
        !generate(dir.path(), &fonts_dir(), &cfg)
            .unwrap()
            .result
            .changed
    );
    fs::write(dir.path().join("App/z.c"), "const char *z = \"新\";\n").unwrap();
    let grown = generate(dir.path(), &fonts_dir(), &cfg).unwrap();
    assert!(grown.result.changed);
    assert_eq!(grown.result.glyphs, 9);
}

#[test]
fn invalid_paths_and_names_are_rejected() {
    let dir = project();
    let bad = [
        json!({ "output": "../font.c" }),
        json!({ "output": "/tmp/font.c" }),
        json!({ "output": "C:/font.c" }),
        json!({ "output": "App\\font.c" }),
        json!({ "output": "App/./font.c" }),
        json!({ "output": "App//font.c" }),
        json!({ "output": "App/a;b.c" }),
        json!({ "output": "App/$<x>.c" }),
        json!({ "output": "App/a\nb.c" }),
        json!({ "output": "App/*.c" }),
        json!({ "output": "App/font.h" }),
        json!({ "output": "App/.c" }),
        json!({ "output": "App/con.c" }),
        json!({ "output": "App/COM1.c" }),
        json!({ "output": "App./font.c" }),
        json!({ "output": "App/a|b.c" }),
        json!({ "font": "fonts/nul.bdf" }),
        json!({ "scan": ["../*.c"] }),
        json!({ "scan": ["/App/*.c"] }),
        json!({ "exclude": ["App/../x.c"] }),
        json!({ "font": "../test.bdf" }),
        json!({ "font": "fonts/test.ttf" }),
        json!({ "font": "builtin:" }),
        json!({ "font": "builtin:../x" }),
        json!({ "symbol": "1font" }),
        json!({ "symbol": "int" }),
        json!({ "symbol": "g-font" }),
        json!({ "name": "" }),
        json!({ "name": "a b" }),
    ];
    for value in bad {
        let error = generate(dir.path(), &fonts_dir(), &config(value.clone())).unwrap_err();
        assert_eq!(error.code, "badManifest", "{value}: {}", error.message);
    }
    assert!(!dir.path().join("App/font_test.c").exists());
    let twice = [
        config(json!({})),
        config(json!({ "name": "other", "output": "App/other.c" })),
    ];
    assert_eq!(
        generate_fonts(dir.path(), &fonts_dir(), &twice)
            .unwrap_err()
            .code,
        "badManifest"
    );
    let clash = [
        config(json!({})),
        config(json!({ "name": "other", "symbol": "g_other", "output": "App/FONT_TEST.c" })),
    ];
    assert_eq!(
        generate_fonts(dir.path(), &fonts_dir(), &clash)
            .unwrap_err()
            .code,
        "badManifest"
    );
    assert_eq!(
        generate(
            dir.path(),
            &fonts_dir(),
            &config(json!({ "font": "builtin:99" }))
        )
        .unwrap_err()
        .code,
        "fontNotFound"
    );
    assert_eq!(
        generate(
            dir.path(),
            &fonts_dir(),
            &config(json!({ "font": "fonts/none.bdf" }))
        )
        .unwrap_err()
        .code,
        "fontNotFound"
    );
}

#[test]
fn manifest_parsing() {
    assert!(parse_manifest(&json!({ "schema": 2 })).unwrap().is_empty());
    assert!(
        parse_manifest(&json!({ "fonts": null }))
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        parse_manifest(&json!({ "fonts": {} })).unwrap_err().code,
        "badManifest"
    );
    let unknown = json!({ "fonts": [{ "name": "a", "font": "builtin:12", "output": "a.c", "symbol": "a", "colour": 1 }] });
    assert_eq!(parse_manifest(&unknown).unwrap_err().code, "badManifest");
    let parsed = parse_manifest(&json!({ "fonts": [{ "name": "font12", "font": "builtin:12", "scan": ["App/*.c"], "extra": "℃", "output": "App/oled_font12.c", "symbol": "g_font12", "layout": "ssd1306" }] })).unwrap();
    assert_eq!(parsed[0].layout, Layout::ColumnsLsb);
    assert!(parsed[0].header && !parsed[0].ascii);
    assert_eq!(
        parsed[0].header_path().as_deref(),
        Some("App/oled_font12.h")
    );
    let bad_layout = json!({ "fonts": [{ "name": "a", "font": "builtin:12", "output": "a.c", "symbol": "a", "layout": "diagonal" }] });
    assert_eq!(parse_manifest(&bad_layout).unwrap_err().code, "badManifest");
}

#[test]
fn foreign_output_files_are_never_overwritten() {
    let dir = project();
    fs::write(
        dir.path().join("App/font_test.c"),
        "int main(void) { return 0; }\n",
    )
    .unwrap();
    assert_eq!(
        generate(dir.path(), &fonts_dir(), &config(json!({})))
            .unwrap_err()
            .code,
        "outputConflict"
    );
    assert_eq!(
        read(&dir, "App/font_test.c"),
        "int main(void) { return 0; }\n"
    );
    fs::remove_file(dir.path().join("App/font_test.c")).unwrap();
    fs::write(dir.path().join("App/font_test.h"), "#define MINE 1\n").unwrap();
    assert_eq!(
        generate(dir.path(), &fonts_dir(), &config(json!({})))
            .unwrap_err()
            .code,
        "outputConflict"
    );
    assert!(
        !dir.path().join("App/font_test.c").exists(),
        "nothing is written when either file conflicts"
    );
    fs::create_dir(dir.path().join("App/dir.c")).unwrap();
    assert_eq!(
        generate(
            dir.path(),
            &fonts_dir(),
            &config(json!({ "output": "App/dir.c", "header": false }))
        )
        .unwrap_err()
        .code,
        "badManifest"
    );
}

#[cfg(unix)]
#[test]
fn links_leaving_the_project_are_refused() {
    use std::os::unix::fs::symlink;
    let dir = project();
    let outside = tempfile::tempdir().unwrap();
    let victim = outside.path().join("victim.c");
    fs::write(&victim, "/*\n * 由 Nodu 生成\n */\n").unwrap();
    symlink(&victim, dir.path().join("App/font_test.c")).unwrap();
    assert_eq!(
        generate(
            dir.path(),
            &fonts_dir(),
            &config(json!({ "header": false }))
        )
        .unwrap_err()
        .code,
        "badManifest"
    );
    assert_eq!(
        fs::read_to_string(&victim).unwrap(),
        "/*\n * 由 Nodu 生成\n */\n"
    );
    symlink(outside.path(), dir.path().join("App/gen")).unwrap();
    assert_eq!(
        generate(
            dir.path(),
            &fonts_dir(),
            &config(json!({ "output": "App/gen/font.c" }))
        )
        .unwrap_err()
        .code,
        "badManifest"
    );
    assert!(!outside.path().join("font.c").exists());
    fs::write(outside.path().join("font.bdf"), read_fixture("test.bdf")).unwrap();
    symlink(
        outside.path().join("font.bdf"),
        dir.path().join("fonts/link.bdf"),
    )
    .unwrap();
    assert_eq!(
        generate(
            dir.path(),
            &fonts_dir(),
            &config(json!({ "font": "fonts/link.bdf", "output": "App/x.c" }))
        )
        .unwrap_err()
        .code,
        "badManifest"
    );
    fs::write(outside.path().join("secret.c"), "const char *s = \"密\";\n").unwrap();
    symlink(
        outside.path().join("secret.c"),
        dir.path().join("App/secret.c"),
    )
    .unwrap();
    let collected = collect(
        dir.path(),
        &["App/*.c".to_owned()],
        &[],
        "",
        nodu_font::AsciiSet::Exclude,
        &[],
    )
    .unwrap();
    assert!(!collected.chars.contains_key(&'密'));
    assert!(
        collected
            .warnings
            .iter()
            .any(|w| w.code == "sourceSkipped" && w.file.as_deref() == Some("App/secret.c"))
    );
}

#[test]
fn non_utf8_sources_are_reported_and_skipped() {
    let dir = project();
    fs::write(
        dir.path().join("App/gbk.c"),
        b"const char *s = \"\xD6\xD0\xCE\xC4\";\n",
    )
    .unwrap();
    let outcome = generate(dir.path(), &fonts_dir(), &config(json!({}))).unwrap();
    let warning = outcome
        .warnings
        .iter()
        .find(|w| w.code == "nonUtf8Source")
        .unwrap();
    assert_eq!(warning.file.as_deref(), Some("App/gbk.c"));
    assert!(warning.message.contains("GBK"));
    assert_eq!(outcome.result.glyphs, 8);
}

#[test]
fn globs_walk_directories_deterministically() {
    let dir = tempfile::tempdir().unwrap();
    for (rel, text) in [
        ("src/a.c", "\"甲\""),
        ("src/deep/b.c", "\"乙\""),
        (".hidden/c.c", "\"丙\""),
        ("build/d.c", "\"丁\""),
        ("src/e1.h", "\"戊\""),
        ("src/e2.h", "\"己\""),
        ("top.c", "\"庚\""),
    ] {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let run = |scan: &[&str], exclude: &[&str]| {
        let c = collect(
            dir.path(),
            &scan.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
            &exclude.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
            "",
            nodu_font::AsciiSet::Exclude,
            &[],
        )
        .unwrap();
        (c.files.join(","), c.chars.keys().collect::<String>())
    };
    assert_eq!(
        run(&["**/*.c"], &[]).0,
        "build/d.c,src/a.c,src/deep/b.c,top.c"
    );
    assert_eq!(
        run(&["**/*.c"], &["build/**"]).0,
        "src/a.c,src/deep/b.c,top.c"
    );
    assert_eq!(run(&["src/*.c"], &[]).0, "src/a.c");
    assert_eq!(run(&["src/e?.h"], &["src/e[2-9].h"]).0, "src/e1.h");
    assert_eq!(run(&[".hidden/*.c", "top.c"], &[]).0, ".hidden/c.c,top.c");
    assert_eq!(
        run(&["src/**/*.[ch]"], &[]),
        (
            "src/a.c,src/deep/b.c,src/e1.h,src/e2.h".to_owned(),
            "乙己戊甲".to_owned()
        )
    );
    let none = collect(
        dir.path(),
        &["nothing/*.c".to_owned()],
        &[],
        "",
        nodu_font::AsciiSet::Exclude,
        &[],
    )
    .unwrap();
    assert_eq!(none.warnings[0].code, "noSourceFiles");
    let extra = collect(
        dir.path(),
        &[],
        &[],
        "B\u{7}z字",
        nodu_font::AsciiSet::Printable,
        &[],
    )
    .unwrap();
    assert_eq!(extra.chars.len(), 96);
    assert_eq!(extra.chars.keys().last(), Some(&'字'));
}

#[test]
fn line_endings_and_listing_order_do_not_change_output() {
    let lf = project();
    generate(lf.path(), &fonts_dir(), &config(json!({}))).unwrap();
    let crlf = tempfile::tempdir().unwrap();
    fs::create_dir_all(crlf.path().join("fonts")).unwrap();
    fs::create_dir_all(crlf.path().join("App")).unwrap();
    fs::write(crlf.path().join("App/zz.c"), "int unused;\r\n").unwrap();
    fs::write(
        crlf.path().join("App/ui.c"),
        read_fixture("ui.c").replace('\n', "\r\n"),
    )
    .unwrap();
    fs::write(
        crlf.path().join("fonts/test.bdf"),
        read_fixture("test.bdf").replace('\n', "\r\n"),
    )
    .unwrap();
    fs::write(lf.path().join("App/zz.c"), "int unused;\n").unwrap();
    generate(lf.path(), &fonts_dir(), &config(json!({}))).unwrap();
    generate(crlf.path(), &fonts_dir(), &config(json!({}))).unwrap();
    assert_eq!(read(&lf, "App/font_test.c"), read(&crlf, "App/font_test.c"));
    assert_eq!(read(&lf, "App/font_test.h"), read(&crlf, "App/font_test.h"));
}

#[test]
fn project_entry_reads_nodu_json() {
    let dir = project();
    fs::write(dir.path().join("nodu.json"), json!({ "schema": 2, "fonts": [config(json!({})), config(json!({ "name": "t2", "symbol": "g_t2", "output": "App/gen/t2.c", "layout": "rows-lsb" }))] }).to_string()).unwrap();
    let outcomes = generate_project(dir.path(), &fonts_dir()).unwrap();
    assert_eq!(
        outcomes
            .iter()
            .map(|o| o.result.output.as_str())
            .collect::<Vec<_>>(),
        ["App/font_test.c", "App/gen/t2.c"]
    );
    let value = serde_json::to_value(&outcomes[0]).unwrap();
    assert_eq!(value["name"], "test");
    assert_eq!(value["changed"], true);
    assert_eq!(value["warnings"][0]["code"], "missingGlyphs");
    assert!(read(&dir, "App/gen/t2.c").contains("NODU_FONT_ROWS_LSB"));
}

fn compiler() -> Option<String> {
    let cc = std::env::var("CC").unwrap_or_else(|_| "cc".to_owned());
    match Command::new(&cc).arg("--version").output() {
        Ok(out) if out.status.success() => Some(cc),
        _ => {
            eprintln!("跳过：没有可用的主机 C 编译器（{cc}）");
            None
        }
    }
}

fn c_test_program(font: &nodu_font::Font, cells: &[nodu_font::Cell]) -> String {
    let mut table = String::new();
    for cell in cells {
        let art: String = cell
            .ascii_art()
            .lines()
            .map(|l| format!("\"{l}\""))
            .collect::<Vec<_>>()
            .join(" ");
        let _ = writeln!(
            table,
            "    {{ 0x{:X}u, {}u, {}u, {} }},",
            cell.code, cell.width, cell.advance, art
        );
    }
    format!(
        r#"#include <stdio.h>
#include "font_test.h"

struct expect {{ uint32_t code; unsigned width; unsigned advance; const char *art; }};
static const struct expect k_expect[] = {{
{table}}};

static int pixel(const nodu_glyph_t *g, unsigned x, unsigned y)
{{
    unsigned stride = (g->width + 7u) / 8u;
    switch (g->layout) {{
    case NODU_FONT_ROWS_MSB: return (g->bitmap[y * stride + x / 8u] >> (7u - x % 8u)) & 1u;
    case NODU_FONT_ROWS_LSB: return (g->bitmap[y * stride + x / 8u] >> (x % 8u)) & 1u;
    case NODU_FONT_COLUMNS_LSB: return (g->bitmap[(y / 8u) * g->width + x] >> (y % 8u)) & 1u;
    default: return (g->bitmap[(y / 8u) * g->width + x] >> (7u - y % 8u)) & 1u;
    }}
}}

int main(void)
{{
    unsigned i, x, y, failures = 0u;
    unsigned count = (unsigned)(sizeof(k_expect) / sizeof(k_expect[0]));
    nodu_glyph_t g;
    for (i = 0u; i < count; ++i) {{
        if (!g_test_find(k_expect[i].code, &g) || g.width != k_expect[i].width || g.advance != k_expect[i].advance || g.height != {height}u) {{
            printf("metrics U+%04lX\n", (unsigned long)k_expect[i].code);
            ++failures;
            continue;
        }}
        for (y = 0u; y < g.height; ++y) {{
            for (x = 0u; x < g.width; ++x) {{
                if (pixel(&g, x, y) != (k_expect[i].art[y * g.width + x] == '#')) {{
                    printf("pixel U+%04lX %u,%u\n", (unsigned long)k_expect[i].code, x, y);
                    ++failures;
                }}
            }}
        }}
    }}
    if (g_test_find(0x42u, &g) || g_test_find(0x10FFFFu, 0) || g_test_find(0u, 0) || !g_test_find(0x4E2Du, 0)) {{
        printf("lookup\n");
        ++failures;
    }}
    if (g_test.count != count || g_test.height != {height}u || g_test.ascent != {ascent}u || g_test.find != g_test_find || g_test.layout != g.layout) {{
        printf("font\n");
        ++failures;
    }}
    printf("%s %u\n", failures ? "failed" : "ok", count);
    return failures ? 1 : 0;
}}
"#,
        height = font.height(),
        ascent = font.ascent,
    )
}

#[test]
fn generated_c_compiles_and_lookups_match() {
    let Some(cc) = compiler() else { return };
    let font = bdf::parse(&read_fixture("test.bdf")).unwrap();
    let cells: Vec<_> = "Ag°↑中文缺😀"
        .chars()
        .map(|c| {
            font.get(c as u32)
                .map_or_else(|| font.placeholder(c as u32), |g| font.cell(g))
        })
        .collect();
    let mut sorted = cells.clone();
    sorted.sort_by_key(|c| c.code);
    for layout in ["rows-msb", "rows-lsb", "columns-lsb", "columns-msb"] {
        let dir = project();
        generate(
            dir.path(),
            &fonts_dir(),
            &config(json!({ "layout": layout })),
        )
        .unwrap();
        fs::write(
            dir.path().join("App/main.c"),
            c_test_program(&font, &sorted),
        )
        .unwrap();
        let exe = dir.path().join("font-test");
        for std in ["-std=c89", "-std=c99"] {
            let status = Command::new(&cc)
                .args([std, "-pedantic", "-Wall", "-Wextra", "-Werror", "-o"])
                .arg(&exe)
                .arg(dir.path().join("App/main.c"))
                .arg(dir.path().join("App/font_test.c"))
                .status()
                .unwrap();
            assert!(status.success(), "{layout} {std}: compile failed");
            let run = Command::new(&exe).output().unwrap();
            assert!(
                run.status.success(),
                "{layout}: {}",
                String::from_utf8_lossy(&run.stdout)
            );
            assert_eq!(
                String::from_utf8_lossy(&run.stdout).trim(),
                "ok 8",
                "{layout}"
            );
        }
    }
    let dir = project();
    generate(
        dir.path(),
        &fonts_dir(),
        &config(json!({ "header": false, "extra": "" })),
    )
    .unwrap();
    let status = Command::new(&cc)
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
        .arg(dir.path().join("App/font_test.c"))
        .status()
        .unwrap();
    assert!(status.success(), "header-less file compiles alone");
    let empty = project();
    fs::write(empty.path().join("App/ui.c"), "int x;\n").unwrap();
    let outcome = generate(empty.path(), &fonts_dir(), &config(json!({ "extra": "" }))).unwrap();
    assert_eq!(outcome.result.glyphs, 0);
    let status = Command::new(&cc)
        .args([
            "-std=c89",
            "-pedantic",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-c",
            "-o",
        ])
        .arg(empty.path().join("f.o"))
        .arg(empty.path().join("App/font_test.c"))
        .status()
        .unwrap();
    assert!(status.success(), "an empty table compiles");
}

#[test]
fn cli_generate_and_exit_codes() {
    let exe = env!("CARGO_BIN_EXE_nodu-font");
    let dir = project();
    fs::write(
        dir.path().join("nodu.json"),
        json!({ "fonts": [config(json!({}))] }).to_string(),
    )
    .unwrap();
    let out = Command::new(exe)
        .args(["generate", "--json", "--project"])
        .arg(dir.path())
        .arg("--fonts-dir")
        .arg(fonts_dir())
        .output()
        .unwrap();
    assert!(out.status.success());
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["fonts"][0]["glyphs"], 8);
    let usage = Command::new(exe)
        .args(["generate", "--bogus", "x"])
        .output()
        .unwrap();
    assert_eq!(usage.status.code(), Some(2));
    fs::write(
        dir.path().join("nodu.json"),
        json!({ "fonts": [config(json!({ "output": "../x.c" }))] }).to_string(),
    )
    .unwrap();
    let bad = Command::new(exe)
        .args(["generate", "--json", "--project"])
        .arg(dir.path())
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(1));
    let value: serde_json::Value = serde_json::from_slice(&bad.stdout).unwrap();
    assert_eq!(value["error"]["code"], "badManifest");
    let scan = Command::new(exe)
        .args(["scan", "--scan", "App/*.c", "--project"])
        .arg(dir.path())
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&scan.stdout).trim(), "°↑中文缺😀");
}

#[test]
fn draw_example_renders_text() {
    let Some(cc) = compiler() else { return };
    let font = bdf::parse(&read_fixture("test.bdf")).unwrap();
    let text = "A中g\u{1F600}缺B";
    let mut expected = vec![vec!['.'; 40]; 8];
    let mut x = 0usize;
    for c in text.chars() {
        let cell = match font.get(c as u32) {
            Some(g) => font.cell(g),
            None if c == '缺' => font.placeholder(c as u32),
            None => continue,
        };
        for (y, row) in expected.iter_mut().enumerate() {
            for dx in 0..usize::from(cell.width) {
                if cell.pixel(dx, y) {
                    row[x + dx] = '#';
                }
            }
        }
        x += usize::from(cell.advance);
    }
    let mut expected_text = String::new();
    for r in &expected {
        expected_text.extend(r.iter());
        expected_text.push('\n');
    }
    let expected = expected_text;
    for layout in ["rows-msb", "columns-lsb", "columns-msb", "rows-lsb"] {
        let dir = project();
        generate(
            dir.path(),
            &fonts_dir(),
            &config(
                json!({ "layout": layout, "output": "App/oled_font12.c", "symbol": "g_font12" }),
            ),
        )
        .unwrap();
        fs::copy(fixture("oled_draw.c"), dir.path().join("App/oled_draw.c")).unwrap();
        let blit = if layout == "columns-lsb" {
            "{ nodu_glyph_t g; unsigned i; memset(g_fb, 0, 1024u); g_font12.find(0x41u, &g); oled_blit_page(&g, 0u, 0u); g_font12.find(0x4E2Du, &g); oled_blit_page(&g, 5u, 0u); for (i = 0u; i < 15u; ++i) if (g_fb[i] != saved[i]) return 3; }"
        } else {
            ""
        };
        let main = format!(
            "#include <stdio.h>\n#include <string.h>\n#include \"oled_font12.h\"\nextern uint8_t g_fb[];\nunsigned oled_draw_text(const nodu_font_t *font, unsigned x, unsigned y, const char *text);\nvoid oled_blit_page(const nodu_glyph_t *g, unsigned x, unsigned page);\nint main(void)\n{{\n    unsigned x, y;\n    uint8_t saved[128];\n    if (oled_draw_text(&g_font12, 0u, 0u, \"{text}\") != {x}u) return 2;\n    memcpy(saved, g_fb, sizeof saved);\n    for (y = 0u; y < 8u; ++y) {{\n        for (x = 0u; x < 40u; ++x) putchar((g_fb[(y / 8u) * 128u + x] >> (y % 8u)) & 1u ? '#' : '.');\n        putchar('\\n');\n    }}\n    {blit}\n    return 0;\n}}\n"
        );
        fs::write(dir.path().join("App/main.c"), main).unwrap();
        let exe = dir.path().join("draw");
        let status = Command::new(&cc)
            .args(["-std=c89", "-pedantic", "-Wall", "-Wextra", "-Werror", "-o"])
            .arg(&exe)
            .args(
                ["App/main.c", "App/oled_draw.c", "App/oled_font12.c"].map(|f| dir.path().join(f)),
            )
            .status()
            .unwrap();
        assert!(status.success(), "{layout}: compile failed");
        let run = Command::new(&exe).output().unwrap();
        assert_eq!(run.status.code(), Some(0), "{layout}");
        assert_eq!(String::from_utf8_lossy(&run.stdout), expected, "{layout}");
    }
}

#[test]
fn readme_embeds_the_tested_draw_example() {
    let readme =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("README.md")).unwrap();
    assert!(
        readme.contains(&read_fixture("oled_draw.c")),
        "README.md 的绘制示例应与 tests/fixtures/oled_draw.c 一致"
    );
}
