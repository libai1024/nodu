// SPDX-License-Identifier: MIT
//! The fixture ELF compiled by the toolkit's arm-none-eabi-gcc: layouts checked
//! against the compiler's own `offsetof`, values decoded from the real image.

use serde_json::{Value, json};

use super::support::{FLASH, RAM, assert_whitelisted, attach, fixture, fixture_regions};
use crate::error::code;
use crate::expr::{Plan, plan_text};
use crate::mock::MockOpenOcd;
use crate::types::Type;

fn address_of(firmware: &crate::Firmware, text: &str) -> u32 {
    match plan_text(firmware.program(), text).unwrap() {
        Plan::Direct(target) => target.address,
        Plan::Indirect { .. } => panic!("{text} is indirect"),
    }
}

#[test]
fn layout_matches_offsetof() {
    let Some(firmware) = fixture() else { return };
    assert!(firmware.has_debug_info());
    let layout_symbol = firmware.program().find(None, None, "g_layout").unwrap();
    let bytes = firmware
        .initial_bytes(layout_symbol.address, 20 * 4)
        .unwrap();
    let layout: Vec<u32> = bytes
        .chunks(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    let base = address_of(firmware, "g_scale");
    let members = [
        "raw", "grams", "avg", "flags", "points", "word", "lo", "hi", "label", "name", "callback",
        "mode", "color", "big_neg", "big", "counter",
    ];
    for (i, member) in members.iter().enumerate() {
        assert_eq!(
            address_of(firmware, &format!("g_scale.{member}")) - base,
            layout[i],
            "offsetof(scale_t, {member})"
        );
    }
    let types = firmware.types();
    let scale = firmware.program().find(None, None, "g_scale").unwrap().ty;
    assert_eq!(types.size_of(scale), Some(u64::from(layout[16])));
    let flags = types.find_member(scale, "flags").unwrap().ty;
    assert_eq!(types.size_of(flags), Some(u64::from(layout[17])));
    let union = firmware.program().find(None, None, "g_union").unwrap().ty;
    assert_eq!(types.size_of(union), Some(u64::from(layout[18])));
    let matrix = firmware.program().find(None, None, "g_matrix").unwrap().ty;
    assert_eq!(types.size_of(matrix), Some(u64::from(layout[19])));
}

#[test]
fn type_names_and_symbol_list() {
    let Some(firmware) = fixture() else { return };
    let program = firmware.program();
    let name = |text: &str| {
        let plan = plan_text(program, text).unwrap();
        let ty = match plan {
            Plan::Direct(t) => t.ty,
            Plan::Indirect { ty, .. } => ty,
        };
        firmware.types().name(ty)
    };
    for (text, expected) in [
        ("g_scale", "scale_alias_t"),
        ("g_scale.flags", "struct flags"),
        ("g_scale.flags.state", "probe_mode_t"),
        ("g_scale.points", "struct point[2]"),
        ("g_scale.name", "const char *"),
        ("g_scale.callback", "void (*)()"),
        ("g_scale.counter", "volatile uint16_t"),
        ("g_matrix", "int16_t[3][4]"),
        ("g_matrix[1]", "int16_t[4]"),
        ("g_table", "const uint16_t[4]"),
        ("g_table_ptr", "const uint16_t *"),
        ("g_scale_ptr", "scale_t *"),
        ("g_void_ptr", "void *"),
        ("g_union", "union value_u"),
        ("g_scale.color", "enum color"),
        ("g_flag", "_Bool"),
    ] {
        assert_eq!(name(text), expected, "{text}");
    }
    let symbols = firmware.symbols();
    let row = |n: &str| {
        symbols
            .iter()
            .find(|s| s.name == n)
            .unwrap_or_else(|| panic!("{n} listed"))
    };
    let scale = row("g_scale");
    assert_eq!(scale.section.as_deref(), Some(".data"));
    assert!(scale.file.as_deref().unwrap().ends_with("probe_main.c"));
    assert_eq!(
        scale.size,
        firmware
            .types()
            .size_of(program.find(None, None, "g_scale").unwrap().ty)
    );
    assert_eq!(row("g_fb").section.as_deref(), Some(".bss"));
    assert_eq!(row("g_fb").size, Some(1024));
    assert!(row("g_table").address >= FLASH && row("g_table").address < RAM);
    let counts: Vec<&str> = symbols
        .iter()
        .filter(|s| s.name == "s_count")
        .map(|s| s.expression.as_str())
        .collect();
    assert_eq!(counts.len(), 2);
    assert!(
        counts.contains(&"probe_main.c::s_count") && counts.contains(&"probe_aux.c::s_count"),
        "{counts:?}"
    );
    assert_eq!(row("calls").expression, "probe_calls::calls");
    assert!(symbols.iter().all(|s| s.address != 0));
    let found = firmware.search_symbols(Some("G_SCALE"), 10);
    assert!(
        found.iter().any(|s| s.name == "g_scale") && found.iter().any(|s| s.name == "g_scale_ptr")
    );
    assert_eq!(firmware.search_symbols(None, 3).len(), 3);
    assert_eq!(row("g_scale").to_json()["type"], json!("scale_alias_t"));
    let ram_segment = firmware
        .segments()
        .iter()
        .find(|s| s.virtual_address == RAM)
        .unwrap();
    assert!(
        ram_segment.address > FLASH && ram_segment.address < RAM,
        ".data loads from Flash"
    );
    assert_eq!(firmware.sha256().len(), 64);
}

#[test]
fn reads_real_layout_through_fake_target() {
    let Some(firmware) = fixture() else { return };
    let mock = MockOpenOcd::start(fixture_regions(firmware)).unwrap();
    let mut session = attach(&mock);
    let cases: Vec<(&str, Value)> = vec![
        ("g_scale.raw", json!(123_456)),
        ("g_scale.grams", json!(1.5)),
        ("g_scale.avg", json!(-2.25)),
        (
            "g_scale.flags",
            json!({"ready": 1, "mode": 5, "delta": -3, "wide": 0xABCDE, "on": true, "state": {"enum": "MODE_FAULT", "value": -1}}),
        ),
        ("g_scale.flags.delta", json!(-3)),
        ("g_scale.points[1].y", json!(-400)),
        (
            "g_scale.points",
            json!([{"x": 1, "y": -2}, {"x": 300, "y": -400}]),
        ),
        ("g_scale.word", json!(0x1122_3344)),
        ("g_scale.bytes", json!([0x44, 0x33, 0x22, 0x11])),
        ("g_scale.lo", json!(0x5A)),
        ("g_scale.hi", json!(0xA5)),
        ("g_scale.label", json!([97, 98, 99, 0, 0, 0, 0, 0])),
        ("g_scale.callback", json!("0x00000000")),
        ("g_scale.mode", json!({"enum": "MODE_RUN", "value": 1})),
        ("g_scale.color", json!({"enum": "COLOR_DEEP", "value": 200})),
        ("g_scale.big_neg", json!(-5)),
        ("g_scale.big", json!("18446744073709551615")),
        ("g_scale.counter", json!(7)),
        ("g_tick", json!(42)),
        ("g_counter", json!(-7)),
        ("g_buf", json!([1, 2, 3, 4, 5, 6, 7, 8])),
        ("g_matrix[2][3]", json!(23)),
        ("g_matrix[1]", json!([10, 11, 12, 13])),
        (
            "g_matrix",
            json!([[0, 1, 2, 3], [10, 11, 12, 13], [20, 21, 22, 23]]),
        ),
        ("g_table", json!([100, 200, 300, 400])),
        ("g_scale_ptr->flags.mode", json!(5)),
        ("g_scale_ptr->points[0].y", json!(-2)),
        ("g_counter_ptr[0]", json!(-7)),
        ("g_opaque->value", json!(99)),
        ("g_opaque->tag", json!(7)),
        ("probe_main.c::s_count", json!(11)),
        ("probe_aux.c::s_count", json!(22)),
        ("probe_calls::calls", json!(3)),
        ("probe_main.c::probe_calls::calls", json!(3)),
        (
            "g_union",
            json!({"word": 0x3f80_0000, "bytes": [0, 0, 128, 63], "f": 1.0}),
        ),
        ("g_flag", json!(true)),
        ("g_double", json!(3.5)),
        ("g_float", json!(-0.1)),
    ];
    let expressions: Vec<String> = cases.iter().map(|(e, _)| (*e).to_string()).collect();
    let values = session.read_expressions(firmware.program(), &expressions);
    for ((expression, expected), got) in cases.iter().zip(&values) {
        assert!(got.error.is_none(), "{expression}: {:?}", got.error);
        assert_eq!(&got.value, expected, "{expression}");
    }
    let texts = session.read_expressions(
        firmware.program(),
        &[
            "g_text".into(),
            "g_raw_text".into(),
            "g_buf".into(),
            "g_scale.label".into(),
            "g_scale".into(),
        ],
    );
    assert_eq!(texts[0].text.as_deref(), Some("你好 nodu"));
    assert_eq!(texts[1].text.as_deref(), Some("hi"));
    assert_eq!(texts[2].text, None, "uint8_t arrays are data, not text");
    assert_eq!(texts[3].text.as_deref(), Some("abc"));
    let whole = texts[4].value.as_object().unwrap();
    let keys: Vec<&str> = whole.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "raw", "grams", "avg", "flags", "points", "word", "bytes", "lo", "hi", "label", "name",
            "callback", "mode", "color", "big_neg", "big", "counter"
        ]
    );
    let name_ptr = whole["name"].as_str().unwrap();
    assert!(
        name_ptr.starts_with("0x080") && name_ptr.len() == 10,
        "{name_ptr}"
    );
    for (expression, wanted) in [
        ("g_table_ptr[1]", code::NOT_IN_RAM),
        ("g_void_ptr->x", code::BAD_EXPRESSION),
        ("s_count", code::BAD_EXPRESSION),
        ("calls", code::NO_SYMBOL),
        ("nope", code::NO_SYMBOL),
        ("g_scale.flags.ready.x", code::BAD_EXPRESSION),
        ("g_matrix[3][0]", code::BAD_EXPRESSION),
        ("g_scale_ptr->name->x", code::BAD_EXPRESSION),
    ] {
        let value = &session.read_expressions(firmware.program(), &[expression.to_string()])[0];
        let error = value
            .error
            .as_ref()
            .unwrap_or_else(|| panic!("{expression} should fail, got {}", value.value));
        assert_eq!(value.value, Value::Null);
        assert_eq!(error.code, wanted, "{expression}: {}", error.message);
    }
    assert_whitelisted(&mock);
}

