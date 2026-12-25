// SPDX-License-Identifier: MIT
//! Tests for GBK strict encoding (`encoding.cjs`), shared serial cursors/handover/sharded JSONL logs,
//! idempotent device `operationId` journals, linked Studio snapshot builds, and `hardware.cjs` approvals.

mod common;

use std::fs;
use std::time::Duration;

use base64::Engine as _;
use common::{TestClient, TestHarness, standard_fake_openocd_script};
use nodu_coordinator::{CoordinatorError, Encoding, encode_text, sha256_hex};
use serde_json::{Value, json};

#[test]
fn gbk_encodes_ascii_euro_common_and_rare_hanzi_and_rejects_emoji() {
    // 1. ASCII + Euro sign (U+20AC -> single byte 0x80 in WHATWG GBK) + common Chinese + GBK Level-3/4 rare Hanzi ('镕' U+9555 -> 0xE9 0xF9).
    let ascii = encode_text("Hello, STM32!\r\n", Encoding::Gbk).expect("ascii gbk");
    assert_eq!(ascii, b"Hello, STM32!\r\n");

    let euro = encode_text("€", Encoding::Gbk).expect("euro gbk");
    assert_eq!(euro, vec![0x80], "WHATWG GBK maps U+20AC to 0x80");

    let common_cn = encode_text("你好世界", Encoding::Gbk).expect("common hanzi");
    assert_eq!(
        common_cn,
        vec![0xC4, 0xE3, 0xBA, 0xC3, 0xCA, 0xC0, 0xBD, 0xE7]
    );

    let rare_cn = encode_text("镕", Encoding::Gbk).expect("GBK rare hanzi 镕");
    assert_eq!(rare_cn, vec![0xE9, 0x46]);

    // 2. Emoji and non-GBK characters fail strictly without substituting '?'.
    let err = encode_text("温度🚀正常", Encoding::Gbk).expect_err("emoji must fail");
    assert!(matches!(
        err,
        CoordinatorError::UnrepresentableGbk { character: '🚀' }
    ));
    assert_eq!(
        err.to_string(),
        "文本包含 GBK 无法表示的字符，请选择 UTF-8 或 HEX。"
    );

    // 3. UTF-8 allows emoji.
    let utf8_bytes = encode_text("温度🚀正常", Encoding::Utf8).expect("utf8 emoji");
    assert_eq!(utf8_bytes, "温度🚀正常".as_bytes());
}

