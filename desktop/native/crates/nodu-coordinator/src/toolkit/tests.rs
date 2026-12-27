// SPDX-License-Identifier: MIT
//! Only the packaged builtin may opt in. Repairs must never modify its files.
use std::time::Duration;

use serde_json::json;
use tempfile::TempDir;

use super::*;
use crate::digest::sha256_hex;

const TOOL: &str = "arm-gnu/bin/compiler";

struct Fixture {
    _temp: TempDir,
    original: PathBuf,
    home: PathBuf,
    cache: PathBuf,
    runtime: ToolkitRuntime,
}

impl Fixture {
    fn new(edit: impl FnOnce(&mut Value)) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("Application Files/内置");
        let home = temp.path().join("shared");
        fs::create_dir_all(original.join("arm-gnu/bin")).unwrap();
        fs::write(original.join(TOOL), b"binary").unwrap();
        let mut manifest = json!({
            "schema": 1, "id": "nodu-stm32-toolkit", "version": "test", "profile": "release",
            "sourceDelivery": "external-offer", "builtinStorage": "in-place",
            "platform": host_node_platform(), "hostArch": host_node_arch(),
            "files": [{"path":TOOL, "size":6, "sha256":sha256_hex(b"binary")}],
        });
        edit(&mut manifest);
        let bytes = serde_json::to_vec(&manifest).unwrap();
        fs::write(original.join("toolkit.json"), &bytes).unwrap();
        let digest = sha256_hex(&bytes);
        let cache = home.join("toolkits").join(&digest);
        let runtime = ToolkitRuntime::new(original.clone(), digest);
        Self {
            _temp: temp,
            original,
            home,
            cache,
            runtime,
        }
    }

    fn ensure(&mut self) -> Result<(), RpcFailure> {
        self.runtime.verify(&self.home)
    }

    fn put_repair(&self) {
        fs::create_dir_all(self.cache.join("arm-gnu/bin")).unwrap();
        fs::copy(
            self.original.join("toolkit.json"),
            self.cache.join("toolkit.json"),
        )
        .unwrap();
        fs::write(self.cache.join(TOOL), b"binary").unwrap();
    }
}

#[test]
fn seed_and_explicit_selection_keep_their_wire_failure_codes() {
    let mut f = Fixture::new(|m| m["builtinStorage"] = Value::Null);
    fs::write(f.original.join(TOOL), b"broken").unwrap();
    let failure = f.runtime.ensure_shared_toolkit(&f.home).unwrap_err();
    assert_eq!(failure.code(), "internal");
    assert!(failure.message().contains("工具包"));
    assert!(!f.cache.exists());
    let mut selected = f
        .runtime
        .candidate(f.runtime.active_digest.clone(), ToolkitOrigin::Selected);
    assert_eq!(
        selected.ensure_shared_toolkit(&f.home).unwrap_err().code(),
        "toolkitDigest"
    );
}

#[test]
fn packaged_builtin_runs_in_place_and_keeps_stamps() {
    let mut f = Fixture::new(|_| {});
    f.ensure().unwrap();
    f.ensure().unwrap();
    assert_eq!(f.runtime.current_toolkit, f.original);
    assert_eq!(f.runtime.checked.as_ref().unwrap().files.len(), 1);
    assert!(!f.home.join("toolkits").exists());
    assert_eq!(fs::read(f.original.join(TOOL)).unwrap(), b"binary");
}

#[test]
fn unmarked_or_development_toolkits_still_get_private_snapshots() {
    for (key, replacement) in [
        ("builtinStorage", Value::Null),
        ("builtinStorage", json!("future")),
        ("profile", json!("dev")),
        ("sourceDelivery", Value::Null),
    ] {
        let mut f = Fixture::new(|m| m[key] = replacement);
        f.ensure().unwrap();
        assert_eq!(f.runtime.current_toolkit, f.cache);
        fs::write(f.original.join(TOOL), b"edited").unwrap();
        f.ensure().unwrap();
        assert_eq!(fs::read(f.cache.join(TOOL)).unwrap(), b"binary");
    }
}