#[test]
fn writes_and_verifies_against_real_image() {
    let Some(firmware) = fixture() else { return };
    let mock = MockOpenOcd::start(fixture_regions(firmware)).unwrap();
    let mut session = attach(&mock);
    let program = firmware.program();
    for (expression, value, previous, written) in [
        ("g_counter", json!(-100), json!(-7), json!(-100)),
        ("g_scale.flags.mode", json!(2), json!(5), json!(2)),
        ("g_scale.flags.delta", json!(-8), json!(-3), json!(-8)),
        (
            "g_scale.flags.state",
            json!("MODE_RUN"),
            json!({"enum": "MODE_FAULT", "value": -1}),
            json!({"enum": "MODE_RUN", "value": 1}),
        ),
        (
            "g_scale.mode",
            json!("MODE_IDLE"),
            json!({"enum": "MODE_RUN", "value": 1}),
            json!({"enum": "MODE_IDLE", "value": 0}),
        ),
        ("g_scale.grams", json!(2.75), json!(1.5), json!(2.75)),
        ("g_scale_ptr->avg", json!("-0.5"), json!(-2.25), json!(-0.5)),
        ("g_flag", json!(false), json!(true), json!(false)),
        (
            "g_scale.big",
            json!("0x8000000000000000"),
            json!("18446744073709551615"),
            json!("9223372036854775808"),
        ),
        ("g_scale.counter", json!(65535), json!(7), json!(65535)),
    ] {
        let outcome = session
            .write_scalar(program, expression, &value)
            .unwrap_or_else(|e| panic!("{expression}: {e}"));
        assert_eq!(
            (&outcome.previous, &outcome.written),
            (&previous, &written),
            "{expression}"
        );
    }
    let flags = session.read_expressions(program, &["g_scale.flags".to_string()]);
    assert_eq!(
        flags[0].value,
        json!({"ready": 1, "mode": 2, "delta": -8, "wide": 0xABCDE, "on": true, "state": {"enum": "MODE_RUN", "value": 1}})
    );
    for (expression, value, wanted) in [
        ("g_scale.flags.mode", json!(8), code::BAD_VALUE),
        ("g_scale.flags.delta", json!(8), code::BAD_VALUE),
        ("g_table[0]", json!(1), code::NOT_IN_RAM),
        ("g_scale.name", json!(0), code::BAD_VALUE),
        ("g_scale.points", json!(0), code::BAD_VALUE),
        ("g_scale.color", json!("COLOR_BLUE"), code::BAD_VALUE),
        ("g_scale.counter", json!(65536), code::BAD_VALUE),
    ] {
        assert_eq!(
            session
                .write_scalar(program, expression, &value)
                .unwrap_err()
                .code,
            wanted,
            "{expression}"
        );
    }
    let verified = session.verify_firmware(firmware).unwrap().unwrap();
    assert!(verified.matched, "{verified:?}");
    assert_eq!(
        verified.compared,
        firmware
            .segments()
            .iter()
            .map(|s| s.data.len() as u64)
            .sum::<u64>()
    );
    let data_segment = firmware
        .segments()
        .iter()
        .find(|s| s.virtual_address == RAM)
        .unwrap();
    let scale_init = data_segment.address;
    mock.poke(scale_init + 4, &[!data_segment.data[4]]);
    let verified = session.verify_firmware(firmware).unwrap().unwrap();
    assert!(!verified.matched);
    assert_eq!(verified.mismatch, Some(scale_init + 4));
    assert!(
        !mock
            .commands()
            .iter()
            .any(|c| c.starts_with("write_memory 0x08"))
    );
    assert_whitelisted(&mock);
}

