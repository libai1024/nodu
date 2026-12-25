// SPDX-License-Identifier: MIT
//! Integration, golden-parity, negative-invariant, and property-based tests for `nodu-target`.

use std::fs;
use std::path::{Path, PathBuf};

use nodu_target::{
    Architecture, CompileTarget, CortexCore, DebugSpec, EraseUnitKind, FlashBank, FlashBankMode,
    FlashGeometry, FlashOptionGuard, FlashSector, FloatAbi, Fpu, IdentitySpec, K210_ALIAS_ID,
    K210_TARGET_ID, MemoryCapabilities, MemoryKind, MemoryRegion, ResetMode, TargetError,
    TargetFamily, TargetId, TargetMetadata, TargetRegistry, TargetSpec, TargetSpecParams, Vendor,
    kendryte_k210,
};
use proptest::prelude::*;
use serde_json::{Value, json};

fn stm32_resources_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scope-extension/resources/stm32")
}

/// Exact copy of `nodu-embedded/src/catalog.rs::Chip::erase_plan` for golden comparison.
fn legacy_catalog_erase_plan(chip_json: &Value, len: u64) -> Value {
    if let Some(sectors) = chip_json
        .pointer("/flash/sectors")
        .and_then(Value::as_array)
    {
        let mut covered = 0u64;
        let mut count = 0u64;
        for size in sectors.iter().filter_map(Value::as_u64) {
            if covered >= len {
                break;
            }
            covered += size;
            count += 1;
        }
        let label = if count == 1 {
            "第 0 扇区".to_string()
        } else {
            format!("第 0–{} 扇区", count - 1)
        };
        json!({"unit": "sector", "count": count, "bytes": covered, "label": label})
    } else {
        let page = chip_json
            .pointer("/flash/pageSize")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .max(1);
        let count = len.div_ceil(page).max(1);
        json!({
            "unit": "page",
            "count": count,
            "bytes": count * page,
            "label": format!("{count} 页（{} KB）", count * page / 1024)
        })
    }
}

/// Exact copy of `nodu-embedded/src/reserve.rs::erase_plan` for golden comparison.
fn legacy_reserve_erase_plan(chip_json: &Value, reserve_kib: u64, len: u64) -> Value {
    let mut plan = legacy_catalog_erase_plan(chip_json, len);
    let flash_base = chip_json
        .pointer("/flash/base")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let flash_size = chip_json
        .pointer("/flash/size")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let reserved = reserve_kib.saturating_mul(1024).min(flash_size);
    if reserved > 0 {
        let start = flash_base + flash_size - reserved;
        plan["reserved"] = json!(reserved);
        plan["reservedStart"] = json!(format!("0x{start:08x}"));
        plan["reservedLabel"] = json!(format!(
            "末尾 {} KB 保留区（0x{start:08X} 起）不擦除",
            reserved / 1024
        ));
    }
    plan
}

#[test]
fn loads_all_ten_stm32_gd32_chips_and_builtin_k210() {
    let registry = TargetRegistry::from_stm32_resources(&stm32_resources_dir())
        .expect("all shipped chip definitions and built-in K210 must load cleanly");

    let expected_ids = [
        "GD32F103C8Tx",
        "GD32F303CCTx",
        "K210",
        "STM32F103C8Tx",
        "STM32F407ZGTx",
        "STM32G070RBTx",
        "STM32G0B1RETx",
        "STM32G431CBTx",
        "STM32G474RETx",
        "STM32H743VITx",
        "STM32H750VBTx",
    ];
    let loaded_ids: Vec<&str> = registry.ids().map(TargetId::as_str).collect();
    assert_eq!(loaded_ids, expected_ids);
    assert_eq!(registry.len(), 11);
    assert!(!registry.is_empty());

    // Alias lookup for KendryteK210 resolves to the built-in K210 spec.
    let k210 = registry.get(K210_TARGET_ID).expect("K210 by primary id");
    let k210_alias = registry.get(K210_ALIAS_ID).expect("K210 by alias");
    assert_eq!(k210, k210_alias);
    assert_eq!(k210.vendor(), Vendor::Kendryte);
    assert_eq!(k210.family(), TargetFamily::KendryteK210);
    assert_eq!(k210.compile().architecture(), Architecture::KendryteK210);
    assert_eq!(k210.compile().fpu(), Fpu::Riscv64D);
    assert_eq!(k210.compile().float_abi(), FloatAbi::Hard);
    assert_eq!(k210.flash_size(), 16 * 1024 * 1024);
    assert_eq!(k210.main_ram().size(), 6 * 1024 * 1024);
    assert_eq!(
        k210.all_ram_regions().map(MemoryRegion::size).sum::<u64>(),
        8 * 1024 * 1024
    );
    assert!(k210.debug().is_none());

    // Verify per-family hardware facts on the 8 newly added MCU definitions.
    let g070 = registry.get("STM32G070RBTx").expect("STM32G070RBTx");
    assert_eq!(
        g070.compile().architecture(),
        Architecture::CortexM(CortexCore::M0Plus)
    );
    assert_eq!(g070.compile().fpu(), Fpu::None);
    assert_eq!(g070.compile().float_abi(), FloatAbi::Soft);
    assert_eq!(g070.flash_size(), 128 * 1024);
    assert_eq!(g070.main_ram().size(), 36 * 1024);
    assert_eq!(g070.identity().device_id(), 0x460);
    assert_eq!(g070.identity().idcode_address(), 0x4001_5800);
    assert_eq!(g070.identity().flash_size_reg(), Some(0x1FFF_75E0));
    assert_eq!(g070.identity().uid_reg(), Some(0x1FFF_7590));
    let g070_rdp = g070.identity().rdp().expect("G070 RDP");
    assert_eq!(g070_rdp.address(), 0x4002_2020);
    assert!(!g070_rdp.is_read_protected(0xFFFF_FFAA));
    assert!(g070_rdp.is_read_protected(0xFFFF_FFBB));
    assert_eq!(
        g070.debug().expect("G070 debug").openocd_target(),
        "target/stm32g0x.cfg"
    );

    let g0b1 = registry.get("STM32G0B1RETx").expect("STM32G0B1RETx");
    assert_eq!(g0b1.flash_size(), 512 * 1024);
    assert_eq!(g0b1.main_ram().size(), 144 * 1024);
    assert_eq!(g0b1.identity().device_id(), 0x467);
    assert!(matches!(g0b1.flash(), FlashGeometry::Banks(banks) if banks.len() == 2));

    let g431 = registry.get("STM32G431CBTx").expect("STM32G431CBTx");
    assert_eq!(
        g431.compile().architecture(),
        Architecture::CortexM(CortexCore::M4)
    );
    assert_eq!(g431.compile().fpu(), Fpu::Fpv4SpD16);
    assert_eq!(g431.compile().float_abi(), FloatAbi::Hard);
    assert_eq!(g431.identity().device_id(), 0x468);
    assert_eq!(
        g431.debug().expect("G431 debug").openocd_target(),
        "target/stm32g4x.cfg"
    );

    let g474 = registry.get("STM32G474RETx").expect("STM32G474RETx");
    assert_eq!(g474.flash_size(), 512 * 1024);
    assert_eq!(g474.main_ram().size(), 96 * 1024);
    assert_eq!(g474.identity().device_id(), 0x469);

    let h743 = registry.get("STM32H743VITx").expect("STM32H743VITx");
    assert_eq!(
        h743.compile().architecture(),
        Architecture::CortexM(CortexCore::M7)
    );
    assert_eq!(h743.compile().fpu(), Fpu::Fpv5D16);
    assert_eq!(h743.compile().float_abi(), FloatAbi::Hard);
    assert_eq!(h743.flash_size(), 2048 * 1024);
    assert_eq!(h743.identity().device_id(), 0x450);
    assert_eq!(h743.identity().idcode_address(), 0x5C00_1000);
    assert_eq!(
        h743.debug().expect("H743 debug").openocd_target(),
        "target/stm32h7x_dual_bank.cfg"
    );

    let gd103 = registry.get("GD32F103C8Tx").expect("GD32F103C8Tx");
    assert_eq!(gd103.vendor(), Vendor::GigaDevice);
    assert_eq!(gd103.family(), TargetFamily::Gd32F1);
    assert_eq!(gd103.identity().compatible_ids().len(), 1);
    assert_eq!(
        gd103.identity().compatible_ids()[0].vendor(),
        Vendor::GigaDevice
    );
    assert!(!gd103.identity().compatible_ids()[0].evidence().is_empty());

    let gd303 = registry.get("GD32F303CCTx").expect("GD32F303CCTx");
    assert_eq!(gd303.vendor(), Vendor::GigaDevice);
    assert_eq!(gd303.family(), TargetFamily::Gd32F3);
    assert_eq!(gd303.compile().fpu(), Fpu::Fpv4SpD16);
    assert_eq!(gd303.compile().float_abi(), FloatAbi::Hard);
    assert_eq!(gd303.flash_size(), 256 * 1024);
    assert_eq!(gd303.main_ram().size(), 48 * 1024);
    assert_eq!(gd303.identity().device_id(), 0x414);
    assert!(gd303.debug().is_none());
    let gd303_reason = gd303
        .debug_unavailable_reason()
        .expect("GD32F303 must declare debugUnavailableReason");
    assert!(gd303_reason.contains("GD32F30x"));
    assert!(gd303_reason.contains("target/stm32f1x.cfg"));

    // Every target round-trips losslessly through both serde and legacy chip JSON!
    for spec in &registry {
        let legacy = spec.to_legacy_chip_json();
        let reparsed = TargetSpec::from_chip_json_value(&legacy)
            .unwrap_or_else(|e| panic!("round-trip legacy JSON failed for {}: {e}", spec.id()));
        assert_eq!(
            &reparsed,
            spec,
            "legacy JSON round-trip mismatch for {}",
            spec.id()
        );

        let serialized = serde_json::to_string(spec).expect("serialize TargetSpec");
        let deserialized: TargetSpec =
            serde_json::from_str(&serialized).expect("deserialize TargetSpec");
        assert_eq!(
            &deserialized,
            spec,
            "serde round-trip mismatch for {}",
            spec.id()
        );
    }
}

