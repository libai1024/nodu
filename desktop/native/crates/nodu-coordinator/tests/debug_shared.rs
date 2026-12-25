// SPDX-License-Identifier: MIT
//! 1:1 port of `test/workbench-debug-shared.cjs`, plus multi-chip OpenOCD target resolution,
//! port-conflict bounded retry, and debug lease heartbeat expiration tests.

mod common;

use std::fs;
use std::net::TcpListener;
use std::thread;
use std::time::Duration;

use common::{TestHarness, standard_fake_openocd_script};
use serde_json::json;

fn now_ms() -> u64 {
    u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(0)
}

#[test]
fn shared_debug_owns_openocd_excludes_other_clients_and_releases_on_disconnect() {
    let sidecar = format!(
        r#"#!/usr/bin/env python3
import json, sys
for line in sys.stdin:
    req = json.loads(line)
    m = req["method"]
    res = {{"ok": True}}
    if m == "openProject":
        res = {{
            "trusted": True,
            "chip": {{"id": "STM32F103C8Tx"}},
            "currentBuild": {{"bundle": "{}"}},
            "buildStale": False,
        }}
    elif m == "listProbes":
        res = [{{"id": "TESTSTLINK", "serial": "TESTSTLINK"}}]
    elif m == "identify":
        res = {{"matches": None, "readProtected": False, "uid": "test-uid"}}
    sys.stdout.write(json.dumps({{"id": req["id"], "result": res}}) + "\n")
    sys.stdout.flush()
"#,
        "a".repeat(64)
    );
    let temp_log = tempfile::NamedTempFile::new().expect("temp ocd log");
    let ocd_log = temp_log.path().to_path_buf();
    let h =
        TestHarness::start_with_scripts(&sidecar, &standard_fake_openocd_script(Some(&ocd_log)));

    let project = h.temp.path().join("project");
    fs::create_dir_all(&project).expect("mkdir project");
    let proj_str = project.to_string_lossy().into_owned();

    let first = h.connect_desktop("nodu");
    let second = h.connect_desktop("nodu");

    first
        .request(
            "editorPulse",
            json!({ "path": proj_str, "generation": 1, "dirty": [] }),
        )
        .expect("editorPulse 1");

    let lease = first
        .request("debugAcquire", json!({ "path": proj_str }))
        .expect("debugAcquire succeeds");
    let session_id = lease["sessionId"]
        .as_str()
        .expect("sessionId string")
        .to_owned();
    assert!(lease["port"].as_u64().unwrap_or(0) > 0);
    assert_eq!(lease["identity"]["uid"], "test-uid");

    assert_eq!(
        second
            .request("debugAcquire", json!({ "path": proj_str }))
            .expect_err("second debugAcquire blocked")
            .code,
        "deviceBusy"
    );
    assert_eq!(
        second
            .request("identify", json!({ "path": proj_str, "method": "stlink" }),)
            .expect_err("identify blocked during debug")
            .code,
        "debugBusy"
    );
    assert_eq!(
        second
            .request("build", json!({ "path": proj_str }))
            .expect_err("build blocked during debug")
            .code,
        "debugBusy"
    );
    assert_eq!(
        second
            .request(
                "reserveEditors",
                json!({ "path": proj_str, "leaseId": "edit", "expiresAt": now_ms() + 8_000 }),
            )
            .expect_err("reserveEditors blocked during debug")
            .code,
        "editorBusy"
    );
    assert_eq!(
        second
            .request("debugRelease", json!({ "sessionId": session_id }))
            .expect_err("non-owner debugRelease blocked")
            .code,
        "debugSession"
    );

    assert_eq!(
        first
            .request("debugHeartbeat", json!({ "sessionId": session_id }))
            .expect("heartbeat")["active"],
        true
    );
    assert_eq!(
        first
            .request("debugRelease", json!({ "sessionId": session_id }))
            .expect("release")["released"],
        true
    );

    // Verify Tcl `resume` + `shutdown` was sent before OpenOCD exited.
    let log_text = fs::read_to_string(&ocd_log).expect("read ocd log");
    assert!(log_text.contains("TCL resume"), "log: {log_text}");
    assert!(log_text.contains("TCL shutdown"), "log: {log_text}");

    // Re-acquire and verify client disconnect automatically releases the debug session.
    first
        .request(
            "editorPulse",
            json!({ "path": proj_str, "generation": 2, "dirty": [] }),
        )
        .expect("editorPulse 2");
    let again = first
        .request("debugAcquire", json!({ "path": proj_str }))
        .expect("second debugAcquire");
    let again_id = again["sessionId"]
        .as_str()
        .expect("again sessionId")
        .to_owned();

    first.close();
    second.wait_for_event(Duration::from_secs(5), |e| {
        e.event == "debug.closed" && e.data["sessionId"] == again_id
    });

    assert_eq!(
        second
            .request("identify", json!({ "path": proj_str, "method": "stlink" }),)
            .expect("identify after disconnect release")["uid"],
        "test-uid"
    );
    assert_eq!(
        second
            .request("debugHeartbeat", json!({ "sessionId": again_id }))
            .expect_err("stale session heartbeat")
            .code,
        "debugSession"
    );

    // Active editor lease blocks `identify` and `configure` until released (`workbench-debug-shared.cjs:64-68`).
    second
        .request(
            "reserveEditors",
            json!({ "path": proj_str, "leaseId": "edit", "expiresAt": now_ms() + 8_000 }),
        )
        .expect("reserveEditors");
    assert_eq!(
        second
            .request("identify", json!({ "path": proj_str, "method": "stlink" }),)
            .expect_err("identify blocked by editor lease")
            .code,
        "editorBusy"
    );
    assert_eq!(
        second
            .request("configure", json!({ "path": proj_str }))
            .expect_err("configure blocked by editor lease")
            .code,
        "editorBusy"
    );
    second
        .request(
            "releaseEditors",
            json!({ "path": proj_str, "leaseId": "edit" }),
        )
        .expect("releaseEditors");
    assert_eq!(
        second
            .request("identify", json!({ "path": proj_str, "method": "stlink" }),)
            .expect("identify after releaseEditors")["uid"],
        "test-uid"
    );

    second.close();
    h.shutdown();
}