#[test]
fn framebuffer_symbol_from_real_image() {
    let Some(firmware) = fixture() else { return };
    let mut regions = fixture_regions(firmware);
    let fb = address_of(firmware, "g_fb");
    regions[0].1[(fb - RAM) as usize] = 0xff;
    let mock = MockOpenOcd::start(regions).unwrap();
    let mut session = attach(&mock);
    let spec = crate::FramebufferSpec::new(128, 64, crate::Format::Ssd1306).unwrap();
    let frame = session
        .read_framebuffer(firmware.program(), "g_fb", &spec)
        .unwrap();
    assert_eq!(frame.address, fb);
    let small = crate::FramebufferSpec::new(128, 128, crate::Format::Ssd1306).unwrap();
    assert_eq!(
        session
            .read_framebuffer(firmware.program(), "g_fb", &small)
            .unwrap_err()
            .code,
        code::BAD_FRAMEBUFFER
    );
    let tiny_rgb = crate::FramebufferSpec::new(2, 2, crate::Format::Rgb565).unwrap();
    assert_eq!(
        session
            .read_framebuffer(firmware.program(), "g_table", &tiny_rgb)
            .unwrap_err()
            .code,
        code::NOT_IN_RAM,
        "const Flash array g_table must be rejected as live framebuffer"
    );
    assert!(matches!(
        firmware
            .types()
            .resolved(firmware.program().find(None, None, "g_fb").unwrap().ty),
        Type::Array { .. }
    ));
    assert_whitelisted(&mock);
}