#[test]
fn shared_serial_cursor_gap_handover_uart_suspend_and_sharded_log() {
    let sidecar = r#"#!/usr/bin/env python3
import base64, json, sys

for line in sys.stdin:
    req = json.loads(line)
    m = req["method"]
    args = req.get("args", {})
    if m == "listPorts":
        sys.stdout.write(json.dumps({"id": req["id"], "result": [{"path": "/dev/tty.usbserial-1"}]}) + "\n")
    elif m == "openMonitor":
        sys.stdout.write(json.dumps({"id": req["id"], "result": {"open": True}}) + "\n")
        # Emit RX chunk right after open
        payload = base64.b64encode(b"BOOT_OK\n").decode("ascii")
        sys.stdout.write(json.dumps({"event": "monitor.data", "data": {"data": payload}}) + "\n")
    elif m == "writeMonitor":
        raw = base64.b64decode(args["data"])
        sys.stdout.write(json.dumps({"id": req["id"], "result": {"sent": len(raw)}}) + "\n")
    elif m == "closeMonitor":
        sys.stdout.write(json.dumps({"id": req["id"], "result": {"closed": True}}) + "\n")
    elif m == "identify":
        sys.stdout.write(json.dumps({"id": req["id"], "result": {"uid": "uart-uid"}}) + "\n")
    else:
        sys.stdout.write(json.dumps({"id": req["id"], "result": {"ok": True}}) + "\n")
    sys.stdout.flush()
"#;
    let h = TestHarness::start_with_scripts(sidecar, &standard_fake_openocd_script(None));
    let c1 = h.connect_desktop("nodu");
    let c2 = h.connect_desktop("dacir");

    // Wire `encodeText` check
    let enc_res = c1
        .request("encodeText", json!({ "text": "你好", "encoding": "gbk" }))
        .expect("encodeText gbk");
    assert_eq!(enc_res["bytes"], 4);
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(enc_res["data"].as_str().expect("b64"))
            .expect("decode"),
        vec![0xC4, 0xE3, 0xBA, 0xC3]
    );
    let emoji_err = c1
        .request("encodeText", json!({ "text": "😀", "encoding": "gbk" }))
        .expect_err("wire emoji gbk error");
    assert_eq!(emoji_err.code, "internal");
    assert!(emoji_err.message.contains("GBK"));

    // `/dev/tty.usbserial-1` is normalized to `/dev/cu.usbserial-1`.
    let opened = c1
        .request(
            "openMonitor",
            json!({ "port": "/dev/tty.usbserial-1", "baud": 115_200 }),
        )
        .expect("c1 openMonitor");
    assert_eq!(opened["port"], "/dev/cu.usbserial-1");
    assert_eq!(opened["canWrite"], true);
    let sid = opened["sessionId"].as_str().expect("sid").to_owned();

    c1.wait_for_event(Duration::from_secs(3), |e| e.event == "monitor.data");

    // `c2` joining with different baud fails with `portBusy`, same baud shares with `canWrite: false`.
    assert_eq!(
        c2.request(
            "openMonitor",
            json!({ "port": "/dev/cu.usbserial-1", "baud": 9_600 }),
        )
        .expect_err("different baud")
        .code,
        "portBusy"
    );
    let joined = c2
        .request(
            "openMonitor",
            json!({ "port": "/dev/cu.usbserial-1", "baud": 115_200 }),
        )
        .expect("c2 join monitor");
    assert_eq!(joined["shared"], true);
    assert_eq!(joined["canWrite"], false);

    // Read RX cursor from `c2`.
    let read_res = c2
        .request("readSerial", json!({ "sessionId": sid, "offset": 0 }))
        .expect("readSerial");
    assert_eq!(read_res["gap"], false);
    assert_eq!(read_res["nextOffset"], 8);
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(read_res["data"].as_str().expect("b64"))
            .expect("decode"),
        b"BOOT_OK\n"
    );

    // `c2` cannot write until taking control with `confirm: true`.
    let ping_b64 = base64::engine::general_purpose::STANDARD.encode(b"PING\n");
    assert_eq!(
        c2.request("writeMonitor", json!({ "data": ping_b64 }))
            .expect_err("c2 readOnly")
            .code,
        "readOnly"
    );
    assert_eq!(
        c2.request("takeMonitorControl", json!({ "confirm": false }))
            .expect_err("without confirm")
            .code,
        "handoverRequired"
    );
    let taken = c2
        .request("takeMonitorControl", json!({ "confirm": true }))
        .expect("takeMonitorControl");
    assert_eq!(taken["canWrite"], true);
    let tx = c2
        .request("writeMonitor", json!({ "data": ping_b64 }))
        .expect("c2 writeMonitor");
    assert_eq!(tx["sent"], 5);

    // UART device operation automatically suspends monitor on same port, and `resumeMonitor` rotates sessionId!
    c1.request(
        "identify",
        json!({ "method": "uart", "port": "/dev/tty.usbserial-1" }),
    )
    .expect("uart identify");
    assert_eq!(
        c1.request("monitorStatus", json!({})).expect("status")["state"],
        "suspended"
    );
    let resumed = c1
        .request("resumeMonitor", json!({ "confirm": true }))
        .expect("resumeMonitor");
    assert_eq!(resumed["state"], "open");
    assert_ne!(resumed["sessionId"], sid, "sessionId rotated after suspend");

    c1.request("closeMonitor", json!({})).expect("c1 close");
    c2.request("closeMonitor", json!({})).expect("c2 close");

    // Verify sharded JSONL log and `.index.json` were flushed on disk.
    assert!(
        h.home_dir
            .join("serial")
            .join(format!("{sid}-0000.jsonl"))
            .exists()
    );
    assert!(
        h.home_dir
            .join("serial")
            .join(format!("{sid}.index.json"))
            .exists()
    );

    c1.close();
    c2.close();
    h.shutdown();
}

