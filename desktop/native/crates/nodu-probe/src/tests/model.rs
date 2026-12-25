// SPDX-License-Identifier: MIT
//! Expressions, planning and value encoding on a hand-built program.

use serde_json::json;

use super::support::{RAM, memory, sample_program};
use crate::error::code;
use crate::expr::{Expression, Plan, Step, Target, plan_text};
use crate::memory::{MemoryMap, Region, covers};
use crate::program::file_matches;
use crate::types::{BitField, Encoding, Type, TypeTable};
use crate::value::{decode, decode_bits, encode_scalar};

#[test]
fn parses_every_expression_form() {
    let e: Expression = "g_scale.points[1]->x".parse().unwrap();
    assert_eq!(e.symbol, "g_scale");
    assert_eq!(
        e.steps,
        vec![
            Step::Member("points".into()),
            Step::Index(1),
            Step::Arrow("x".into())
        ]
    );
    let e: Expression = "App/main.c::s_count".parse().unwrap();
    assert_eq!(
        (e.file.as_deref(), e.function.as_deref(), e.symbol.as_str()),
        (Some("App/main.c"), None, "s_count")
    );
    let e: Expression = "main.c::tick::calls".parse().unwrap();
    assert_eq!(
        (e.file.as_deref(), e.function.as_deref()),
        (Some("main.c"), Some("tick"))
    );
    let e: Expression = "tick::calls".parse().unwrap();
    assert_eq!((e.file, e.function.as_deref()), (None, Some("tick")));
    let e: Expression = " g_buf [ 0x10 ] . x ".parse().unwrap();
    assert_eq!(e.steps, vec![Step::Index(16), Step::Member("x".into())]);
    assert_eq!(e.to_string(), "g_buf[16].x");
    for bad in [
        "",
        "1abc",
        "g_x + 1",
        "f()",
        "g_x[-1]",
        "g_x[i]",
        "g_x.",
        "g_x->",
        "a::b::c::d",
        "g_x[1",
        "::g",
        "g\u{1}x",
    ] {
        let error = bad.parse::<Expression>().unwrap_err();
        assert_eq!(error.code, code::BAD_EXPRESSION, "{bad:?}");
    }
}

#[test]
fn plans_members_bitfields_and_one_dereference() {
    let program = sample_program();
    let Plan::Direct(c) = plan_text(&program, "g_sample.c").unwrap() else {
        panic!("direct")
    };
    assert_eq!((c.address, c.size), (RAM + 0x44, 4));
    let Plan::Direct(mode) = plan_text(&program, "g_sample.mode").unwrap() else {
        panic!("direct")
    };
    assert_eq!(
        (mode.address, mode.size, mode.bits),
        (RAM + 0x48, 1, Some(BitField { offset: 1, size: 3 }))
    );
    let plan = plan_text(&program, "g_ptr->b").unwrap();
    assert_eq!(plan.pointer(), Some(RAM + 0x20));
    let target = plan.resolve(Some(RAM + 0x40), &memory()).unwrap();
    assert_eq!((target.address, target.size), (RAM + 0x42, 2));
    let error = plan.resolve(Some(0x0800_0000), &memory()).unwrap_err();
    assert_eq!(error.code, code::NOT_IN_RAM);
    assert_eq!(
        plan.resolve(Some(0), &memory()).unwrap_err().code,
        code::NOT_IN_RAM
    );
    let indexed = plan_text(&program, "g_ptr[1].c").unwrap();
    assert_eq!(
        indexed
            .resolve(Some(RAM + 0x40), &memory())
            .unwrap()
            .address,
        RAM + 0x40 + 12 + 4
    );
    for (text, wanted) in [
        ("g_ptr->b->c", code::BAD_EXPRESSION),
        ("g_ptr.b", code::BAD_EXPRESSION),
        ("g_sample->b", code::BAD_EXPRESSION),
        ("g_sample.zz", code::BAD_EXPRESSION),
        ("g_sample.mode.x", code::BAD_EXPRESSION),
        ("g_word[0]", code::BAD_EXPRESSION),
        ("missing", code::NO_SYMBOL),
        ("other.c::g_word", code::NO_SYMBOL),
    ] {
        assert_eq!(
            plan_text(&program, text).unwrap_err().code,
            wanted,
            "{text}"
        );
    }
    assert!(plan_text(&program, "main.c::g_word").is_ok());
    assert!(file_matches("/Users/x/App/main.c", "App/main.c"));
    assert!(file_matches("App\\main.c", "main.c"));
    assert!(!file_matches("App/domain.c", "main.c"));
}