#[test]
fn debug_resolves_multichip_targets_and_retries_port_conflicts() {
    let sidecar = r#"#!/usr/bin/env python3
import json, os, sys
for line in sys.stdin:
    req = json.loads(line)
    m = req["method"]
    args = req.get("args", {})
    if m == "openProject":
        chip_file = os.path.join(args["path"], "chip_id.txt")
        chip_id = open(chip_file, encoding="utf-8").read().strip()
        res = {
            "trusted": True,
            "chip": {"id": chip_id},
            "currentBuild": {"bundle": "b" * 64},
            "buildStale": False,
        }
    elif m == "listProbes":
        res = [{"id": "usb:1-4", "serial": "S1"}]
    elif m == "identify":
        res = {"matches": None, "readProtected": False, "uid": "u1"}
    else:
        res = {"ok": True}
    sys.stdout.write(json.dumps({"id": req["id"], "result": res}) + "\n")
    sys.stdout.flush()
"#;
    let state_dir = tempfile::tempdir().expect("temp state dir");
    let conflict_marker = state_dir.path().join("fail-once");
    fs::write(&conflict_marker, b"1").expect("write conflict marker");
    let args_log = state_dir.path().join("ocd_args.log");

    // Fake OpenOCD that fails with `Address already in use` on the very first invocation,
    // verifying bounded port-conflict retry (`Must fix 5`).
    let base_ocd = standard_fake_openocd_script(Some(&args_log));
    let body_ocd = base_ocd.trim_start_matches("#!/usr/bin/env python3\n");
    let retrying_ocd = format!(
        r#"#!/usr/bin/env python3
import os, sys
marker = {:?}
if os.path.exists(marker):
    os.remove(marker)
    sys.stderr.write("Error: couldn't bind gdb to socket: Address already in use\n")
    sys.stderr.flush()
    sys.exit(1)
{body_ocd}"#,
        conflict_marker.to_string_lossy()
    );

    let h = TestHarness::start_with_scripts(sidecar, &retrying_ocd);
    let project = h.temp.path().join("multichip");
    fs::create_dir_all(project.join("chips")).expect("mkdir chips");
    let proj_str = project.to_string_lossy().into_owned();
    let client = h.connect_desktop("nodu");

    for (chip_id, expected_cfg) in [
        ("STM32H743VITx", "target/stm32h7x_dual_bank.cfg"),
        ("STM32G474RETx", "target/stm32g4x.cfg"),
    ] {
        fs::write(project.join("chip_id.txt"), chip_id).expect("write chip_id");
        client
            .request("editorPulse", json!({ "path": proj_str, "dirty": [] }))
            .expect("pulse");
        let lease = client
            .request("debugAcquire", json!({ "path": proj_str }))
            .expect("debugAcquire multichip");
        client
            .request("debugRelease", json!({ "sessionId": lease["sessionId"] }))
            .expect("debugRelease");
        let recorded = fs::read_to_string(&args_log).expect("read args log");
        assert!(
            recorded.contains(expected_cfg),
            "expected {expected_cfg} for {chip_id}, got:\n{recorded}"
        );
    }

    // GD32F303CCTx & GD32F103C8Tx must NEVER implicitly fall back to `target/stm32f1x.cfg`!
    for unverified_gd in ["GD32F303CCTx", "GD32F103C8Tx"] {
        fs::write(&args_log, "").expect("clear args log");
        fs::write(project.join("chip_id.txt"), unverified_gd).expect("write gd chip_id");
        client
            .request("editorPulse", json!({ "path": proj_str, "dirty": [] }))
            .expect("pulse");
        let gd_err = client
            .request("debugAcquire", json!({ "path": proj_str }))
            .expect_err("unverified GD32 without explicit openocdTarget must fail closed");
        assert_eq!(gd_err.code, "debugUnsupported");
        assert!(
            !fs::read_to_string(&args_log)
                .expect("read args log")
                .contains("stm32f1x.cfg"),
            "{unverified_gd} must never launch OpenOCD with stm32f1x.cfg"
        );
    }

    // Also verify shipped `GD32F303CCTx.json` (with `debugUnavailableReason`) fails closed with `debugUnsupported`.
    let shipped_gd303 = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../scope-extension/resources/stm32/chips/GD32F303CCTx.json");
    fs::copy(&shipped_gd303, project.join("chips/GD32F303CCTx.json")).expect("copy GD32F303 json");
    fs::write(project.join("chip_id.txt"), "GD32F303CCTx").expect("set GD32F303");
    client
        .request("editorPulse", json!({ "path": proj_str, "dirty": [] }))
        .expect("pulse");
    let gd303_err = client
        .request("debugAcquire", json!({ "path": proj_str }))
        .expect_err("GD32F303CCTx with debugUnavailableReason must fail closed");
    assert_eq!(gd303_err.code, "debugUnsupported");
    assert!(
        !fs::read_to_string(&args_log)
            .expect("read args log")
            .contains("stm32f1x.cfg")
    );

    // Chip JSON on disk lacking a valid `openocdTarget` (even on STM32F4) must fail closed rather than falling through to builtin prefix table.
    fs::write(
        project.join("chips/STM32F407ZGTx.json"),
        r#"{"id":"STM32F407ZGTx","debugUnavailableReason":"disabled in custom board profile"}"#,
    )
    .expect("write disabled F407 json");
    fs::write(project.join("chip_id.txt"), "STM32F407ZGTx").expect("set disabled F407");
    client
        .request("editorPulse", json!({ "path": proj_str, "dirty": [] }))
        .expect("pulse");
    let f407_disabled = client
        .request("debugAcquire", json!({ "path": proj_str }))
        .expect_err("chip JSON with debugUnavailableReason must fail closed");
    assert_eq!(f407_disabled.code, "debugUnsupported");

    // Custom JSON `chips/CUSTOM_CHIP.json` `openocdTarget` resolution + unsupported fallback.
    fs::write(
        project.join("chips/CUSTOM_CHIP.json"),
        r#"{"openocdTarget":"target/stm32g0x.cfg"}"#,
    )
    .expect("write custom chip json");
    fs::write(project.join("chip_id.txt"), "CUSTOM_CHIP").expect("set custom chip");
    client
        .request("editorPulse", json!({ "path": proj_str, "dirty": [] }))
        .expect("pulse");
    let custom = client
        .request("debugAcquire", json!({ "path": proj_str }))
        .expect("custom chip debugAcquire");
    client
        .request("debugRelease", json!({ "sessionId": custom["sessionId"] }))
        .expect("release custom");

    fs::write(project.join("chip_id.txt"), "UNKNOWN_CHIP_XYZ").expect("set unknown chip");
    client
        .request("editorPulse", json!({ "path": proj_str, "dirty": [] }))
        .expect("pulse");
    let unsupported = client
        .request("debugAcquire", json!({ "path": proj_str }))
        .expect_err("unknown chip must fail closed");
    assert_eq!(unsupported.code, "debugUnsupported");

    let _ = TcpListener::bind("127.0.0.1:0");
    client.close();
    h.shutdown();
}

