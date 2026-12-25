// SPDX-License-Identifier: MIT
//! Command whitelist, launch arguments and Tcl client failure modes.

use std::time::{Duration, Instant};

use super::support::{FLASH, RAM, assert_whitelisted, attach, memory, sample_regions};
use crate::error::code;
use crate::memory::Region;
use crate::mock::{Fault, MockOpenOcd};
use crate::openocd::{Launch, check_config, classify_exit};
use crate::tcl::{TclClient, Width, check_command, parse_rtt_channels, parse_values};

#[test]
fn whitelist_allows_only_observation_commands() {
    let mem = memory();
    for ok in [
        "read_memory 0x20000000 32 4",
        "read_memory 0x08000000 8 1",
        "write_memory 0x20000010 32 {0x12345678}",
        "write_memory 0x20004ffc 8 {0x1 0x2 0x3 0x4}",
        "rtt setup 0x20000000 20480 \"SEGGER RTT\"",
        "rtt start",
        "rtt stop",
        "rtt channels",
        "rtt polling_interval 20",
        "rtt server start 50123 0",
        "rtt server stop 50123",
        "shutdown",
    ] {
        assert!(check_command(ok, &mem).is_ok(), "{ok}");
    }
    for rejected in [
        "halt",
        "reset",
        "reset run",
        "reset halt",
        "program firmware.elf verify reset",
        "flash write_image erase firmware.bin 0x08000000",
        "flash erase_sector 0 0 last",
        "mww 0x40021000 1",
        "mdw 0x20000000",
        "resume",
        "step",
        "init",
        "read_memory 0x20000000 32 4; halt",
        "read_memory [halt] 32 1",
        "read_memory 0x20000000 12 1",
        "read_memory 0x20000000 32 0",
        "read_memory $addr 32 1",
        "rtt setup 0x20000000 1024 \"OTHER ID\"",
        "rtt server start 0 0",
        "write_memory 0x20000000 32 {0x1} ; reset",
        "write_memory 0x20000000 8 {0x100}",
        "write_memory 0x20000000 32 {[halt]}",
        "read_memory 0x20000000 32 1\nhalt",
    ] {
        let error = check_command(rejected, &mem).unwrap_err();
        assert_eq!(error.code, code::COMMAND_REJECTED, "{rejected}");
    }
    for wrapping in [
        "read_memory 0xffffffff 32 1",
        "read_memory 0xffffffffffffffff 8 1",
        "read_memory 0xfffffff0 32 65536",
        "read_memory 0x100000000 8 1",
    ] {
        assert_eq!(
            check_command(wrapping, &mem).unwrap_err().code,
            code::COMMAND_REJECTED,
            "{wrapping}"
        );
    }
    assert_eq!(
        check_command("read_memory 0xfffffffc 32 1", &mem)
            .unwrap_err()
            .code,
        code::NOT_IN_RAM
    );
    assert!(
        check_command(
            "read_memory 0xfffffffc 32 1",
            &memory().with_readable(Region::new(0xffff_fffc, 4))
        )
        .is_ok()
    );
    for outside in [
        "read_memory 0x40013804 32 1",
        "read_memory 0x40021000 32 1",
        "read_memory 0x20004ffe 32 1",
        "read_memory 0x0800fffe 32 1",
        "write_memory 0x08000000 32 {0x1}",
        "write_memory 0x40021018 32 {0x4}",
        "write_memory 0x20004ffe 32 {0x1}",
        "write_memory 0xffffffffffffffff 8 {0x1}",
        "write_memory 0xfffffffffffffffc 32 {0x1 0x2}",
        "rtt setup 0x08000000 1024 \"SEGGER RTT\"",
        "rtt setup 0x20004f00 1024 \"SEGGER RTT\"",
        "rtt setup 0xffffffffffffffff 16 \"SEGGER RTT\"",
    ] {
        assert_eq!(
            check_command(outside, &mem).map_err(|e| e.code),
            Err(code::NOT_IN_RAM),
            "{outside}"
        );
    }
}

#[test]
fn launch_arguments_are_validated() {
    let ok = Launch::new(
        "openocd",
        [
            "-s",
            "/toolkit/openocd/scripts",
            "-f",
            "interface/stlink.cfg",
            "-c",
            "adapter serial 066DFF485550755187121418",
            "-c",
            "adapter usb location 3-1.2.1",
            "-c",
            "set CPUTAPID 0",
            "-f",
            "target/stm32f1x.cfg",
            "-c",
            "reset_config none",
            "-c",
            "adapter speed 1800",
            "-d2",
        ]
        .map(String::from)
        .to_vec(),
    );
    ok.validate().unwrap();
    let args = ok.session_args(50000);
    let tail: Vec<&str> = args[args.len() - 10..].iter().map(String::as_str).collect();
    assert_eq!(
        tail,
        [
            "-c",
            "bindto 127.0.0.1",
            "-c",
            "gdb_port disabled",
            "-c",
            "telnet_port disabled",
            "-c",
            "tcl_port 50000",
            "-c",
            "init"
        ]
    );
    for bad in [
        "halt",
        "reset",
        "reset halt",
        "init",
        "program x.elf",
        "gdb_port 3333",
        "tcl_port 6666",
        "telnet_port 4444",
        "bindto 0.0.0.0",
        "adapter speed 1000; halt",
        "adapter serial [exec rm]",
        "set CPUTAPID $x",
        "reset_config srst_only",
        "flash protect 0 0 last off",
        "shutdown",
        "source x.tcl",
    ] {
        assert_eq!(
            check_config(bad).unwrap_err().code,
            code::COMMAND_REJECTED,
            "{bad}"
        );
        let launch = Launch::new("openocd", vec!["-c".into(), bad.into()]);
        assert!(launch.validate().is_err(), "{bad}");
    }
    for bad in [
        vec!["-c"],
        vec!["--version"],
        vec!["x.cfg"],
        vec!["-f", "a\nb"],
        vec!["-p"],
    ] {
        assert!(
            Launch::new("openocd", bad.iter().map(|s| (*s).to_string()).collect())
                .validate()
                .is_err(),
            "{bad:?}"
        );
    }
}