#[test]
fn oversized_and_wrapping_indexes_are_refused() {
    let program = sample_program();
    for text in [
        "g_ptr[0x7fffffffffffffff]",
        "g_ptr[0x7fffffffffffffff].c",
        "g_wptr[0x3fffffffffffffff]",
        "g_wptr[0x40000000]",
        "g_tail[0xffffffff]",
        "g_tail[0xdfffe600]",
    ] {
        let error = plan_text(&program, text).unwrap_err();
        assert_eq!(
            error.code,
            code::BAD_EXPRESSION,
            "{text}: {}",
            error.message
        );
        assert!(error.message.contains("32 位"), "{text}: {}", error.message);
    }
    let Plan::Direct(tail) = plan_text(&program, "g_tail[16]").unwrap() else {
        panic!("direct")
    };
    assert_eq!(tail.address, RAM + 0x1A10);
    let wrap = plan_text(&program, "g_wptr[0x3ffffffc]").unwrap();
    let Plan::Indirect { offset, .. } = wrap else {
        panic!("indirect")
    };
    assert_eq!(offset, 0xFFFF_FFF0);
    let error = wrap.resolve(Some(RAM + 0x10), &memory()).unwrap_err();
    assert_eq!(
        error.code,
        code::NOT_IN_RAM,
        "0x20000010 + 0xfffffff0 must not wrap to 0x20000000"
    );
    let crafted = Plan::Indirect {
        pointer: RAM + 0x20,
        offset: u64::MAX,
        size: 4,
        ty: 0,
        bits: None,
    };
    assert_eq!(
        crafted.resolve(Some(u32::MAX), &memory()).unwrap_err().code,
        code::NOT_IN_RAM
    );
    let mut t = TypeTable::new();
    let u32_ = t.add(Type::Base {
        name: "unsigned int".into(),
        encoding: Encoding::Unsigned,
        size: 4,
    });
    let member = |name: &str, offset: u64, bits: Option<BitField>| crate::types::Member {
        name: Some(name.into()),
        ty: u32_,
        offset,
        bits,
    };
    let odd = t.add(Type::Aggregate {
        kind: crate::types::Aggregate::Struct,
        name: Some("odd".into()),
        size: 4,
        members: vec![member(
            "wide",
            0,
            Some(BitField {
                offset: 3,
                size: u32::MAX,
            }),
        )],
    });
    let far = t.add(Type::Aggregate {
        kind: crate::types::Aggregate::Struct,
        name: Some("far".into()),
        size: 4,
        members: vec![member("x", u64::MAX, None)],
    });
    let variable = |name: &str, address: u32, ty| crate::program::Variable {
        name: name.into(),
        address,
        ty,
        file: None,
        function: None,
        external: true,
    };
    let broken = crate::program::Program::new(
        t,
        vec![variable("g_odd", RAM, odd), variable("g_far", RAM + 4, far)],
    );
    assert_eq!(
        plan_text(&broken, "g_odd.wide").unwrap_err().code,
        code::BAD_EXPRESSION
    );
    assert_eq!(
        plan_text(&broken, "g_far.x").unwrap_err().code,
        code::BAD_EXPRESSION
    );
    let invalid = BitField {
        offset: 7,
        size: u32::MAX,
    };
    assert_eq!(
        decode_bits(&broken.types, u32_, &[0xff; 16], invalid),
        serde_json::Value::Null
    );
}

