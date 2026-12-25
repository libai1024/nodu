// SPDX-License-Identifier: MIT
//! Integration tests for `updateReadiness` introspection and `shutdownIfIdle` graceful drain.

mod common;

use std::fs;
use std::time::{Duration, Instant};

use base64::Engine as _;
use common::{
    TestClient, TestHarness, copy_embedded_core, create_toolkit_dir, standard_fake_openocd_script,
    write_executable_script,
};
use fs2::FileExt as _;
use nodu_coordinator::{
    COORDINATOR_LOCK_FILE, Coordinator, CoordinatorConfig, CoordinatorError,
    UPDATE_MAINTENANCE_SENTINEL_FILE, UpdateBlocker, core_digest, endpoint_for_home, file_hash,
};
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

fn wait_for_file(path: &std::path::Path, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while !path.exists() {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for marker file {}",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn update_readiness_enforces_auth_is_side_effect_free_and_counts_passive_sessions() {
    let sidecar = r#"#!/usr/bin/env python3
import json, sys
for line in sys.stdin:
    req = json.loads(line)
    m = req["method"]
    if m == "listPorts":
        res = [{"path": "/dev/cu.fake-readiness"}]
    elif m == "openMonitor":
        res = {"open": True}
    elif m == "closeMonitor":
        res = {"open": False}
    elif m == "observeOpen":
        res = {
            "session": "o-passive",
            "state": "running",
            "port": "swd",
            "rtt": {"session": "r-passive", "port": "rtt:0"},
        }
    elif m in ("observeClose", "rttClose"):
        res = {"session": req["args"].get("session"), "state": "closed"}
    else:
        res = {"ok": True}
    sys.stdout.write(json.dumps({"id": req["id"], "result": res}) + "\n")
    sys.stdout.flush()
"#;
    let h = TestHarness::start_with_scripts(sidecar, &standard_fake_openocd_script(None));
    let proj = h.temp.path().join("proj-passive");
    fs::create_dir_all(&proj).expect("mkdir proj");
    let proj_str = proj.to_string_lossy().into_owned();

    // 1. Unauthenticated sockets cannot call `updateReadiness` or `shutdownIfIdle`.
    let raw = TestClient::connect_raw(h.handle.endpoint());
    assert_eq!(
        raw.request("updateReadiness", json!({}))
            .expect_err("unauth updateReadiness")
            .code,
        "handshakeRequired"
    );
    assert_eq!(
        raw.request("shutdownIfIdle", json!({}))
            .expect_err("unauth shutdownIfIdle")
            .code,
        "handshakeRequired"
    );
    raw.close();

    // 2. Agent role is forbidden from probing or draining the coordinator.
    let agent = TestClient::connect_with_role(h.handle.endpoint(), &h.config, "nodu-mcp", "agent");
    assert_eq!(
        agent
            .request("updateReadiness", json!({}))
            .expect_err("agent updateReadiness")
            .code,
        "forbidden"
    );
    assert_eq!(
        agent
            .request("shutdownIfIdle", json!({}))
            .expect_err("agent shutdownIfIdle")
            .code,
        "forbidden"
    );
    agent.close();

    // Wait briefly for raw/agent disconnect cleanup so `connectedClients` reflects only `first`.
    let first = h.connect_desktop("nodu");
    let deadline = Instant::now() + Duration::from_secs(2);
    let initial = loop {
        let snap = first
            .request("updateReadiness", json!({}))
            .expect("idle updateReadiness");
        if snap["connectedClients"] == 1 || Instant::now() >= deadline {
            break snap;
        }
        std::thread::sleep(Duration::from_millis(10));
    };

    let expected_lock_path = h.home_dir.join(COORDINATOR_LOCK_FILE);
    assert_eq!(
        initial,
        json!({
            "ready": true,
            "busy": false,
            "blockers": [],
            "activeDebug": false,
            "activeDeviceOperations": 0,
            "connectedClients": 1,
            "observeSessions": 0,
            "serialSessions": 0,
            "editorLeases": 0,
            "coordinatorPid": std::process::id(),
            "lockPath": expected_lock_path,
        })
    );
    assert!(
        !h.home_dir.join("binaries").exists(),
        "updateReadiness must never stage or spawn the sidecar on an idle coordinator"
    );
    let direct_snap = h
        .handle
        .update_readiness()
        .expect("CoordinatorHandle::update_readiness");
    assert!(direct_snap.is_ready());
    assert!(!direct_snap.is_busy());
    assert_eq!(direct_snap.coordinator_pid(), Some(std::process::id()));
    assert_eq!(direct_snap.lock_path(), Some(expected_lock_path.as_path()));

    // 3. Open passive serial monitor, watch+RTT observation, and an editor lease across 2 clients.
    let second = h.connect_desktop("dacir");
    first
        .request(
            "openMonitor",
            json!({ "port": "/dev/cu.fake-readiness", "baud": 115_200 }),
        )
        .expect("openMonitor");
    first
        .request(
            "observeOpen",
            json!({ "path": proj_str, "expressions": ["g_tick"], "rtt": true }),
        )
        .expect("observeOpen");
    second
        .request(
            "reserveEditors",
            json!({ "path": proj_str, "leaseId": "L-passive", "expiresAt": now_ms() + 8_000 }),
        )
        .expect("reserveEditors");

    let with_passive = first
        .request("updateReadiness", json!({}))
        .expect("updateReadiness with passive sessions");
    assert_eq!(with_passive["ready"], true);
    assert_eq!(with_passive["busy"], false);
    assert_eq!(with_passive["blockers"], json!([]));
    assert_eq!(with_passive["activeDebug"], false);
    assert_eq!(with_passive["activeDeviceOperations"], 0);
    assert_eq!(with_passive["connectedClients"], 2);
    assert_eq!(with_passive["serialSessions"], 1);
    assert_eq!(with_passive["observeSessions"], 2);
    assert_eq!(with_passive["editorLeases"], 1);

    first.close();
    second.close();
    h.shutdown();
}

#[test]
fn halting_debug_blocks_update_readiness_and_refuses_shutdown_without_disturbing_sessions() {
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
        res = [{{"id": "DBGPROBE1", "serial": "DBGPROBE1"}}]
    elif m == "identify":
        res = {{"matches": None, "readProtected": False, "uid": "dbg-uid"}}
    elif m == "listPorts":
        res = [{{"path": "/dev/cu.dbg-serial"}}]
    elif m == "openMonitor":
        res = {{"open": True}}
    elif m == "closeMonitor":
        res = {{"open": False}}
    sys.stdout.write(json.dumps({{"id": req["id"], "result": res}}) + "\n")
    sys.stdout.flush()
"#,
        "d".repeat(64)
    );
    let temp_log = tempfile::NamedTempFile::new().expect("temp ocd log");
    let ocd_log = temp_log.path().to_path_buf();
    let h =
        TestHarness::start_with_scripts(&sidecar, &standard_fake_openocd_script(Some(&ocd_log)));

    let project = h.temp.path().join("debug-gate-proj");
    fs::create_dir_all(&project).expect("mkdir project");
    let proj_str = project.to_string_lossy().into_owned();

    let debugger_client = h.connect_desktop("nodu");
    let updater_client = h.connect_desktop("nodu");

    debugger_client
        .request(
            "openMonitor",
            json!({ "port": "/dev/cu.dbg-serial", "baud": 115_200 }),
        )
        .expect("openMonitor");
    debugger_client
        .request(
            "editorPulse",
            json!({ "path": proj_str, "generation": 1, "dirty": [] }),
        )
        .expect("editorPulse");
    let lease = debugger_client
        .request("debugAcquire", json!({ "path": proj_str }))
        .expect("debugAcquire");
    let session_id = lease["sessionId"].as_str().expect("sessionId").to_owned();

    // 1. `updateReadiness` reports `ready: false`, `busy: true`, `blockers: ["debug_active"]`.
    let readiness = updater_client
        .request("updateReadiness", json!({}))
        .expect("updateReadiness during debug");
    assert_eq!(readiness["ready"], false);
    assert_eq!(readiness["busy"], true);
    assert_eq!(readiness["blockers"], json!(["debug_active"]));
    assert_eq!(readiness["activeDebug"], true);
    assert_eq!(readiness["serialSessions"], 1);
    assert_eq!(
        h.handle.update_readiness().expect("handle").blockers(),
        &[UpdateBlocker::DebugActive]
    );

    // 2. `shutdownIfIdle` refuses with `coordinatorBusy` and leaves OpenOCD & serial completely untouched.
    let err = updater_client
        .request("shutdownIfIdle", json!({}))
        .expect_err("shutdownIfIdle must refuse while halting debug is active");
    assert_eq!(err.code, "coordinatorBusy");
    let detail = err.detail.expect("structured busy detail");
    assert_eq!(detail["accepted"], false);
    assert_eq!(detail["draining"], false);
    assert_eq!(detail["ready"], false);
    assert_eq!(detail["busy"], true);
    assert_eq!(detail["blockers"], json!(["debug_active"]));
    assert_eq!(detail["activeDebug"], true);

    let log_so_far = fs::read_to_string(&ocd_log).expect("read ocd log");
    assert!(
        !log_so_far.contains("TCL shutdown") && !log_so_far.contains("EXIT"),
        "refused shutdownIfIdle must not touch running OpenOCD: {log_so_far}"
    );
    assert_eq!(
        debugger_client
            .request("debugHeartbeat", json!({ "sessionId": session_id }))
            .expect("heartbeat still active")["active"],
        true
    );
    assert_eq!(
        debugger_client
            .request("monitorStatus", json!({}))
            .expect("serial monitor still open")["state"],
        "open"
    );

    // 3. Once `debugRelease` ends halting debug, `updateReadiness` returns to `ready: true`.
    debugger_client
        .request("debugRelease", json!({ "sessionId": session_id }))
        .expect("debugRelease");
    let after_release = updater_client
        .request("updateReadiness", json!({}))
        .expect("updateReadiness after debugRelease");
    assert_eq!(after_release["ready"], true);
    assert_eq!(after_release["busy"], false);
    assert_eq!(after_release["blockers"], json!([]));
    assert_eq!(after_release["activeDebug"], false);
    assert_eq!(after_release["serialSessions"], 1);

    debugger_client.close();
    updater_client.close();
    h.shutdown();
}

