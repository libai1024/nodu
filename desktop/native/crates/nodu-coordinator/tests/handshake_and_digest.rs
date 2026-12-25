// SPDX-License-Identifier: MIT
//! Handshake, `coreDigest` / `treeHash` parity, single-instance lock, legacy migration, and crash recovery tests.

mod common;

use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::os::unix::net::UnixListener;

use common::{
    TestClient, TestHarness, copy_embedded_core, repo_embedded_core_dir,
    standard_fake_openocd_script, write_executable_script,
};
use nodu_coordinator::{
    CORE_DIGEST_FILES, CORE_VERSION, Coordinator, PROTOCOL_VERSION, core_digest, endpoint_for_home,
    file_hash, sha256_hex, tree_hash,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[test]
fn core_digest_matches_embedded_core_layout_and_detects_mutations() {
    let real_core = repo_embedded_core_dir();
    let got = core_digest(&real_core).expect("compute core digest on real embedded-core");

    // Independent computation matching `client.cjs:11`: `digest.update(name).update(bytes)`.
    let mut expected_hasher = Sha256::new();
    for name in CORE_DIGEST_FILES {
        expected_hasher.update(name.as_bytes());
        expected_hasher.update(fs::read(real_core.join(name)).expect("read core file"));
    }
    let expected = format!("{:x}", expected_hasher.finalize());
    assert_eq!(got, expected);

    let temp = tempfile::tempdir().expect("tempdir");
    let copy_dir = temp.path().join("core-copy");
    copy_embedded_core(&copy_dir);
    assert_eq!(
        core_digest(&copy_dir).expect("copy core digest"),
        got,
        "identical copy produces identical coreDigest"
    );

    // Appending a newline to `profiles.json` (`observe-shared.cjs:212`) changes `coreDigest`.
    let profiles_path = copy_dir.join("profiles.json");
    let mut profiles_bytes = fs::read(&profiles_path).expect("read profiles.json");
    profiles_bytes.push(b'\n');
    fs::write(&profiles_path, profiles_bytes).expect("mutate profiles.json");
    assert_ne!(core_digest(&copy_dir).expect("mutated digest"), got);
}

#[test]
fn tree_hash_matches_node_hex_concatenation_and_rejects_symlinks() {
    let temp = tempfile::tempdir().expect("tempdir");
    let empty_dir = temp.path().join("empty");
    fs::create_dir_all(&empty_dir).expect("mkdir empty");
    assert_eq!(
        tree_hash(&empty_dir).expect("empty tree_hash"),
        sha256_hex(b""),
        "empty directory hashes empty input like service.cjs treeHash"
    );

    let nested = temp.path().join("nested");
    fs::create_dir_all(nested.join("b")).expect("mkdir b");
    fs::create_dir_all(nested.join("a/sub")).expect("mkdir a/sub");
    fs::write(nested.join("root.txt"), b"hello").expect("write root.txt");
    fs::write(nested.join("a/sub/leaf.bin"), b"\x00\x01\x02").expect("write leaf.bin");
    fs::write(nested.join("b/item.json"), b"{}").expect("write item.json");

    // Exact Node `service.cjs:16` order: sorted entries `["a", "b", "root.txt"]`:
    // 1. "a/sub/leaf.bin" + hex(sha256(leaf.bin))
    // 2. "b/item.json" + hex(sha256(item.json))
    // 3. "root.txt" + hex(sha256(root.txt))
    let mut manual = Sha256::new();
    for rel in ["a/sub/leaf.bin", "b/item.json", "root.txt"] {
        let fh = file_hash(&nested.join(rel)).expect("file_hash");
        manual.update(rel.as_bytes());
        manual.update(fh.as_bytes());
    }
    let want = format!("{:x}", manual.finalize());
    assert_eq!(tree_hash(&nested).expect("nested tree_hash"), want);

    // Any symbolic link inside resources must be rejected with exact Chinese message.
    symlink(nested.join("root.txt"), nested.join("linked.txt")).expect("create symlink");
    let err = tree_hash(&nested).expect_err("symlink must fail closed");
    assert_eq!(err.to_string(), "运行资源不能为符号链接。");
}

#[test]
fn hello_validates_digests_enforces_auth_and_migrates_verified_legacy_records() {
    let sidecar = r#"#!/usr/bin/env python3
import json, sys
for line in sys.stdin:
    req = json.loads(line)
    sys.stdout.write(json.dumps({"id": req["id"], "result": {"pong": True}}) + "\n")
    sys.stdout.flush()
"#;
    let h = TestHarness::start_with_scripts(sidecar, &standard_fake_openocd_script(None));

    // 1. Calling any method before `hello` fails with `handshakeRequired`.
    let unauth = TestClient::connect_raw(h.handle.endpoint());
    let err = unauth
        .request("ping", json!({}))
        .expect_err("must reject unauthenticated call");
    assert_eq!(err.code, "handshakeRequired");
    unauth.close();

    // 2. Mismatched protocol / coreDigest / binary / resources / toolkit all return `versionMismatch`.
    let valid_core = core_digest(&h.core_dir).expect("core_digest");
    for bad_hello in [
        json!({
            "protocol": 1,
            "coreDigest": valid_core,
            "binary": h.config.binary().to_string_lossy(),
            "toolkit": h.config.toolkit().to_string_lossy(),
            "resources": h.config.resources().to_string_lossy(),
        }),
        json!({
            "protocol": PROTOCOL_VERSION,
            "coreDigest": "0".repeat(64),
            "binary": h.config.binary().to_string_lossy(),
            "toolkit": h.config.toolkit().to_string_lossy(),
            "resources": h.config.resources().to_string_lossy(),
        }),
        json!({
            "protocol": PROTOCOL_VERSION,
            "coreDigest": valid_core,
            "binary": h.temp.path().join("missing-bin").to_string_lossy(),
            "toolkit": h.config.toolkit().to_string_lossy(),
            "resources": h.config.resources().to_string_lossy(),
        }),
    ] {
        let c = TestClient::connect_raw(h.handle.endpoint());
        let mismatch = c
            .request("hello", bad_hello)
            .expect_err("mismatched hello must fail");
        assert_eq!(mismatch.code, "versionMismatch");
        c.close();
    }

    // 3. Prepare legacy store with 1 valid backup, 1 tampered backup, and 1 trusted project.
    let legacy = h.temp.path().join("legacy-store");
    let uid = "0123456789abcdef01234567";
    let chip_slot = format!("410-{uid}");
    let good_slot = legacy
        .join("stm32/backups")
        .join(&chip_slot)
        .join("20261207-100000");
    fs::create_dir_all(&good_slot).expect("mkdir good backup");
    let flash_image = vec![0xA5_u8; 64 * 1024];
    fs::write(good_slot.join("flash.bin"), &flash_image).expect("write good flash.bin");
    fs::write(
        good_slot.join("backup.json"),
        serde_json::to_vec(&json!({
            "uid": uid,
            "bytes": flash_image.len(),
            "flashKiB": 64,
            "sha256": sha256_hex(&flash_image),
        }))
        .expect("backup json"),
    )
    .expect("write good backup.json");

    let bad_slot = legacy
        .join("stm32/backups")
        .join(&chip_slot)
        .join("20261207-100001");
    fs::create_dir_all(&bad_slot).expect("mkdir bad backup");
    fs::write(bad_slot.join("flash.bin"), &flash_image).expect("write bad flash.bin");
    fs::write(
        bad_slot.join("backup.json"),
        serde_json::to_vec(&json!({
            "uid": uid,
            "bytes": flash_image.len(),
            "flashKiB": 64,
            "sha256": "f".repeat(64),
        }))
        .expect("bad backup json"),
    )
    .expect("write bad backup.json");

    let trusted_proj = h.temp.path().join("trusted-proj");
    fs::create_dir_all(&trusted_proj).expect("mkdir trusted_proj");
    fs::write(trusted_proj.join("nodu.json"), b"{\"schema\":1}").expect("write nodu.json");
    fs::write(
        legacy.join("stm32/trusted-projects.json"),
        serde_json::to_vec(&json!({
            "schema": 1,
            "projects": [
                trusted_proj.to_string_lossy(),
                h.temp.path().join("nonexistent-proj").to_string_lossy(),
            ]
        }))
        .expect("trusted json"),
    )
    .expect("write legacy trusted-projects.json");

    let fake_launcher = h.temp.path().join("fake-launcher");
    write_executable_script(&fake_launcher, "#!/bin/sh\nexit 0\n");

    let client = TestClient::connect_raw(h.handle.endpoint());
    let hello_res = client
        .request(
            "hello",
            json!({
                "protocol": PROTOCOL_VERSION,
                "coreDigest": valid_core,
                "binary": h.config.binary().to_string_lossy(),
                "toolkit": h.config.toolkit().to_string_lossy(),
                "resources": h.config.resources().to_string_lossy(),
                "app": "nodu",
                "role": "desktop",
                "legacyData": legacy.to_string_lossy(),
                "launcher": fake_launcher.to_string_lossy(),
                "launchArgs": ["--project-mode"],
            }),
        )
        .expect("valid hello succeeds");

    assert_eq!(hello_res["protocol"], 2);
    assert_eq!(hello_res["coreVersion"], CORE_VERSION);
    assert_eq!(
        hello_res["capabilities"],
        json!([
            "sharedBuild",
            "sharedSerial",
            "sharedObserve",
            "journal",
            "leases"
        ])
    );

    // Verify valid backup migrated, tampered backup skipped, trusted project canonicalized, launcher saved.
    let migrated_base = h.home_dir.join("native/stm32/backups").join(&chip_slot);
    assert!(migrated_base.join("20261207-100000/flash.bin").exists());
    assert!(!migrated_base.join("20261207-100001").exists());

    let migrated_trusted: Value = serde_json::from_slice(
        &fs::read(h.home_dir.join("native/stm32/trusted-projects.json"))
            .expect("read migrated trusted-projects.json"),
    )
    .expect("parse migrated trusted-projects.json");
    let canon_proj = fs::canonicalize(&trusted_proj).expect("canonicalize trusted_proj");
    assert_eq!(
        migrated_trusted["projects"],
        json!([canon_proj.to_string_lossy()])
    );
    assert!(h.home_dir.join("launchers/nodu.json").exists());

    assert_eq!(
        client.request("ping", json!({})).expect("ping")["pong"],
        true
    );
    client.close();
    h.shutdown();
}

#[test]
fn single_instance_recovers_stale_socket_sets_0600_and_preserves_live_owner() {
    let sidecar = "#!/usr/bin/env python3\nimport sys\nfor _ in sys.stdin:\n    pass\n";
    let temp = tempfile::tempdir().expect("tempdir");
    let home_dir = temp.path().join("shared-lock-test");
    fs::create_dir_all(&home_dir).expect("mkdir home");
    let sock_addr = endpoint_for_home(&home_dir).expect("endpoint_for_home");

    // Create a stale Unix socket file whose listener has already dropped (`ECONNREFUSED`).
    {
        let _dead_listener = UnixListener::bind(&sock_addr).expect("bind temporary socket");
    }
    assert!(
        fs::symlink_metadata(&sock_addr).is_ok(),
        "stale socket file remains on disk after UnixListener drop"
    );

    let core_dir = temp.path().join("core");
    let res_dir = temp.path().join("res");
    let tk_dir = temp.path().join("tk");
    let bin_path = temp.path().join("bin");
    copy_embedded_core(&core_dir);
    fs::create_dir_all(&res_dir).expect("mkdir res");
    write_executable_script(&bin_path, sidecar);
    common::create_toolkit_dir(&tk_dir, "builtin", &standard_fake_openocd_script(None));

    let cfg = nodu_coordinator::CoordinatorConfig::new(&core_dir, &bin_path, &tk_dir, &res_dir)
        .with_home_dir(&home_dir);

    let first = Coordinator::start(cfg.clone())
        .expect("recover stale socket")
        .expect("bind first coordinator");
    let mode = fs::symlink_metadata(first.endpoint())
        .expect("stat bound socket")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "coordinator socket must have 0600 permissions");

    // Starting a second instance while `first` is alive must detect live socket and return `Ok(None)`.
    let second = Coordinator::start(cfg.clone()).expect("probe live coordinator");
    assert!(
        second.is_none(),
        "second coordinator must yield to live instance"
    );
    assert!(
        fs::symlink_metadata(first.endpoint()).is_ok(),
        "live socket must never be unlinked by competing startup"
    );

    let client = TestClient::connect_desktop(first.endpoint(), &cfg, "nodu");
    client.close();
    first.shutdown();
}

