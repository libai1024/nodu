// SPDX-License-Identifier: MIT
//! A successful check only describes one installation of one toolkit.
#![forbid(unsafe_code)]

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use nodu_embedded::toolkit::{CheckLevel, Toolkit, cached_full_check};
use nodu_embedded::util::{sha256_hex, write_json};
use serde_json::json;

fn fixture(root: &Path) -> Toolkit {
    fs::create_dir_all(root).unwrap();
    fs::write(root.join("libgcc.a"), b"core").unwrap();
    let manifest = json!({
        "id": "nodu-stm32-toolkit", "version": "2026.10.24", "profile": "release",
        "files": [{"path": "libgcc.a", "sha256": sha256_hex(b"core"), "size": 4}],
        "totalBytes": 4
    });
    write_json(&root.join("toolkit.json"), &manifest).unwrap();
    Toolkit::open(root).unwrap()
}

#[test]
fn a_full_report_cannot_move_between_equal_version_installations() {
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("cache.json");
    let kit = fixture(&temp.path().join("original"));
    let copy = fixture(&temp.path().join("copy"));
    assert!(cached_full_check(&cache, &kit).is_none());
    let full = kit.check(CheckLevel::Full, Some(&cache));
    assert_eq!(full["ok"], true);
    let reused = cached_full_check(&cache, &kit).expect("same untouched kit");
    assert_eq!(reused["checkedAt"], full["checkedAt"]);
    assert!(cached_full_check(&cache, &copy).is_none());
}

#[test]
fn changed_manifest_with_same_version_path_and_length_needs_a_new_check() {
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("cache.json");
    let mut kit = fixture(&temp.path().join("kit"));
    assert_eq!(kit.check(CheckLevel::Full, Some(&cache))["ok"], true);
    kit.manifest["files"][0]["sha256"] = json!(sha256_hex(b"next"));
    write_json(&kit.root.join("toolkit.json"), &kit.manifest).unwrap();
    let changed = Toolkit::open(&kit.root).unwrap();
    assert!(cached_full_check(&cache, &changed).is_none());
    assert_eq!(changed.check(CheckLevel::Full, Some(&cache))["ok"], false);
    assert!(cached_full_check(&cache, &kit).is_none());
}

#[test]
fn size_preserving_edit_invalidates_full_check_even_when_quick_passes() {
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("cache.json");
    let kit = fixture(&temp.path().join("kit"));
    kit.check(CheckLevel::Full, Some(&cache));
    let file = kit.root.join("libgcc.a");
    fs::write(&file, b"edit").unwrap();
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000))
        .unwrap();
    assert_eq!(kit.check(CheckLevel::Quick, None)["ok"], true);
    assert!(cached_full_check(&cache, &kit).is_none());
    assert_eq!(
        kit.check(CheckLevel::Full, Some(&cache))["damaged"],
        json!(["libgcc.a"])
    );
    fs::remove_file(&file).unwrap();
    assert_eq!(kit.check(CheckLevel::Quick, None)["ok"], false);
}

#[test]
fn old_partial_or_unsuccessful_reports_are_not_full_verification() {
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("cache.json");
    let kit = fixture(&temp.path().join("kit"));
    let old = json!({"version": kit.version(), "ok": true, "full": true, "root": kit.root});
    write_json(&cache, &old).unwrap();
    assert!(cached_full_check(&cache, &kit).is_none());
    kit.check(CheckLevel::Full, Some(&cache));
    let mut report = nodu_embedded::util::read_json(&cache).unwrap();
    report["full"] = json!(false);
    write_json(&cache, &report).unwrap();
    assert!(cached_full_check(&cache, &kit).is_none());
    fs::write(&cache, b"not-json").unwrap();
    assert!(cached_full_check(&cache, &kit).is_none());
}
