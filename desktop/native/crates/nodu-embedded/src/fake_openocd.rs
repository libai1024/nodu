// SPDX-License-Identifier: MIT
//! Stand-in OpenOCD for integration tests (feature `test-doubles`, never in release builds).
//!
//! Tests place this binary as `openocd/bin/openocd` of a temporary toolkit copy, next to a
//! `fake-openocd.json` written by the test: `{"dir": "<test directory>"}`. The fake then
//! serves the Tcl protocol on the `tcl_port` OpenOCD would use, in front of a fake target:
//! Flash 0xff with the load segments of `<dir>/elf` (when that file names an ELF), RAM zero
//! with `.data` initial values, the chip UID, and a valid RTT identifier at `_SEGGER_RTT`.
//! `uwTick` advances by one every millisecond. RTT down bytes are echoed back as
//! `echo:<bytes>`. Every start appends `START <args>` and every Tcl command `CMD <command>`
//! to `<dir>/openocd.log`; `<dir>/fail` containing `probe` or `target` makes `init` fail.
//! One-shot command lines (download, identify) fail like a missing probe after `<dir>/oneshot-delay-ms`.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use nodu_probe::Firmware;
use nodu_probe::mock::MockOpenOcd;

const FLASH: u32 = 0x0800_0000;
const FLASH_SIZE: usize = 1024 * 1024;
const RAM: u32 = 0x2000_0000;
const RAM_SIZE: usize = 192 * 1024;
const UID_F1: u32 = 0x1fff_f7e8;
const UID_F4: u32 = 0x1fff_7a10;
const UID_G4: u32 = 0x1fff_7590;
const UID: [u8; 12] = [
    0x37, 0xff, 0x71, 0x06, 0x4e, 0x57, 0x34, 0x36, 0x12, 0x55, 0x1e, 0x43,
];

fn parse_u32_token(text: &str) -> Option<u32> {
    let trimmed = text.trim();
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        u32::from_str_radix(hex, 16).ok()
    } else {
        trimmed.parse::<u32>().ok()
    }
}

fn load_configured_registers(dir: &Path) -> Option<BTreeMap<u32, u32>> {
    let raw = fs::read_to_string(dir.join("registers.json")).ok()?;
    let obj = serde_json::from_str::<serde_json::Value>(&raw)
        .ok()?
        .as_object()?
        .clone();
    let mut map = BTreeMap::new();
    for (k, v) in obj {
        let Some(addr) = parse_u32_token(&k) else {
            continue;
        };
        let val = v
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .or_else(|| v.as_str().and_then(parse_u32_token));
        if let Some(word) = val {
            map.insert(addr, word);
        }
    }
    Some(map)
}

fn append(dir: &Path, line: &str) {
    if let Ok(mut file) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("openocd.log"))
    {
        let _ = writeln!(file, "{line}");
    }
}