#[test]
fn sidecar_crash_fails_inflight_requests_with_outcome_unknown() {
    let crashing_sidecar = r#"#!/usr/bin/env python3
import json, os, sys, time
for line in sys.stdin:
    req = json.loads(line)
    m = req["method"]
    if m == "listPorts":
        sys.stdout.write(json.dumps({"id": req["id"], "result": [{"path": "/dev/cu.fake"}]}) + "\n")
        sys.stdout.flush()
    elif m == "openMonitor":
        sys.stdout.write(json.dumps({"id": req["id"], "result": {"open": True}}) + "\n")
        sys.stdout.flush()
    elif m == "observeOpen":
        sys.stdout.write(json.dumps({"id": req["id"], "result": {"session": "o-crash", "state": "running", "port": "swd"}}) + "\n")
        sys.stdout.flush()
    elif m == "crashNow":
        time.sleep(0.05)
        os._exit(1)
"#;
    let h = TestHarness::start_with_scripts(crashing_sidecar, &standard_fake_openocd_script(None));
    let proj = h.temp.path().join("proj");
    fs::create_dir_all(&proj).expect("mkdir proj");

    let c = h.connect_desktop("nodu");
    c.request(
        "openMonitor",
        json!({ "port": "/dev/cu.fake", "baud": 115_200 }),
    )
    .expect("openMonitor");
    c.request(
        "observeOpen",
        json!({ "path": proj.to_string_lossy(), "expressions": ["x"] }),
    )
    .expect("observeOpen");

    let err = c
        .request("crashNow", json!({}))
        .expect_err("sidecar crash must reject inflight request");
    assert_eq!(err.code, "outcomeUnknown");

    c.wait_for_event(std::time::Duration::from_secs(3), |e| {
        e.event == "observe.state" && e.data["session"] == "o-crash" && e.data["state"] == "closed"
    });
    c.wait_for_event(std::time::Duration::from_secs(3), |e| {
        e.event == "monitor.state" && e.data["state"] == "disconnected"
    });

    c.close();
    h.shutdown();
}

