// SPDX-License-Identifier: MIT
//! Exercise the coordinator, wire transport and process lifecycle with no physical ports.
#![cfg(unix)]
mod common;

use common::{TestHarness, standard_fake_openocd_script, write_executable_script};
use nodu_coordinator::sha256_hex;
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command, thread, time::Duration};

const SIDECAR: &str = r#"#!/usr/bin/env python3
import json, sys, os, pathlib
home=pathlib.Path(os.environ['NODU_ARDUINO_HOME'])
for line in sys.stdin:
    req=json.loads(line)
    method=req["method"]
    args=req.get("args",{})
    out={"id":req["id"]}
    res={"ok":True}
    if method=="listPorts":
        res=json.loads((home/"ports").read_text())
    if method=="acquireExternalPort":
        res={"wasOpen":True,"baud":115200}
        if (home/"busy").exists():
            out.update(error="busy",code="deviceBusy")
    if method=="releaseExternalPort":
        (home/"released").write_text(json.dumps(args))
        res={"released":True}
    if method=="monitorStatus":
        res={"open":True,"port":"COM7","state":"open"}
    if "error" not in out: out["result"]=res
    print(json.dumps(out),flush=True)
"#;

const UPLOAD: &str = r#"#!/usr/bin/env python3
import pathlib,sys,os,json,time
home=pathlib.Path(os.environ['NODU_ARDUINO_HOME'])
assert 'upload' in sys.argv and '--verify' in sys.argv
assert sys.argv[sys.argv.index('--port')+1]=="COM6"
with (home/'calls').open('a') as f: f.write('write\n')
while (home/'hold').exists(): time.sleep(0.01)
if (home/'fail').exists(): sys.exit(2)
port=json.loads((home/'ports').read_text())[0]
port['path']='COM7'
port['pid']=2
(home/'ports').write_text(json.dumps([port]))
print('Hash of data verified.')
"#;
fn job(home: &Path) -> Value {
    let project = home.join("Demo");
    let build = home.join("builds/abc");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(&build).unwrap();
    fs::write(project.join("sketch.yaml"), "test").unwrap();
    fs::write(home.join("arduino-cli.yaml"), "").unwrap();
    let mut files = json!({});
    for file in [
        "Demo.ino.bin",
        "Demo.ino.bootloader.bin",
        "flash_args",
        "build.options.json",
    ] {
        fs::write(build.join(file), file).unwrap();
        files[file] = json!(sha256_hex(file.as_bytes()));
    }
    let port = json!({"path":"COM6","vid":12346,"pid":1,"serial_number":"one"});
    fs::write(home.join("ports"), json!([port]).to_string()).unwrap();
    let receipt = json!({"schema":1, "buildId":"abc", "project":project, "target":"esp32c3",
        "configuration":"esp32:esp32:esp32c3","binarySha256":files["Demo.ino.bin"]});
    fs::write(build.join("receipt.json"), receipt.to_string()).unwrap();
    json!({"operationId":"one", "buildId":"abc","project":project, "port":port, "files":files, "profile":"nodu",
       "profileDigest":sha256_hex(b"test"),"target":"esp32c3","configuration":"esp32:esp32:esp32c3"})
}

fn until(condition: impl Fn() -> bool) {
    for _ in 0..300 {
        if condition() {
            return;
        }
        thread::sleep(Duration::from_millis(20));
    }
    panic!("mock did not reach expected stage");
}