#[test]
fn golden_parity_f103_and_f407_erase_and_reserve() {
    let chips_dir = stm32_resources_dir().join("chips");
    let f103_raw: Value = serde_json::from_str(
        &fs::read_to_string(chips_dir.join("STM32F103C8Tx.json")).expect("read F103 JSON"),
    )
    .expect("parse F103 JSON");
    let f407_raw: Value = serde_json::from_str(
        &fs::read_to_string(chips_dir.join("STM32F407ZGTx.json")).expect("read F407 JSON"),
    )
    .expect("parse F407 JSON");

    let f103 = TargetSpec::from_chip_json_value(&f103_raw).expect("validate F103");
    let f407 = TargetSpec::from_chip_json_value(&f407_raw).expect("validate F407");

    // 1. Golden parity of reserve_options_kib vs nodu-embedded/src/reserve.rs
    assert_eq!(
        f103.reserve_options_kib().expect("F103 options"),
        (1..=63).collect::<Vec<u64>>()
    );
    assert_eq!(
        f407.reserve_options_kib().expect("F407 options"),
        vec![128, 256, 384, 512, 640, 768, 896, 960, 976, 992, 1008]
    );

    // 2. Golden parity of reserve_layout start addresses & sizes
    let f103_r1 = f103.reserve_layout(1).expect("F103 1 KiB reserve");
    assert_eq!(f103_r1.reserved_bytes(), 1024);
    assert_eq!(f103_r1.usable_bytes(), 64_512);
    assert_eq!(f103_r1.reserved_start_address(), 0x0800_FC00);
    assert_eq!(f103_r1.unit_count(), 1);
    assert!(f103_r1.banks_touched().is_empty());
    assert!(matches!(
        f103.reserve_layout(64),
        Err(TargetError::ReserveOutOfBounds { .. })
    ));

    let f407_r128 = f407.reserve_layout(128).expect("F407 128 KiB reserve");
    assert_eq!(f407_r128.reserved_bytes(), 131_072);
    assert_eq!(f407_r128.usable_bytes(), 917_504);
    assert_eq!(f407_r128.reserved_start_address(), 0x080E_0000);
    assert_eq!(f407_r128.unit_count(), 1);
    // Requesting an unaligned 64 KiB on F407 (128 KiB tail sector) is rejected fail-closed.
    assert!(matches!(
        f407.reserve_layout(64),
        Err(TargetError::ReserveOutOfBounds {
            requested_kib: 64,
            ..
        })
    ));
    assert!(matches!(
        f407.reserve_layout(1024),
        Err(TargetError::ReserveOutOfBounds { .. })
    ));

    // 3. Byte-for-byte JSON parity with catalog.rs & reserve.rs on F103
    for image_len in [1, 512, 1024, 1025, 2048, 2624, 12_288, 64_512, 65_536] {
        let plan = f103.erase_plan(image_len, None).expect("F103 erase plan");
        let got = plan.to_legacy_json();
        let want = legacy_catalog_erase_plan(&f103_raw, image_len);
        assert_eq!(got, want, "F103 erase_plan mismatch at {image_len} bytes");
        assert_eq!(
            serde_json::to_string(&got).expect("json"),
            serde_json::to_string(&want).expect("json"),
            "F103 serialized key/byte mismatch at {image_len} bytes"
        );
    }

    for (reserve_kib, image_len) in [(0, 2048), (1, 2048), (1, 64_512), (16, 8148)] {
        let reserve = f103.reserve_layout(reserve_kib).expect("F103 reserve");
        let plan = f103
            .erase_plan(image_len, Some(reserve.usable_bytes()))
            .expect("F103 plan with reserve");
        let got = plan.to_legacy_json_with_reserve(&reserve);
        let want = legacy_reserve_erase_plan(&f103_raw, reserve_kib, image_len);
        assert_eq!(got, want);
        assert_eq!(
            serde_json::to_string(&got).expect("json"),
            serde_json::to_string(&want).expect("json")
        );
    }

    // 4. Byte-for-byte JSON parity with catalog.rs & reserve.rs on F407
    for image_len in [
        1, 3592, 16_384, 16_385, 65_536, 70_000, 131_072, 131_073, 917_504, 1_048_576,
    ] {
        let plan = f407.erase_plan(image_len, None).expect("F407 erase plan");
        let got = plan.to_legacy_json();
        let want = legacy_catalog_erase_plan(&f407_raw, image_len);
        assert_eq!(got, want, "F407 erase_plan mismatch at {image_len} bytes");
        assert_eq!(
            serde_json::to_string(&got).expect("json"),
            serde_json::to_string(&want).expect("json"),
            "F407 serialized key/byte mismatch at {image_len} bytes"
        );
    }

    for (reserve_kib, image_len) in [(0, 70_000), (128, 70_000), (256, 131_072), (960, 16_384)] {
        let reserve = f407.reserve_layout(reserve_kib).expect("F407 reserve");
        let plan = f407
            .erase_plan(image_len, Some(reserve.usable_bytes()))
            .expect("F407 plan with reserve");
        let got = plan.to_legacy_json_with_reserve(&reserve);
        let want = legacy_reserve_erase_plan(&f407_raw, reserve_kib, image_len);
        assert_eq!(got, want);
        assert_eq!(
            serde_json::to_string(&got).expect("json"),
            serde_json::to_string(&want).expect("json")
        );
    }
}