#[test]
fn debug_heartbeat_expiration_resumes_and_closes_session() {
    let sidecar = r#"#!/usr/bin/env python3
import json, sys
for line in sys.stdin:
    req = json.loads(line)
    m = req["method"]
    if m == "openProject":
        res = {"trusted": True, "chip": {"id": "STM32F407ZGTx"}, "currentBuild": {"bundle": "c" * 64}, "buildStale": False}
    elif m == "listProbes":
        res = [{"id": "TESTSTLINK", "serial": "TESTSTLINK"}]
    elif m == "identify":
        res = {"matches": None, "readProtected": False, "uid": "u407"}
    else:
        res = {"ok": True}
    sys.stdout.write(json.dumps({"id": req["id"], "result": res}) + "\n")
    sys.stdout.flush()
"#;
    let log_file = tempfile::NamedTempFile::new().expect("temp ocd log");
    let h = TestHarness::start_with_options(
        sidecar,
        &standard_fake_openocd_script(Some(log_file.path())),
        Duration::from_millis(220),
    );
    let project = h.temp.path().join("hb-proj");
    fs::create_dir_all(&project).expect("mkdir");
    let proj_str = project.to_string_lossy().into_owned();

    let client = h.connect_desktop("nodu");
    client
        .request("editorPulse", json!({ "path": proj_str, "dirty": [] }))
        .expect("pulse");
    let lease = client
        .request("debugAcquire", json!({ "path": proj_str }))
        .expect("acquire");
    let sid = lease["sessionId"].as_str().expect("sid").to_owned();

    let closed = client.wait_for_event(Duration::from_secs(4), |e| {
        e.event == "debug.closed" && e.data["sessionId"] == sid
    });
    assert_eq!(closed.data["reason"], "调试心跳超时");
    thread::sleep(Duration::from_millis(50));
    let log_text = fs::read_to_string(log_file.path()).expect("read ocd log");
    assert!(log_text.contains("TCL resume"), "log: {log_text}");

    client.close();
    h.shutdown();
}
