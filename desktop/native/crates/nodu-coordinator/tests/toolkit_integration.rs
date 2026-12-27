// SPDX-License-Identifier: MIT
//! 1:1 port of `test/workbench-integration-toolkit.cjs`: project toolkit switching, seed handshake
//! stability, busy exclusions, maintenance lease ownership & disconnect release, simultaneous
//! multi-project calls, and strict manifest traversal/symlink defenses.

mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use common::{
    TestClient, TestHarness, create_toolkit_dir, node_platform_arch, standard_fake_openocd_script,
};
use nodu_coordinator::sha256_hex;
use serde_json::{Value, json};

fn now_ms() -> u64 {
    u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(0)
}

struct ToolkitFixture {
    harness: TestHarness,
    calls_file: PathBuf,
    project_a: PathBuf,
    project_b: PathBuf,
    alternate_digest: String,
}

impl ToolkitFixture {
    fn setup() -> Self {
        let calls_tmp = tempfile::NamedTempFile::new().expect("calls tempfile");
        let calls_file = calls_tmp.keep().expect("persist calls file").1;
        let sidecar = format!(
            r#"#!/usr/bin/env python3
import json, os, sys, threading, time

toolkit = os.environ["NODU_STM32_TOOLKIT"]
version = json.loads(open(os.path.join(toolkit, "toolkit.json"), encoding="utf-8").read())["version"]
calls_path = {:?}
out_lock = threading.Lock()

def handle(req):
    m = req["method"]
    args = req.get("args", {{}})
    with open(calls_path, "a", encoding="utf-8") as f:
        f.write(m + "\n")
    res = {{"ok": True, "startupToolkit": version}}
    if m == "openProject":
        res = {{
            "path": args.get("path"),
            "trusted": True,
            "chip": {{"id": "STM32F103C8Tx"}},
            "currentBuild": {{"bundle": "{}"}},
            "buildStale": False,
            "toolkit": {{"root": toolkit, "version": version}},
            "startupToolkit": version,
        }}
    elif m == "listProbes":
        res = [{{"id": "TESTSTLINK", "serial": "TESTSTLINK"}}]
    elif m == "listPorts":
        res = [{{"path": "/dev/nodu-fixture"}}]
    elif m == "identify":
        res = {{"matches": None, "readProtected": False, "uid": "test-uid", "startupToolkit": version}}
    if m == "build":
        time.sleep(0.35)
    with out_lock:
        sys.stdout.write(json.dumps({{"id": req["id"], "result": res}}) + "\n")
        sys.stdout.flush()

threads = []
for line in sys.stdin:
    req = json.loads(line)
    t = threading.Thread(target=handle, args=(req,), daemon=True)
    t.start()
    threads.append(t)
"#,
            calls_file.to_string_lossy(),
            "a".repeat(64)
        );

        let ocd_script = standard_fake_openocd_script(None);
        let harness = TestHarness::start_with_scripts(&sidecar, &ocd_script);
        let project_a = harness.temp.path().join("a");
        let project_b = harness.temp.path().join("b");
        fs::create_dir_all(&project_a).expect("mkdir a");
        fs::create_dir_all(&project_b).expect("mkdir b");

        let alternate_digest =
            Self::install_cached_toolkit(&harness.home_dir, "alternate", &ocd_script, None);
        Self::select_project_toolkit(&project_b, &alternate_digest);

        Self {
            harness,
            calls_file,
            project_a,
            project_b,
            alternate_digest,
        }
    }

    fn install_cached_toolkit(
        home_dir: &Path,
        version: &str,
        ocd_script: &str,
        override_files: Option<Value>,
    ) -> String {
        let staging = tempfile::tempdir().expect("staging toolkit");
        let _ = create_toolkit_dir(staging.path(), version, ocd_script);
        if let Some(files_val) = override_files {
            let (platform, arch) = node_platform_arch();
            let custom = json!({
                "schema": 1,
                "id": "nodu-stm32-toolkit",
                "version": version,
                "platform": platform,
                "hostArch": arch,
                "files": files_val,
            });
            fs::write(
                staging.path().join("toolkit.json"),
                serde_json::to_vec(&custom).expect("custom manifest"),
            )
            .expect("write custom toolkit.json");
        }
        let manifest_bytes = fs::read(staging.path().join("toolkit.json")).expect("read manifest");
        let digest = sha256_hex(&manifest_bytes);
        let dest = home_dir.join("toolkits").join(&digest);
        fs::create_dir_all(dest.parent().expect("toolkits parent")).expect("mkdir toolkits");
        fs::rename(staging.keep(), &dest).expect("move cached toolkit into place");
        digest
    }