#[test]
fn device_operation_id_journal_is_idempotent_and_rejects_conflicts() {
    let calls_file = tempfile::NamedTempFile::new().expect("calls file");
    let calls_path = calls_file.path().to_path_buf();
    let sidecar = format!(
        r#"#!/usr/bin/env python3
import json, sys
calls = {:?}
for line in sys.stdin:
    req = json.loads(line)
    m = req["method"]
    with open(calls, "a", encoding="utf-8") as f:
        f.write(m + "\n")
    sys.stdout.write(json.dumps({{"id": req["id"], "result": {{"state": "completed", "verified": True}}}}) + "\n")
    sys.stdout.flush()
"#,
        calls_path.to_string_lossy()
    );
    let h = TestHarness::start_with_scripts(&sidecar, &standard_fake_openocd_script(None));
    let client = h.connect_desktop("dacir");

    let op_id = "0123456789abcdef0123456789abcdef";
    let first = client
        .request(
            "resetBoard",
            json!({
                "operationId": op_id,
                "method": "stlink",
                "uid": "00112233445566778899aabb",
            }),
        )
        .expect("first resetBoard");
    assert_eq!(first["state"], "completed");

    // Repeating the exact same `operationId` + arguments returns durable journal status WITHOUT re-invoking sidecar!
    let second = client
        .request(
            "resetBoard",
            json!({
                "operationId": op_id,
                "method": "stlink",
                "uid": "00112233445566778899aabb",
            }),
        )
        .expect("idempotent replay");
    assert_eq!(second["state"], "completed");
    let count = fs::read_to_string(&calls_path)
        .expect("read calls")
        .lines()
        .filter(|&l| l == "resetBoard")
        .count();
    assert_eq!(
        count, 1,
        "sidecar must only be invoked once for same operationId"
    );

    // Reusing `operationId` with different arguments fails with `operationConflict`!
    let conflict = client
        .request(
            "resetBoard",
            json!({
                "operationId": op_id,
                "method": "stlink",
                "uid": "ffeeddccbbaa998877665544",
            }),
        )
        .expect_err("different signature must conflict");
    assert_eq!(conflict.code, "operationConflict");

    let history = client
        .request("boardHistory", json!({}))
        .expect("boardHistory");
    assert_eq!(history.as_array().expect("array").len(), 1);

    client.close();
    h.shutdown();
}

