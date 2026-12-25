// SPDX-License-Identifier: MIT
//! RTT through the fake OpenOCD's RTT server: byte-exact in both directions.

use std::time::{Duration, Instant};

use super::support::{RAM, assert_whitelisted, attach, sample_regions};
use crate::error::code;
use crate::memory::Region;
use crate::mock::MockOpenOcd;
use crate::rtt::RttOptions;

fn regions_with_control_block() -> Vec<(u32, Vec<u8>)> {
    let mut regions = sample_regions();
    regions[0].1[0x800..0x80a].copy_from_slice(b"SEGGER RTT");
    regions
}

#[test]
fn utf8_split_across_chunks_arrives_intact() {
    let mock = MockOpenOcd::start(regions_with_control_block()).unwrap();
    let mut session = attach(&mock);
    let mut channel = session
        .rtt_open(&RttOptions::new(Region::new(RAM, 0x1000)))
        .unwrap();
    assert_eq!(channel.channel(), 0);
    assert_eq!(channel.channels().up[0].name, "Terminal");
    let text = "温度 23.5℃，重量 12.0 克\n";
    let bytes = text.as_bytes();
    for piece in [&bytes[..1], &bytes[1..4], &bytes[4..11], &bytes[11..]] {
        mock.rtt_send(piece);
    }
    let mut received = Vec::new();
    let mut buffer = [0u8; 7];
    let deadline = Instant::now() + Duration::from_secs(3);
    while received.len() < bytes.len() && Instant::now() < deadline {
        let n = channel
            .read(&mut buffer, Duration::from_millis(50))
            .unwrap();
        received.extend_from_slice(&buffer[..n]);
    }
    assert_eq!(received, bytes);
    assert_eq!(String::from_utf8(received).unwrap(), text);
    let reply = "设定 1 千克\r\n".as_bytes();
    let mut writer = channel.try_clone().unwrap();
    writer.write_all(reply).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while mock.rtt_received().len() < reply.len() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(mock.rtt_received(), reply);
    let port = channel.port();
    let commands = mock.commands();
    for expected in [
        "rtt setup 0x20000000 4096 \"SEGGER RTT\"".to_string(),
        "rtt polling_interval 20".into(),
        "rtt start".into(),
        "rtt channels".into(),
        format!("rtt server start {port} 0"),
    ] {
        assert!(
            commands.contains(&expected),
            "missing {expected} in {commands:?}"
        );
    }
    session.rtt_close();
    assert!(mock.commands().contains(&format!("rtt server stop {port}")));
    assert!(mock.rtt_servers().is_empty());
    assert_whitelisted(&mock);
}

#[test]
fn missing_control_block_is_rtt_not_found() {
    let mock = MockOpenOcd::start(sample_regions()).unwrap();
    let mut session = attach(&mock);
    let error = session
        .rtt_open(&RttOptions::new(Region::new(RAM, 0x1000)))
        .unwrap_err();
    assert_eq!(error.code, code::RTT_NOT_FOUND);
    assert!(
        !mock
            .commands()
            .iter()
            .any(|c| c.starts_with("rtt server start"))
    );
    let mock = MockOpenOcd::start(regions_with_control_block()).unwrap();
    let mut session = attach(&mock);
    let options = RttOptions {
        channel: 3,
        ..RttOptions::new(Region::new(RAM, 0x1000))
    };
    assert_eq!(
        session.rtt_open(&options).unwrap_err().code,
        code::RTT_NOT_FOUND
    );
    let outside = RttOptions::new(Region::new(0x0800_0000, 0x100));
    assert_eq!(
        session.rtt_open(&outside).unwrap_err().code,
        code::NOT_IN_RAM
    );
    assert_whitelisted(&mock);
}

/// A SEGGER-layout control block: `(buffer, size, write offset, read offset)` per channel.
fn control_block(up: &[(u32, u32, u32, u32)], down: &[(u32, u32, u32, u32)]) -> Vec<u8> {
    let mut bytes = b"SEGGER RTT\0\0\0\0\0\0".to_vec();
    bytes.extend(
        u32::try_from(up.len())
            .expect("up channel count fits in u32")
            .to_le_bytes(),
    );
    bytes.extend(
        u32::try_from(down.len())
            .expect("down channel count fits in u32")
            .to_le_bytes(),
    );
    for (buffer, size, write, read) in up.iter().chain(down) {
        for word in [RAM + 0x7f0, *buffer, *size, *write, *read, 0] {
            bytes.extend(word.to_le_bytes());
        }
    }
    bytes
}

const BLOCK: u32 = RAM + 0x800;

fn regions_with(block: &[u8]) -> Vec<(u32, Vec<u8>)> {
    let mut regions = sample_regions();
    regions[0].1[0x800..0x800 + block.len()].copy_from_slice(block);
    regions
}