    fn select_project_toolkit(project: &Path, digest: &str) {
        fs::create_dir_all(project.join(".nodu")).expect("mkdir .nodu");
        fs::write(
            project.join(".nodu/toolkit-selection.json"),
            serde_json::to_vec(&json!({
                "schema": 1,
                "digest": digest,
                "history": [],
            }))
            .expect("selection json"),
        )
        .expect("write toolkit-selection.json");
    }

    fn wait_for_sidecar_call(&self, method: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let text = fs::read_to_string(&self.calls_file).unwrap_or_default();
            if text.lines().any(|l| l == method) {
                return;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {method}");
            thread::sleep(Duration::from_millis(15));
        }
    }

    fn connect(&self) -> TestClient {
        self.harness.connect_desktop("nodu")
    }

    fn shutdown(self) {
        let _ = fs::remove_file(&self.calls_file);
        self.harness.shutdown();
    }
}

#[test]
fn switches_native_toolkit_and_keeps_seed_handshake_stable() {
    let f = ToolkitFixture::setup();
    let first = f.connect();
    let second = f.connect();
    let pa = f.project_a.to_string_lossy().into_owned();
    let pb = f.project_b.to_string_lossy().into_owned();

    assert_eq!(
        first
            .request("openProject", json!({ "path": pa }))
            .expect("open A")["startupToolkit"],
        "builtin"
    );
    assert_eq!(
        second
            .request("openProject", json!({ "path": pb }))
            .expect("open B")["startupToolkit"],
        "alternate"
    );

    // A newly connecting client still passes `hello` using the seed builtin toolkit digest!
    let late = f.connect();
    assert_eq!(
        late.request("openProject", json!({ "path": pb }))
            .expect("late open B")["startupToolkit"],
        "alternate"
    );
    assert_eq!(
        first
            .request("openProject", json!({ "path": pa }))
            .expect("switch back to A")["startupToolkit"],
        "builtin"
    );

    first.close();
    second.close();
    late.close();
    f.shutdown();
}

#[test]
fn toolkit_switch_excludes_build_monitor_debug_and_editor_leases() {
    let f = ToolkitFixture::setup();
    let first = f.connect();
    let second = f.connect();
    let pa = f.project_a.to_string_lossy().into_owned();
    let pb = f.project_b.to_string_lossy().into_owned();

    first
        .request("openProject", json!({ "path": pa }))
        .expect("open A");

    // 1. In-flight build blocks toolkit switch.
    let building = first.send_async("build", json!({ "path": pa }));
    f.wait_for_sidecar_call("build");
    assert_eq!(
        second
            .request("openProject", json!({ "path": pb }))
            .expect_err("switch blocked during build")
            .code,
        "toolkitBusy"
    );
    building
        .recv_timeout(Duration::from_secs(5))
        .expect("build finishes")
        .expect("build ok");

    // 2. Active serial monitor blocks toolkit switch.
    first
        .request(
            "openMonitor",
            json!({ "port": "/dev/nodu-fixture", "baud": 115_200 }),
        )
        .expect("openMonitor");
    assert_eq!(
        second
            .request("openProject", json!({ "path": pb }))
            .expect_err("switch blocked during serial monitor")
            .code,
        "toolkitBusy"
    );
    first
        .request("closeMonitor", json!({}))
        .expect("closeMonitor");

    // 3. Active editor protection lease blocks toolkit switch.
    first
        .request(
            "reserveEditors",
            json!({ "path": pa, "leaseId": "test-edit", "expiresAt": now_ms() + 8_000 }),
        )
        .expect("reserveEditors");
    assert_eq!(
        second
            .request("openProject", json!({ "path": pb }))
            .expect_err("switch blocked during editor lease")
            .code,
        "toolkitBusy"
    );
    first
        .request(
            "releaseEditors",
            json!({ "path": pa, "leaseId": "test-edit" }),
        )
        .expect("releaseEditors");

    // 4. Active halting debug lease blocks toolkit switch.
    first
        .request(
            "editorPulse",
            json!({ "path": pa, "generation": 1, "dirty": [] }),
        )
        .expect("editorPulse");
    let debug = first
        .request("debugAcquire", json!({ "path": pa }))
        .expect("debugAcquire");
    assert_eq!(
        second
            .request("openProject", json!({ "path": pb }))
            .expect_err("switch blocked during debug")
            .code,
        "toolkitBusy"
    );
    first
        .request("debugRelease", json!({ "sessionId": debug["sessionId"] }))
        .expect("debugRelease");

    // Once all leases/sessions are idle, toolkit switch succeeds.
    assert_eq!(
        second
            .request("openProject", json!({ "path": pb }))
            .expect("switch to alternate")["startupToolkit"],
        "alternate"
    );

    first.close();
    second.close();
    f.shutdown();
}