#[test]
fn linked_snapshot_build_and_agent_hardware_approval_workflow() {
    let sidecar = r#"#!/usr/bin/env python3
import hashlib, json, os, sys

for line in sys.stdin:
    req = json.loads(line)
    m = req["method"]
    args = req.get("args", {})
    if m == "openProject":
        res = {"trusted": True, "chip": {"id": "STM32F103C8Tx"}}
    elif m == "trustProject":
        res = {"trusted": True}
    elif m == "build":
        snap = args["path"]
        fw_bin = b"\x00\x50\x00\x20\x41\x00\x00\x08"
        bin_sha = hashlib.sha256(fw_bin).hexdigest()
        bundle = hashlib.sha256(b"bundle-1").hexdigest()
        art_dir = os.path.join(snap, ".nodu", "artifacts", bundle)
        os.makedirs(art_dir, exist_ok=True)
        for name, data in [
            ("firmware.elf", b"\x7fELF-fake"),
            ("firmware.bin", fw_bin),
            ("firmware.hex", b":00000001FF\n"),
            ("firmware.map", b"Memory Map\n"),
        ]:
            with open(os.path.join(art_dir, name), "wb") as f:
                f.write(data)
        res = {
            "ok": True,
            "buildId": "build-001",
            "artifact": {
                "bundleSha256": bundle,
                "binaryBytes": len(fw_bin),
                "fileSha256": {
                    "firmware.elf": hashlib.sha256(b"\x7fELF-fake").hexdigest(),
                    "firmware.bin": bin_sha,
                },
            },
            "diagnostics": [],
        }
    elif m == "inspectBoard":
        res = {
            "deviceId": 0x410,
            "uid": "0123456789abcdef01234567",
            "readProtected": False,
            "flashKiB": 64,
        }
    elif m == "flashImage":
        res = {"state": "completed", "ok": True}
    else:
        res = {"ok": True}
    sys.stdout.write(json.dumps({"id": req["id"], "result": res}) + "\n")
    sys.stdout.flush()
"#;
    let h = TestHarness::start_with_scripts(sidecar, &standard_fake_openocd_script(None));

    // Create a valid linked project matching `profiles.json` via custom `profiles.json` entry in test copy!
    let proj = h.temp.path().join("linked_proj");
    fs::create_dir_all(proj.join("cmake")).expect("mkdir cmake");
    fs::create_dir_all(proj.join("src")).expect("mkdir src");
    let cmake_txt = b"cmake_minimum_required(VERSION 3.24)\nproject(demo C)\n";
    let toolchain_txt = b"# fake arm-gcc toolchain\n";
    fs::write(proj.join("CMakeLists.txt"), cmake_txt).expect("write CMakeLists.txt");
    fs::write(proj.join("cmake/gcc-arm-none-eabi.cmake"), toolchain_txt).expect("write toolchain");
    fs::write(proj.join("src/main.c"), b"int main(void) { return 0; }\n").expect("write main.c");

    // Register test recipe in our isolated `core_dir/profiles.json` BEFORE starting?
    // Note: `coreDigest` was computed at `TestHarness::start_with_scripts`! Let's check:
    // `profiles.json` is read lazily during `collect_linked_inputs`, and `hello` checks `core_digest`
    // against `self.identity.core` computed at startup! So let's connect clients FIRST, then add
    // our test fixture's `cmakeSHA256` to `h.core_dir/profiles.json`!
    let desktop = h.connect_desktop("nodu");
    let agent = TestClient::connect_with_role(h.handle.endpoint(), &h.config, "dacir", "agent");

    let mut profiles: Value =
        serde_json::from_slice(&fs::read(h.core_dir.join("profiles.json")).expect("read profiles"))
            .expect("parse profiles");
    profiles["profiles"]
        .as_array_mut()
        .expect("profiles array")
        .push(json!({
            "id": "dacir-directory-v1",
            "cmakeSHA256": sha256_hex(cmake_txt),
            "toolchainSHA256": sha256_hex(toolchain_txt),
            "clockHz": 72_000_000,
        }));
    fs::write(
        h.core_dir.join("profiles.json"),
        serde_json::to_vec(&profiles).expect("serialize profiles"),
    )
    .expect("update test profiles.json");

    fs::write(
        proj.join("studio.project.json"),
        serde_json::to_vec(&json!({
            "projectId": "proj-123",
            "mcu": "STM32F103C8T6",
            "clockHz": 72_000_000,
        }))
        .expect("studio json"),
    )
    .expect("write studio.project.json");

    // 1. Hooks in `nodu.json` must be rejected with `linkedPrepareUnsupported`!
    fs::write(
        proj.join("nodu.json"),
        serde_json::to_vec(&json!({
            "schema": 1,
            "kind": "stm32-hal",
            "name": "linked",
            "target": { "mcu": "STM32F103C8Tx" },
            "build": {
                "adapter": "dacir-directory-v1",
                "clockHz": 72_000_000,
                "hooks": [{ "name": "gen", "run": ["/usr/bin/true"] }],
            }
        }))
        .expect("nodu json"),
    )
    .expect("write nodu.json with hook");

    let proj_str = proj.to_string_lossy().into_owned();
    desktop
        .request("editorPulse", json!({ "path": proj_str, "dirty": [] }))
        .expect("pulse");
    assert_eq!(
        desktop
            .request("build", json!({ "path": proj_str }))
            .expect_err("hooks refused in linked build")
            .code,
        "linkedPrepareUnsupported"
    );

    // 2. Remove hooks and run linked snapshot build.
    fs::write(
        proj.join("nodu.json"),
        serde_json::to_vec(&json!({
            "schema": 1,
            "kind": "stm32-hal",
            "name": "linked",
            "target": { "mcu": "STM32F103C8Tx" },
            "build": {
                "adapter": "dacir-directory-v1",
                "clockHz": 72_000_000,
            },
            "flash": { "reserveTailKiB": 2 },
        }))
        .expect("clean nodu json"),
    )
    .expect("write clean nodu.json");

    let built = desktop
        .request("build", json!({ "path": proj_str }))
        .expect("linked snapshot build");
    assert_eq!(built["ok"], true);
    assert!(built["snapshotPath"].as_str().is_some());

    // 3. Agent role cannot call raw hardware methods directly (`forbidden`), only `agentCall`.
    assert_eq!(
        agent
            .request("flashImage", json!({}))
            .expect_err("agent direct call forbidden")
            .code,
        "forbidden"
    );

    let binding = json!({
        "sessionId": "sess-agent-1",
        "projectId": "proj-123",
        "path": proj_str,
    });
    let prepared = agent
        .request(
            "agentCall",
            json!({
                "binding": binding,
                "tool": "studio_board_prepare",
                "arguments": { "method": "stlink", "probe": "usb:1-1" },
            }),
        )
        .expect("studio_board_prepare");
    let plan_id = prepared["planId"].as_str().expect("planId").to_owned();

    // First `studio_board_flash` returns `approvalRequired: true`.
    let needs_approval = agent
        .request(
            "agentCall",
            json!({
                "binding": binding,
                "tool": "studio_board_flash",
                "arguments": { "planId": plan_id },
            }),
        )
        .expect("flash asks for approval");
    assert_eq!(needs_approval["approvalRequired"], true);
    let request_id = needs_approval["requestId"]
        .as_str()
        .expect("requestId")
        .to_owned();

    // Desktop inspects `hardwareApprovals` and approves `request_id`.
    let pending = desktop
        .request("hardwareApprovals", json!({}))
        .expect("hardwareApprovals");
    assert_eq!(pending.as_array().expect("approvals array").len(), 1);

    let approved = desktop
        .request("approveHardware", json!({ "id": request_id }))
        .expect("approveHardware");
    assert_eq!(approved["approved"], true);

    // Agent retries `studio_board_flash` -> dispatches operation and queries `status` to completion!
    let dispatched = agent
        .request(
            "agentCall",
            json!({
                "binding": binding,
                "tool": "studio_board_flash",
                "arguments": { "planId": plan_id },
            }),
        )
        .expect("approved flash dispatch");
    let op_id = dispatched["operationId"]
        .as_str()
        .expect("operationId")
        .to_owned();

    let mut completed = false;
    for _ in 0..40 {
        let status = agent
            .request(
                "agentCall",
                json!({
                    "binding": binding,
                    "tool": "studio_board_flash",
                    "arguments": { "action": "status", "operationId": op_id },
                }),
            )
            .expect("query flash status");
        if status["state"] == "completed" {
            completed = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(completed, "approved agent flash operation completed");

    desktop.close();
    agent.close();
    h.shutdown();
}