#[test]
fn dual_bank_erase_and_tail_reserve_plans() {
    let registry =
        TargetRegistry::from_stm32_resources(&stm32_resources_dir()).expect("load registry");

    // Dual-bank 2 KiB pages: STM32G0B1RETx & STM32G474RETx (Bank 1 = 256 KiB, Bank 2 = 256 KiB)
    for id in ["STM32G0B1RETx", "STM32G474RETx"] {
        let chip = registry.get(id).expect(id);

        // Entirely inside Bank 1
        let bank1_only = chip.erase_plan(262_144, None).expect("exact Bank 1");
        assert_eq!(bank1_only.unit_kind(), EraseUnitKind::Page);
        assert_eq!(bank1_only.unit_count(), 128);
        assert_eq!(bank1_only.covered_bytes(), 262_144);
        assert_eq!(bank1_only.banks_touched(), &[1]);
        assert_eq!(bank1_only.last_unit().expect("last").bank(), Some(1));
        assert_eq!(bank1_only.last_unit().expect("last").unit_index(), 127);

        // Spilling 1 byte into Bank 2
        let cross_bank = chip.erase_plan(262_145, None).expect("cross into Bank 2");
        assert_eq!(cross_bank.unit_count(), 129);
        assert_eq!(cross_bank.covered_bytes(), 264_192);
        assert_eq!(cross_bank.banks_touched(), &[1, 2]);
        assert_eq!(cross_bank.last_unit().expect("last").bank(), Some(2));
        assert_eq!(cross_bank.last_unit().expect("last").unit_index(), 0);

        // Tail reserve in Bank 2 only (64 KiB = 32 pages) vs spanning Bank 2 + Bank 1 (300 KiB = 150 pages)
        let tail_b2 = chip.reserve_layout(64).expect("64 KiB reserve");
        assert_eq!(tail_b2.banks_touched(), &[2]);
        assert_eq!(tail_b2.unit_count(), 32);
        assert_eq!(tail_b2.usable_bytes(), (512 - 64) * 1024);

        let tail_both = chip
            .reserve_layout(300)
            .expect("300 KiB cross-bank reserve");
        assert_eq!(tail_both.banks_touched(), &[1, 2]);
        assert_eq!(tail_both.unit_count(), 150);
        assert_eq!(tail_both.usable_bytes(), (512 - 300) * 1024);
    }

    // Dual-bank 128 KiB sectors: STM32H743VITx (Bank 1 = 8x128 KiB, Bank 2 = 8x128 KiB)
    let h743 = registry.get("STM32H743VITx").expect("STM32H743VITx");
    let h743_b1 = h743.erase_plan(500_000, None).expect("H743 Bank 1 plan");
    assert_eq!(h743_b1.unit_kind(), EraseUnitKind::Sector);
    assert_eq!(h743_b1.unit_count(), 4);
    assert_eq!(h743_b1.covered_bytes(), 524_288);
    assert_eq!(h743_b1.banks_touched(), &[1]);

    let h743_cross = h743
        .erase_plan(1_100_000, None)
        .expect("H743 cross-bank plan");
    assert_eq!(h743_cross.unit_count(), 9);
    assert_eq!(h743_cross.covered_bytes(), 9 * 131_072);
    assert_eq!(h743_cross.banks_touched(), &[1, 2]);
    assert_eq!(h743_cross.last_unit().expect("last").bank(), Some(2));
    assert_eq!(h743_cross.last_unit().expect("last").unit_index(), 0);

    let h743_reserve = h743.reserve_layout(1152).expect("9 tail sectors");
    assert_eq!(h743_reserve.banks_touched(), &[1, 2]);
    assert_eq!(h743_reserve.unit_count(), 9);
    assert_eq!(h743_reserve.usable_bytes(), 7 * 131_072);
    assert_eq!(h743_reserve.reserved_start_address(), 0x080E_0000);
    assert!(matches!(
        h743.erase_plan(7 * 131_072 + 1, Some(h743_reserve.usable_bytes())),
        Err(TargetError::ImageTooLarge { .. })
    ));
}