#[test]
fn coordinator_owns_upload_and_recovers_result() {
    // An isolated child supplies the environment without mutating a multithreaded test runner.
    if std::env::var_os("NODU_UPLOAD_FIXTURE").is_none() {
        let tmp = tempfile::tempdir().unwrap();
        let cli = tmp.path().join("cli");
        write_executable_script(&cli, UPLOAD);
        assert!(
            Command::new(std::env::current_exe().unwrap())
                .env("NODU_UPLOAD_FIXTURE", tmp.path())
                .env("NODU_ARDUINO_HOME", tmp.path())
                .env("NODU_ARDUINO_CLI", cli)
                .args([
                    "--exact",
                    "coordinator_owns_upload_and_recovers_result",
                    "--nocapture"
                ])
                .status()
                .unwrap()
                .success()
        );
        return;
    }
    let temp = std::env::var_os("NODU_UPLOAD_FIXTURE").unwrap();
    let home = Path::new(&temp);
    let h = TestHarness::start_with_scripts(SIDECAR, &standard_fake_openocd_script(None));
    let c = h.connect_desktop("nodu");
    let other = h.connect_desktop("nodu");
    let mut args = job(home);
    let link = home
        .join("projects")
        .join(sha256_hex(args["project"].as_str().unwrap().as_bytes()))
        .join("last-upload.json");
    let mut wrong = args.clone();
    wrong["operationId"] = json!("wrong");
    wrong["port"]["serial_number"] = json!("other");
    assert_eq!(
        c.request("arduinoUpload", wrong).unwrap_err().code,
        "portChanged"
    );
    args["operationId"] = json!("busy");
    fs::write(home.join("busy"), "").unwrap();
    assert!(c.request("arduinoUpload", args.clone()).is_err());
    fs::remove_file(home.join("busy")).unwrap();
    args["operationId"] = json!("one");
    assert!(!home.join("calls").exists());
    assert!(!link.exists());
    let result = c.request("arduinoUpload", args.clone()).unwrap();
    assert_eq!(result["writeOutcome"], "toolSucceeded");
    assert_eq!(result["monitor"], "restored");
    assert_eq!(result["port"], "COM7");
    assert_eq!(
        c.request("boardStatus", json!({"operationId":"wrong"}))
            .unwrap()["writeOutcome"],
        "notStarted"
    );
    let history = c.request("boardHistory", json!({})).unwrap();
    assert!(
        history
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["operationId"] == "one"
                && r["kind"] == "arduinoUpload"
                && r["writeOutcome"] == "toolSucceeded")
    );
    assert_eq!(
        result,
        other.request("arduinoUpload", args.clone()).unwrap()
    );
    args["profile"] = json!("other");
    assert_eq!(
        other.request("arduinoUpload", args).unwrap_err().code,
        "operationConflict"
    );
    assert_eq!(fs::read_to_string(home.join("calls")).unwrap(), "write\n");
    let mut args = job(home);
    args["operationId"] = json!("two");
    fs::write(home.join("hold"), "").unwrap();
    let rx = c.send_async("arduinoUpload", args.clone());
    until(|| {
        fs::read_to_string(home.join("calls"))
            .unwrap()
            .lines()
            .count()
            == 2
    });
    args["operationId"] = json!("three");
    assert_eq!(
        other
            .request("arduinoUpload", args.clone())
            .unwrap_err()
            .code,
        "deviceBusy"
    );
    let active: Value = serde_json::from_slice(&fs::read(&link).unwrap()).unwrap();
    assert_eq!(active, json!({"operationId":"two","buildId":"abc"}));
    c.request("arduinoStopRestore", json!({"operationId":"two"}))
        .unwrap();
    fs::remove_file(home.join("hold")).unwrap();
    let r = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    assert_eq!(r["writeOutcome"], "toolSucceeded");
    assert_eq!(r["monitor"], "cancelled");
    let _ = job(home);
    fs::write(home.join("hold"), "").unwrap();
    let _reply = c.send_async("arduinoUpload", args.clone());
    until(|| {
        fs::read_to_string(home.join("calls"))
            .unwrap()
            .lines()
            .count()
            == 3
    });
    c.close();
    fs::remove_file(home.join("hold")).unwrap();
    until(|| {
        other
            .request("arduinoOperation", json!({"operationId":"three"}))
            .is_ok_and(|v| v["writeOutcome"] == "toolSucceeded")
    });
    assert_eq!(
        other.request("arduinoUpload", args).unwrap()["writeOutcome"],
        "toolSucceeded"
    );
    assert_eq!(
        fs::read_to_string(home.join("calls"))
            .unwrap()
            .lines()
            .count(),
        3
    );
    other.close();
    h.shutdown();
}

#[test]
fn ordinary_stm32_flash_replays_verified_build_without_programming_again() {
    let fake = r#"#!/usr/bin/env python3
import json,sys
count=0
for line in sys.stdin:
    req=json.loads(line)
    result={"ok":True}
    if req["method"]=="flash":
        count+=1
        result.update(readbackSha256="c"*64, runId=str(count),buildId="f103-receipt")
    print(json.dumps({"id":req["id"],"result":result}),flush=True)
"#;
    let h = TestHarness::start_with_scripts(fake, &standard_fake_openocd_script(None));
    let c = h.connect_desktop("nodu");
    let id = "e".repeat(32);
    let request = json!({"method":"stlink", "operationId":id, "buildId":"f103-receipt"});
    let result = c.request("flash", request.clone()).unwrap();
    assert_eq!(result["operation"]["operationId"], id);
    assert_eq!(result["operation"]["verification"], "readbackMatched");
    assert_eq!(result["operation"]["buildId"], "f103-receipt");
    let saved = c.request("boardStatus", json!({"operationId":id})).unwrap();
    assert_eq!(saved["state"], "completed");
    assert_eq!(saved["writeOutcome"], "toolSucceeded");
    assert_eq!(c.request("flash", request).unwrap()["runId"], "1");
    c.close();
    h.shutdown();
}