#[test]
fn known_control_block_is_checked_before_rtt_start() {
    let good = control_block(&[(RAM + 0x900, 256, 0, 0)], &[(RAM + 0xa00, 16, 3, 3)]);
    let mock = MockOpenOcd::start(regions_with(&good)).unwrap();
    let mut session = attach(&mock);
    let block = session.rtt_control_block(BLOCK).unwrap();
    assert_eq!(block.size, 72);
    assert_eq!((block.up[0].buffer, block.up[0].size), (RAM + 0x900, 256));
    assert_eq!(
        (block.down[0].buffer, block.down[0].write_offset),
        (RAM + 0xa00, 3)
    );
    let channel = session
        .rtt_open_at(&RttOptions::new(Region::new(RAM, 0x4000)), BLOCK)
        .unwrap();
    assert_eq!(channel.channel(), 0);
    let commands = mock.commands();
    let setup = commands
        .iter()
        .position(|c| c.starts_with("rtt setup"))
        .unwrap();
    assert_eq!(
        commands[setup], "rtt setup 0x20000800 72 \"SEGGER RTT\"",
        "OpenOCD searches exactly the checked block"
    );
    assert!(
        commands[..setup]
            .iter()
            .all(|c| c.starts_with("read_memory 0x200008")),
        "{commands:?}"
    );
    assert!(
        setup >= 2,
        "header and descriptors were read first: {commands:?}"
    );
    session.rtt_close();
    assert_whitelisted(&mock);
}

#[test]
fn bad_control_blocks_never_start_rtt() {
    let end = RAM + 20 * 1024;
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        (
            "no id",
            control_block(&[(RAM + 0x900, 256, 0, 0)], &[])
                .iter()
                .enumerate()
                .map(|(i, b)| if i == 0 { b'X' } else { *b })
                .collect(),
            code::RTT_NOT_FOUND,
        ),
        (
            "up buffer in flash",
            control_block(&[(0x0800_0000, 256, 0, 0)], &[]),
            code::NOT_IN_RAM,
        ),
        (
            "down buffer past RAM",
            control_block(&[(RAM + 0x900, 256, 0, 0)], &[(end - 8, 16, 0, 0)]),
            code::NOT_IN_RAM,
        ),
        (
            "down buffer wraps",
            control_block(&[(RAM + 0x900, 256, 0, 0)], &[(0xffff_fff0, 0x40, 0, 0)]),
            code::NOT_IN_RAM,
        ),
        (
            "write offset past size",
            control_block(&[(RAM + 0x900, 256, 0, 0)], &[(RAM + 0xa00, 16, 16, 0)]),
            code::RTT_NOT_FOUND,
        ),
        (
            "read offset past size",
            control_block(&[(RAM + 0x900, 256, 0, 999)], &[]),
            code::RTT_NOT_FOUND,
        ),
        (
            "buffer over the block",
            control_block(&[(BLOCK + 8, 64, 0, 0)], &[]),
            code::RTT_NOT_FOUND,
        ),
        (
            "channel 0 inactive",
            control_block(&[(0, 0, 0, 0)], &[(0, 0, 0, 0)]),
            code::RTT_NOT_FOUND,
        ),
    ];
    for (name, block, wanted) in cases {
        let mock = MockOpenOcd::start(regions_with(&block)).unwrap();
        let mut session = attach(&mock);
        let error = session
            .rtt_open_at(&RttOptions::new(Region::new(RAM, 0x4000)), BLOCK)
            .unwrap_err();
        assert_eq!(error.code, wanted, "{name}: {}", error.message);
        assert!(
            mock.commands().iter().all(|c| c.starts_with("read_memory")),
            "{name}: {:?}",
            mock.commands()
        );
    }
    let mut counts = control_block(&[(RAM + 0x900, 256, 0, 0)], &[]);
    counts[16..20].copy_from_slice(&1000u32.to_le_bytes());
    let mock = MockOpenOcd::start(regions_with(&counts)).unwrap();
    let mut session = attach(&mock);
    assert_eq!(
        session.rtt_control_block(BLOCK).unwrap_err().code,
        code::RTT_NOT_FOUND
    );
    assert_eq!(mock.commands().len(), 1, "only the header was read");
    assert_eq!(
        session.rtt_control_block(0x0800_0000).unwrap_err().code,
        code::NOT_IN_RAM
    );
    assert_eq!(
        session.rtt_control_block(end - 20).unwrap_err().code,
        code::NOT_IN_RAM
    );
    let two = control_block(&[(RAM + 0x900, 256, 0, 0)], &[]);
    let block = crate::rtt::check_control_block(
        BLOCK,
        &two,
        &crate::MemoryMap::stm32(64 * 1024, 20 * 1024),
    )
    .unwrap();
    let options = RttOptions {
        channel: 1,
        ..RttOptions::new(Region::new(RAM, 0x4000))
    };
    assert_eq!(block.up.len(), 1);
    let mock = MockOpenOcd::start(regions_with(&two)).unwrap();
    let mut session = attach(&mock);
    assert_eq!(
        session.rtt_open_at(&options, BLOCK).unwrap_err().code,
        code::RTT_NOT_FOUND
    );
    assert!(!mock.commands().iter().any(|c| c.starts_with("rtt")));
}