#[test]
fn changed_tool_or_manifest_blocks_the_next_request_even_after_startup() {
    let mut f = Fixture::new(|_| {});
    f.ensure().unwrap();
    let tool = f.original.join(TOOL);
    let future = fs::metadata(&tool).unwrap().modified().unwrap() + Duration::from_secs(30);
    fs::write(&tool, b"tamper").unwrap();
    fs::File::options()
        .write(true)
        .open(&tool)
        .unwrap()
        .set_modified(future)
        .unwrap();
    assert_eq!(f.ensure().unwrap_err().code(), "toolkitDigest");
    assert_eq!(f.ensure().unwrap_err().code(), "toolkitDigest");
    fs::write(&tool, b"binary").unwrap();
    f.ensure().unwrap();
    fs::write(f.original.join("toolkit.json"), b"{}").unwrap();
    assert_eq!(f.ensure().unwrap_err().code(), "toolkitDigest");
    assert!(!f.cache.exists());
}

#[test]
fn invalid_packaged_manifests_cannot_seed_a_snapshot_or_start() {
    for (field, value) in [
        ("hostArch", json!("wrong-arch")),
        ("platform", json!("other-os")),
        ("id", json!("unknown")),
        ("files", json!([])),
        (
            "files",
            json!([{"path":"../escape","size":6,"sha256":sha256_hex(b"binary")}]),
        ),
    ] {
        let mut f = Fixture::new(|m| m[field] = value);
        assert_eq!(f.ensure().unwrap_err().code(), "toolkitManifest");
        assert!(f.runtime.checked.is_none() && !f.cache.exists());
    }
    let mut f = Fixture::new(|m| m["files"] = json!([m["files"][0], m["files"][0]]));
    assert_eq!(f.ensure().unwrap_err().code(), "toolkitManifest");
    assert!(f.runtime.checked.is_none() && !f.cache.exists());
}

#[test]
fn failed_initial_integrity_check_leaves_no_snapshot_and_can_be_repaired() {
    let mut f = Fixture::new(|_| {});
    fs::write(f.original.join(TOOL), b"broken").unwrap();
    assert_eq!(f.ensure().unwrap_err().code(), "toolkitDigest");
    assert!(f.runtime.checked.is_none() && !f.cache.exists());
    f.put_repair();
    f.ensure().unwrap();
    assert_eq!(f.runtime.current_toolkit, f.cache);
    assert_eq!(fs::read(f.original.join(TOOL)).unwrap(), b"broken");
}

#[test]
fn maintenance_uses_the_repaired_copy_but_refuses_a_bad_cache() {
    let mut f = Fixture::new(|_| {});
    f.ensure().unwrap();
    f.runtime.invalidate_ready();
    f.put_repair();
    fs::write(f.cache.join(TOOL), b"broken").unwrap();
    assert_eq!(f.ensure().unwrap_err().code(), "toolkitDigest");
    assert!(f.runtime.checked.is_none());
    assert_eq!(fs::read(f.cache.join(TOOL)).unwrap(), b"broken");
    f.put_repair();
    f.ensure().unwrap();
    assert_eq!(f.runtime.current_toolkit, f.cache);
    assert_eq!(fs::read(f.original.join(TOOL)).unwrap(), b"binary");
}

#[test]
fn partial_existing_cache_cannot_be_overwritten_or_ignored() {
    let mut f = Fixture::new(|_| {});
    fs::create_dir_all(&f.cache).unwrap();
    fs::write(f.cache.join("keep"), b"existing").unwrap();
    assert_eq!(f.ensure().unwrap_err().code(), "toolkitDigest");
    assert_eq!(fs::read(f.cache.join("keep")).unwrap(), b"existing");
    assert!(!f.cache.join("toolkit.json").exists());
}

#[cfg(unix)]
#[test]
fn a_linked_snapshot_parent_cannot_redirect_seed_creation() {
    let mut f = Fixture::new(|m| m["builtinStorage"] = Value::Null);
    let other = f.home.join("other");
    fs::create_dir_all(&other).unwrap();
    std::os::unix::fs::symlink(&other, f.home.join("toolkits")).unwrap();
    assert_eq!(f.ensure().unwrap_err().code(), "toolkitPath");
    assert_eq!(fs::read_dir(other).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn symlinks_are_rejected_before_and_after_first_verification() {
    use std::os::unix::fs::symlink;
    for member in ["toolkit.json", "arm-gnu/bin", TOOL] {
        for warmed in [false, true] {
            let mut f = Fixture::new(|_| {});
            if warmed {
                f.ensure().unwrap();
            }
            let target = f.original.join(member);
            let elsewhere = f.original.parent().unwrap().join("elsewhere");
            fs::rename(&target, &elsewhere).unwrap();
            symlink(&elsewhere, &target).unwrap();
            assert_eq!(f.ensure().unwrap_err().code(), "toolkitPath");
            assert!(!f.cache.exists());
        }
    }
}
