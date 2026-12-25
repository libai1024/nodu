// SPDX-License-Identifier: MIT
//! Session behaviour against the in-process fake OpenOCD.

use serde_json::json;

use super::support::{FLASH, RAM, assert_whitelisted, attach, sample_program, sample_regions};
use crate::error::code;
use crate::framebuffer::{Format, FramebufferSpec};
use crate::mock::MockOpenOcd;

#[test]
fn batched_reads_merge_neighbours() {
    let mock = MockOpenOcd::start(sample_regions()).unwrap();
    let mut session = attach(&mock);
    let results = session.read_ranges(&[
        (RAM + 0x44, 4),
        (RAM + 0x10, 4),
        (RAM + 0x40, 1),
        (FLASH + 0x100, 4),
        (RAM, 0),
        (RAM + 0x2c, 2),
    ]);
    assert_eq!(results[0].as_ref().unwrap(), &123_456u32.to_le_bytes());
    assert_eq!(results[1].as_ref().unwrap(), &0xdead_beef_u32.to_le_bytes());
    assert_eq!(results[2].as_ref().unwrap(), &[0x12]);
    assert_eq!(results[3].as_ref().unwrap(), &7u32.to_le_bytes());
    assert!(results[4].as_ref().unwrap().is_empty());
    assert_eq!(results[5].as_ref().unwrap(), &[0, 0]);
    let commands = mock.commands();
    assert_eq!(
        commands.len(),
        2,
        "two batches: RAM 0x10..0x48 (gaps ≤ 32 bytes) and the Flash word: {commands:?}"
    );
    assert_eq!(commands[0], "read_memory 0x08000100 32 1");
    assert_eq!(commands[1], "read_memory 0x20000010 32 14");
    let apart = session.read_ranges(&[(RAM + 0x10, 4), (RAM + 0x60, 4)]);
    assert!(apart.iter().all(Result::is_ok));
    assert_eq!(
        mock.commands().len(),
        4,
        "ranges 80 bytes apart are read separately"
    );
}

#[test]
fn expressions_read_in_two_passes_with_per_item_errors() {
    let mock = MockOpenOcd::start(sample_regions()).unwrap();
    let mut session = attach(&mock);
    let program = sample_program();
    let list: Vec<String> = [
        "g_sample",
        "g_ptr->c",
        "g_sample.mode",
        "g_word",
        "g_flash",
        "nope",
        "g_ptr->b->x",
    ]
    .map(String::from)
    .to_vec();
    let values = session.read_expressions(&program, &list);
    assert_eq!(
        values[0].value,
        json!({"a": 18, "b": 48879, "c": 123_456, "ready": 1, "mode": 5, "delta": -3})
    );
    assert_eq!(values[0].type_name.as_deref(), Some("struct sample"));
    assert_eq!(values[1].value, json!(123_456));
    assert_eq!(values[1].address, Some(RAM + 0x44));
    assert_eq!(values[2].value, json!(5));
    assert_eq!(values[3].value, json!(0xdead_beef_u32));
    assert_eq!(values[3].to_json()["type"], json!("uint32_t"));
    assert_eq!(values[4].value, json!(7));
    assert_eq!(values[5].error.as_ref().unwrap().code, code::NO_SYMBOL);
    assert_eq!(values[5].to_json()["error"]["code"], json!("noSymbol"));
    assert_eq!(values[6].error.as_ref().unwrap().code, code::BAD_EXPRESSION);
    assert!(mock.commands().len() <= 4, "{:?}", mock.commands());
    mock.poke(RAM + 0x20, &0x0800_0000u32.to_le_bytes());
    let values = session.read_expressions(&program, &["g_ptr->c".to_string()]);
    assert_eq!(values[0].error.as_ref().unwrap().code, code::NOT_IN_RAM);
    assert_whitelisted(&mock);
}

#[test]
fn oversized_indexes_never_reach_reads_or_writes() {
    let mock = MockOpenOcd::start(sample_regions()).unwrap();
    let mut session = attach(&mock);
    let program = sample_program();
    let before = mock.peek(RAM, 0x80).unwrap();
    for (expression, wanted) in [
        ("g_wptr[0x3ffffffc]", code::NOT_IN_RAM),
        ("g_wptr[0x3fffffffffffffff]", code::BAD_EXPRESSION),
        ("g_ptr[0x7fffffffffffffff].c", code::BAD_EXPRESSION),
        ("g_tail[0xffffffff]", code::BAD_EXPRESSION),
    ] {
        let error = session
            .write_scalar(&program, expression, &json!(1))
            .unwrap_err();
        assert_eq!(error.code, wanted, "write {expression}: {}", error.message);
        let read = &session.read_expressions(&program, &[expression.to_string()])[0];
        assert_eq!(
            read.error.as_ref().map(|e| e.code),
            Some(wanted),
            "read {expression}"
        );
    }
    assert_eq!(mock.peek(RAM, 0x80).unwrap(), before);
    assert!(
        !mock
            .commands()
            .iter()
            .any(|c| c.starts_with("write_memory"))
    );
    let near = session
        .write_scalar(&program, "g_wptr[1]", &json!(5))
        .unwrap();
    assert_eq!(near.address, RAM + 0x14);
    assert_whitelisted(&mock);
}