#[test]
fn toolkit_maintenance_excludes_requests_enforces_ownership_and_releases_on_disconnect() {
    let f = ToolkitFixture::setup();
    let first = f.connect();
    let second = f.connect();
    let pa = f.project_a.to_string_lossy().into_owned();
    let pb = f.project_b.to_string_lossy().into_owned();

    first
        .request("openProject", json!({ "path": pa }))
        .expect("open A");
    let lease = first
        .request(
            "toolkitMaintenance",
            json!({ "digest": f.alternate_digest }),
        )
        .expect("acquire maintenance");
    let token = lease["token"].as_str().expect("token").to_owned();

    assert_eq!(
        second
            .request("openProject", json!({ "path": pa }))
            .expect_err("requests blocked during maintenance")
            .code,
        "toolkitBusy"
    );
    assert_eq!(
        second
            .request("toolkitMaintenanceRelease", json!({ "token": token }))
            .expect_err("non-owner cannot release maintenance")
            .code,
        "toolkitAccess"
    );
    first
        .request("toolkitMaintenanceRelease", json!({ "token": token }))
        .expect("owner releases maintenance");

    assert_eq!(
        second
            .request("openProject", json!({ "path": pa }))
            .expect("open A after maintenance")["startupToolkit"],
        "builtin"
    );

    // Re-acquire maintenance and disconnect owner -> automatically released!
    first
        .request(
            "toolkitMaintenance",
            json!({ "digest": f.alternate_digest }),
        )
        .expect("re-acquire maintenance");
    first.close();
    thread::sleep(Duration::from_millis(120));

    assert_eq!(
        second
            .request("openProject", json!({ "path": pb }))
            .expect("open B after owner disconnect")["startupToolkit"],
        "alternate"
    );

    second.close();
    f.shutdown();
}

#[test]
fn simultaneous_different_project_calls_never_reuse_wrong_toolkit() {
    let f = ToolkitFixture::setup();
    let first = f.connect();
    let pa = f.project_a.to_string_lossy().into_owned();
    let pb = f.project_b.to_string_lossy().into_owned();

    for _ in 0..8 {
        let rx_a = first.send_async("openProject", json!({ "path": pa }));
        let rx_b = first.send_async("openProject", json!({ "path": pb }));
        let res_a = rx_a.recv_timeout(Duration::from_secs(5)).expect("rx_a");
        let res_b = rx_b.recv_timeout(Duration::from_secs(5)).expect("rx_b");

        match res_a {
            Ok(val) => assert_eq!(val["startupToolkit"], "builtin"),
            Err(err) => assert_eq!(err.code, "toolkitBusy"),
        }
        match res_b {
            Ok(val) => assert_eq!(val["startupToolkit"], "alternate"),
            Err(err) => assert_eq!(err.code, "toolkitBusy"),
        }
    }

    first.close();
    f.shutdown();
}