#[test]
fn decodes_scalars_aggregates_and_bitfields() {
    let program = sample_program();
    let types = &program.types;
    let sample = program.variables[2].ty;
    let mut bytes = vec![0u8; 12];
    bytes[0] = 0x12;
    bytes[2..4].copy_from_slice(&0xbeef_u16.to_le_bytes());
    bytes[4..8].copy_from_slice(&123_456_u32.to_le_bytes());
    bytes[8] = 0b1101_1011;
    assert_eq!(
        decode(types, sample, &bytes),
        json!({"a": 18, "b": 48879, "c": 123_456, "ready": 1, "mode": 5, "delta": -3})
    );
    let i8_ = types.find_member(sample, "delta").unwrap().ty;
    assert_eq!(
        decode_bits(types, i8_, &[0x80], BitField { offset: 4, size: 4 }),
        json!(-8)
    );
    let mut t = TypeTable::new();
    let u64_ = t.add(Type::Base {
        name: "long long unsigned int".into(),
        encoding: Encoding::Unsigned,
        size: 8,
    });
    let i64_ = t.add(Type::Base {
        name: "long long int".into(),
        encoding: Encoding::Signed,
        size: 8,
    });
    let f32_ = t.add(Type::Base {
        name: "float".into(),
        encoding: Encoding::Float,
        size: 4,
    });
    let f64_ = t.add(Type::Base {
        name: "double".into(),
        encoding: Encoding::Float,
        size: 8,
    });
    let bool_ = t.add(Type::Base {
        name: "_Bool".into(),
        encoding: Encoding::Bool,
        size: 1,
    });
    let ch = t.add(Type::Base {
        name: "char".into(),
        encoding: Encoding::Unsigned,
        size: 1,
    });
    let text = t.add(Type::Array {
        element: ch,
        count: Some(4),
    });
    let ptr = t.add(Type::Pointer {
        target: ch,
        size: 4,
    });
    let e = t.add(Type::Enum {
        name: Some("mode".into()),
        size: 1,
        signed: true,
        values: vec![("IDLE".into(), 0), ("FAULT".into(), -1)],
    });
    assert_eq!(
        decode(&t, u64_, &u64::MAX.to_le_bytes()),
        json!("18446744073709551615")
    );
    assert_eq!(
        decode(&t, u64_, &((1u64 << 53) - 1).to_le_bytes()),
        json!(9_007_199_254_740_991_u64)
    );
    assert_eq!(decode(&t, i64_, &(-5i64).to_le_bytes()), json!(-5));
    assert_eq!(
        decode(&t, i64_, &i64::MIN.to_le_bytes()),
        json!("-9223372036854775808")
    );
    assert_eq!(decode(&t, f32_, &(-0.1f32).to_le_bytes()), json!(-0.1));
    assert_eq!(decode(&t, f32_, &f32::NAN.to_le_bytes()), json!("NaN"));
    assert_eq!(
        decode(&t, f64_, &f64::NEG_INFINITY.to_le_bytes()),
        json!("-Infinity")
    );
    assert_eq!(decode(&t, bool_, &[2]), json!(true));
    assert_eq!(decode(&t, text, b"hi\0x"), json!([104, 105, 0, 120]));
    assert_eq!(
        crate::value::char_text(&t, text, b"hi\0x").as_deref(),
        Some("hi")
    );
    assert_eq!(
        decode(&t, ptr, &0x2000_0010_u32.to_le_bytes()),
        json!("0x20000010")
    );
    assert_eq!(
        decode(&t, e, &[0xff]),
        json!({"enum": "FAULT", "value": -1})
    );
    assert_eq!(decode(&t, e, &[3]), json!({"enum": null, "value": 3}));
    assert_eq!(t.name(text), "char[4]");
    assert_eq!(t.name(ptr), "char *");
}

#[test]
fn encodes_scalars_with_range_checks() {
    let program = sample_program();
    let types = &program.types;
    let word = Target {
        address: RAM + 0x10,
        size: 4,
        ty: program.variables[0].ty,
        bits: None,
    };
    assert_eq!(
        encode_scalar(types, &word, &json!(0x1234_5678), &[0; 4]).unwrap(),
        0x1234_5678_u32.to_le_bytes()
    );
    assert_eq!(
        encode_scalar(types, &word, &json!("0xFFFFFFFF"), &[0; 4]).unwrap(),
        [0xff; 4]
    );
    assert_eq!(
        encode_scalar(types, &word, &json!("4_096"), &[0; 4]).unwrap(),
        4096_u32.to_le_bytes()
    );
    for bad in [
        json!(-1),
        json!("0x100000000"),
        json!(1.5),
        json!("abc"),
        json!(null),
        json!([1]),
    ] {
        assert_eq!(
            encode_scalar(types, &word, &bad, &[0; 4]).unwrap_err().code,
            code::BAD_VALUE,
            "{bad}"
        );
    }
    let sample = program.variables[2].ty;
    let mode = types.find_member(sample, "mode").unwrap();
    let target = Target {
        address: RAM + 0x48,
        size: 1,
        ty: mode.ty,
        bits: mode.bits,
    };
    assert_eq!(
        encode_scalar(types, &target, &json!(2), &[0b1101_1011]).unwrap(),
        [0b1101_0101]
    );
    assert_eq!(
        encode_scalar(types, &target, &json!(8), &[0])
            .unwrap_err()
            .code,
        code::BAD_VALUE
    );
    let delta = types.find_member(sample, "delta").unwrap();
    let target = Target {
        address: RAM + 0x48,
        size: 1,
        ty: delta.ty,
        bits: delta.bits,
    };
    assert_eq!(
        encode_scalar(types, &target, &json!(-8), &[0x0f]).unwrap(),
        [0x8f]
    );
    assert_eq!(
        encode_scalar(types, &target, &json!(8), &[0x0f])
            .unwrap_err()
            .code,
        code::BAD_VALUE
    );
    let mut t = TypeTable::new();
    let f32_ = t.add(Type::Base {
        name: "float".into(),
        encoding: Encoding::Float,
        size: 4,
    });
    let e = t.add(Type::Enum {
        name: None,
        size: 4,
        signed: false,
        values: vec![("RED".into(), 1), ("DEEP".into(), 200)],
    });
    let ptr = t.add(Type::Pointer {
        target: f32_,
        size: 4,
    });
    let f = Target {
        address: RAM,
        size: 4,
        ty: f32_,
        bits: None,
    };
    assert_eq!(
        encode_scalar(&t, &f, &json!(2.75), &[0; 4]).unwrap(),
        2.75f32.to_le_bytes()
    );
    assert_eq!(
        encode_scalar(&t, &f, &json!("1e39"), &[0; 4])
            .unwrap_err()
            .code,
        code::BAD_VALUE
    );
    let en = Target {
        address: RAM,
        size: 4,
        ty: e,
        bits: None,
    };
    assert_eq!(
        encode_scalar(&t, &en, &json!("DEEP"), &[0; 4]).unwrap(),
        200_u32.to_le_bytes()
    );
    assert_eq!(
        encode_scalar(&t, &en, &json!({"enum": "RED"}), &[0; 4]).unwrap(),
        1_u32.to_le_bytes()
    );
    assert_eq!(
        encode_scalar(&t, &en, &json!("BLUE"), &[0; 4])
            .unwrap_err()
            .code,
        code::BAD_VALUE
    );
    let p = Target {
        address: RAM,
        size: 4,
        ty: ptr,
        bits: None,
    };
    assert_eq!(
        encode_scalar(&t, &p, &json!(0), &[0; 4]).unwrap_err().code,
        code::BAD_VALUE
    );
    let huge = Target {
        address: RAM,
        size: 32,
        ty: e,
        bits: None,
    };
    assert_eq!(
        encode_scalar(&t, &huge, &json!(1), &[0; 32])
            .unwrap_err()
            .code,
        code::BAD_VALUE
    );
    let wide = Target {
        address: RAM,
        size: 13,
        ty: e,
        bits: Some(BitField {
            offset: 0,
            size: 100,
        }),
    };
    assert_eq!(
        encode_scalar(&t, &wide, &json!(1), &[0; 13])
            .unwrap_err()
            .code,
        code::BAD_VALUE
    );
    let mismatched = Target {
        address: RAM,
        size: 4,
        ty: e,
        bits: Some(BitField { offset: 1, size: 3 }),
    };
    assert_eq!(
        encode_scalar(&t, &mismatched, &json!(1), &[0; 4])
            .unwrap_err()
            .code,
        code::BAD_VALUE
    );
}

