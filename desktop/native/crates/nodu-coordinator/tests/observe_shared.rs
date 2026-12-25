// SPDX-License-Identifier: MIT
//! 1:1 port of `test/observe-shared.cjs`: multi-window watch `attach` sharing, last-subscriber
//! teardown, in-flight `observeOpen` vs `debugAcquire` & non-owner `cancel`, silent `observeClose`
//! map cleanup, orphan event FIFO replay strictly after registration reply, and RTT `busyElsewhere`.

mod common;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::thread;
use std::time::Duration;

use common::{TestHarness, standard_fake_openocd_script};
use nodu_coordinator::{PROTOCOL_VERSION, core_digest};
use serde_json::{Value, json};

#[test]
fn watch_sessions_are_shared_between_windows_and_close_with_last_subscriber() {
    let sidecar = r#"#!/usr/bin/env python3
import json, sys, threading, time

out_lock = threading.Lock()
active_session = None

def send(obj):
    with out_lock:
        sys.stdout.write(json.dumps(obj) + "\n")
        sys.stdout.flush()

def sampler():
    seq = 0
    while True:
        time.sleep(0.03)
        if active_session:
            seq += 1
            send({"event": "observe.data", "data": {"session": active_session, "seq": seq, "values": {"g_shared": seq}}})

threading.Thread(target=sampler, daemon=True).start()

for line in sys.stdin:
    req = json.loads(line)
    m = req["method"]
    args = req.get("args", {})
    if m == "observeOpen":
        active_session = "o-1"
        send({"id": req["id"], "result": {"session": "o-1", "state": "running", "expressions": ["g_shared", "uwTick"]}})
    elif m == "observeClose":
        sess = args.get("session")
        active_session = None
        send({"event": "observe.state", "data": {"session": sess, "state": "closed"}})
        send({"id": req["id"], "result": {"session": sess, "state": "closed"}})
    else:
        send({"id": req["id"], "result": {"ok": True}})
"#;
    let h = TestHarness::start_with_scripts(sidecar, &standard_fake_openocd_script(None));
    let project = h.temp.path().join("shared_demo");
    fs::create_dir_all(&project).expect("mkdir");
    let proj_str = project.to_string_lossy().into_owned();

    let first = h.connect_desktop("nodu");
    let other = h.connect_desktop("nodu");

    let opened = first
        .request(
            "observeOpen",
            json!({ "path": proj_str, "expressions": ["g_shared", "uwTick"], "intervalMs": 30 }),
        )
        .expect("first observeOpen");
    assert_eq!(opened["session"], "o-1");

    // Second window without `attach: true` is refused with `observeBusy`.
    assert_eq!(
        other
            .request(
                "observeOpen",
                json!({ "path": proj_str, "expressions": ["g_shared"] }),
            )
            .expect_err("without attach")
            .code,
        "observeBusy"
    );

    // Joining with `attach: true` shares the existing watch session.
    let joined = other
        .request("observeOpen", json!({ "path": proj_str, "attach": true }))
        .expect("attach observeOpen");
    assert_eq!(joined["session"], "o-1");
    assert_eq!(joined["shared"], true);
    assert_eq!(joined["expressions"], json!(["g_shared", "uwTick"]));

    let ev = other.wait_for_event(Duration::from_secs(3), |e| {
        e.event == "observe.data" && e.data["session"] == "o-1"
    });
    let seen_seq = ev.data["seq"].as_u64().unwrap_or(0);

    // Unsubscribed session ID is rejected on `observeUpdate`.
    assert_eq!(
        other
            .request(
                "observeUpdate",
                json!({ "session": "o-unknown", "intervalMs": 200 }),
            )
            .expect_err("unsubscribed update")
            .code,
        "notSubscribed"
    );

    // Leaving from `other` keeps `first` running (`shared: true`).
    let left = other
        .request("observeClose", json!({ "session": "o-1" }))
        .expect("other observeClose");
    assert_eq!(left["shared"], true);

    // `first` continues receiving fresh samples > `seen_seq`.
    first.wait_for_event(Duration::from_secs(3), |e| {
        e.event == "observe.data"
            && e.data["session"] == "o-1"
            && e.data["seq"].as_u64().unwrap_or(0) > seen_seq
    });

    // Closing from the last subscriber tears down the native session and delivers `observe.state: closed`
    // only to `first`, never to `other` (`observe-shared.cjs:59-63`).
    let closed = first
        .request("observeClose", json!({ "session": "o-1" }))
        .expect("final observeClose");
    assert_eq!(closed["state"], "closed");
    first.wait_for_event(Duration::from_secs(3), |e| {
        e.event == "observe.state" && e.data["session"] == "o-1" && e.data["state"] == "closed"
    });
    assert!(
        !other
            .events()
            .iter()
            .any(|e| e.event == "observe.state" && e.data["state"] == "closed"),
        "window that already left must not receive closing state"
    );

    first.close();
    other.close();
    h.shutdown();
}