fn config_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let text = fs::read_to_string(exe.parent()?.join("fake-openocd.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value["dir"].as_str().map(PathBuf::from)
}

fn write_rtt_control_block(
    slot: &mut [u8],
    up_buf: u32,
    up_size: u32,
    down_buf: u32,
    down_size: u32,
) {
    slot.fill(0);
    slot[0..10].copy_from_slice(b"SEGGER RTT");
    slot[16..20].copy_from_slice(&1u32.to_le_bytes());
    slot[20..24].copy_from_slice(&1u32.to_le_bytes());
    slot[28..32].copy_from_slice(&up_buf.to_le_bytes());
    slot[32..36].copy_from_slice(&up_size.to_le_bytes());
    slot[52..56].copy_from_slice(&down_buf.to_le_bytes());
    slot[56..60].copy_from_slice(&down_size.to_le_bytes());
}

fn memory(
    firmware: Option<&Firmware>,
    configured_regs: Option<&BTreeMap<u32, u32>>,
) -> Vec<(u32, Vec<u8>)> {
    let mut flash = vec![0xff; FLASH_SIZE];
    let mut ram = vec![0; RAM_SIZE];
    for segment in firmware.map(Firmware::segments).unwrap_or_default() {
        let place = |base: u32, area: &mut Vec<u8>, at: u32| {
            if let Some(offset) = at
                .checked_sub(base)
                .map(|o| o as usize)
                .filter(|o| o + segment.data.len() <= area.len())
            {
                area[offset..offset + segment.data.len()].copy_from_slice(&segment.data);
            }
        };
        place(FLASH, &mut flash, segment.address);
        if segment.virtual_address >= RAM {
            place(RAM, &mut ram, segment.virtual_address);
        }
    }
    if let Some((address, _)) = firmware.and_then(|f| f.symbol("_SEGGER_RTT"))
        && let Some(offset) = address
            .checked_sub(RAM)
            .map(|o| o as usize)
            .filter(|o| o + 72 <= RAM_SIZE)
    {
        let (up_buf, down_buf) = if address + 72 + 256 + 16 <= RAM + 20 * 1024 {
            (address + 72, address + 72 + 256)
        } else {
            (RAM, RAM + 256)
        };
        write_rtt_control_block(&mut ram[offset..offset + 72], up_buf, 256, down_buf, 16);
    }
    let mut regions = vec![
        (FLASH, flash),
        (RAM, ram),
        (UID_F1, UID.to_vec()),
        (UID_F4, UID.to_vec()),
        (UID_G4, UID.to_vec()),
    ];
    if let Some(regs) = configured_regs {
        for (&addr, &word) in regs {
            regions.push((addr, word.to_le_bytes().to_vec()));
        }
    }
    regions
}

fn format_read_words(regs: &BTreeMap<u32, u32>, addr: u32, width: u32, count: u32) -> String {
    let uid_words = [
        u32::from_le_bytes([UID[0], UID[1], UID[2], UID[3]]),
        u32::from_le_bytes([UID[4], UID[5], UID[6], UID[7]]),
        u32::from_le_bytes([UID[8], UID[9], UID[10], UID[11]]),
    ];
    let mut parts = Vec::with_capacity(count as usize);
    for idx in 0..count {
        let cur = addr.wrapping_add(idx * (width / 8).max(1));
        let word = if let Some(&v) = regs.get(&cur) {
            v
        } else if matches!(addr, UID_F1 | UID_F4 | UID_G4) && (idx as usize) < uid_words.len() {
            uid_words[idx as usize]
        } else {
            0
        };
        if width == 16 {
            parts.push(format!("0x{:04x}", word & 0xffff));
        } else {
            parts.push(format!("0x{word:08x}"));
        }
    }
    parts.join(" ")
}

fn eval_read_memory_expr(expr: &str, regs: &BTreeMap<u32, u32>) -> Option<String> {
    let body = expr
        .trim()
        .strip_prefix("read_memory ")
        .unwrap_or(expr.trim());
    let mut tokens = body.split_whitespace();
    let addr = parse_u32_token(tokens.next()?)?;
    let width = tokens.next()?.parse::<u32>().ok()?;
    let count = tokens.next()?.parse::<u32>().ok()?;
    Some(format_read_words(regs, addr, width, count))
}

fn extract_brace_arg(rest: &str) -> Option<(&str, &str)> {
    let after_open = rest.trim_start().strip_prefix('{')?;
    after_open.split_once('}')
}

fn run_oneshot_emulation(dir: &Path, commands: &[&str], regs: &BTreeMap<u32, u32>) -> ! {
    eprintln!("Info : STLINK V2J37S7 (API v2) VID:PID 0483:3748");
    eprintln!("Info : Target voltage: 3.300");
    let mut vars: BTreeMap<String, String> = BTreeMap::new();
    let flash_store = dir.join("oneshot-flash.bin");
    let mut after_init = false;

    for &raw_cmd in commands {
        let cmd = raw_cmd.trim();
        if cmd == "init" {
            after_init = true;
            continue;
        }
        if !after_init {
            continue;
        }
        append(dir, &format!("ONESHOT_CMD {cmd}"));
        if cmd == "shutdown" {
            break;
        }
        if let Some(rest) = cmd.strip_prefix("set ") {
            if let Some((var, rhs)) = rest.split_once(" [")
                && let Some(inner) = rhs.strip_suffix(']')
                && let Some(val) = eval_read_memory_expr(inner, regs)
            {
                vars.insert(var.trim().to_owned(), val);
            }
            continue;
        }
        if let Some(rest) = cmd.strip_prefix("if {([read_memory ") {
            // `if {([read_memory 0x40022020 32 1] & 0x00400000) != 0x00400000} {error TAG}`
            if let Some((read_part, tail)) = rest.split_once("] & ")
                && let Some((mask_str, tail2)) = tail.split_once(") != ")
                && let Some((exp_str, err_part)) = tail2.split_once("} {error ")
                && let Some(tag) = err_part.strip_suffix('}')
                && let Some(val_str) =
                    eval_read_memory_expr(&format!("read_memory {read_part}"), regs)
                && let (Some(actual), Some(mask), Some(expected)) = (
                    parse_u32_token(&val_str),
                    parse_u32_token(mask_str),
                    parse_u32_token(exp_str),
                )
                && (actual & mask) != expected
            {
                eprintln!("Error: {}", tag.trim());
                std::process::exit(1);
            }
            continue;
        }
        if let Some(rest) = cmd.strip_prefix("if {[read_memory ") {
            // `if {[read_memory 0x... 32 3] ne {uid}} {error NODU_CHIP_CHANGED}`
            if let Some((read_part, tail)) = rest.split_once("] ne {")
                && let Some((expected_uid, err_part)) = tail.split_once("}} {error ")
                && let Some(tag) = err_part.strip_suffix('}')
                && let Some(actual_uid) =
                    eval_read_memory_expr(&format!("read_memory {read_part}"), regs)
                && actual_uid != expected_uid.trim()
            {
                eprintln!("Error: {}", tag.trim());
                std::process::exit(1);
            }
            continue;
        }
        if let Some(rest) = cmd.strip_prefix("if {(($") {
            let _ = rest;
        }
        if let Some(rest) = cmd.strip_prefix("if {($nodu_id & 0xfff) == ") {
            if let Some((exp_str, body_with_brace)) = rest.split_once("} {")
                && let Some(body) = body_with_brace.strip_suffix('}')
                && let (Some(id_val), Some(exp_id)) = (
                    vars.get("nodu_id").and_then(|s| parse_u32_token(s)),
                    parse_u32_token(exp_str),
                )
                && (id_val & 0xfff) == exp_id
            {
                for sub in body.split(';') {
                    emit_echo_command(sub.trim(), &vars, regs);
                }
            }
            continue;
        }
        if let Some(rest) = cmd.strip_prefix("flash write_image erase ") {
            if let Some((img_path, _)) = extract_brace_arg(rest)
                && let Ok(bytes) = fs::read(img_path)
            {
                let _ = fs::write(&flash_store, bytes);
            }
            continue;
        }
        if let Some(rest) = cmd.strip_prefix("dump_image ") {
            if let Some((out_path, after_path)) = extract_brace_arg(rest) {
                let len = after_path
                    .split_whitespace()
                    .nth(1)
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(0);
                let data = fs::read(&flash_store).unwrap_or_else(|_| vec![0xff; len]);
                let slice = if data.len() >= len {
                    &data[..len]
                } else {
                    &data[..]
                };
                let _ = fs::write(out_path, slice);
            }
            continue;
        }
        emit_echo_command(cmd, &vars, regs);
    }
    std::process::exit(0);
}

fn emit_echo_command(cmd: &str, vars: &BTreeMap<String, String>, regs: &BTreeMap<u32, u32>) {
    let Some(rest) = cmd.strip_prefix("echo ") else {
        return;
    };
    let unquoted = rest
        .trim()
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(rest.trim());
    let mut rendered = unquoted.to_owned();
    for (k, v) in vars {
        rendered = rendered.replace(&format!("${k}"), v);
    }
    while let (Some(open), Some(close)) = (rendered.find('['), rendered.find(']')) {
        if close <= open {
            break;
        }
        let inner = &rendered[open + 1..close];
        let replacement = eval_read_memory_expr(inner, regs).unwrap_or_default();
        rendered.replace_range(open..=close, &replacement);
    }
    println!("{rendered}");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let commands: Vec<&str> = args
        .windows(2)
        .filter(|w| w[0] == "-c")
        .map(|w| w[1].as_str())
        .collect();
    let port = commands
        .iter()
        .find_map(|c| c.strip_prefix("tcl_port "))
        .and_then(|p| p.trim().parse::<u16>().ok());
    let dir = config_dir().unwrap_or_else(std::env::temp_dir);
    append(&dir, &format!("START {}", args.join("\u{1f}")));
    let configured_regs = load_configured_registers(&dir);
    let (Some(port), true) = (port, commands.contains(&"init")) else {
        if commands.contains(&"init")
            && let Some(regs) = configured_regs.as_ref()
        {
            run_oneshot_emulation(&dir, &commands, regs);
        }
        // One-shot command lines (identify, program) are not emulated unless `registers.json`
        // opts in; `<dir>/oneshot-delay-ms` keeps them busy.
        let delay = fs::read_to_string(dir.join("oneshot-delay-ms"))
            .ok()
            .and_then(|t| t.trim().parse().ok())
            .unwrap_or(0);
        std::thread::sleep(Duration::from_millis(delay));
        eprintln!("Error: open failed");
        std::process::exit(1);
    };
    match fs::read_to_string(dir.join("fail"))
        .unwrap_or_default()
        .trim()
    {
        "probe" => {
            eprintln!("Error: open failed");
            std::process::exit(1);
        }
        "target" => {
            eprintln!(
                "Info : Target voltage: 3.245\nError: init mode failed (unable to connect to the target)"
            );
            std::process::exit(1);
        }
        _ => {}
    }
    let init_delay = fs::read_to_string(dir.join("init-delay-ms"))
        .ok()
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or(0);
    if init_delay > 0 {
        std::thread::sleep(Duration::from_millis(init_delay));
    }
    let firmware = fs::read_to_string(dir.join("elf"))
        .ok()
        .and_then(|p| Firmware::load(Path::new(p.trim())).ok());
    let tick = firmware
        .as_ref()
        .and_then(|f| f.symbol("uwTick"))
        .map(|(address, _)| address);
    let mock = match MockOpenOcd::bind(
        SocketAddr::from(([127, 0, 0, 1], port)),
        memory(firmware.as_ref(), configured_regs.as_ref()),
    ) {
        Ok(mock) => mock,
        Err(e) => {
            eprintln!("Error: couldn't bind tcl to socket on port {port}: {e}");
            std::process::exit(1);
        }
    };
    eprintln!("Info : Listening on port {port} for tcl connections");
    let started = Instant::now();
    let (mut logged, mut echoed, mut greeted) = (0, 0, false);
    while !mock.wait_shutdown(Duration::from_millis(5)) {
        if let Some(address) = tick {
            let ms = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
            mock.poke(address, &ms.to_le_bytes());
        }
        if !greeted && !mock.rtt_servers().is_empty() {
            greeted = true;
            mock.rtt_send("RTT 你好\n".as_bytes());
        }
        let received = mock.rtt_received();
        if received.len() > echoed {
            let mut reply = b"echo:".to_vec();
            reply.extend_from_slice(&received[echoed..]);
            mock.rtt_send(&reply);
            echoed = received.len();
        }
        let commands = mock.commands();
        for command in &commands[logged..] {
            append(&dir, &format!("CMD {command}"));
        }
        logged = commands.len();
    }
    for command in &mock.commands()[logged..] {
        append(&dir, &format!("CMD {command}"));
    }
    append(&dir, "EXIT");
    eprintln!("shutdown command invoked");
}