#[test]
fn inflight_device_write_serial_tx_and_toolkit_maintenance_block_shutdown_if_idle() {
    let sync_dir = tempfile::tempdir().expect("sync tempdir");
    let flash_entered = sync_dir.path().join("flash.entered");
    let flash_release = sync_dir.path().join("flash.release");
    let tx_entered = sync_dir.path().join("tx.entered");
    let tx_release = sync_dir.path().join("tx.release");

    let sidecar = format!(
        r#"#!/usr/bin/env python3
import json, os, sys, time

FLASH_ENTERED = {:?}
FLASH_RELEASE = {:?}
TX_ENTERED = {:?}
TX_RELEASE = {:?}

for line in sys.stdin:
    req = json.loads(line)
    m = req["method"]
    if m == "flashImage":
        open(FLASH_ENTERED, "w").write("1")
        while not os.path.exists(FLASH_RELEASE):
            time.sleep(0.01)
        res = {{"state": "succeeded", "operationId": req["args"].get("operationId")}}
    elif m == "listPorts":
        res = [{{"path": "/dev/cu.tx-gate"}}]
    elif m == "openMonitor":
        res = {{"open": True}}
    elif m == "closeMonitor":
        res = {{"open": False}}
    elif m == "writeMonitor":
        open(TX_ENTERED, "w").write("1")
        while not os.path.exists(TX_RELEASE):
            time.sleep(0.01)
        res = {{"sent": 2}}
    elif m == "ping":
        res = {{"pong": True}}
    else:
        res = {{"ok": True}}
    sys.stdout.write(json.dumps({{"id": req["id"], "result": res}}) + "\n")
    sys.stdout.flush()
"#,
        flash_entered.to_string_lossy(),
        flash_release.to_string_lossy(),
        tx_entered.to_string_lossy(),
        tx_release.to_string_lossy(),
    );

    let h = TestHarness::start_with_scripts(&sidecar, &standard_fake_openocd_script(None));
    let project = h.temp.path().join("write-gate-proj");
    fs::create_dir_all(&project).expect("mkdir project");
    fs::write(project.join("nodu.json"), br#"{"schema":1}"#).expect("write nodu.json");
    let proj_str = project.to_string_lossy().into_owned();

    let worker_client = h.connect_desktop("nodu");
    let probe_client = h.connect_desktop("nodu");

    worker_client
        .request(
            "editorPulse",
            json!({ "path": proj_str, "generation": 1, "dirty": [] }),
        )
        .expect("clean editorPulse before flashImage");

    // 1. In-flight journaled `flashImage` operation blocks `updateReadiness` & `shutdownIfIdle`.
    let op_id = "a".repeat(32);
    let flash_rx = worker_client.send_async(
        "flashImage",
        json!({
            "projectPath": proj_str,
            "operationId": op_id,
            "method": "stlink",
            "probe": "PROBE1",
        }),
    );
    wait_for_file(&flash_entered, Duration::from_secs(5));

    let op_status = probe_client
        .request("boardStatus", json!({ "operationId": op_id }))
        .expect("boardStatus while running");
    assert_eq!(op_status["state"], "running");

    let during_flash = probe_client
        .request("updateReadiness", json!({}))
        .expect("updateReadiness during flashImage");
    assert_eq!(during_flash["ready"], false);
    assert_eq!(during_flash["busy"], true);
    assert_eq!(during_flash["blockers"], json!(["device_write_active"]));
    assert_eq!(during_flash["activeDeviceOperations"], 1);

    let flash_refused = probe_client
        .request("shutdownIfIdle", json!({}))
        .expect_err("shutdownIfIdle must refuse during flashImage");
    assert_eq!(flash_refused.code, "coordinatorBusy");
    assert_eq!(
        flash_refused.detail.expect("detail")["blockers"],
        json!(["device_write_active"])
    );

    fs::write(&flash_release, b"go").expect("release flashImage");
    let flash_done = flash_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("flashImage response")
        .expect("flashImage succeeded");
    assert_eq!(flash_done["state"], "succeeded");

    // 2. In-flight `writeMonitor` serial transmit blocks `updateReadiness` & `shutdownIfIdle`.
    worker_client
        .request(
            "openMonitor",
            json!({ "port": "/dev/cu.tx-gate", "baud": 115_200 }),
        )
        .expect("openMonitor");
    let payload_b64 = base64::engine::general_purpose::STANDARD.encode(b"AT");
    let tx_rx = worker_client.send_async("writeMonitor", json!({ "data": payload_b64 }));
    wait_for_file(&tx_entered, Duration::from_secs(5));

    let during_tx = probe_client
        .request("updateReadiness", json!({}))
        .expect("updateReadiness during writeMonitor");
    assert_eq!(during_tx["ready"], false);
    assert_eq!(during_tx["busy"], true);
    assert_eq!(during_tx["blockers"], json!(["device_write_active"]));
    assert_eq!(during_tx["activeDeviceOperations"], 1);
    assert_eq!(during_tx["serialSessions"], 1);

    let tx_refused = probe_client
        .request("shutdownIfIdle", json!({}))
        .expect_err("shutdownIfIdle must refuse during serial transmit");
    assert_eq!(tx_refused.code, "coordinatorBusy");

    fs::write(&tx_release, b"go").expect("release writeMonitor");
    let tx_done = tx_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("writeMonitor response")
        .expect("writeMonitor succeeded");
    assert_eq!(tx_done["sent"], 2);

    worker_client
        .request("closeMonitor", json!({}))
        .expect("closeMonitor before toolkitMaintenance");
    worker_client
        .request(
            "editorClose",
            json!({ "path": proj_str, "generation": 1, "dirty": [] }),
        )
        .expect("editorClose");

    // 3. Active `toolkitMaintenance` lease blocks with `"toolkit_switching"` instead of failing `updateReadiness`.
    let maint = worker_client
        .request("toolkitMaintenance", json!({ "digest": h.builtin_digest }))
        .expect("toolkitMaintenance");
    let token = maint["token"].as_str().expect("maintenance token");

    assert_eq!(
        probe_client
            .request("ping", json!({}))
            .expect_err("ordinary RPC blocked during toolkitMaintenance")
            .code,
        "toolkitBusy"
    );
    let during_maint = probe_client
        .request("updateReadiness", json!({}))
        .expect("updateReadiness must remain side-effect-free during toolkitMaintenance");
    assert_eq!(during_maint["ready"], false);
    assert_eq!(during_maint["busy"], true);
    assert_eq!(during_maint["blockers"], json!(["toolkit_switching"]));

    let maint_refused = probe_client
        .request("shutdownIfIdle", json!({}))
        .expect_err("shutdownIfIdle must refuse with coordinatorBusy during toolkitMaintenance");
    assert_eq!(maint_refused.code, "coordinatorBusy");
    assert_eq!(
        maint_refused.detail.expect("detail")["blockers"],
        json!(["toolkit_switching"])
    );

    worker_client
        .request("toolkitMaintenanceRelease", json!({ "token": token }))
        .expect("toolkitMaintenanceRelease");
    let idle_again = probe_client
        .request("updateReadiness", json!({}))
        .expect("idle after toolkitMaintenanceRelease");
    assert_eq!(idle_again["ready"], true);
    assert_eq!(idle_again["blockers"], json!([]));

    worker_client.close();
    probe_client.close();
    h.shutdown();
}

#[test]
fn shutdown_if_idle_drains_passive_sidecars_exits_serve_and_allows_immediate_updated_rebind() {
    let temp = tempfile::tempdir().expect("tempdir");
    let home_dir = temp.path().join("shared-upgrade-home");
    let core_v1 = temp.path().join("core-v1");
    let core_v2 = temp.path().join("core-v2");
    let res_dir = temp.path().join("resources");
    let tk_dir = temp.path().join("toolkit");
    let bin_v1 = temp.path().join("sidecar-v1");
    let bin_v2 = temp.path().join("sidecar-v2");
    let sidecar_v1_exited = temp.path().join("sidecar-v1.exited");
    let proj_dir = temp.path().join("proj");

    copy_embedded_core(&core_v1);
    copy_embedded_core(&core_v2);
    // Mutate `core_v2/profiles.json` so `coreDigest` changes across the simulated update!
    let mut mutated_profiles = fs::read(core_v2.join("profiles.json")).expect("read profiles");
    mutated_profiles.push(b'\n');
    fs::write(core_v2.join("profiles.json"), mutated_profiles).expect("mutate core_v2");
    assert_ne!(
        core_digest(&core_v1).expect("digest v1"),
        core_digest(&core_v2).expect("digest v2"),
        "simulated backend update must have a distinct coreDigest"
    );

    fs::create_dir_all(&res_dir).expect("mkdir res");
    fs::create_dir_all(&proj_dir).expect("mkdir proj");
    create_toolkit_dir(&tk_dir, "builtin", &standard_fake_openocd_script(None));

    let sidecar_script_v1 = format!(
        r#"#!/usr/bin/env python3
import base64, json, sys

EXIT_MARKER = {:?}

for line in sys.stdin:
    req = json.loads(line)
    m = req["method"]
    if m == "listPorts":
        res = [{{"path": "/dev/cu.upgrade-port"}}]
    elif m == "openMonitor":
        res = {{"open": True}}
    elif m == "emitRx":
        payload = base64.b64encode(b"boot ok\n").decode("ascii")
        sys.stdout.write(json.dumps({{"event": "monitor.data", "data": {{"port": "/dev/cu.upgrade-port", "data": payload}}}}) + "\n")
        sys.stdout.flush()
        res = {{"emitted": True}}
    elif m == "observeOpen":
        res = {{"session": "o-drain", "state": "running", "port": "swd"}}
    elif m == "ping":
        res = {{"sidecarVersion": "1.0.0"}}
    else:
        res = {{"ok": True}}
    sys.stdout.write(json.dumps({{"id": req["id"], "result": res}}) + "\n")
    sys.stdout.flush()

open(EXIT_MARKER, "w").write("clean-eof")
"#,
        sidecar_v1_exited.to_string_lossy()
    );
    let sidecar_script_v2 = r#"#!/usr/bin/env python3
import json, sys
for line in sys.stdin:
    req = json.loads(line)
    sys.stdout.write(json.dumps({"id": req["id"], "result": {"sidecarVersion": "2.0.0"}}) + "\n")
    sys.stdout.flush()
"#;
    write_executable_script(&bin_v1, &sidecar_script_v1);
    write_executable_script(&bin_v2, sidecar_script_v2);
    assert_ne!(
        file_hash(&bin_v1).expect("hash bin_v1"),
        file_hash(&bin_v2).expect("hash bin_v2"),
        "simulated native update must have a distinct binary digest"
    );

    let cfg_v1 = CoordinatorConfig::new(&core_v1, &bin_v1, &tk_dir, &res_dir)
        .with_home_dir(&home_dir)
        .with_idle_timeout(Duration::from_secs(60));
    let serve_cfg_v1 = cfg_v1.clone();
    let serve_v1_thread = std::thread::spawn(move || Coordinator::serve(serve_cfg_v1));

    let sock_addr = endpoint_for_home(&home_dir).expect("endpoint_for_home");
    let deadline = Instant::now() + Duration::from_secs(3);
    while fs::symlink_metadata(&sock_addr).is_err() {
        assert!(Instant::now() < deadline, "v1 coordinator socket bind");
        std::thread::sleep(Duration::from_millis(10));
    }

    let client_v1 = TestClient::connect_desktop(&sock_addr, &cfg_v1, "nodu");
    let mon = client_v1
        .request(
            "openMonitor",
            json!({ "port": "/dev/cu.upgrade-port", "baud": 115_200 }),
        )
        .expect("openMonitor v1");
    let serial_session_id = mon["sessionId"]
        .as_str()
        .expect("serial sessionId")
        .to_owned();
    client_v1
        .request("emitRx", json!({}))
        .expect("emitRx marks serial index dirty");
    client_v1.wait_for_event(Duration::from_secs(3), |e| e.event == "monitor.data");
    client_v1
        .request(
            "observeOpen",
            json!({ "path": proj_dir.to_string_lossy(), "expressions": ["x"] }),
        )
        .expect("observeOpen v1");

    // Confirm a v2 client CANNOT connect while v1 coordinator is still owning the endpoint.
    let cfg_v2 =
        CoordinatorConfig::new(&core_v2, &bin_v2, &tk_dir, &res_dir).with_home_dir(&home_dir);
    let mismatch_before_drain = TestClient::connect_raw(&sock_addr)
        .request(
            "hello",
            json!({
                "protocol": nodu_coordinator::PROTOCOL_VERSION,
                "coreDigest": core_digest(&core_v2).expect("core v2"),
                "binary": bin_v2.to_string_lossy(),
                "toolkit": tk_dir.to_string_lossy(),
                "resources": res_dir.to_string_lossy(),
                "app": "nodu",
                "role": "desktop",
            }),
        )
        .expect_err("v2 hello against running v1 coordinator must fail with versionMismatch");
    assert_eq!(mismatch_before_drain.code, "versionMismatch");

    let expected_lock_path = home_dir.join(COORDINATOR_LOCK_FILE);
    {
        let probe_lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&expected_lock_path)
            .expect("open running coordinator.lock");
        assert!(
            probe_lock.try_lock_exclusive().is_err(),
            "running coordinator must hold an exclusive fs2 lock on coordinator.lock"
        );
    }

    // Request `shutdownIfIdle`: passive serial + observe sessions do not block, sidecar drains cleanly,
    // and the listening endpoint + exclusive fs2 lock are already released when the reply returns!
    let drain_reply = client_v1
        .request("shutdownIfIdle", json!({}))
        .expect("shutdownIfIdle succeeds when only passive sessions are open");
    assert_eq!(
        drain_reply,
        json!({
            "accepted": true,
            "draining": true,
            "coordinatorPid": std::process::id(),
            "lockPath": expected_lock_path,
        })
    );

    {
        let probe_lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&expected_lock_path)
            .expect("open drained coordinator.lock");
        probe_lock
            .try_lock_exclusive()
            .expect("coordinator.lock must be unlocked before shutdownIfIdle returns");
        probe_lock.unlock().expect("unlock probe lock");
    }

    // Immediately bind the new v2 coordinator on the EXACT same `home_dir` without any sleep!
    let handle_v2 = Coordinator::start(cfg_v2.clone())
        .expect("start v2 coordinator")
        .expect("v2 coordinator must bind immediately after shutdownIfIdle returns");
    assert_eq!(handle_v2.endpoint(), sock_addr);

    client_v1.close();
    serve_v1_thread
        .join()
        .expect("join v1 serve thread")
        .expect("Coordinator::serve v1 exits cleanly");

    // Verify v1 passive sidecar saw clean EOF and serial index was flushed before shutdown.
    assert!(
        sidecar_v1_exited.exists(),
        "passive v1 sidecar must exit cleanly during shutdownIfIdle"
    );
    let serial_index_path = home_dir
        .join("serial")
        .join(format!("{serial_session_id}.index.json"));
    let serial_index: Value =
        serde_json::from_slice(&fs::read(&serial_index_path).expect("flushed serial index exists"))
            .expect("valid serial index json");
    assert_eq!(serial_index["sessionId"], serial_session_id);
    assert!(serial_index["endOffset"].as_u64().unwrap_or(0) >= 8);

    // Connect a v2 client with the new `coreDigest` and `binary` digest and verify handshake + sidecar v2!
    let client_v2 = TestClient::connect_desktop(handle_v2.endpoint(), &cfg_v2, "nodu");
    let ping_v2 = client_v2.request("ping", json!({})).expect("ping v2");
    assert_eq!(ping_v2["sidecarVersion"], "2.0.0");

    client_v2.close();
    handle_v2.shutdown();
}