#[test]
fn single_sector_h750_rejects_any_nonzero_tail_reserve() {
    let registry =
        TargetRegistry::from_stm32_resources(&stm32_resources_dir()).expect("load registry");
    let h750 = registry.get("STM32H750VBTx").expect("STM32H750VBTx");

    assert_eq!(
        h750.reserve_options_kib().expect("H750 options"),
        Vec::<u64>::new()
    );
    let zero = h750.reserve_layout(0).expect("0 KiB reserve is valid");
    assert_eq!(zero.usable_bytes(), 131_072);
    assert_eq!(zero.reserved_bytes(), 0);
    assert_eq!(zero.reserved_start_address(), 0x0802_0000);

    for kib in [1, 4, 64, 128, 256] {
        let err = h750
            .reserve_layout(kib)
            .expect_err("single-sector H750 cannot split a tail reserve");
        assert!(
            matches!(err, TargetError::ReserveOutOfBounds { requested_kib, .. } if requested_kib == kib),
            "unexpected error for {kib} KiB: {err}"
        );
    }

    let plan = h750
        .erase_plan(40_000, None)
        .expect("H750 single-sector erase");
    assert_eq!(plan.unit_count(), 1);
    assert_eq!(plan.covered_bytes(), 131_072);
    assert_eq!(plan.label(), "第 0 扇区");
}

#[test]
fn memory_domain_queries_distinguish_dma_tcm_ccm_and_adjacent_sram() {
    let registry =
        TargetRegistry::from_stm32_resources(&stm32_resources_dir()).expect("load registry");

    for id in ["STM32H743VITx", "STM32H750VBTx"] {
        let h7 = registry.get(id).expect(id);
        assert_eq!(h7.main_ram().kind(), MemoryKind::AxiSram, "{id}");
        assert_eq!(h7.main_ram().name(), "AXI_SRAM", "{id}");
        assert_eq!(h7.main_ram().base(), 0x2400_0000, "{id}");
        assert_eq!(h7.main_ram().size(), 512 * 1024, "{id}");
        assert_eq!(h7.total_ram_bytes(), 1060 * 1024, "{id}");

        let ram_names: Vec<&str> = h7.all_ram_regions().map(MemoryRegion::name).collect();
        assert_eq!(
            ram_names,
            vec![
                "ITCM",
                "DTCM",
                "AXI_SRAM",
                "SRAM1",
                "SRAM2",
                "SRAM3",
                "SRAM4",
                "BACKUP_SRAM",
            ],
            "{id}"
        );
        let dma_names: Vec<&str> = h7.dma_ram_regions().map(MemoryRegion::name).collect();
        assert_eq!(
            dma_names,
            vec![
                "AXI_SRAM",
                "SRAM1",
                "SRAM2",
                "SRAM3",
                "SRAM4",
                "BACKUP_SRAM",
            ],
            "{id}"
        );

        let by_name = |name: &str| {
            h7.memory()
                .iter()
                .find(|r| r.name() == name)
                .unwrap_or_else(|| panic!("{id} missing region {name}"))
        };
        assert!(!by_name("ITCM").dma_capable());
        assert!(!by_name("DTCM").dma_capable());
        assert!(by_name("BACKUP_SRAM").dma_capable());
        assert!(by_name("AXI_SRAM").dma_capable());
        assert!(by_name("SRAM1").dma_capable());
        assert!(by_name("SRAM2").dma_capable());
        assert!(by_name("SRAM3").dma_capable());
        assert!(by_name("SRAM4").dma_capable());

        for (addr, len) in [
            (0x0000_0000, 65_536),
            (0x2000_0000, 131_072),
            (0x2400_0000, 524_288),
            (0x3000_0000, 131_072),
            (0x3002_0000, 131_072),
            (0x3004_0000, 32_768),
            (0x3000_0000, 294_912), // Seamless span across contiguous D2 SRAM1 + SRAM2 + SRAM3
            (0x3800_0000, 65_536),
            (0x3880_0000, 4_096),
        ] {
            assert!(
                h7.contains_ram(addr, len),
                "{id} expected RAM at 0x{addr:08x}+{len}"
            );
            let hitting = h7
                .all_ram_regions()
                .find(|r| addr >= r.base() && addr < r.end())
                .expect("matching RAM region");
            assert!(hitting.is_readable() && hitting.is_writable(), "{id}");
        }
        assert!(h7.contains_ram(0x2002_0000, 0));
        assert!(!h7.contains_dma_ram(0x2000_0000, 64));
        assert!(h7.contains_dma_ram(0x3880_0000, 4_096));
        assert!(h7.contains_dma_ram(0x3000_0000, 294_912));
        assert!(h7.contains_dma_ram(0x3800_0000, 65_536));
        assert!(!h7.contains_dma_ram(0x0000_0000, 64));
    }

    let g474 = registry.get("STM32G474RETx").expect("STM32G474RETx");
    let ccm = g474
        .memory()
        .iter()
        .find(|r| r.kind() == MemoryKind::Ccm)
        .expect("G474 CCM");
    assert!(ccm.is_executable());
    assert!(!ccm.is_dma_capable());
    assert!(g474.contains_ram(0x1000_0000, 32_768));
    assert!(!g474.contains_dma_ram(0x1000_0000, 16));

    // K210 adjacent 6 MiB SRAM (0x8000_0000..0x8060_0000) + 2 MiB AI_SRAM (0x8060_0000..0x8080_0000)
    let k210 = kendryte_k210();
    assert!(k210.contains_ram(0x805F_FF00, 512));
    assert!(!k210.contains_dma_ram(0x805F_FF00, 512));
    assert!(!k210.contains_ram(u64::MAX, 4));
}