#[test]
fn strict_launch_accepts_only_toolkit_scripts() {
    let scripts = tempfile::tempdir().unwrap();
    let dir = scripts.path().to_str().unwrap().to_string();
    let base = |extra: &[&str]| {
        let mut args: Vec<String> = [
            "-s",
            dir.as_str(),
            "-f",
            "interface/stlink.cfg",
            "-c",
            "set CPUTAPID 0",
            "-f",
            "target/stm32f1x.cfg",
            "-c",
            "adapter speed 1800",
        ]
        .map(String::from)
        .to_vec();
        args.extend(extra.iter().map(|s| (*s).to_string()));
        Launch::new("openocd", args)
    };
    base(&[]).validate_strict(scripts.path()).unwrap();
    base(&["-f", "board/stm32f103c8_blue_pill.cfg", "-d2"])
        .validate_strict(scripts.path())
        .unwrap();
    let dotted = format!("{dir}/.");
    base(&["-s", dotted.as_str()])
        .validate_strict(scripts.path())
        .unwrap();
    for extra in [
        &["-s", "/usr/share/openocd/scripts"][..],
        &["-f", "/tmp/evil.cfg"],
        &["-f", "../target/stm32f1x.cfg"],
        &["-f", "target/../../evil.cfg"],
        &["-f", "target/sub/x.cfg"],
        &["-f", "target/x.tcl"],
        &["-f", "target/.hidden.cfg"],
        &["-f", "tools/x.cfg"],
        &["-f", "stm32f1x.cfg"],
        &["-l", "openocd.log"],
        &["-c", "halt"],
    ] {
        let error = base(extra).validate_strict(scripts.path()).unwrap_err();
        assert_eq!(error.code, code::COMMAND_REJECTED, "{extra:?}");
        assert!(
            base(extra).validate().is_ok() || extra[0] == "-c",
            "{extra:?} passes the lenient check"
        );
    }
    let unsearched = Launch::new(
        "openocd",
        ["-f", "interface/stlink.cfg"].map(String::from).to_vec(),
    );
    assert!(unsearched.validate().is_ok());
    assert_eq!(
        unsearched.validate_strict(scripts.path()).unwrap_err().code,
        code::COMMAND_REJECTED
    );
    let options = crate::SessionOptions::new(
        Launch::new(
            "/nonexistent/openocd",
            ["-s", "/elsewhere", "-f", "target/stm32f1x.cfg"]
                .map(String::from)
                .to_vec(),
        ),
        memory(),
    );
    assert_eq!(
        crate::Session::open_strict(options, scripts.path())
            .unwrap_err()
            .code,
        code::COMMAND_REJECTED,
        "refused before spawning"
    );
}

#[test]
fn classifies_openocd_exit_output() {
    assert_eq!(
        classify_exit("Error: open failed", None).code,
        code::NO_PROBE
    );
    assert_eq!(
        classify_exit("Error: libusb_open() failed with LIBUSB_ERROR_ACCESS", None).code,
        code::PROBE_BUSY
    );
    assert_eq!(classify_exit("Info : Target voltage: 0.012345\nError: init mode failed (unable to connect to the target)", None).code, code::NO_POWER);
    assert_eq!(classify_exit("Info : Target voltage: 3.25\nError: init mode failed (unable to connect to the target)", None).code, code::NO_TARGET);
    assert_eq!(
        classify_exit("something else", None).code,
        code::PROCESS_EXITED
    );
}

#[test]
fn parses_replies() {
    assert_eq!(
        parse_values("0x1 0xff 0x20000000", 3, Width::W32),
        Some(vec![1, 255, 0x2000_0000])
    );
    assert_eq!(parse_values("0x1 0x2", 3, Width::W32), None);
    assert_eq!(parse_values("0x100", 1, Width::W8), None);
    assert_eq!(
        parse_values("read_memory: failed to read memory", 1, Width::W32),
        None
    );
    let channels = parse_rtt_channels("Channels: up=2, down=1\nUp-channels:\n0: Terminal 1024 0\n1: My Log 256 2\nDown-channels:\n0: Terminal 16 0\n").unwrap();
    assert_eq!(channels.up.len(), 2);
    assert_eq!(
        (
            channels.up[1].name.as_str(),
            channels.up[1].size,
            channels.up[1].flags
        ),
        ("My Log", 256, 2)
    );
    assert_eq!(channels.down[0].size, 16);
    assert!(parse_rtt_channels("rtt: Control block not available").is_none());
}