#[test]
fn concurrent_admitted_inflight_dispatch_blocks_readiness_and_shutdown_atomically() {
    let sync_dir = tempfile::tempdir().expect("sync tempdir");
    let ping_entered = sync_dir.path().join("ping.entered");
    let ping_release = sync_dir.path().join("ping.release");
    let open_entered = sync_dir.path().join("open.entered");
    let open_release = sync_dir.path().join("open.release");
    let close_entered = sync_dir.path().join("close.entered");
    let close_release = sync_dir.path().join("close.release");

    let sidecar = format!(
        r#"#!/usr/bin/env python3
import json, os, sys, time

PING_ENTERED = {:?}
PING_RELEASE = {:?}
OPEN_ENTERED = {:?}
OPEN_RELEASE = {:?}
CLOSE_ENTERED = {:?}
CLOSE_RELEASE = {:?}

for line in sys.stdin:
    req = json.loads(line)
    m = req["method"]
    if m == "ping":
        open(PING_ENTERED, "w").write("1")
        while not os.path.exists(PING_RELEASE):
            time.sleep(0.01)
        res = {{"pong": True}}
    elif m == "listPorts":
        res = [{{"path": "/dev/cu.race-gate"}}]
    elif m == "openMonitor":
        open(OPEN_ENTERED, "w").write("1")
        while not os.path.exists(OPEN_RELEASE):
            time.sleep(0.01)
        res = {{"open": True}}
    elif m == "closeMonitor":
        open(CLOSE_ENTERED, "w").write("1")
        while not os.path.exists(CLOSE_RELEASE):
            time.sleep(0.01)
        res = {{"open": False}}
    else:
        res = {{"ok": True}}
    sys.stdout.write(json.dumps({{"id": req["id"], "result": res}}) + "\n")
    sys.stdout.flush()
"#,
        ping_entered.to_string_lossy(),
        ping_release.to_string_lossy(),
        open_entered.to_string_lossy(),
        open_release.to_string_lossy(),
        close_entered.to_string_lossy(),
        close_release.to_string_lossy(),
    );

    let h = TestHarness::start_with_scripts(&sidecar, &standard_fake_openocd_script(None));
    let client_a = h.connect_desktop("nodu");
    let updater = h.connect_desktop("nodu");

    // 1. In-flight general RPC (`ping`, which touches zero device/build/debug counters) blocks
    // `updateReadiness` with `sidecar_busy` and refuses `shutdownIfIdle` with `coordinatorBusy`.
    let ping_rx = client_a.send_async("ping", json!({}));
    wait_for_file(&ping_entered, Duration::from_secs(5));

    let during_ping = updater
        .request("updateReadiness", json!({}))
        .expect("updateReadiness while ping is admitted in flight");
    assert_eq!(during_ping["ready"], false);
    assert_eq!(during_ping["busy"], true);
    assert_eq!(during_ping["blockers"], json!(["sidecar_busy"]));
    assert_eq!(during_ping["coordinatorPid"], std::process::id());
    assert_eq!(
        during_ping["lockPath"],
        json!(h.home_dir.join(COORDINATOR_LOCK_FILE))
    );

    let refused_during_ping = updater
        .request("shutdownIfIdle", json!({}))
        .expect_err("shutdownIfIdle must refuse while admitted ping is in flight");
    assert_eq!(refused_during_ping.code, "coordinatorBusy");
    assert_eq!(
        refused_during_ping.detail.expect("detail")["blockers"],
        json!(["sidecar_busy"])
    );

    fs::write(&ping_release, b"go").expect("release ping");
    assert_eq!(
        ping_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("ping reply")
            .expect("ping ok")["pong"],
        true
    );

    // 2. A second request (`closeMonitor`) admitted into `dispatch_client_request` and queued
    // on `monitor_gate` BEFORE `handle_request` keeps `in_flight_dispatches > 0` across the handoff
    // with zero idle window between `openMonitor` finishing and `closeMonitor` entering `handle_request`.
    let open_rx = client_a.send_async(
        "openMonitor",
        json!({ "port": "/dev/cu.race-gate", "baud": 115_200 }),
    );
    wait_for_file(&open_entered, Duration::from_secs(5));
    let close_rx = client_a.send_async("closeMonitor", json!({}));

    let during_monitor_gate = updater
        .request("updateReadiness", json!({}))
        .expect("updateReadiness while openMonitor + queued closeMonitor are admitted");
    assert_eq!(during_monitor_gate["ready"], false);
    assert_eq!(during_monitor_gate["blockers"], json!(["sidecar_busy"]));
    assert_eq!(
        updater
            .request("shutdownIfIdle", json!({}))
            .expect_err("shutdownIfIdle refused while monitor RPCs are in flight")
            .code,
        "coordinatorBusy"
    );

    fs::write(&open_release, b"go").expect("release openMonitor");
    open_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("openMonitor reply")
        .expect("openMonitor ok");
    wait_for_file(&close_entered, Duration::from_secs(5));

    // `closeMonitor` was already admitted before acquiring `monitor_gate` and continues blocking drain.
    assert_eq!(
        updater
            .request("shutdownIfIdle", json!({}))
            .expect_err("shutdownIfIdle still refused during queued closeMonitor")
            .code,
        "coordinatorBusy"
    );

    fs::write(&close_release, b"go").expect("release closeMonitor");
    close_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("closeMonitor reply")
        .expect("closeMonitor ok");

    // 3. Once all in-flight dispatches complete, `shutdownIfIdle` atomically flips `draining = true`
    // and rejects subsequent requests at admission with `serviceShuttingDown`.
    let drained = updater
        .request("shutdownIfIdle", json!({}))
        .expect("shutdownIfIdle succeeds once in-flight dispatches drain");
    assert_eq!(drained["accepted"], true);
    assert_eq!(drained["draining"], true);
    assert_eq!(drained["coordinatorPid"], std::process::id());
    assert_eq!(
        drained["lockPath"],
        json!(h.home_dir.join(COORDINATOR_LOCK_FILE))
    );

    let post_drain = client_a
        .request("encodeText", json!({ "text": "hi", "encoding": "utf-8" }))
        .expect_err("post-drain request must fail at admission");
    assert_eq!(post_drain.code, "serviceShuttingDown");

    client_a.close();
    updater.close();
    h.shutdown();
}