#[test]
fn regions_join_and_refuse_gaps() {
    let regions = [
        Region::new(0x2000_0000, 0x1_C000),
        Region::new(0x2001_C000, 0x4000),
    ];
    assert!(covers(&regions, 0x2001_BFF0, 0x20));
    assert!(
        !covers(&regions, u64::MAX, 1),
        "a range past u64::MAX is never covered"
    );
    assert!(!covers(&regions, u64::MAX - 3, 8));
    assert!(!MemoryMap::stm32(64 * 1024, 20 * 1024).in_ram(u64::MAX, 4));
    assert!(!covers(&regions, 0x2001_FFF0, 0x20));
    let map = MemoryMap::stm32(64 * 1024, 20 * 1024).with_readable(Region::new(0x4001_0800, 0x400));
    assert!(map.can_read(0x4001_0800, 4));
    assert!(!map.in_ram(0x4001_0800, 4));
    assert!(!map.can_read(0x4001_3804, 4));

    let empty = MemoryMap::default();
    assert!(!empty.can_read(0, 0));
    assert!(!empty.can_read(0, 1));

    let cross = MemoryMap {
        ram: vec![
            Region::new(0x2000_0000, 0x1000),
            Region::new(0x2000_0000, 0),
        ],
        flash: vec![
            Region::new(0x0800_1000, 0x1000),
            Region::new(0x0800_0000, 0x1000),
        ],
        readable: vec![
            Region::new(0x2000_1000, 0x400),
            Region::new(0x2000_1401, 0x100),
        ],
    };
    assert!(
        cross.can_read(0x2000_0ff0, 0x20),
        "adjacent ram + readable join"
    );
    assert!(
        !cross.in_ram(0x2000_0ff0, 0x20),
        "in_ram stays restricted to ram"
    );
    assert!(
        cross.can_read(0x0800_0ff0, 0x20),
        "unsorted adjacent flash regions join"
    );
    assert!(
        !cross.can_read(0x2000_13f8, 0x10),
        "1-byte gap between readable regions rejected"
    );
    assert!(cross.can_read(0x2000_0000, 0));
    assert!(
        cross.can_read(0x2000_1400, 0),
        "zero-len at region end allowed"
    );
    assert!(!cross.can_read(0x2000_1400, 1), "gap byte itself rejected");
    assert!(
        !cross.can_read(0xffff_fffc, 8),
        "u64/32-bit boundary overflow rejected"
    );
}