#[test]
fn editor_lease_ack_stale_generation_base64_config_and_idle_shutdown() {
    use base64::Engine as _;
    use nodu_coordinator::CoordinatorConfig;
    use std::time::Duration;

    let sidecar = "#!/usr/bin/env python3\nimport sys\nfor _ in sys.stdin:\n    pass\n";
    let temp = tempfile::tempdir().expect("tempdir");
    let home_dir = temp.path().join("idle-home");
    let core_dir = temp.path().join("core");
    let res_dir = temp.path().join("res");
    let tk_dir = temp.path().join("tk");
    let bin_path = temp.path().join("bin");
    let proj_dir = temp.path().join("proj");

    copy_embedded_core(&core_dir);
    fs::create_dir_all(&res_dir).expect("mkdir res");
    fs::create_dir_all(&proj_dir).expect("mkdir proj");
    write_executable_script(&bin_path, sidecar);
    common::create_toolkit_dir(&tk_dir, "builtin", &standard_fake_openocd_script(None));

    // Verify `CoordinatorConfig::from_base64` parses the full `client.cjs` payload shape (including extra client keys).
    let b64 = base64::engine::general_purpose::STANDARD.encode(
        serde_json::to_vec(&json!({
            "binary": bin_path.to_string_lossy(),
            "toolkit": tk_dir.to_string_lossy(),
            "resources": res_dir.to_string_lossy(),
            "app": "nodu",
            "role": "desktop",
            "autostart": true,
        }))
        .expect("wire json"),
    );
    let cfg = CoordinatorConfig::from_base64(&core_dir, &b64)
        .expect("decode base64 config")
        .with_home_dir(&home_dir)
        .with_idle_timeout(Duration::from_millis(600));

    let serve_cfg = cfg.clone();
    let server_thread = std::thread::spawn(move || Coordinator::serve(serve_cfg));

    let sock_addr = endpoint_for_home(&home_dir).expect("endpoint");
    for _ in 0..50 {
        if fs::symlink_metadata(&sock_addr).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }

    let nodu = TestClient::connect_desktop(&sock_addr, &cfg, "nodu");
    let dacir = TestClient::connect_desktop(&sock_addr, &cfg, "dacir");
    let proj_str = proj_dir.to_string_lossy().into_owned();

    // Register two editors (`nodu` and `dacir`) on `proj`.
    nodu.request(
        "editorPulse",
        json!({ "path": proj_str, "clientId": "ed-nodu", "generation": 2, "dirty": [] }),
    )
    .expect("nodu pulse");
    // Older generation is rejected with `staleEditor`.
    assert_eq!(
        nodu.request(
            "editorPulse",
            json!({ "path": proj_str, "clientId": "ed-nodu", "generation": 1, "dirty": [] }),
        )
        .expect_err("older generation")
        .code,
        "staleEditor"
    );
    dacir
        .request(
            "editorPulse",
            json!({ "path": proj_str, "clientId": "ed-dacir", "generation": 1, "dirty": [] }),
        )
        .expect("dacir pulse");

    let now = u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(0);
    nodu.request(
        "reserveEditors",
        json!({ "path": proj_str, "leaseId": "L-1", "expiresAt": now + 8_000 }),
    )
    .expect("reserveEditors");

    // Before both editors ACK `L-1`, `assertEditorLease` fails with `editorLeaseExpired`.
    assert_eq!(
        nodu.request(
            "assertEditorLease",
            json!({ "path": proj_str, "leaseId": "L-1" }),
        )
        .expect_err("unacked lease")
        .code,
        "editorLeaseExpired"
    );

    // Both editors ACK `L-1` with `ready: true, dirty: []`.
    for (c, cid, g) in [(&nodu, "ed-nodu", 2_u64), (&dacir, "ed-dacir", 1_u64)] {
        c.request(
            "editorPulse",
            json!({
                "path": proj_str,
                "clientId": cid,
                "generation": g,
                "dirty": [],
                "leaseId": "L-1",
                "ready": true,
            }),
        )
        .expect("ack pulse");
    }
    let prot = nodu
        .request(
            "assertEditorLease",
            json!({ "path": proj_str, "leaseId": "L-1" }),
        )
        .expect("acked assertEditorLease");
    assert_eq!(prot["ready"], true);
    assert_eq!(prot["registered"], 2);

    nodu.request(
        "releaseEditors",
        json!({ "path": proj_str, "leaseId": "L-1" }),
    )
    .expect("releaseEditors");

    // Disconnect all clients and verify `Coordinator::serve` auto-exits cleanly after `idle_timeout`!
    nodu.close();
    dacir.close();
    server_thread
        .join()
        .expect("server thread join")
        .expect("Coordinator::serve exits cleanly on idle");
}
