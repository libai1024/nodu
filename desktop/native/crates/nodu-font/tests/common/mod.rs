// SPDX-License-Identifier: MIT
#![allow(dead_code)]

use std::path::{Path, PathBuf};

pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

pub fn read_fixture(name: &str) -> String {
    std::fs::read_to_string(fixture(name)).unwrap()
}

pub fn fonts_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scope-extension/resources/fonts")
}

pub fn art(rows: &[&str]) -> String {
    let mut out = String::new();
    for r in rows {
        out.push_str(r);
        out.push('\n');
    }
    out
}