#[test]
fn inflight_observe_open_blocks_debug_acquire_non_owner_cancel_and_isolates_rtt() {
    let sidecar = r#"#!/usr/bin/env python3
import json, sys, threading, time

out_lock = threading.Lock()
rtt_open = False
rtt_channel = 0

def send(obj):
    with out_lock:
        sys.stdout.write(json.dumps(obj) + "\n")
        sys.stdout.flush()

def handle(req):
    global rtt_open, rtt_channel
    m = req["method"]
    args = req.get("args", {})
    if m == "observeOpen":
        time.sleep(0.30)
        send({"id": req["id"], "result": {"session": "o-slow", "state": "running", "path": args.get("path")}})
    elif m == "observeClose":
        send({"id": req["id"], "result": {"session": args.get("session"), "state": "closed"}})
    elif m == "rttOpen":
        rtt_open = True
        rtt_channel = args.get("channel", 0)
        send({"id": req["id"], "result": {"open": True, "state": "open", "session": "r-0", "port": f"rtt:{rtt_channel}", "channel": rtt_channel}})
    elif m == "rttStatus":
        if rtt_open:
            send({"id": req["id"], "result": {"open": True, "state": "open", "session": "r-0", "port": f"rtt:{rtt_channel}", "channel": rtt_channel}})
        else:
            send({"id": req["id"], "result": {"open": False, "state": "closed", "session": None}})
    elif m == "rttWrite":
        send({"id": req["id"], "result": {"written": len(args.get("text", ""))}})
    elif m == "rttClose":
        rtt_open = False
        send({"id": req["id"], "result": {"open": False, "state": "closed", "session": None}})
    else:
        send({"id": req["id"], "result": {"ok": True}})

for line in sys.stdin:
    req = json.loads(line)
    threading.Thread(target=handle, args=(req,), daemon=True).start()
"#;
    let h = TestHarness::start_with_scripts(sidecar, &standard_fake_openocd_script(None));
    let project = h.temp.path().join("rtt_mutex");
    fs::create_dir_all(&project).expect("mkdir");
    let proj_str = project.to_string_lossy().into_owned();

    let first = h.connect_desktop("nodu");
    let other = h.connect_desktop("nodu");
    other
        .request(
            "editorPulse",
            json!({ "path": proj_str, "dirty": [], "generation": 1 }),
        )
        .expect("pulse");

    // 1. In-flight `observeOpen` blocks `debugAcquire` and non-owner `cancel(device)`.
    let opening = first.send_async(
        "observeOpen",
        json!({ "path": proj_str, "expressions": ["g_shared"] }),
    );
    thread::sleep(Duration::from_millis(60));

    let dbg_err = other
        .request("debugAcquire", json!({ "path": proj_str }))
        .expect_err("debugAcquire blocked during in-flight observeOpen");
    assert!(
        dbg_err.code == "deviceBusy" || dbg_err.code == "observeBusy",
        "unexpected error code: {}",
        dbg_err.code
    );
    assert_eq!(
        other
            .request("cancel", json!({ "queue": "device" }))
            .expect_err("non-owner cannot cancel device queue")
            .code,
        "notOwner"
    );

    let opened = opening
        .recv_timeout(Duration::from_secs(5))
        .expect("observeOpen reply")
        .expect("observeOpen ok");
    assert_eq!(opened["state"], "running");
    first
        .request("observeClose", json!({ "session": opened["session"] }))
        .expect("observeClose");

    // 2. RTT isolation (`busyElsewhere: true`), cross-channel `observeBusy`, and same-channel sharing.
    let rtt_opened = first
        .request("rttOpen", json!({ "path": proj_str, "channel": 0 }))
        .expect("rttOpen ch0");
    assert_eq!(rtt_opened["open"], true);
    assert_eq!(rtt_opened["port"], "rtt:0");
    assert_eq!(
        first.request("rttStatus", json!({})).expect("owner status")["open"],
        true
    );

    let peer_status = other.request("rttStatus", json!({})).expect("peer status");
    assert_eq!(peer_status["open"], false);
    assert_eq!(peer_status["state"], "closed");
    assert_eq!(peer_status["busyElsewhere"], true);
    assert!(peer_status["session"].is_null());

    assert_eq!(
        other
            .request("rttWrite", json!({ "text": "nope\n" }))
            .expect_err("unsubscribed rttWrite")
            .code,
        "notSubscribed"
    );

    let noop_close = other.request("rttClose", json!({})).expect("noop rttClose");
    assert_eq!(noop_close["open"], false);
    assert_eq!(
        first
            .request("rttStatus", json!({}))
            .expect("owner still open")["open"],
        true
    );

    // Requesting channel 1 while channel 0 is open on `first` fails with `observeBusy`.
    assert_eq!(
        other
            .request("rttOpen", json!({ "path": proj_str, "channel": 1 }))
            .expect_err("cross-channel rttOpen")
            .code,
        "observeBusy"
    );

    // Requesting channel 0 shares cleanly.
    let shared_rtt = other
        .request("rttOpen", json!({ "path": proj_str, "channel": 0 }))
        .expect("shared rttOpen ch0");
    assert_eq!(shared_rtt["session"], "r-0");
    assert_eq!(shared_rtt["shared"], true);
    assert_eq!(
        other
            .request("rttStatus", json!({}))
            .expect("shared status")["open"],
        true
    );

    // Leaving from `other` returns `{open: false, shared: true}` while keeping `first` open.
    let left_rtt = other
        .request("rttClose", json!({}))
        .expect("other rttClose");
    assert_eq!(left_rtt["open"], false);
    assert_eq!(left_rtt["shared"], true);
    assert_eq!(
        other.request("rttStatus", json!({})).expect("other closed")["open"],
        false
    );
    assert_eq!(
        first
            .request("rttStatus", json!({}))
            .expect("first still open")["open"],
        true
    );

    let final_close = first
        .request("rttClose", json!({}))
        .expect("final rttClose");
    assert_eq!(final_close["open"], false);

    first.close();
    other.close();
    h.shutdown();
}