#[test]
fn rejects_invalid_target_definitions_fail_closed() {
    // 1. Unsafe TargetId values
    for bad_id in [
        "",
        "../STM32F103",
        "stm32/f1",
        "stm32\\f1",
        "a..b",
        "STM32.json",
        "id with space",
    ] {
        assert!(
            matches!(
                TargetId::try_new(bad_id),
                Err(TargetError::InvalidTargetId { .. })
            ),
            "expected InvalidTargetId for `{bad_id}`"
        );
    }

    // 2. Overlapping memory regions
    let overlap_params = TargetSpecParams {
        id: TargetId::try_new("BadOverlap").expect("id"),
        name: "BadOverlap".to_string(),
        vendor: Vendor::StMicroelectronics,
        family: TargetFamily::Stm32F1,
        series: "STM32F1xx".to_string(),
        compile: CompileTarget::try_new(
            Architecture::CortexM(CortexCore::M3),
            Fpu::None,
            FloatAbi::Soft,
            vec![
                "-mcpu=cortex-m3".to_string(),
                "-mfloat-abi=soft".to_string(),
            ],
            Some("7-M".to_string()),
            None,
        )
        .expect("compile"),
        flash_base: 0x0800_0000,
        flash_size: 65_536,
        flash: FlashGeometry::UniformPages {
            page_size: 1024,
            page_count: 64,
        },
        memory: vec![
            MemoryRegion::try_new(
                MemoryKind::Flash,
                "FLASH".to_string(),
                0x0800_0000,
                65_536,
                MemoryCapabilities::FLASH_DEFAULT,
            )
            .expect("flash"),
            MemoryRegion::try_new(
                MemoryKind::MainRam,
                "SRAM1".to_string(),
                0x2000_0000,
                20_480,
                MemoryCapabilities::MAIN_RAM_DEFAULT,
            )
            .expect("sram1"),
            MemoryRegion::try_new(
                MemoryKind::Ccm,
                "OVERLAP_RAM".to_string(),
                0x2000_4000,
                8192,
                MemoryCapabilities::DATA_RAM_NO_DMA,
            )
            .expect("overlap"),
        ],
        identity: IdentitySpec::try_new(0xE004_2000, 0x410, Vec::new(), None, None, None)
            .expect("identity"),
        debug: Some(
            DebugSpec::try_new("target/stm32f1x.cfg".to_string(), ResetMode::None, 1000)
                .expect("debug"),
        ),
        hal_pack: None,
        metadata: TargetMetadata::default(),
    };
    assert!(matches!(
        TargetSpec::try_new(overlap_params),
        Err(TargetError::OverlappingMemoryRegions { .. })
    ));

    // 3. Zero-size and u64-overflow memory regions
    assert!(matches!(
        MemoryRegion::try_new(
            MemoryKind::MainRam,
            "ZERO".to_string(),
            0x2000_0000,
            0,
            MemoryCapabilities::MAIN_RAM_DEFAULT
        ),
        Err(TargetError::InvalidMemoryRegion { .. })
    ));
    assert!(matches!(
        MemoryRegion::try_new(
            MemoryKind::MainRam,
            "OVERFLOW".to_string(),
            u64::MAX - 15,
            32,
            MemoryCapabilities::MAIN_RAM_DEFAULT
        ),
        Err(TargetError::InvalidMemoryRegion { .. })
    ));

    // 4. FPU::None + FloatAbi::Hard & Cortex-M0+ with FPU & KendryteK210 with Cortex-M flags
    assert!(matches!(
        CompileTarget::try_new(
            Architecture::CortexM(CortexCore::M3),
            Fpu::None,
            FloatAbi::Hard,
            vec![
                "-mcpu=cortex-m3".to_string(),
                "-mfloat-abi=hard".to_string()
            ],
            None,
            None,
        ),
        Err(TargetError::IncompatibleCompileTarget { .. })
    ));
    assert!(matches!(
        CompileTarget::try_new(
            Architecture::CortexM(CortexCore::M0Plus),
            Fpu::Fpv4SpD16,
            FloatAbi::Hard,
            vec![
                "-mcpu=cortex-m0plus".to_string(),
                "-mfpu=fpv4-sp-d16".to_string(),
                "-mfloat-abi=hard".to_string(),
            ],
            None,
            None,
        ),
        Err(TargetError::IncompatibleCompileTarget { .. })
    ));
    assert!(matches!(
        CompileTarget::try_new(
            Architecture::KendryteK210,
            Fpu::Fpv5D16,
            FloatAbi::Hard,
            vec!["-march=rv64imafdc".to_string(), "-mabi=lp64d".to_string()],
            None,
            None,
        ),
        Err(TargetError::IncompatibleCompileTarget { .. })
    ));
    assert!(matches!(
        CompileTarget::try_new(
            Architecture::KendryteK210,
            Fpu::Riscv64D,
            FloatAbi::Hard,
            vec!["-mcpu=cortex-m4".to_string()],
            None,
            None,
        ),
        Err(TargetError::InvalidCompileFlags { .. })
    ));

    // 5. Flash geometry size mismatch and non-contiguous sectors
    let bad_geom = FlashGeometry::VariableSectors(vec![
        FlashSector::try_new(0, 0, 16_384).expect("s0"),
        FlashSector::try_new(1, 32_768, 16_384).expect("s1 gap"),
    ]);
    assert!(matches!(
        bad_geom.validate(Some(32_768)),
        Err(TargetError::InvalidFlashGeometry { .. })
    ));
    assert!(matches!(
        FlashGeometry::UniformPages {
            page_size: 2048,
            page_count: 64
        }
        .validate(Some(65_536)),
        Err(TargetError::InvalidFlashGeometry { .. })
    ));

    // 6. Unsafe OpenOCD target paths
    for bad_cfg in [
        "",
        "/etc/passwd.cfg",
        "../stm32f1x.cfg",
        "target/stm32f1x.cfg; shutdown",
        "target/{stm32f1x}.cfg",
        "target/stm32f1x.tcl",
    ] {
        assert!(
            matches!(
                DebugSpec::try_new(bad_cfg.to_string(), ResetMode::None, 1000),
                Err(TargetError::InvalidDebugSpec { .. })
            ),
            "expected InvalidDebugSpec for `{bad_cfg}`"
        );
    }

    // 7. Unknown family or GD32 without explicit vendor fails closed (never falls back to F103)
    let mut bad_json = kendryte_k210().to_legacy_chip_json();
    bad_json["family"] = json!("esp32");
    assert!(matches!(
        TargetSpec::from_chip_json_value(&bad_json),
        Err(TargetError::InvalidFieldValue {
            field: "family",
            ..
        })
    ));

    let mut gd_missing_vendor =
        TargetSpec::from_chip_json_file(&stm32_resources_dir().join("chips/GD32F103C8Tx.json"))
            .expect("GD32F103")
            .to_legacy_chip_json();
    gd_missing_vendor
        .as_object_mut()
        .expect("object")
        .remove("vendor");
    assert!(matches!(
        TargetSpec::from_chip_json_value(&gd_missing_vendor),
        Err(TargetError::MissingField {
            field: "vendor",
            ..
        })
    ));

    // 8. CompatibleId without positive evidence fails closed
    let mut gd_blank_evidence =
        TargetSpec::from_chip_json_file(&stm32_resources_dir().join("chips/GD32F303CCTx.json"))
            .expect("GD32F303")
            .to_legacy_chip_json();
    gd_blank_evidence["compatibleIds"][0]["evidence"] = json!("   ");
    assert!(matches!(
        TargetSpec::from_chip_json_value(&gd_blank_evidence),
        Err(TargetError::Json { .. })
    ));

    // 9. Deserializing tampered TargetSpec via serde_json::from_value enforces invariants
    let mut raw_spec_val = serde_json::to_value(kendryte_k210()).expect("to_value");
    raw_spec_val["flash_size"] = json!(12345);
    assert!(serde_json::from_value::<TargetSpec>(raw_spec_val).is_err());

    // 10. Cortex-M without openocdTarget or debugUnavailableReason (or with both / blank reason) fails closed
    let mut gd_no_debug =
        TargetSpec::from_chip_json_file(&stm32_resources_dir().join("chips/GD32F303CCTx.json"))
            .expect("GD32F303")
            .to_legacy_chip_json();
    gd_no_debug
        .as_object_mut()
        .expect("object")
        .remove("debugUnavailableReason");
    assert!(matches!(
        TargetSpec::from_chip_json_value(&gd_no_debug),
        Err(TargetError::MissingField {
            field: "openocdTarget",
            ..
        })
    ));

    let mut gd_blank_reason = gd_no_debug.clone();
    gd_blank_reason["debugUnavailableReason"] = json!("   ");
    assert!(matches!(
        TargetSpec::from_chip_json_value(&gd_blank_reason),
        Err(TargetError::InvalidDebugSpec { .. })
    ));

    let mut gd_both_debug = gd_no_debug;
    gd_both_debug["openocdTarget"] = json!("target/stm32f4x.cfg");
    gd_both_debug["debugUnavailableReason"] = json!("conflicts with openocdTarget");
    assert!(matches!(
        TargetSpec::from_chip_json_value(&gd_both_debug),
        Err(TargetError::InvalidDebugSpec { .. })
    ));
}