#[test]
fn scalar_writes_stay_in_ram_and_report_previous_value() {
    let mock = MockOpenOcd::start(sample_regions()).unwrap();
    let mut session = attach(&mock);
    let program = sample_program();
    let outcome = session
        .write_scalar(&program, "g_word", &json!(42))
        .unwrap();
    assert_eq!(
        (outcome.previous.clone(), outcome.written.clone()),
        (json!(0xdead_beef_u32), json!(42))
    );
    assert_eq!(mock.peek(RAM + 0x10, 4).unwrap(), 42u32.to_le_bytes());
    assert!(
        mock.commands()
            .contains(&"write_memory 0x20000010 32 {0x2a}".to_string())
    );
    let outcome = session
        .write_scalar(&program, "g_ptr->mode", &json!(2))
        .unwrap();
    assert_eq!((outcome.previous, outcome.written), (json!(5), json!(2)));
    assert_eq!(mock.peek(RAM + 0x48, 1).unwrap(), [0b1101_0101]);
    assert_eq!(
        session
            .write_scalar(&program, "g_flash", &json!(1))
            .unwrap_err()
            .code,
        code::NOT_IN_RAM
    );
    assert_eq!(
        session
            .write_scalar(&program, "g_sample", &json!(1))
            .unwrap_err()
            .code,
        code::BAD_VALUE
    );
    assert_eq!(
        session
            .write_scalar(&program, "g_ptr", &json!(0))
            .unwrap_err()
            .code,
        code::BAD_VALUE
    );
    assert_eq!(
        session
            .write_scalar(&program, "g_sample.a", &json!(256))
            .unwrap_err()
            .code,
        code::BAD_VALUE
    );
    assert_eq!(mock.peek(FLASH + 0x100, 4).unwrap(), 7u32.to_le_bytes());
    assert!(
        !mock
            .commands()
            .iter()
            .any(|c| c.starts_with("write_memory 0x08"))
    );
    assert_whitelisted(&mock);
}

#[test]
fn verify_image_reads_back_and_finds_first_difference() {
    let mut regions = sample_regions();
    let image: Vec<u8> = (0..10_000u32).map(|i| (i % 251) as u8).collect();
    regions[1].1[..image.len()].copy_from_slice(&image);
    let mock = MockOpenOcd::start(regions).unwrap();
    let mut session = attach(&mock);
    let ok = session.verify_image(FLASH, &image).unwrap();
    assert!(ok.matched);
    assert_eq!(ok.compared, 10_000);
    mock.poke(FLASH + 5000, &[0]);
    let bad = session.verify_image(FLASH, &image).unwrap();
    assert!(!bad.matched);
    assert_eq!(bad.mismatch, Some(FLASH + 5000));
    assert!(mock.commands().iter().all(|c| c.starts_with("read_memory")));
    assert_whitelisted(&mock);
}

#[test]
fn framebuffer_from_array_or_pointer() {
    let mut regions = sample_regions();
    regions[0].1[0x400] = 0b0000_0001;
    regions[0].1[0x400 + 127] = 0b1000_0000;
    let mock = MockOpenOcd::start(regions).unwrap();
    let mut session = attach(&mock);
    let spec = FramebufferSpec::new(128, 64, Format::Ssd1306).unwrap();
    let frame = session.read_framebuffer_at(RAM + 0x400, &spec).unwrap();
    assert_eq!(
        (frame.width, frame.height, frame.format.as_str()),
        (128, 64, "ssd1306")
    );
    assert_eq!(&frame.png[..8], b"\x89PNG\r\n\x1a\n");
    let json = frame.to_json();
    assert_eq!(json["sha256"].as_str().unwrap().len(), 64);
    let program = sample_program();
    let error = session
        .read_framebuffer(&program, "g_word", &spec)
        .unwrap_err();
    assert_eq!(error.code, code::BAD_FRAMEBUFFER);
    mock.poke(RAM + 0x20, &(RAM + 0x400).to_le_bytes());
    let via_pointer = session.read_framebuffer(&program, "g_ptr", &spec).unwrap();
    assert_eq!(via_pointer.sha256, frame.sha256);
    mock.poke(RAM + 0x20, &(RAM + 20 * 1024 - 16).to_le_bytes());
    assert_eq!(
        session
            .read_framebuffer(&program, "g_ptr", &spec)
            .unwrap_err()
            .code,
        code::NOT_IN_RAM
    );
    assert_whitelisted(&mock);
}