#[test]
fn direction_checks_reject_down_only_and_forbid_writes_without_down_buffer() {
    let opts = RttOptions::new(Region::new(RAM, 0x4000));
    for (name, block) in [
        (
            "down only, no up",
            control_block(&[], &[(RAM + 0xa00, 16, 0, 0)]),
        ),
        (
            "up size zero, down active",
            control_block(&[(RAM + 0x900, 0, 0, 0)], &[(RAM + 0xa00, 16, 0, 0)]),
        ),
    ] {
        let mock = MockOpenOcd::start(regions_with(&block)).unwrap();
        let mut session = attach(&mock);
        let err_at = session.rtt_open_at(&opts, BLOCK).unwrap_err();
        assert_eq!(err_at.code, code::RTT_NOT_FOUND, "{name}: {err_at}");
        assert!(
            !mock.commands().iter().any(|c| c.starts_with("rtt")),
            "{name} rtt_open_at must stop before rtt setup: {:?}",
            mock.commands()
        );

        let err_scan = session.rtt_open(&opts).unwrap_err();
        assert_eq!(err_scan.code, code::RTT_NOT_FOUND, "{name}: {err_scan}");
        assert!(
            !mock
                .commands()
                .iter()
                .any(|c| c.starts_with("rtt server start")),
            "{name} rtt_open must not start rtt server: {:?}",
            mock.commands()
        );
        assert!(
            mock.commands().contains(&"rtt stop".to_string()),
            "{name} rtt_open stops rtt polling after rejecting channel"
        );
        assert_whitelisted(&mock);
    }

    for (name, block) in [
        (
            "up only, no down",
            control_block(&[(RAM + 0x900, 256, 0, 0)], &[]),
        ),
        (
            "up active, down size zero",
            control_block(&[(RAM + 0x900, 256, 0, 0)], &[(RAM + 0xa00, 0, 0, 0)]),
        ),
    ] {
        let mock = MockOpenOcd::start(regions_with(&block)).unwrap();
        let mut session = attach(&mock);
        let mut ch = session.rtt_open_at(&opts, BLOCK).unwrap();
        assert!(!ch.can_write(), "{name}");
        mock.rtt_send(b"hello\n");
        let mut buf = [0u8; 16];
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut got = Vec::new();
        while got.len() < 6 && Instant::now() < deadline {
            let n = ch.read(&mut buf, Duration::from_millis(50)).unwrap();
            got.extend_from_slice(&buf[..n]);
        }
        assert_eq!(got, b"hello\n", "{name}");
        let write_err = ch.write_all(b"cmd\n").unwrap_err();
        assert_eq!(write_err.code, code::WRITE_FAILED, "{name}: {write_err}");
        let mut cloned = ch.try_clone().unwrap();
        assert!(!cloned.can_write(), "{name}");
        assert_eq!(
            cloned.write_all(b"cmd\n").unwrap_err().code,
            code::WRITE_FAILED,
            "{name}"
        );
        assert!(mock.rtt_received().is_empty(), "{name}");
        session.rtt_close();
        assert_whitelisted(&mock);
    }
}

#[test]
fn rtt_port_conflict_retries_boundedly_and_recovers() {
    let held_a = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let held_b = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port_a = held_a.local_addr().unwrap().port();
    let port_b = held_b.local_addr().unwrap().port();
    let good_port = {
        let tmp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        tmp.local_addr().unwrap().port()
    };

    let mock = MockOpenOcd::start(regions_with_control_block()).unwrap();
    let mut session = attach(&mock);
    let opts = RttOptions::new(Region::new(RAM, 0x1000));
    let mut seq = [port_a, port_b, good_port].into_iter();
    let mut channel = session
        .rtt_open_with_ports(&opts, || Ok(seq.next().unwrap()))
        .unwrap();
    assert_eq!(channel.port(), good_port);
    mock.rtt_send(b"ok");
    let mut buf = [0u8; 8];
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut got = Vec::new();
    while got.len() < 2 && Instant::now() < deadline {
        let n = channel.read(&mut buf, Duration::from_millis(50)).unwrap();
        got.extend_from_slice(&buf[..n]);
    }
    assert_eq!(got, b"ok");
    let cmds = mock.commands();
    assert!(cmds.contains(&format!("rtt server start {port_a} 0")));
    assert!(cmds.contains(&format!("rtt server start {port_b} 0")));
    assert!(cmds.contains(&format!("rtt server start {good_port} 0")));
    session.rtt_close();

    let mut attempts = 0usize;
    let err = session
        .rtt_open_with_ports(&opts, || {
            attempts += 1;
            Ok(port_a)
        })
        .unwrap_err();
    assert_eq!(err.code, code::BAD_REPLY);
    assert_eq!(attempts, 4, "bounded to 4 port bind attempts");
    assert_eq!(
        mock.commands().last().map(String::as_str),
        Some("rtt stop"),
        "stops RTT polling when port retries are exhausted"
    );
    drop((held_a, held_b));
    assert_whitelisted(&mock);
}