#[test]
fn golden_g474_dbank_dual_vs_single_bank_flash_modes_and_option_guard() {
    let registry =
        TargetRegistry::from_stm32_resources(&stm32_resources_dir()).expect("load registry");
    let g474 = registry.get("STM32G474RETx").expect("STM32G474RETx");

    // Factory default: DBANK == 1 (DualBank 2 x 128 x 2 KiB pages)
    assert_eq!(g474.flash_bank_mode(), FlashBankMode::DualBank);
    let dual_guard: &FlashOptionGuard = g474.flash_option_guard().expect("G474 dual option guard");
    assert_eq!(dual_guard.register, 0x4002_2020);
    assert_eq!(dual_guard.mask, 0x0040_0000);
    assert_eq!(dual_guard.expected, 0x0040_0000);
    assert_eq!(dual_guard.mode_name, "dual-bank");
    assert!(dual_guard.matches(0xFFEF_F8AA | 0x0040_0000));
    assert!(!dual_guard.matches(0xFFEF_F8AA & !0x0040_0000));

    let dual = g474
        .with_flash_bank_mode(FlashBankMode::DualBank)
        .expect("DualBank idempotent");
    assert_eq!(&dual, g474);

    // Switch to DBANK == 0 (SingleBank 128 x 4 KiB pages)
    let single = g474
        .with_flash_bank_mode(FlashBankMode::SingleBank)
        .expect("STM32G474RETx supports SingleBank mode");
    assert_eq!(single.flash_bank_mode(), FlashBankMode::SingleBank);
    assert_eq!(
        single.flash(),
        &FlashGeometry::UniformPages {
            page_size: 4096,
            page_count: 128,
        }
    );
    let single_guard = single
        .flash_option_guard()
        .expect("G474 single option guard");
    assert_eq!(single_guard.register, 0x4002_2020);
    assert_eq!(single_guard.mask, 0x0040_0000);
    assert_eq!(single_guard.expected, 0x0000_0000);
    assert_eq!(single_guard.mode_name, "single-bank");
    assert!(single_guard.matches(0xFFEF_F8AA & !0x0040_0000));
    assert!(!single_guard.matches(0xFFEF_F8AA | 0x0040_0000));
    assert_ne!(dual_guard.expected, single_guard.expected);

    // Round-trip switched SingleBank spec through legacy JSON and back to DualBank!
    let single_legacy = single.to_legacy_chip_json();
    let single_reparsed =
        TargetSpec::from_chip_json_value(&single_legacy).expect("reparse single-bank legacy JSON");
    assert_eq!(single_reparsed, single);
    let back_to_dual = single
        .with_flash_bank_mode(FlashBankMode::DualBank)
        .expect("switch back to DualBank");
    assert_eq!(&back_to_dual, g474);

    // Reservation comparison:
    // - reserveTailKiB = 2 is valid in DualBank (1 x 2 KiB page), MUST fail in SingleBank (4 KiB page)
    let dual_r2 = dual
        .reserve_layout(2)
        .expect("2 KiB aligned in DualBank 2 KiB pages");
    assert_eq!(dual_r2.reserved_bytes(), 2048);
    assert_eq!(dual_r2.unit_count(), 1);
    assert_eq!(dual_r2.banks_touched(), &[2]);
    assert!(
        dual.reserve_options_kib()
            .expect("dual options")
            .contains(&2)
    );

    assert!(
        !single
            .reserve_options_kib()
            .expect("single options")
            .contains(&2)
    );
    assert!(matches!(
        single.reserve_layout(2),
        Err(TargetError::ReserveOutOfBounds {
            requested_kib: 2,
            ..
        })
    ));

    // - reserveTailKiB = 4 succeeds in both modes, but reserves 2 pages in Bank 2 vs 1 page in SingleBank
    let dual_r4 = dual.reserve_layout(4).expect("DualBank 4 KiB reserve");
    let single_r4 = single.reserve_layout(4).expect("SingleBank 4 KiB reserve");
    assert_eq!(dual_r4.usable_bytes(), 520_192);
    assert_eq!(single_r4.usable_bytes(), 520_192);
    assert_eq!(dual_r4.reserved_start_address(), 0x0807_F000);
    assert_eq!(single_r4.reserved_start_address(), 0x0807_F000);
    assert_eq!(dual_r4.unit_count(), 2);
    assert_eq!(single_r4.unit_count(), 1);
    assert_eq!(dual_r4.banks_touched(), &[2]);
    assert!(single_r4.banks_touched().is_empty());

    // Cross-bank image (256 KiB + 1 = 262_145 bytes) + reserveTailKiB = 4:
    let cross_image_bytes = 262_145;
    let dual_plan = dual
        .erase_plan(cross_image_bytes, Some(dual_r4.usable_bytes()))
        .expect("DualBank cross-bank plan");
    let single_plan = single
        .erase_plan(cross_image_bytes, Some(single_r4.usable_bytes()))
        .expect("SingleBank plan");

    assert_eq!(dual_plan.unit_count(), 129);
    assert_eq!(dual_plan.covered_bytes(), 264_192); // 129 * 2048
    assert_eq!(dual_plan.banks_touched(), &[1, 2]);
    assert_eq!(dual_plan.last_unit().expect("last").size(), 2048);
    assert_eq!(dual_plan.last_unit().expect("last").bank(), Some(2));
    assert_eq!(dual_plan.last_unit().expect("last").unit_index(), 0);

    assert_eq!(single_plan.unit_count(), 65);
    assert_eq!(single_plan.covered_bytes(), 266_240); // 65 * 4096
    assert!(single_plan.banks_touched().is_empty());
    assert_eq!(single_plan.last_unit().expect("last").size(), 4096);
    assert_eq!(single_plan.last_unit().expect("last").bank(), None);
    assert_eq!(single_plan.last_unit().expect("last").unit_index(), 64);

    // Non-configurable chips reject non-native bank modes fail-closed
    let f103 = registry.get("STM32F103C8Tx").expect("F103");
    assert_eq!(
        f103.with_flash_bank_mode(FlashBankMode::SingleBank)
            .expect("F103 native SingleBank"),
        *f103
    );
    assert!(matches!(
        f103.with_flash_bank_mode(FlashBankMode::DualBank),
        Err(TargetError::UnsupportedFlashBankMode {
            requested: FlashBankMode::DualBank,
            ..
        })
    ));

    let h743 = registry.get("STM32H743VITx").expect("H743");
    assert!(matches!(
        h743.with_flash_bank_mode(FlashBankMode::SingleBank),
        Err(TargetError::UnsupportedFlashBankMode {
            requested: FlashBankMode::SingleBank,
            ..
        })
    ));
}