#[test]
fn column_major_gram_array_matches_page_major_buffer() {
    let mut regions = sample_regions();
    let pages = 8;
    for x in 0..128usize {
        for y in [0usize, x % 64, 63 - x % 64] {
            regions[0].1[0x400 + (y / 8) * 128 + x] |= 1 << (y % 8);
            regions[0].1[0x1000 + x * pages + y / 8] |= 1 << (y % 8);
            regions[0].1[0x1600 + (y / 8) * 128 + x] |= 1 << (y % 8);
        }
    }
    let mock = MockOpenOcd::start(regions).unwrap();
    let mut session = attach(&mock);
    let program = sample_program();
    let page = FramebufferSpec::new(128, 64, Format::Ssd1306).unwrap();
    let col = FramebufferSpec::new(128, 64, Format::Ssd1306Col).unwrap();
    let reference = session.read_framebuffer_at(RAM + 0x400, &page).unwrap();
    let gram = session.read_framebuffer(&program, "g_gram", &col).unwrap();
    assert_eq!(
        (gram.address, gram.format.as_str()),
        (RAM + 0x1000, "ssd1306-col")
    );
    assert_eq!(gram.sha256, reference.sha256);
    let page_gram = session
        .read_framebuffer(&program, "g_page_gram", &page)
        .unwrap();
    assert_eq!(page_gram.sha256, reference.sha256);
    for (expression, spec, hint) in [
        (
            "g_gram",
            FramebufferSpec::new(128, 32, Format::Ssd1306Col).unwrap(),
            "不一致",
        ),
        ("g_small_gram", col, "不一致"),
        ("g_gram", page, "ssd1306-col"),
        ("g_page_gram", col, "请改用 ssd1306"),
        (
            "g_gram",
            FramebufferSpec::new(64, 128, Format::Ssd1306Col).unwrap(),
            "应填宽 128、高 64",
        ),
    ] {
        let error = session
            .read_framebuffer(&program, expression, &spec)
            .unwrap_err();
        assert_eq!(
            error.code,
            code::BAD_FRAMEBUFFER,
            "{expression} {}",
            spec.format
        );
        assert!(
            error.message.contains(hint),
            "{expression}: {}",
            error.message
        );
        assert!(error.message.contains("uint8_t["), "{}", error.message);
    }
    let half = session
        .read_framebuffer(
            &program,
            "g_small_gram",
            &FramebufferSpec::new(128, 32, Format::Ssd1306Col).unwrap(),
        )
        .unwrap();
    assert_eq!(half.address, RAM + 0x1400);
    let mono = FramebufferSpec::new(128, 64, Format::MonoHmsb).unwrap();
    assert!(
        session.read_framebuffer(&program, "g_gram", &mono).is_ok(),
        "other formats only check the byte count"
    );
    assert_whitelisted(&mock);
}

#[test]
fn flash_const_array_and_ram_overflow_are_rejected_as_framebuffer() {
    let mock = MockOpenOcd::start(sample_regions()).unwrap();
    let mut session = attach(&mock);
    let program = sample_program();
    let page = FramebufferSpec::new(128, 64, Format::Ssd1306).unwrap();
    let col = FramebufferSpec::new(128, 64, Format::Ssd1306Col).unwrap();

    for expr_name in ["g_flash_gram", "g_flash_fb", "g_flash"] {
        let spec = if expr_name == "g_flash_gram" {
            &col
        } else {
            &page
        };
        let err = session
            .read_framebuffer(&program, expr_name, spec)
            .unwrap_err();
        assert_eq!(err.code, code::NOT_IN_RAM, "{expr_name}: {err}");
    }
    assert!(
        mock.commands().is_empty(),
        "Flash const arrays are rejected before any read_memory: {:?}",
        mock.commands()
    );

    let oversized = FramebufferSpec::new(128, 128, Format::Rgb565).unwrap();
    let overflow_err = session
        .read_framebuffer(&program, "g_tail", &oversized)
        .unwrap_err();
    assert_eq!(overflow_err.code, code::NOT_IN_RAM);
    assert!(mock.commands().is_empty());
}

#[test]
fn nonblocking_drop_skips_slow_tcl_shutdown() {
    let mock = MockOpenOcd::start(sample_regions()).unwrap();
    mock.add_fault(crate::mock::Fault::Delay {
        prefix: "shutdown".into(),
        delay: std::time::Duration::from_secs(3),
    });
    let session = attach(&mock);
    let started = std::time::Instant::now();
    drop(session);
    let elapsed = started.elapsed();
    assert!(
        elapsed < std::time::Duration::from_millis(100),
        "drop(session) must not send blocking Tcl shutdown (took {elapsed:?})"
    );
    assert!(
        !mock.commands().iter().any(|c| c == "shutdown"),
        "implicit drop aborts socket without waiting on Tcl shutdown"
    );
}

#[test]
fn close_sends_shutdown() {
    let mock = MockOpenOcd::start(sample_regions()).unwrap();
    let session = attach(&mock);
    assert!(session.close());
    assert!(mock.wait_shutdown(std::time::Duration::from_secs(2)));
    assert_eq!(mock.commands(), ["shutdown"]);
}