#[test]
fn column_major_oled_gram_from_real_image() {
    let Some(firmware) = fixture() else { return };
    let program = firmware.program();
    let gram_ty = program.find(None, None, "OLED_GRAM").unwrap().ty;
    assert_eq!(firmware.types().name(gram_ty), "uint8_t[128][8]");
    let mut regions = fixture_regions(firmware);
    let (fb, gram) = (
        address_of(firmware, "g_fb"),
        address_of(firmware, "OLED_GRAM"),
    );
    for x in 0..128usize {
        for y in [x / 2, 63 - x / 2, 31] {
            regions[0].1[(fb - RAM) as usize + (y / 8) * 128 + x] |= 1 << (y % 8);
            regions[0].1[(gram - RAM) as usize + x * 8 + y / 8] |= 1 << (y % 8);
        }
    }
    let mock = MockOpenOcd::start(regions).unwrap();
    let mut session = attach(&mock);
    let page = crate::FramebufferSpec::new(128, 64, crate::Format::Ssd1306).unwrap();
    let col = crate::FramebufferSpec::new(128, 64, crate::Format::Ssd1306Col).unwrap();
    let reference = session.read_framebuffer(program, "g_fb", &page).unwrap();
    let frame = session
        .read_framebuffer(program, "OLED_GRAM", &col)
        .unwrap();
    assert_eq!(frame.address, gram);
    assert_eq!(
        frame.sha256, reference.sha256,
        "both layouts store the same picture"
    );
    let wrong = session
        .read_framebuffer(program, "OLED_GRAM", &page)
        .unwrap_err();
    assert_eq!(wrong.code, code::BAD_FRAMEBUFFER);
    assert!(wrong.message.contains("ssd1306-col"), "{}", wrong.message);
    assert_whitelisted(&mock);
}