#[test]
fn client_reads_with_aligned_widths_and_rejects_before_sending() {
    let mock = MockOpenOcd::start(sample_regions()).unwrap();
    let mut client = TclClient::connect(mock.address(), memory(), Duration::from_secs(2)).unwrap();
    assert_eq!(client.memory(), &memory());
    assert_eq!(client.ram(), memory().ram.as_slice());
    assert_eq!(
        client.read_bytes(RAM + 0x41, 7).unwrap(),
        [0x00, 0xef, 0xbe, 0x40, 0xe2, 0x01, 0x00]
    );
    let commands = mock.commands();
    assert_eq!(
        commands,
        [
            "read_memory 0x20000041 8 1",
            "read_memory 0x20000042 16 1",
            "read_memory 0x20000044 32 1"
        ]
    );
    assert_eq!(
        client.read_bytes(FLASH + 0x100, 4).unwrap(),
        7u32.to_le_bytes()
    );
    let error = client.command("halt").unwrap_err();
    assert_eq!(error.code, code::COMMAND_REJECTED);
    let error = client.command("read_memory 0x40013804 32 1").unwrap_err();
    assert_eq!(error.code, code::NOT_IN_RAM);
    let error = client.read_memory(0x4001_3804, Width::W32, 1).unwrap_err();
    assert_eq!(error.code, code::NOT_IN_RAM);
    let error = client.read_bytes(0x4002_1000, 4).unwrap_err();
    assert_eq!(error.code, code::NOT_IN_RAM);
    let error = client.write_bytes(FLASH, &[1, 2, 3, 4]).unwrap_err();
    assert_eq!(error.code, code::NOT_IN_RAM);
    assert!(
        !mock.commands().iter().any(|c| {
            c.starts_with("halt")
                || c.starts_with("write_memory 0x08")
                || c.contains("0x40013804")
                || c.contains("0x40021000")
        }),
        "rejected commands never leave TclClient: {:?}",
        mock.commands()
    );
    client.write_bytes(RAM + 0x12, &[0xaa, 0xbb]).unwrap();
    assert_eq!(
        mock.commands().last().unwrap(),
        "write_memory 0x20000012 16 {0xbbaa}"
    );
    assert_eq!(mock.peek(RAM + 0x12, 2).unwrap(), [0xaa, 0xbb]);
    let big = client.read_bytes(RAM, 8192).unwrap();
    assert_eq!(big.len(), 8192);
    assert!(
        mock.commands()
            .iter()
            .any(|c| c == "read_memory 0x20000000 32 1024")
    );
    assert!(
        mock.commands()
            .iter()
            .any(|c| c == "read_memory 0x20001000 32 1024")
    );
    assert_whitelisted(&mock);
}

#[test]
fn timeout_breaks_the_connection() {
    let mock = MockOpenOcd::start(sample_regions()).unwrap();
    mock.add_fault(Fault::Delay {
        prefix: "read_memory".into(),
        delay: Duration::from_millis(1500),
    });
    let mut session = attach(&mock);
    session.set_command_timeout(Duration::from_millis(300));
    let started = Instant::now();
    let error = session.read_memory(RAM, 4).unwrap_err();
    assert_eq!(error.code, code::TIMEOUT);
    assert!(
        started.elapsed() < Duration::from_millis(1200),
        "timeout honoured"
    );
    mock.clear_faults();
    assert_eq!(session.broken().unwrap().code, code::TIMEOUT);
    assert_eq!(
        session.read_memory(RAM, 4).unwrap_err().code,
        code::DISCONNECTED
    );
}

#[test]
fn dropped_connection_and_read_errors_are_reported() {
    let mock = MockOpenOcd::start(sample_regions()).unwrap();
    mock.add_fault(Fault::ReadError {
        start: RAM + 0x100,
        end: RAM + 0x200,
    });
    let mut session = attach(&mock);
    let error = session.read_memory(RAM + 0x180, 4).unwrap_err();
    assert_eq!(error.code, code::READ_FAILED);
    assert!(error.message.contains("0x20000180"), "{}", error.message);
    assert_eq!(
        session.read_memory(RAM + 0x10, 4).unwrap(),
        0xdead_beef_u32.to_le_bytes(),
        "a read error keeps the session"
    );
    mock.add_fault(Fault::Drop {
        prefix: "read_memory 0x20000010".into(),
    });
    assert_eq!(
        session.read_memory(RAM + 0x10, 4).unwrap_err().code,
        code::DISCONNECTED
    );
    assert_eq!(
        session.read_memory(RAM, 4).unwrap_err().code,
        code::DISCONNECTED
    );
    assert_eq!(
        session.read_memory(0x4001_3804, 4).unwrap_err().code,
        code::NOT_IN_RAM
    );
    assert_whitelisted(&mock);
}