#[test]
fn update_maintenance_sentinel_blocks_cold_start_and_cleans_up_expired_or_dead_sentinels() {
    let temp = tempfile::tempdir().expect("tempdir");
    let home_dir = temp.path().join("sentinel-home");
    let core_dir = temp.path().join("core");
    let res_dir = temp.path().join("resources");
    let tk_dir = temp.path().join("toolkit");
    let bin_path = temp.path().join("sidecar");

    fs::create_dir_all(&home_dir).expect("mkdir home");
    copy_embedded_core(&core_dir);
    fs::create_dir_all(&res_dir).expect("mkdir res");
    create_toolkit_dir(&tk_dir, "builtin", &standard_fake_openocd_script(None));
    write_executable_script(
        &bin_path,
        "#!/usr/bin/env python3\nimport sys\nfor _ in sys.stdin:\n    pass\n",
    );

    let cfg =
        CoordinatorConfig::new(&core_dir, &bin_path, &tk_dir, &res_dir).with_home_dir(&home_dir);
    let sentinel_path = home_dir.join(UPDATE_MAINTENANCE_SENTINEL_FILE);
    let sock_addr = endpoint_for_home(&home_dir).expect("endpoint_for_home");

    // 1. Active sentinel (`pid` alive, `expiresAtMs > now`) refuses both `start` and `serve`.
    fs::write(
        &sentinel_path,
        serde_json::to_vec(&json!({
            "pid": std::process::id(),
            "expiresAtMs": now_ms() + 120_000,
        }))
        .expect("serialize active sentinel"),
    )
    .expect("write active sentinel");

    let err = Coordinator::start(cfg.clone()).expect_err("active sentinel must refuse cold-start");
    assert!(matches!(err, CoordinatorError::ServiceUpdating));
    assert_eq!(
        err.to_string(),
        "serviceUpdating: coordinator home is locked for an in-progress application update"
    );
    let serve_err = Coordinator::serve(cfg.clone())
        .expect_err("active sentinel must refuse Coordinator::serve");
    assert!(matches!(serve_err, CoordinatorError::ServiceUpdating));
    assert!(
        sentinel_path.exists(),
        "active sentinel must remain in place after refused cold-start"
    );
    assert!(
        fs::symlink_metadata(&sock_addr).is_err(),
        "refused cold-start must never bind coordinator socket"
    );

    // 2. Freshly written malformed JSON (`modified() < 60s`) also fails closed.
    fs::write(&sentinel_path, b"{ malformed-in-progress-write").expect("write malformed sentinel");
    let malformed_err = Coordinator::start(cfg.clone())
        .expect_err("fresh malformed sentinel (< 60s old) must fail closed");
    assert!(matches!(malformed_err, CoordinatorError::ServiceUpdating));

    // 3. Expired sentinel (`now >= expiresAtMs`) is automatically deleted and startup succeeds.
    fs::write(
        &sentinel_path,
        serde_json::to_vec(&json!({
            "pid": std::process::id(),
            "expiresAtMs": now_ms().saturating_sub(1),
        }))
        .expect("serialize expired sentinel"),
    )
    .expect("write expired sentinel");

    let handle_after_expiry = Coordinator::start(cfg.clone())
        .expect("expired sentinel must be cleaned up automatically")
        .expect("coordinator binds after cleaning expired sentinel");
    assert!(
        !sentinel_path.exists(),
        "expired update-maintenance.json must be removed on recovery"
    );
    handle_after_expiry.shutdown();

    // 4. Unexpired sentinel whose creator PID is dead (`ESRCH` on Unix) is automatically cleaned up.
    #[cfg(unix)]
    {
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", "exit 0"])
            .spawn()
            .expect("spawn short-lived process");
        let dead_pid = child.id();
        let _ = child.wait().expect("reap short-lived process");

        fs::write(
            &sentinel_path,
            serde_json::to_vec(&json!({
                "pid": dead_pid,
                "expiresAtMs": now_ms() + 300_000,
            }))
            .expect("serialize dead-pid sentinel"),
        )
        .expect("write dead-pid sentinel");

        let handle_after_dead_pid = Coordinator::start(cfg)
            .expect("dead-PID sentinel must be cleaned up automatically")
            .expect("coordinator binds after cleaning dead-PID sentinel");
        assert!(
            !sentinel_path.exists(),
            "dead-PID update-maintenance.json must be removed on recovery"
        );
        handle_after_dead_pid.shutdown();
    }
}
