// SPDX-License-Identifier: MIT
//! End-to-end tests for Wave 3B `nodu-embedded` runtime guarantees:
//! - `--mcp-stdio` real `Service` binding (`ToolBus::with_runtime_backend`) vs. bare-binary standalone fallback;
//! - `nodu-fake-openocd` `registers.json` simulation of `STM32G474RETx` `FLASH_OPTR.DBANK` option-byte guard.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

fn create_f407_project(root: &Path) -> std::path::PathBuf {
    let proj = root.join("f407_mcp_proj");
    fs::create_dir_all(proj.join("App")).expect("mkdir App");
    fs::write(
        proj.join("nodu.json"),
        serde_json::to_string_pretty(&json!({
            "schema": 2,
            "kind": "stm32-hal",
            "name": "F407McpProject",
            "target": {
                "mcu": "STM32F407ZGTx",
                "board": "chip-f407zg@1"
            },
            "flash": {
                "reserveTailKiB": 128
            }
        }))
        .expect("serialize nodu.json"),
    )
    .expect("write nodu.json");
    fs::write(
        proj.join("App/control.c"),
        "int compute_duty(int err) { return err * 4; }\n",
    )
    .expect("write control.c");
    proj
}

fn run_mcp_session(
    bin: &Path,
    cwd: Option<&Path>,
    args: &[&str],
    requests: &[Value],
) -> Vec<Value> {
    let mut cmd = Command::new(bin);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let mut child = cmd
        .args(args)
        .env_remove("NODU_STM32_RESOURCES")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn nodu-embedded --mcp-stdio");

    let mut stdin = child.stdin.take().expect("child stdin");
    let stdout = child.stdout.take().expect("child stdout");
    let mut reader = BufReader::new(stdout);
    let mut responses = Vec::new();

    for req in requests {
        let line = serde_json::to_string(req).expect("serialize request");
        writeln!(stdin, "{line}").expect("write request line");
        stdin.flush().expect("flush stdin");

        if req.get("id").is_some() {
            let mut reply_line = String::new();
            let bytes = reader
                .read_line(&mut reply_line)
                .expect("read JSON-RPC response line");
            assert!(bytes > 0, "unexpected EOF waiting for response to {req}");
            let parsed: Value =
                serde_json::from_str(reply_line.trim()).expect("stdout must carry pure JSON-RPC");
            responses.push(parsed);
        }
    }

    drop(stdin);
    let output = child.wait_with_output().expect("wait child exit");
    assert!(
        output.status.success(),
        "nodu-embedded --mcp-stdio exited with {:?}; stderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    responses
}

#[test]
fn mcp_stdio_auto_binds_real_service_and_falls_back_to_standalone_when_bare() {
    let temp = tempfile::tempdir().expect("tempdir");
    let proj = create_f407_project(temp.path());
    let data_dir = temp.path().join("nodu-home");
    let proj_str = proj.display().to_string();
    let data_str = data_dir.display().to_string();

    let embedded_bin = Path::new(env!("CARGO_BIN_EXE_nodu-embedded"));

    // 1. Running from the workspace target directory auto-discovers `scope-extension/resources/stm32`
    // and binds the real 15-tool `Service` runtime backend (filtered to 11 tools in default read-only mode).
    let responses = run_mcp_session(
        embedded_bin,
        None,
        &[
            "--mcp-stdio",
            "--project",
            &proj_str,
            "--data-dir",
            &data_str,
        ],
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": { "name": "wave3b-test", "version": "1.0" }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "notifications/initialized"
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/list",
                "params": {}
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "debug_snapshot",
                    "arguments": {}
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "project_status",
                    "arguments": {}
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "c_ast_inspect",
                    "arguments": { "file": "App/control.c" }
                }
            }),
        ],
    );

    let tools = responses[1]["result"]["tools"]
        .as_array()
        .expect("tools array");
    let tool_names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(tool_names.len(), 11);
    for write_tool in [
        "write_symbol",
        "flash_firmware",
        "reset_target",
        "monitor_write",
    ] {
        assert!(
            !tool_names.contains(&write_tool),
            "write tool {write_tool} must be hidden without --allow-device-write"
        );
    }

    let snap_call = &responses[2]["result"];
    assert_ne!(snap_call["isError"], json!(true), "{snap_call}");
    let snap_structured = &snap_call["structuredContent"];
    assert_eq!(snap_structured["untrusted"], true);
    assert_eq!(snap_structured["target"]["chipId"], "STM32F407ZGTx");
    assert_eq!(
        snap_structured["target"]["memoryRegions"]
            .as_array()
            .expect("memoryRegions")
            .len(),
        3
    );
    assert_eq!(snap_structured["freshness"], "untrustedProject");
    assert_eq!(snap_structured["sourceHealth"]["inspectedFileCount"], 1);

    let status_call = &responses[3]["result"];
    assert_ne!(status_call["isError"], json!(true), "{status_call}");
    assert_eq!(
        status_call["structuredContent"]["chip"]["id"],
        "STM32F407ZGTx"
    );
    assert_eq!(
        status_call["structuredContent"]["reserve"]["bytes"],
        128 * 1024
    );

    let ast_call = &responses[4]["result"];
    assert_ne!(ast_call["isError"], json!(true), "{ast_call}");
    assert_eq!(
        ast_call["structuredContent"]["functions"],
        json!(["compute_duty"])
    );

    // 2. Copy binary into an isolated directory with no `resources/stm32` -> falls back cleanly
    // to `ToolBus::with_standalone_tools` (only `debug_snapshot` and `c_ast_inspect`).
    let bare_dir = temp.path().join("bare/bin");
    fs::create_dir_all(&bare_dir).expect("mkdir bare_dir");
    let bare_bin = bare_dir.join(embedded_bin.file_name().expect("exe file_name"));
    fs::copy(embedded_bin, &bare_bin).expect("copy bare binary");

    let bare_responses = run_mcp_session(
        &bare_bin,
        Some(temp.path()),
        &[
            "--mcp-stdio",
            "--allow-device-write",
            "--project",
            &proj_str,
        ],
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": { "name": "wave3b-bare", "version": "1.0" }
                }
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "notifications/initialized"
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/list",
                "params": {}
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "debug_snapshot",
                    "arguments": {}
                }
            }),
        ],
    );

    let bare_tools = bare_responses[1]["result"]["tools"]
        .as_array()
        .expect("bare tools array");
    let bare_names: Vec<&str> = bare_tools
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(
        bare_names,
        ["debug_snapshot", "c_ast_inspect"],
        "bare binary must expose only standalone tools, never unbound shells"
    );
    let bare_snap = &bare_responses[2]["result"]["structuredContent"];
    assert_eq!(bare_snap["untrusted"], true);
    assert_eq!(bare_snap["target"]["chipId"], "STM32F407ZGTx");
    assert_eq!(bare_snap["target"]["family"], "STM32F4");
    assert_eq!(bare_snap["target"]["architecture"], "cortex-m4f");
    assert_eq!(bare_snap["sourceHealth"]["inspectedFileCount"], 1);
}