#[test]
fn compile_target_rejects_conflicting_duplicate_and_mismatched_riscv_flags() {
    // Conflicting duplicate -mcpu, -mfloat-abi, -mfpu on Cortex-M
    for (arch, fpu, abi, bad_flags) in [
        (
            Architecture::CortexM(CortexCore::M4),
            Fpu::None,
            FloatAbi::Soft,
            vec!["-mcpu=cortex-m3", "-mcpu=cortex-m4", "-mfloat-abi=soft"],
        ),
        (
            Architecture::CortexM(CortexCore::M4),
            Fpu::Fpv4SpD16,
            FloatAbi::Hard,
            vec![
                "-mcpu=cortex-m4",
                "-mfpu=fpv4-sp-d16",
                "-mfloat-abi=soft",
                "-mfloat-abi=hard",
            ],
        ),
        (
            Architecture::CortexM(CortexCore::M7),
            Fpu::Fpv5D16,
            FloatAbi::Hard,
            vec![
                "-mcpu=cortex-m7",
                "-mfpu=fpv5-sp-d16",
                "-mfpu=fpv5-d16",
                "-mfloat-abi=hard",
            ],
        ),
        (
            Architecture::CortexM(CortexCore::M3),
            Fpu::None,
            FloatAbi::Soft,
            vec!["-mcpu=cortex-m3", "-march=armv7e-m", "-mfloat-abi=soft"],
        ),
        // Wrong / conflicting / missing RISC-V march & mabi on KendryteK210
        (
            Architecture::KendryteK210,
            Fpu::Riscv64D,
            FloatAbi::Hard,
            vec!["-march=rv64imafdc", "-mabi=lp64"],
        ),
        (
            Architecture::KendryteK210,
            Fpu::Riscv64D,
            FloatAbi::Hard,
            vec!["-march=rv64imafdc", "-mabi=ilp32d"],
        ),
        (
            Architecture::KendryteK210,
            Fpu::Riscv64D,
            FloatAbi::Hard,
            vec!["-march=rv64imac", "-mabi=lp64d"],
        ),
        (
            Architecture::KendryteK210,
            Fpu::Riscv64D,
            FloatAbi::Hard,
            vec!["-march=rv64imafdc"],
        ),
        (
            Architecture::KendryteK210,
            Fpu::Riscv64D,
            FloatAbi::Hard,
            vec!["-mabi=lp64d"],
        ),
        (
            Architecture::KendryteK210,
            Fpu::Riscv64D,
            FloatAbi::Hard,
            vec!["-march=rv64imafdc", "-march=rv64gc", "-mabi=lp64d"],
        ),
        (
            Architecture::KendryteK210,
            Fpu::Riscv64D,
            FloatAbi::Hard,
            vec!["-march=rv64imafdc", "-mabi=lp64", "-mabi=lp64d"],
        ),
    ] {
        let flags: Vec<String> = bad_flags.into_iter().map(str::to_string).collect();
        let res = CompileTarget::try_new(arch, fpu, abi, flags.clone(), None, None);
        assert!(
            matches!(res, Err(TargetError::InvalidCompileFlags { .. })),
            "expected InvalidCompileFlags for {flags:?}, got {res:?}"
        );
    }

    // Valid `-march=rv64gc` + `-mabi=lp64d` succeeds on KendryteK210
    assert!(
        CompileTarget::try_new(
            Architecture::KendryteK210,
            Fpu::Riscv64D,
            FloatAbi::Hard,
            vec!["-march=rv64gc".to_string(), "-mabi=lp64d".to_string()],
            None,
            None,
        )
        .is_ok()
    );
}

#[test]
fn registry_lookup_filtering_duplicate_and_filesystem_error_chains() {
    use std::error::Error as _;

    let registry =
        TargetRegistry::from_stm32_resources(&stm32_resources_dir()).expect("load registry");
    assert_eq!(registry.by_vendor(Vendor::StMicroelectronics).count(), 8);
    assert_eq!(registry.by_vendor(Vendor::GigaDevice).count(), 2);
    assert_eq!(registry.by_vendor(Vendor::Kendryte).count(), 1);
    assert_eq!(registry.by_family(TargetFamily::Stm32G0).count(), 2);
    assert_eq!(registry.by_family(TargetFamily::Stm32G4).count(), 2);
    assert_eq!(registry.by_family(TargetFamily::Stm32H7).count(), 2);
    assert_eq!(registry.by_family(TargetFamily::Gd32F1).count(), 1);
    assert_eq!(registry.by_family(TargetFamily::Gd32F3).count(), 1);

    assert!(registry.contains("STM32G474RETx"));
    assert!(!registry.contains("NonExistentChip"));
    assert!(matches!(
        registry.get("NonExistentChip"),
        Err(TargetError::UnknownTarget { .. })
    ));
    assert!(matches!(
        registry.get("../STM32F103C8Tx"),
        Err(TargetError::InvalidTargetId { .. })
    ));

    let mut dup_reg = TargetRegistry::with_builtins();
    assert!(matches!(
        dup_reg.register(kendryte_k210()),
        Err(TargetError::DuplicateTarget { .. })
    ));

    // Missing directory preserves std::io::Error source
    let temp = tempfile::tempdir().expect("tempdir");
    let io_err = TargetRegistry::from_stm32_resources(temp.path())
        .expect_err("missing chips/ dir must fail");
    assert!(matches!(io_err, TargetError::Io { .. }));
    assert!(io_err.source().is_some());

    // Malformed JSON preserves serde_json::Error source
    let chips_dir = temp.path().join("chips");
    fs::create_dir_all(&chips_dir).expect("mkdir chips");
    let broken_path = chips_dir.join("Broken.json");
    fs::write(&broken_path, "{ not valid json ").expect("write broken json");
    let json_err =
        TargetRegistry::from_stm32_resources(temp.path()).expect_err("malformed JSON must fail");
    assert!(matches!(json_err, TargetError::Json { path: Some(_), .. }));
    assert!(json_err.source().is_some());

    // Filename stem mismatch against declared id fails closed
    fs::remove_file(&broken_path).expect("remove broken");
    fs::copy(
        stm32_resources_dir().join("chips/STM32G070RBTx.json"),
        chips_dir.join("WrongStem.json"),
    )
    .expect("copy mismatched filename");
    assert!(matches!(
        TargetRegistry::from_stm32_resources(temp.path()),
        Err(TargetError::InvalidFieldValue { field: "id", .. })
    ));
}