#[test]
fn silently_closed_observe_entry_is_cleaned_up_before_debug_acquire() {
    // Reproduces `observe-shared.cjs:138-205`: `observeClose` returns `{state: "closed"}` WITHOUT
    // emitting an `observe.state` event, and a subsequent `debugAcquire` must succeed!
    let sidecar = r#"#!/usr/bin/env python3
import json, sys, time

live = False
for line in sys.stdin:
    req = json.loads(line)
    m = req["method"]
    args = req.get("args", {})
    if m == "openProject":
        res = {"path": args.get("path"), "trusted": True, "chip": {"id": "STM32F103C8Tx"}, "currentBuild": {"bundle": "aa"}, "buildStale": False}
    elif m == "listProbes":
        res = [{"id": "usb:1-2", "serial": "F1"}]
    elif m == "observeOpen":
        live = True
        res = {"session": "o-1", "state": "running", "path": args.get("path")}
    elif m == "observeClose":
        # Intentionally silent: no `observe.state` event emitted!
        live = False
        res = {"session": args.get("session"), "state": "closed"}
    elif m == "identify":
        res = {"matches": None, "readProtected": False, "liveAfterIdentify": live}
    else:
        res = {"ok": True}
    sys.stdout.write(json.dumps({"id": req["id"], "result": res}) + "\n")
    sys.stdout.flush()
"#;
    let h = TestHarness::start_with_scripts(sidecar, &standard_fake_openocd_script(None));
    let proj = h.temp.path().join("silent_close_proj");
    fs::create_dir_all(&proj).expect("mkdir");
    let proj_str = proj.to_string_lossy().into_owned();

    let c1 = h.connect_desktop("nodu");
    let c2 = h.connect_desktop("nodu");

    let obs = c1
        .request(
            "observeOpen",
            json!({ "path": proj_str, "expressions": ["uwTick"] }),
        )
        .expect("observeOpen");
    assert_eq!(obs["session"], "o-1");

    let closed = c1
        .request("observeClose", json!({ "session": "o-1" }))
        .expect("silent observeClose");
    assert_eq!(closed["state"], "closed");

    c2.request(
        "editorPulse",
        json!({ "path": proj_str, "dirty": [], "generation": 2 }),
    )
    .expect("editorPulse");
    let dbg = c2
        .request("debugAcquire", json!({ "path": proj_str }))
        .expect("debugAcquire after silent observeClose must succeed");
    assert_eq!(dbg["identity"]["liveAfterIdentify"], false);
    c2.request("debugRelease", json!({ "sessionId": dbg["sessionId"] }))
        .expect("debugRelease");

    c1.close();
    c2.close();
    h.shutdown();
}