#[cfg(feature = "test-doubles")]
#[test]
fn fake_openocd_registers_json_verifies_g474_dbank_guard_before_flash_write() {
    use std::sync::atomic::AtomicBool;

    let temp = tempfile::tempdir().expect("tempdir");
    let state_dir = temp.path().join("fake-state");
    fs::create_dir_all(&state_dir).expect("mkdir fake-state");

    let tk_root = temp.path().join("toolkit");
    let bin_dir = tk_root.join("openocd/bin");
    fs::create_dir_all(&bin_dir).expect("mkdir openocd/bin");
    fs::create_dir_all(tk_root.join("openocd/share/openocd/scripts")).expect("mkdir scripts");

    let fake_src = Path::new(env!("CARGO_BIN_EXE_nodu-fake-openocd"));
    let openocd_exe = if cfg!(windows) {
        "openocd.exe"
    } else {
        "openocd"
    };
    fs::copy(fake_src, bin_dir.join(openocd_exe)).expect("install nodu-fake-openocd");
    fs::write(
        bin_dir.join("fake-openocd.json"),
        serde_json::to_string(&json!({ "dir": state_dir.display().to_string() })).unwrap(),
    )
    .expect("write fake-openocd.json");

    let resources =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scope-extension/resources/stm32");
    let catalog = nodu_embedded::catalog::Catalog::new(&resources);
    let g474 = catalog.chip("STM32G474RETx").expect("STM32G474RETx");
    let board = nodu_embedded::catalog::Board {
        value: json!({"id": "g474-fake-openocd", "mcu": "STM32G474RETx"}),
        dir: resources,
    };
    let toolkit = nodu_embedded::toolkit::Toolkit {
        root: tk_root,
        manifest: json!({}),
    };
    let out = nodu_embedded::proto::Output::new(Box::new(std::io::sink()));
    let cancel = AtomicBool::new(false);
    let session = nodu_embedded::stlink::Session {
        toolkit: &toolkit,
        chip: &g474,
        board: &board,
        serial: "FAKEG474",
        out: &out,
        cancel: &cancel,
        run_id: "fake-openocd-g474",
    };

    let fw_path = temp.path().join("fw.bin");
    let rb_path = temp.path().join("rb.bin");
    let fw_bytes = [0x00u8, 0x80, 0x01, 0x20, 0x01, 0x01, 0x00, 0x08];
    fs::write(&fw_path, fw_bytes).expect("write fw.bin");
    let uid_words = "0x0671ff37 0x3634574e 0x431e5512";

    // 1. DBANK = 0 (`0x0000_0000`) -> rejected with `flashGeometryMismatch` before erase/program.
    fs::write(
        state_dir.join("registers.json"),
        serde_json::to_string(&json!({
            "0xe0042000": "0x10006469",
            "0x1fff75e0": 512,
            "0x40022020": "0x00000000"
        }))
        .unwrap(),
    )
    .expect("write registers.json (DBANK=0)");

    let mismatch = session
        .program(uid_words, &fw_path, &rb_path, 8)
        .expect_err("DBANK=0 must fail closed");
    assert_eq!(mismatch.code, "flashGeometryMismatch");
    assert!(mismatch.message.contains("0x40022020"));
    assert!(!state_dir.join("oneshot-flash.bin").exists());

    // 2. DBANK = 1 (`0x0040_0000`) -> passes hardware option guard and writes Flash.
    fs::write(
        state_dir.join("registers.json"),
        serde_json::to_string(&json!({
            "0xe0042000": "0x10006469",
            "0x1fff75e0": 512,
            "0x40022020": "0x00400000"
        }))
        .unwrap(),
    )
    .expect("write registers.json (DBANK=1)");

    session
        .program(uid_words, &fw_path, &rb_path, 8)
        .expect("DBANK=1 must pass and program");
    assert_eq!(fs::read(&rb_path).expect("readback"), fw_bytes);
}