#[test]
fn rtt_control_block_from_real_image_is_checked() {
    let Some(firmware) = fixture() else { return };
    let region = firmware.rtt_control_block().expect("_SEGGER_RTT");
    assert_eq!(
        region.size,
        24 + 3 * 24,
        "compiler layout of the fixture's control block"
    );
    let up_buffer = address_of(firmware, "probe_aux.c::s_rtt_up");
    let down_buffer = address_of(firmware, "probe_aux.c::s_rtt_down");
    let mock = MockOpenOcd::start(fixture_regions(firmware)).unwrap();
    let mut session = attach(&mock);
    let block = session.rtt_control_block(region.start).unwrap();
    assert_eq!((block.up.len(), block.down.len()), (2, 1));
    assert_eq!((block.up[0].buffer, block.up[0].size), (up_buffer, 256));
    assert!(!block.up[1].active());
    assert_eq!(
        (block.down[0].buffer, block.down[0].size),
        (down_buffer, 16)
    );
    let options = crate::RttOptions::new(crate::Region::new(RAM, 20 * 1024));
    let channel = session.rtt_open_at(&options, region.start).unwrap();
    assert_eq!(channel.channel(), 0);
    assert!(mock.commands().contains(&format!(
        "rtt setup 0x{:08x} 96 \"SEGGER RTT\"",
        region.start
    )));
    session.rtt_close();
    let inactive = crate::RttOptions {
        channel: 1,
        ..options
    };
    let mock = MockOpenOcd::start(fixture_regions(firmware)).unwrap();
    let mut session = attach(&mock);
    assert_eq!(
        session
            .rtt_open_at(&inactive, region.start)
            .unwrap_err()
            .code,
        code::RTT_NOT_FOUND
    );
    let mut corrupt = fixture_regions(firmware);
    let descriptor = (region.start - RAM) as usize + 24 + 4;
    corrupt[0].1[descriptor..descriptor + 4].copy_from_slice(&0x0800_0000u32.to_le_bytes());
    let mock = MockOpenOcd::start(corrupt).unwrap();
    let mut session = attach(&mock);
    assert_eq!(
        session
            .rtt_open_at(&options, region.start)
            .unwrap_err()
            .code,
        code::NOT_IN_RAM
    );
    assert!(mock.commands().iter().all(|c| c.starts_with("read_memory")));
    assert_whitelisted(&mock);
}

#[test]
fn oversized_indexes_on_real_pointers_are_refused() {
    let Some(firmware) = fixture() else { return };
    let mock = MockOpenOcd::start(fixture_regions(firmware)).unwrap();
    let mut session = attach(&mock);
    let program = firmware.program();
    for (expression, wanted) in [
        ("g_table_ptr[0x7fffffffffffffff]", code::BAD_EXPRESSION),
        ("g_counter_ptr[0x3fffffff]", code::NOT_IN_RAM),
        ("g_scale_ptr[0x7fffffffffffffff].raw", code::BAD_EXPRESSION),
        ("g_scale_ptr->points[0x7fffffff]", code::BAD_EXPRESSION),
    ] {
        let read = &session.read_expressions(program, &[expression.to_string()])[0];
        assert_eq!(
            read.error.as_ref().map(|e| e.code),
            Some(wanted),
            "read {expression}"
        );
        let write = session
            .write_scalar(program, expression, &json!(1))
            .unwrap_err();
        assert_eq!(write.code, wanted, "write {expression}: {}", write.message);
    }
    assert!(
        !mock
            .commands()
            .iter()
            .any(|c| c.starts_with("write_memory"))
    );
    assert_whitelisted(&mock);
}