#[test]
fn erase_plan_rejects_unaligned_usable_limit_spillover() {
    let registry =
        TargetRegistry::from_stm32_resources(&stm32_resources_dir()).expect("load registry");
    let f103 = registry.get("STM32F103C8Tx").expect("F103");
    // 1200 bytes requires 2 pages (2048 bytes), which would spill across an unaligned 1500-byte limit.
    assert!(matches!(
        f103.erase_plan(1200, Some(1500)),
        Err(TargetError::ImageTooLarge {
            image_bytes: 1200,
            limit_bytes: 1500,
            ..
        })
    ));
    // 900 bytes requires 1 page (1024 bytes <= 1500), which is safe.
    let safe_plan = f103.erase_plan(900, Some(1500)).expect("1 page <= 1500");
    assert_eq!(safe_plan.covered_bytes(), 1024);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn prop_shipped_targets_erase_covers_image_without_crossing_usable_limit(
        target_idx in 0usize..11,
        reserve_frac in 0u64..1000,
        image_frac in 0u64..=1000,
    ) {
        let registry = TargetRegistry::from_stm32_resources(&stm32_resources_dir())
            .expect("registry loads");
        let spec = registry.iter().nth(target_idx).expect("valid index");

        let options = spec.reserve_options_kib().expect("reserve options");
        let chosen_reserve_kib = if options.is_empty() || reserve_frac == 0 {
            0
        } else {
            let opt_idx = usize::try_from(reserve_frac).expect("usize") % options.len();
            options[opt_idx]
        };

        let reserve = spec.reserve_layout(chosen_reserve_kib).expect("valid reserve layout");
        prop_assert!(reserve.usable_bytes() > 0);
        prop_assert_eq!(reserve.usable_bytes() + reserve.reserved_bytes(), spec.flash_size());
        prop_assert_eq!(
            reserve.reserved_start_address(),
            spec.flash_base() + reserve.usable_bytes()
        );
        if chosen_reserve_kib > 0 {
            prop_assert!(reserve.reserved_bytes() >= chosen_reserve_kib * 1024);
        }

        let usable = reserve.usable_bytes();
        // Scale image_frac (0..=1000) across 0..=usable without u64 overflow.
        let image_bytes = u64::try_from(
            (u128::from(usable) * u128::from(image_frac)) / 1000
        ).expect("fits in u64");

        let plan = spec
            .erase_plan(image_bytes, Some(usable))
            .expect("image within usable_bytes must produce valid ErasePlan");
        prop_assert!(plan.covered_bytes() >= image_bytes);
        prop_assert!(plan.covered_bytes() <= usable);

        if image_bytes == 0 {
            prop_assert_eq!(plan.unit_count(), 0);
            prop_assert_eq!(plan.covered_bytes(), 0);
        } else {
            prop_assert!(plan.unit_count() >= 1);
        }

        let too_big = usable.saturating_add(1);
        if too_big > usable {
            let rejected = matches!(
                spec.erase_plan(too_big, Some(usable)),
                Err(TargetError::ImageTooLarge { .. })
            );
            prop_assert!(rejected);
        }
    }

    #[test]
    fn prop_arbitrary_dual_bank_geometry_is_monotonic_and_bounded(
        b1_sectors in prop::collection::vec(1u64..=8, 1..=8),
        b2_sectors in prop::collection::vec(1u64..=8, 1..=8),
        reserve_units in 0usize..15,
        img_a_frac in 0u64..=1000,
        img_b_frac in 0u64..=1000,
    ) {
        let b1_bytes: Vec<u64> = b1_sectors.into_iter().map(|k| k * 4096).collect();
        let b2_bytes: Vec<u64> = b2_sectors.into_iter().map(|k| k * 4096).collect();
        let bank1 = FlashBank::try_from_sector_sizes(1, 0, &b1_bytes).expect("bank1");
        let bank2 = FlashBank::try_from_sector_sizes(2, bank1.size_bytes(), &b2_bytes).expect("bank2");
        let total_units = bank1.sectors().len() + bank2.sectors().len();
        let geom = FlashGeometry::Banks(vec![bank1, bank2]);
        let total_bytes = geom.validate(None).expect("valid dual-bank geometry");

        let options = geom.reserve_options_kib().expect("options");
        let req_kib = if reserve_units == 0 || options.is_empty() {
            0
        } else {
            options[reserve_units.min(options.len() - 1)]
        };
        let reserve = geom.reserve_layout_at("PropDualBank", 0x0800_0000, req_kib).expect("reserve");
        prop_assert!(total_units >= 2);
        prop_assert!(reserve.usable_bytes() >= 4096);
        prop_assert_eq!(reserve.usable_bytes() + reserve.reserved_bytes(), total_bytes);

        let usable = reserve.usable_bytes();
        let raw_a = u64::try_from((u128::from(usable) * u128::from(img_a_frac)) / 1000).expect("u64");
        let raw_b = u64::try_from((u128::from(usable) * u128::from(img_b_frac)) / 1000).expect("u64");
        let (small, large) = if raw_a <= raw_b { (raw_a, raw_b) } else { (raw_b, raw_a) };

        let plan_small = geom.erase_plan_for("PropDualBank", small, Some(usable)).expect("plan_small");
        let plan_large = geom.erase_plan_for("PropDualBank", large, Some(usable)).expect("plan_large");

        prop_assert!(plan_small.covered_bytes() >= small);
        prop_assert!(plan_small.covered_bytes() <= usable);
        prop_assert!(plan_large.covered_bytes() >= large);
        prop_assert!(plan_large.covered_bytes() <= usable);
        prop_assert!(plan_small.covered_bytes() <= plan_large.covered_bytes());
        prop_assert!(plan_small.unit_count() <= plan_large.unit_count());
    }
}