#[test]
fn orphan_events_replay_in_order_strictly_after_registration_reply() {
    // Sidecar emits `seq: 1` and `seq: 2` BEFORE sending the `observeOpen` RPC reply!
    // Raw socket inspection verifies the client receives `{id: 2, result}` FIRST, followed by
    // `seq: 1`, `seq: 2`, and `seq: 3` in exact FIFO order!
    let sidecar = r#"#!/usr/bin/env python3
import json, sys, time
for line in sys.stdin:
    req = json.loads(line)
    if req["method"] == "observeOpen":
        sys.stdout.write(json.dumps({"event": "observe.data", "data": {"session": "o-early", "seq": 1}}) + "\n")
        sys.stdout.write(json.dumps({"event": "observe.data", "data": {"session": "o-early", "seq": 2}}) + "\n")
        sys.stdout.flush()
        time.sleep(0.03)
        sys.stdout.write(json.dumps({"id": req["id"], "result": {"session": "o-early", "state": "running"}}) + "\n")
        sys.stdout.write(json.dumps({"event": "observe.data", "data": {"session": "o-early", "seq": 3}}) + "\n")
        sys.stdout.flush()
"#;
    let h = TestHarness::start_with_scripts(sidecar, &standard_fake_openocd_script(None));
    let proj = h.temp.path().join("orphan_proj");
    fs::create_dir_all(&proj).expect("mkdir");

    let mut raw = UnixStream::connect(h.handle.endpoint()).expect("connect raw");
    raw.set_read_timeout(Some(Duration::from_secs(5)))
        .expect("set timeout");
    let mut reader = BufReader::new(raw.try_clone().expect("clone"));

    // 1. Send `hello` (id = 1)
    let hello_line = serde_json::to_string(&json!({
        "id": 1,
        "method": "hello",
        "args": {
            "protocol": PROTOCOL_VERSION,
            "coreDigest": core_digest(&h.core_dir).expect("core_digest"),
            "binary": h.config.binary().to_string_lossy(),
            "toolkit": h.config.toolkit().to_string_lossy(),
            "resources": h.config.resources().to_string_lossy(),
            "app": "nodu",
            "role": "desktop",
        }
    }))
    .expect("hello json")
        + "\n";
    raw.write_all(hello_line.as_bytes()).expect("write hello");
    let mut reply1 = String::new();
    reader.read_line(&mut reply1).expect("read hello reply");
    let parsed1: Value = serde_json::from_str(&reply1).expect("parse hello");
    assert_eq!(parsed1["id"], 1);

    // 2. Send `observeOpen` (id = 2)
    let open_line = serde_json::to_string(&json!({
        "id": 2,
        "method": "observeOpen",
        "args": { "path": proj.to_string_lossy(), "expressions": ["x"] },
    }))
    .expect("open json")
        + "\n";
    raw.write_all(open_line.as_bytes())
        .expect("write observeOpen");

    let mut wire_frames = Vec::new();
    for _ in 0..4 {
        let mut line = String::new();
        reader.read_line(&mut line).expect("read frame");
        wire_frames.push(serde_json::from_str::<Value>(&line).expect("parse frame"));
    }

    // Frame 0 MUST be the RPC reply `{id: 2, result: {session: "o-early"}}`!
    assert_eq!(wire_frames[0]["id"], 2, "frames: {wire_frames:?}");
    assert_eq!(wire_frames[0]["result"]["session"], "o-early");

    // Frames 1..=3 MUST be `seq: 1`, `seq: 2`, `seq: 3` in strict FIFO order!
    assert_eq!(wire_frames[1]["event"], "observe.data");
    assert_eq!(wire_frames[1]["data"]["seq"], 1);
    assert_eq!(wire_frames[2]["event"], "observe.data");
    assert_eq!(wire_frames[2]["data"]["seq"], 2);
    assert_eq!(wire_frames[3]["event"], "observe.data");
    assert_eq!(wire_frames[3]["data"]["seq"], 3);

    drop(raw);
    h.shutdown();
}