#[test]
fn unvalidated_cached_manifests_reject_traversal_empty_files_and_symlinks() {
    let f = ToolkitFixture::setup();
    let first = f.connect();
    let second = f.connect();
    let pa = f.project_a.to_string_lossy().into_owned();
    let pb = f.project_b.to_string_lossy().into_owned();
    let ocd_script = standard_fake_openocd_script(None);

    // 1. Path traversal `../outside`
    let traversal = ToolkitFixture::install_cached_toolkit(
        &f.harness.home_dir,
        "traversal",
        &ocd_script,
        Some(json!([{ "path": "../outside", "size": 1, "sha256": sha256_hex(b"x") }])),
    );
    ToolkitFixture::select_project_toolkit(&f.project_b, &traversal);
    assert_eq!(
        second
            .request("openProject", json!({ "path": pb }))
            .expect_err("traversal rejected")
            .code,
        "toolkitManifest"
    );

    // 2. Empty `files: []`
    let empty = ToolkitFixture::install_cached_toolkit(
        &f.harness.home_dir,
        "empty",
        &ocd_script,
        Some(json!([])),
    );
    ToolkitFixture::select_project_toolkit(&f.project_b, &empty);
    let empty_err = second
        .request("openProject", json!({ "path": pb }))
        .expect_err("empty files rejected");
    assert_eq!(empty_err.code, "toolkitManifest");

    // 3. Symlinked executable inside toolkit
    let linked =
        ToolkitFixture::install_cached_toolkit(&f.harness.home_dir, "linked", &ocd_script, None);
    let exe_in_tk = f
        .harness
        .home_dir
        .join("toolkits")
        .join(&linked)
        .join("openocd/bin/openocd");
    let outside_exe = f.harness.temp.path().join("outside-executable");
    fs::rename(&exe_in_tk, &outside_exe).expect("move executable outside");
    symlink(&outside_exe, &exe_in_tk).expect("symlink executable back");
    ToolkitFixture::select_project_toolkit(&f.project_b, &linked);
    let sym_err = second
        .request("openProject", json!({ "path": pb }))
        .expect_err("symlink member rejected");
    assert_eq!(sym_err.code, "toolkitPath");

    // Builtin toolkit remains healthy after rejected switches.
    assert_eq!(
        first
            .request("openProject", json!({ "path": pa }))
            .expect("builtin still works")["startupToolkit"],
        "builtin"
    );

    first.close();
    second.close();
    f.shutdown();
}

#[test]
fn toolkit_packaged_switch_rollback_and_same_digest_repair_change_the_live_root() {
    let mut f = ToolkitFixture::setup();
    // Restart the isolated coordinator with a fresh handshake for the released manifest.
    f.harness.handle.shutdown();
    let seed = &f.harness.builtin_toolkit_dir;
    let manifest_file = seed.join("toolkit.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&manifest_file).unwrap()).unwrap();
    manifest["profile"] = json!("release");
    manifest["builtinStorage"] = json!("in-place");
    manifest["sourceDelivery"] = json!("external-offer");
    let bytes = serde_json::to_vec(&manifest).unwrap();
    fs::write(&manifest_file, &bytes).unwrap();
    let digest = sha256_hex(&bytes);
    f.harness.builtin_digest.clone_from(&digest);
    f.harness.handle = nodu_coordinator::Coordinator::start(f.harness.config.clone())
        .unwrap()
        .expect("fresh coordinator");
    let first = f.connect();
    let second = f.connect();
    let open = |client: &TestClient, project: &Path| {
        client
            .request("openProject", json!({"path":project}))
            .unwrap()["toolkit"]["root"]
            .clone()
    };
    let snapshots = f.harness.home_dir.join("toolkits");
    let repaired = snapshots.join(&digest);
    assert_eq!(open(&first, &f.project_a), json!(seed));
    assert_eq!(
        open(&second, &f.project_b),
        json!(snapshots.join(&f.alternate_digest))
    );
    assert_eq!(open(&first, &f.project_a), json!(seed));
    assert!(!repaired.exists());

    let lease = first
        .request("toolkitMaintenance", json!({"digest":digest}))
        .unwrap();
    let member = "openocd/bin/openocd";
    fs::create_dir_all(repaired.join("openocd/bin")).unwrap();
    fs::copy(&manifest_file, repaired.join("toolkit.json")).unwrap();
    fs::copy(seed.join(member), repaired.join(member)).unwrap();
    fs::write(seed.join(member), b"damaged").unwrap();
    first
        .request("toolkitMaintenanceRelease", json!({"token":lease["token"]}))
        .unwrap();
    assert_eq!(open(&second, &f.project_a), json!(repaired));
    assert_eq!(
        open(&first, &f.project_b),
        json!(snapshots.join(&f.alternate_digest))
    );
    assert_eq!(open(&second, &f.project_a), json!(repaired));
    assert_eq!(fs::read(seed.join(member)).unwrap(), b"damaged");
    first.close();
    second.close();
    f.shutdown();
}
