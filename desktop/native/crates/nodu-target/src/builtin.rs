// SPDX-License-Identifier: MIT
//! Built-in validated target definitions for non-STM32 heterogeneous platforms (`Kendryte K210`).

use crate::flash::FlashGeometry;
use crate::identity::IdentitySpec;
use crate::memory::{MemoryCapabilities, MemoryKind, MemoryRegion};
use crate::spec::{
    Architecture, CompileTarget, FloatAbi, Fpu, TargetFamily, TargetId, TargetMetadata, TargetSpec,
    TargetSpecParams, Vendor,
};

/// Canonical [`TargetId`] string of the built-in Kendryte K210 SoC target.
pub const K210_TARGET_ID: &str = "K210";

/// Alternate descriptive alias accepted when querying K210 in [`crate::TargetRegistry`].
pub const K210_ALIAS_ID: &str = "KendryteK210";

/// Base address of K210 external SPI3 Flash in ISP / image layout space.
const K210_FLASH_BASE: u64 = 0x0000_0000;

/// Default 16 MiB SPI Flash capacity on Maix Bit / Dock / Go K210 boards.
const K210_FLASH_BYTES: u64 = 16 * 1024 * 1024;

/// 4 KiB uniform SPI Flash sector erase size on K210 boards.
const K210_FLASH_SECTOR_BYTES: u64 = 4096;

/// Number of 4 KiB sectors across the 16 MiB SPI Flash (`4096`).
const K210_FLASH_SECTOR_COUNT: u32 = 4096;

/// Cached physical base address of K210 6 MiB general-purpose dual-core SRAM.
const K210_SRAM_BASE: u64 = 0x8000_0000;

/// Size of K210 general-purpose SRAM (`6 MiB`).
const K210_SRAM_BYTES: u64 = 6 * 1024 * 1024;

/// Cached physical base address of K210 2 MiB KPU AI SRAM (`0x8060_0000`).
const K210_AI_SRAM_BASE: u64 = 0x8060_0000;

/// Size of K210 KPU AI SRAM (`2 MiB`).
const K210_AI_SRAM_BYTES: u64 = 2 * 1024 * 1024;

/// Returns the built-in validated [`TargetSpec`] for the dual-core RISC-V `RV64GC` Kendryte K210.
#[must_use]
pub fn kendryte_k210() -> TargetSpec {
    let id =
        TargetId::try_new(K210_TARGET_ID).unwrap_or_else(|_| unreachable!("valid constant id"));
    let compile = CompileTarget::try_new(
        Architecture::KendryteK210,
        Fpu::Riscv64D,
        FloatAbi::Hard,
        vec![
            "-march=rv64imafdc".to_string(),
            "-mabi=lp64d".to_string(),
            "-mcmodel=medany".to_string(),
        ],
        None,
        Some("KENDRYTE_K210".to_string()),
    )
    .unwrap_or_else(|_| unreachable!("valid K210 compile target"));

    let memory = vec![
        MemoryRegion::try_new(
            MemoryKind::Flash,
            "SPI_FLASH".to_string(),
            K210_FLASH_BASE,
            K210_FLASH_BYTES,
            MemoryCapabilities::FLASH_DEFAULT,
        )
        .unwrap_or_else(|_| unreachable!("valid K210 flash region")),
        MemoryRegion::try_new(
            MemoryKind::MainRam,
            "SRAM".to_string(),
            K210_SRAM_BASE,
            K210_SRAM_BYTES,
            MemoryCapabilities::MAIN_RAM_DEFAULT,
        )
        .unwrap_or_else(|_| unreachable!("valid K210 general SRAM region")),
        MemoryRegion::try_new(
            MemoryKind::Ccm,
            "AI_SRAM".to_string(),
            K210_AI_SRAM_BASE,
            K210_AI_SRAM_BYTES,
            MemoryCapabilities::EXEC_RAM_NO_DMA,
        )
        .unwrap_or_else(|_| unreachable!("valid K210 AI SRAM region")),
    ];

    let identity = IdentitySpec::try_new(0, 0, Vec::new(), None, None, None)
        .unwrap_or_else(|_| unreachable!("valid K210 identity spec"));

    let metadata = TargetMetadata {
        erase_unit_label: Some("4 KB SPI 扇区".to_string()),
        gpio_ports: None,
        notes: Some(
            "双核 RISC-V RV64GC：6 MiB 通用 SRAM + 2 MiB KPU AI SRAM，16 MiB SPI Flash 按 4 KiB 扇区擦除。"
                .to_string(),
        ),
        boot_uart: None,
    };

    TargetSpec::try_new(TargetSpecParams {
        id,
        name: "Kendryte K210".to_string(),
        vendor: Vendor::Kendryte,
        family: TargetFamily::KendryteK210,
        series: "Kendryte K210".to_string(),
        compile,
        flash_base: K210_FLASH_BASE,
        flash_size: K210_FLASH_BYTES,
        flash: FlashGeometry::UniformPages {
            page_size: K210_FLASH_SECTOR_BYTES,
            page_count: K210_FLASH_SECTOR_COUNT,
        },
        memory,
        identity,
        debug: None,
        hal_pack: None,
        metadata,
    })
    .unwrap_or_else(|_| unreachable!("valid built-in K210 target specification"))
}
