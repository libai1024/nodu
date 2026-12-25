// SPDX-License-Identifier: MIT
//! Multi-family Flash geometries (`UniformPages`, `VariableSectors`, `Banks`), tail reserve
//! calculation (`ReserveLayout`), and golden-compatible erase planning (`ErasePlan`).

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::TargetError;

/// Hardware Flash bank organization mode (for example controlled by `FLASH_OPTR.DBANK` on STM32G4 Category 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FlashBankMode {
    /// Dual-bank Flash organization (for example `2 × 128 × 2 KiB` pages when `DBANK == 1`).
    DualBank,
    /// Single-bank Flash organization (for example `128 × 4 KiB` pages when `DBANK == 0`).
    SingleBank,
}

impl FlashBankMode {
    /// Returns the lowercase kebab-case wire identifier (`"dual-bank"` or `"single-bank"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DualBank => "dual-bank",
            Self::SingleBank => "single-bank",
        }
    }
}

impl fmt::Display for FlashBankMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Hardware option-byte register guard verifying active Flash bank organization before erase or write.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "RawFlashOptionGuard")]
pub struct FlashOptionGuard {
    /// Memory-mapped option register address (for example `0x4002_2020` for `STM32G4` `FLASH_OPTR`).
    pub register: u32,
    /// Bitmask isolating the bank-mode bit(s) (for example `0x0040_0000` for `DBANK`).
    pub mask: u32,
    /// Expected masked register value (`(raw & mask) == expected`) required for this geometry.
    pub expected: u32,
    /// Canonical mode name (for example `"dual-bank"` or `"single-bank"`).
    #[serde(rename = "mode")]
    pub mode_name: String,
    /// Human-readable description of the option-byte invariant.
    pub description: String,
}

#[derive(Deserialize)]
struct RawFlashOptionGuard {
    register: u32,
    mask: u32,
    expected: u32,
    #[serde(rename = "mode", alias = "mode_name", alias = "modeName")]
    mode_name: String,
    description: String,
}

impl TryFrom<RawFlashOptionGuard> for FlashOptionGuard {
    type Error = TargetError;

    fn try_from(raw: RawFlashOptionGuard) -> Result<Self, Self::Error> {
        Self::try_new(
            raw.register,
            raw.mask,
            raw.expected,
            raw.mode_name,
            raw.description,
        )
    }
}

impl FlashOptionGuard {
    /// Constructs a validated [`FlashOptionGuard`].
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::InvalidFieldValue`] if `register == 0`, `mask == 0`, `expected`
    /// contains bits outside `mask`, or `mode_name`/`description` is blank.
    pub fn try_new(
        register: u32,
        mask: u32,
        expected: u32,
        mode_name: String,
        description: String,
    ) -> Result<Self, TargetError> {
        if register == 0 {
            return Err(TargetError::InvalidFieldValue {
                target: None,
                field: "flash.optionGuard.register",
                detail: "option guard register address must be non-zero".to_string(),
            });
        }
        if mask == 0 {
            return Err(TargetError::InvalidFieldValue {
                target: None,
                field: "flash.optionGuard.mask",
                detail: "option guard bitmask must be non-zero".to_string(),
            });
        }
        if (expected & !mask) != 0 {
            return Err(TargetError::InvalidFieldValue {
                target: None,
                field: "flash.optionGuard.expected",
                detail: format!(
                    "option guard expected value 0x{expected:08x} has bits outside mask 0x{mask:08x}"
                ),
            });
        }
        if mode_name.trim().is_empty() {
            return Err(TargetError::InvalidFieldValue {
                target: None,
                field: "flash.optionGuard.mode",
                detail: "option guard mode name must not be blank".to_string(),
            });
        }
        if description.trim().is_empty() {
            return Err(TargetError::InvalidFieldValue {
                target: None,
                field: "flash.optionGuard.description",
                detail: "option guard description must not be blank".to_string(),
            });
        }
        Ok(Self {
            register,
            mask,
            expected,
            mode_name,
            description,
        })
    }

    /// Returns the memory-mapped option register address.
    #[must_use]
    pub const fn register(&self) -> u32 {
        self.register
    }

    /// Returns the bitmask isolating the bank-mode field.
    #[must_use]
    pub const fn mask(&self) -> u32 {
        self.mask
    }

    /// Returns the expected masked register value for this Flash geometry.
    #[must_use]
    pub const fn expected(&self) -> u32 {
        self.expected
    }

    /// Returns the canonical mode name (`"dual-bank"` or `"single-bank"`).
    #[must_use]
    pub fn mode_name(&self) -> &str {
        &self.mode_name
    }

    /// Returns the human-readable description of the option-byte invariant.
    #[must_use]
    pub fn description(&self) -> &str {
        &self.description
    }

    /// Returns `true` when `raw_register_value` satisfies `(raw_register_value & mask) == expected`.
    #[must_use]
    pub const fn matches(&self, raw_register_value: u32) -> bool {
        (raw_register_value & self.mask) == self.expected
    }
}

/// Hardware erase granularity kind used for display and legacy JSON reporting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EraseUnitKind {
    /// Fixed-size Flash page (for example 1 KiB on STM32F103, 2 KiB on STM32G0/G4/GD32F303).
    Page,
    /// Fixed- or variable-size Flash sector (for example 16–128 KiB on STM32F4, 128 KiB on STM32H7).
    Sector,
}

/// Single contiguous Flash erase sector/unit within a bank or single-bank Flash array.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "RawFlashSector")]
pub struct FlashSector {
    index: u16,
    offset: u64,
    size: u64,
}

#[derive(Deserialize)]
struct RawFlashSector {
    index: u16,
    offset: u64,
    size: u64,
}

impl TryFrom<RawFlashSector> for FlashSector {
    type Error = TargetError;

    fn try_from(raw: RawFlashSector) -> Result<Self, Self::Error> {
        Self::try_new(raw.index, raw.offset, raw.size)
    }
}

impl FlashSector {
    /// Constructs a validated Flash sector/unit descriptor (`size > 0`, non-overflowing `offset + size`).
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::InvalidFlashGeometry`] if `size == 0` or `offset + size` overflows `u64`.
    pub fn try_new(index: u16, offset: u64, size: u64) -> Result<Self, TargetError> {
        if size == 0 {
            return Err(TargetError::InvalidFlashGeometry {
                reason: format!("sector {index} at offset 0x{offset:x} has zero size"),
            });
        }
        if offset.checked_add(size).is_none() {
            return Err(TargetError::InvalidFlashGeometry {
                reason: format!("sector {index} at offset 0x{offset:x} overflows u64"),
            });
        }
        Ok(Self {
            index,
            offset,
            size,
        })
    }

    /// Returns the 0-based hardware index of this sector within its bank or Flash array.
    #[must_use]
    pub const fn index(&self) -> u16 {
        self.index
    }

    /// Returns the byte offset of this sector from the start of its owning bank (or `flash_base`).
    #[must_use]
    pub const fn offset(&self) -> u64 {
        self.offset
    }

    /// Returns the byte size of this sector (guaranteed `> 0`).
    #[must_use]
    pub const fn size(&self) -> u64 {
        self.size
    }
}

/// One physical Flash bank containing contiguous erase units (pages or sectors).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawFlashBank")]
pub struct FlashBank {
    bank: u8,
    offset: u64,
    sectors: Vec<FlashSector>,
}

#[derive(Deserialize)]
struct RawFlashBank {
    bank: u8,
    offset: u64,
    sectors: Vec<FlashSector>,
}

impl TryFrom<RawFlashBank> for FlashBank {
    type Error = TargetError;

    fn try_from(raw: RawFlashBank) -> Result<Self, Self::Error> {
        Self::try_new(raw.bank, raw.offset, raw.sectors)
    }
}

impl FlashBank {
    /// Constructs a validated Flash bank from contiguous bank-relative [`FlashSector`] entries.
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::InvalidFlashGeometry`] if `sectors` is empty, indices or offsets
    /// are non-contiguous, or `offset + bank_bytes` overflows `u64`.
    pub fn try_new(bank: u8, offset: u64, sectors: Vec<FlashSector>) -> Result<Self, TargetError> {
        if sectors.is_empty() {
            return Err(TargetError::InvalidFlashGeometry {
                reason: format!("flash bank {bank} must contain at least one erase unit"),
            });
        }
        let mut running_offset = 0u64;
        for (expected_idx, sector) in sectors.iter().enumerate() {
            let expected_u16 =
                u16::try_from(expected_idx).map_err(|_| TargetError::InvalidFlashGeometry {
                    reason: format!("flash bank {bank} exceeds u16 sector count"),
                })?;
            if sector.index() != expected_u16 {
                return Err(TargetError::InvalidFlashGeometry {
                    reason: format!(
                        "flash bank {bank} expected sector index {expected_u16}, got {}",
                        sector.index()
                    ),
                });
            }
            if sector.offset() != running_offset {
                return Err(TargetError::InvalidFlashGeometry {
                    reason: format!(
                        "flash bank {bank} sector {} offset 0x{:x} is non-contiguous (expected 0x{running_offset:x})",
                        sector.index(),
                        sector.offset()
                    ),
                });
            }
            running_offset = running_offset.checked_add(sector.size()).ok_or_else(|| {
                TargetError::InvalidFlashGeometry {
                    reason: format!("flash bank {bank} size overflows u64"),
                }
            })?;
        }
        if offset.checked_add(running_offset).is_none() {
            return Err(TargetError::InvalidFlashGeometry {
                reason: format!("flash bank {bank} offset + size overflows u64"),
            });
        }
        Ok(Self {
            bank,
            offset,
            sectors,
        })
    }

    /// Constructs a uniform-page Flash bank (such as STM32G0B1 / STM32G474 Bank 1 or Bank 2).
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::InvalidFlashGeometry`] if `page_size == 0`, `page_count == 0`,
    /// `page_count > u16::MAX`, or byte offsets overflow `u64`.
    pub fn try_uniform_pages(
        bank: u8,
        offset: u64,
        page_size: u64,
        page_count: u32,
    ) -> Result<Self, TargetError> {
        if page_size == 0 || page_count == 0 {
            return Err(TargetError::InvalidFlashGeometry {
                reason: format!("flash bank {bank} must have positive page_size and page_count"),
            });
        }
        let count_u16 =
            u16::try_from(page_count).map_err(|_| TargetError::InvalidFlashGeometry {
                reason: format!("flash bank {bank} page_count {page_count} exceeds u16::MAX"),
            })?;
        let cap = usize::try_from(page_count).map_err(|_| TargetError::InvalidFlashGeometry {
            reason: format!("flash bank {bank} page_count {page_count} exceeds usize"),
        })?;
        let mut sectors = Vec::with_capacity(cap);
        let mut rel_offset = 0u64;
        for index in 0..count_u16 {
            sectors.push(FlashSector::try_new(index, rel_offset, page_size)?);
            rel_offset = rel_offset.checked_add(page_size).ok_or_else(|| {
                TargetError::InvalidFlashGeometry {
                    reason: format!("flash bank {bank} page offsets overflow u64"),
                }
            })?;
        }
        Self::try_new(bank, offset, sectors)
    }

    /// Constructs a Flash bank from an ordered list of sector sizes in bytes.
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::InvalidFlashGeometry`] if `sector_sizes` is empty, contains `0`,
    /// or overflows `u64`.
    pub fn try_from_sector_sizes(
        bank: u8,
        offset: u64,
        sector_sizes: &[u64],
    ) -> Result<Self, TargetError> {
        if sector_sizes.is_empty() {
            return Err(TargetError::InvalidFlashGeometry {
                reason: format!("flash bank {bank} sector list must not be empty"),
            });
        }
        let mut sectors = Vec::with_capacity(sector_sizes.len());
        let mut rel_offset = 0u64;
        for (idx, &size) in sector_sizes.iter().enumerate() {
            let index = u16::try_from(idx).map_err(|_| TargetError::InvalidFlashGeometry {
                reason: format!("flash bank {bank} sector count exceeds u16::MAX"),
            })?;
            sectors.push(FlashSector::try_new(index, rel_offset, size)?);
            rel_offset =
                rel_offset
                    .checked_add(size)
                    .ok_or_else(|| TargetError::InvalidFlashGeometry {
                        reason: format!("flash bank {bank} sector offsets overflow u64"),
                    })?;
        }
        Self::try_new(bank, offset, sectors)
    }

    /// Returns the hardware bank identifier (for example `1` or `2`).
    #[must_use]
    pub const fn bank(&self) -> u8 {
        self.bank
    }

    /// Returns the byte offset of this bank from `flash_base`.
    #[must_use]
    pub const fn offset(&self) -> u64 {
        self.offset
    }

    /// Returns the contiguous erase units within this bank.
    #[must_use]
    pub fn sectors(&self) -> &[FlashSector] {
        &self.sectors
    }

    /// Returns the total byte capacity of this bank.
    #[must_use]
    pub fn size_bytes(&self) -> u64 {
        self.sectors
            .last()
            .map_or(0, |last| last.offset() + last.size())
    }
}

/// Hardware Flash erase organization across STM32, GD32, and SPI-Flash targets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum FlashGeometry {
    /// Single-bank Flash composed of `page_count` identical pages of `page_size` bytes.
    UniformPages {
        /// Erase page size in bytes.
        page_size: u64,
        /// Total number of erase pages.
        page_count: u32,
    },
    /// Single-bank Flash composed of contiguous fixed- or variable-sized sectors.
    VariableSectors(Vec<FlashSector>),
    /// Multi-bank Flash where each bank owns its own contiguous pages or sectors.
    Banks(Vec<FlashBank>),
}

/// Validated alternate Flash bank organization selectable via [`crate::TargetSpec::with_flash_bank_mode`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FlashAlternateSpec {
    pub(crate) mode: FlashBankMode,
    pub(crate) geometry: FlashGeometry,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) erase_unit_label: Option<String>,
    pub(crate) option_guard: FlashOptionGuard,
}

/// Identifies a specific hardware erase unit (page or sector) in an [`ErasePlan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EraseUnitRef {
    global_index: u32,
    bank: Option<u8>,
    unit_index: u32,
    offset: u64,
    size: u64,
}

impl EraseUnitRef {
    /// Returns the 0-based global unit index across the entire Flash array.
    #[must_use]
    pub const fn global_index(&self) -> u32 {
        self.global_index
    }

    /// Returns `Some(bank_id)` on multi-bank geometries, or `None` on single-bank geometries.
    #[must_use]
    pub const fn bank(&self) -> Option<u8> {
        self.bank
    }

    /// Returns the 0-based index of this page/sector within its bank (or within single-bank Flash).
    #[must_use]
    pub const fn unit_index(&self) -> u32 {
        self.unit_index
    }

    /// Returns the byte offset of this erase unit from `flash_base`.
    #[must_use]
    pub const fn offset(&self) -> u64 {
        self.offset
    }

    /// Returns the byte size of this erase unit.
    #[must_use]
    pub const fn size(&self) -> u64 {
        self.size
    }
}

/// Computed layout splitting on-chip Flash into usable application space and a protected tail reserve.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReserveLayout {
    usable_bytes: u64,
    reserved_bytes: u64,
    reserved_start_address: u64,
    unit_count: u32,
    banks_touched: Vec<u8>,
}

impl ReserveLayout {
    /// Returns the maximum firmware image size in bytes before reaching the reserved tail.
    #[must_use]
    pub const fn usable_bytes(&self) -> u64 {
        self.usable_bytes
    }

    /// Returns the actual number of bytes reserved at the end of Flash (aligned to whole erase units).
    #[must_use]
    pub const fn reserved_bytes(&self) -> u64 {
        self.reserved_bytes
    }

    /// Returns the absolute start address of the reserved tail (`flash_base + flash_size` when `0` bytes are reserved).
    #[must_use]
    pub const fn reserved_start_address(&self) -> u64 {
        self.reserved_start_address
    }

    /// Returns the number of whole tail erase units dedicated to the reserve.
    #[must_use]
    pub const fn unit_count(&self) -> u32 {
        self.unit_count
    }

    /// Returns the sorted list of bank IDs touched by the reserved tail (empty on single-bank geometries or zero reserve).
    #[must_use]
    pub fn banks_touched(&self) -> &[u8] {
        &self.banks_touched
    }
}

/// Minimal erase unit sequence required to cover `[0, image_bytes)` from `flash_base`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErasePlan {
    unit_kind: EraseUnitKind,
    image_bytes: u64,
    covered_bytes: u64,
    unit_count: u32,
    first_unit: Option<EraseUnitRef>,
    last_unit: Option<EraseUnitRef>,
    banks_touched: Vec<u8>,
    label: String,
}

impl ErasePlan {
    /// Returns whether the plan erases pages or sectors.
    #[must_use]
    pub const fn unit_kind(&self) -> EraseUnitKind {
        self.unit_kind
    }

    /// Returns the input firmware image byte length covered by this plan.
    #[must_use]
    pub const fn image_bytes(&self) -> u64 {
        self.image_bytes
    }

    /// Returns the total Flash byte span erased by `[first_unit..=last_unit]`.
    #[must_use]
    pub const fn covered_bytes(&self) -> u64 {
        self.covered_bytes
    }

    /// Returns the number of erase units touched by this plan.
    #[must_use]
    pub const fn unit_count(&self) -> u32 {
        self.unit_count
    }

    /// Returns the first erase unit touched (`None` only when `image_bytes == 0`).
    #[must_use]
    pub const fn first_unit(&self) -> Option<EraseUnitRef> {
        self.first_unit
    }

    /// Returns the last erase unit touched (`None` only when `image_bytes == 0`).
    #[must_use]
    pub const fn last_unit(&self) -> Option<EraseUnitRef> {
        self.last_unit
    }

    /// Returns the ordered list of bank IDs touched by this erase plan.
    #[must_use]
    pub fn banks_touched(&self) -> &[u8] {
        &self.banks_touched
    }

    /// Returns the human-readable Chinese erase summary matching `nodu-embedded` conventions.
    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Exports the legacy JSON object (`unit`, `count`, `bytes`, `label`) byte-compatible with
    /// `nodu-embedded/src/catalog.rs`.
    #[must_use]
    pub fn to_legacy_json(&self) -> Value {
        let unit = match self.unit_kind {
            EraseUnitKind::Page => "page",
            EraseUnitKind::Sector => "sector",
        };
        let mut obj = json!({
            "unit": unit,
            "count": u64::from(self.unit_count),
            "bytes": self.covered_bytes,
            "label": self.label,
        });
        if !self.banks_touched.is_empty() {
            obj["banks"] = json!(self.banks_touched);
        }
        obj
    }

    /// Exports the legacy JSON object augmented with `reserved`, `reservedStart`, and
    /// `reservedLabel` when `reserve.reserved_bytes() > 0`, matching `nodu-embedded/src/reserve.rs`.
    #[must_use]
    pub fn to_legacy_json_with_reserve(&self, reserve: &ReserveLayout) -> Value {
        let mut plan = self.to_legacy_json();
        let reserved = reserve.reserved_bytes();
        if reserved > 0 {
            let start = reserve.reserved_start_address();
            plan["reserved"] = json!(reserved);
            plan["reservedStart"] = json!(format!("0x{start:08x}"));
            plan["reservedLabel"] = json!(format!(
                "末尾 {} KB 保留区（0x{start:08X} 起）不擦除",
                reserved / 1024
            ));
        }
        plan
    }
}

impl FlashGeometry {
    /// Constructs a validated `VariableSectors` geometry from an ordered list of sector byte sizes.
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::InvalidFlashGeometry`] if `sector_sizes` is empty, contains `0`,
    /// or overflows `u64`.
    pub fn try_from_sector_sizes(sector_sizes: &[u64]) -> Result<Self, TargetError> {
        if sector_sizes.is_empty() {
            return Err(TargetError::InvalidFlashGeometry {
                reason: "variable sectors list must not be empty".to_string(),
            });
        }
        let mut sectors = Vec::with_capacity(sector_sizes.len());
        let mut offset = 0u64;
        for (idx, &size) in sector_sizes.iter().enumerate() {
            let index = u16::try_from(idx).map_err(|_| TargetError::InvalidFlashGeometry {
                reason: "sector count exceeds u16::MAX".to_string(),
            })?;
            sectors.push(FlashSector::try_new(index, offset, size)?);
            offset = offset
                .checked_add(size)
                .ok_or_else(|| TargetError::InvalidFlashGeometry {
                    reason: "sector offsets overflow u64".to_string(),
                })?;
        }
        let geom = Self::VariableSectors(sectors);
        geom.validate(None)?;
        Ok(geom)
    }

    /// Validates internal contiguity, positive unit sizes, and optional total byte equality.
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::InvalidFlashGeometry`] on any structural defect or size mismatch.
    pub fn validate(&self, expected_total_bytes: Option<u64>) -> Result<u64, TargetError> {
        let total = match self {
            Self::UniformPages {
                page_size,
                page_count,
            } => {
                if *page_size == 0 || *page_count == 0 {
                    return Err(TargetError::InvalidFlashGeometry {
                        reason: "uniform pages must have positive page_size and page_count"
                            .to_string(),
                    });
                }
                page_size
                    .checked_mul(u64::from(*page_count))
                    .ok_or_else(|| TargetError::InvalidFlashGeometry {
                        reason: "page_size * page_count overflows u64".to_string(),
                    })?
            }
            Self::VariableSectors(sectors) => {
                if sectors.is_empty() {
                    return Err(TargetError::InvalidFlashGeometry {
                        reason: "variable sectors must not be empty".to_string(),
                    });
                }
                let mut running_offset = 0u64;
                for (expected_idx, sector) in sectors.iter().enumerate() {
                    let expected_u16 = u16::try_from(expected_idx).map_err(|_| {
                        TargetError::InvalidFlashGeometry {
                            reason: "sector count exceeds u16::MAX".to_string(),
                        }
                    })?;
                    if sector.index() != expected_u16 {
                        return Err(TargetError::InvalidFlashGeometry {
                            reason: format!(
                                "expected contiguous sector index {expected_u16}, got {}",
                                sector.index()
                            ),
                        });
                    }
                    if sector.size() == 0 {
                        return Err(TargetError::InvalidFlashGeometry {
                            reason: format!("sector {expected_u16} has zero size"),
                        });
                    }
                    if sector.offset() != running_offset {
                        return Err(TargetError::InvalidFlashGeometry {
                            reason: format!(
                                "sector {expected_u16} offset 0x{:x} is non-contiguous (expected 0x{running_offset:x})",
                                sector.offset()
                            ),
                        });
                    }
                    running_offset =
                        running_offset.checked_add(sector.size()).ok_or_else(|| {
                            TargetError::InvalidFlashGeometry {
                                reason: "sum of sector sizes overflows u64".to_string(),
                            }
                        })?;
                }
                running_offset
            }
            Self::Banks(banks) => {
                if banks.is_empty() {
                    return Err(TargetError::InvalidFlashGeometry {
                        reason: "banks list must not be empty".to_string(),
                    });
                }
                let mut running_bank_offset = 0u64;
                let mut prev_bank_id: Option<u8> = None;
                for bank in banks {
                    if let Some(prev) = prev_bank_id
                        && bank.bank() <= prev
                    {
                        return Err(TargetError::InvalidFlashGeometry {
                            reason: format!(
                                "bank numbers must be strictly increasing (saw {} after {prev})",
                                bank.bank()
                            ),
                        });
                    }
                    prev_bank_id = Some(bank.bank());
                    if bank.offset() != running_bank_offset {
                        return Err(TargetError::InvalidFlashGeometry {
                            reason: format!(
                                "bank {} offset 0x{:x} is non-contiguous (expected 0x{running_bank_offset:x})",
                                bank.bank(),
                                bank.offset()
                            ),
                        });
                    }
                    // Re-verify bank's internal sectors in case deserialized/constructed before check.
                    let checked =
                        FlashBank::try_new(bank.bank(), bank.offset(), bank.sectors().to_vec())?;
                    running_bank_offset = running_bank_offset
                        .checked_add(checked.size_bytes())
                        .ok_or_else(|| TargetError::InvalidFlashGeometry {
                            reason: "sum of bank sizes overflows u64".to_string(),
                        })?;
                }
                running_bank_offset
            }
        };

        if let Some(expected) = expected_total_bytes
            && total != expected
        {
            return Err(TargetError::InvalidFlashGeometry {
                reason: format!(
                    "geometry total {total} bytes does not match declared flash_size {expected} bytes"
                ),
            });
        }
        Ok(total)
    }

    /// Returns the [`FlashBankMode`] (`DualBank` when two or more banks exist, else `SingleBank`).
    #[must_use]
    pub fn bank_mode(&self) -> FlashBankMode {
        match self {
            Self::Banks(banks) if banks.len() >= 2 => FlashBankMode::DualBank,
            Self::UniformPages { .. } | Self::VariableSectors(_) | Self::Banks(_) => {
                FlashBankMode::SingleBank
            }
        }
    }

    /// Returns the hardware erase unit kind (`Page` vs `Sector`) of this geometry.
    #[must_use]
    pub fn unit_kind(&self) -> EraseUnitKind {
        match self {
            Self::UniformPages { .. } => EraseUnitKind::Page,
            Self::VariableSectors(_) => EraseUnitKind::Sector,
            Self::Banks(banks) => {
                // Dual-bank devices with uniform <= 8 KiB units (e.g. STM32G0B1 / STM32G474 2 KiB pages)
                // erase pages; large or variable units (e.g. STM32H743 128 KiB sectors) erase sectors.
                let first_size = banks
                    .first()
                    .and_then(|b| b.sectors().first())
                    .map_or(0, FlashSector::size);
                let all_uniform_small = first_size > 0
                    && first_size <= 8192
                    && banks
                        .iter()
                        .flat_map(FlashBank::sectors)
                        .all(|s| s.size() == first_size);
                if all_uniform_small {
                    EraseUnitKind::Page
                } else {
                    EraseUnitKind::Sector
                }
            }
        }
    }

    /// Returns the total number of individual erase units across the geometry.
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::InvalidFlashGeometry`] if the geometry is invalid or exceeds `u32::MAX` units.
    pub fn total_unit_count(&self) -> Result<u32, TargetError> {
        self.validate(None)?;
        match self {
            Self::UniformPages { page_count, .. } => Ok(*page_count),
            Self::VariableSectors(sectors) => {
                u32::try_from(sectors.len()).map_err(|_| TargetError::InvalidFlashGeometry {
                    reason: "sector count exceeds u32::MAX".to_string(),
                })
            }
            Self::Banks(banks) => {
                let count: usize = banks.iter().map(|b| b.sectors().len()).sum();
                u32::try_from(count).map_err(|_| TargetError::InvalidFlashGeometry {
                    reason: "total bank sector count exceeds u32::MAX".to_string(),
                })
            }
        }
    }

    /// Computes a [`ReserveLayout`] covering whole tail erase units totaling exactly `requested_tail_kib * 1024`,
    /// always leaving at least the first erase unit available for application code.
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::InvalidFlashGeometry`] if the geometry is malformed, or
    /// [`TargetError::ReserveOutOfBounds`] if `requested_tail_kib` is not aligned to whole tail
    /// erase units or cannot be satisfied without consuming the first erase unit.
    pub fn reserve_layout_at(
        &self,
        target_name: &str,
        flash_base: u64,
        requested_tail_kib: u64,
    ) -> Result<ReserveLayout, TargetError> {
        let total_bytes = self.validate(None)?;
        let flash_end = flash_base.checked_add(total_bytes).ok_or_else(|| {
            TargetError::InvalidFlashGeometry {
                reason: "flash_base + total_bytes overflows u64".to_string(),
            }
        })?;

        if requested_tail_kib == 0 {
            return Ok(ReserveLayout {
                usable_bytes: total_bytes,
                reserved_bytes: 0,
                reserved_start_address: flash_end,
                unit_count: 0,
                banks_touched: Vec::new(),
            });
        }

        let requested_bytes = requested_tail_kib.checked_mul(1024).ok_or_else(|| {
            TargetError::ReserveOutOfBounds {
                target: target_name.to_string(),
                requested_kib: requested_tail_kib,
                flash_bytes: total_bytes,
                reason: "requested_tail_kib * 1024 overflows u64".to_string(),
            }
        })?;

        // Fast O(1) path for UniformPages (important for 4096-page SPI Flash on K210).
        if let Self::UniformPages {
            page_size,
            page_count,
        } = self
        {
            if *page_count <= 1 {
                return Err(TargetError::ReserveOutOfBounds {
                    target: target_name.to_string(),
                    requested_kib: requested_tail_kib,
                    flash_bytes: total_bytes,
                    reason: "single-unit flash cannot partition a tail reserve while keeping unit 0 for firmware".to_string(),
                });
            }
            if !requested_bytes.is_multiple_of(*page_size) {
                return Err(TargetError::ReserveOutOfBounds {
                    target: target_name.to_string(),
                    requested_kib: requested_tail_kib,
                    flash_bytes: total_bytes,
                    reason: format!(
                        "requested tail reserve of {requested_tail_kib} KiB ({requested_bytes} bytes) is not aligned to {page_size}-byte page boundary"
                    ),
                });
            }
            let max_reservable_units = u64::from(*page_count - 1);
            let needed_units = requested_bytes / *page_size;
            if needed_units > max_reservable_units {
                return Err(TargetError::ReserveOutOfBounds {
                    target: target_name.to_string(),
                    requested_kib: requested_tail_kib,
                    flash_bytes: total_bytes,
                    reason: format!(
                        "requires {needed_units} pages ({} bytes), but at most {max_reservable_units} tail pages can be reserved",
                        needed_units.saturating_mul(*page_size)
                    ),
                });
            }
            let unit_count =
                u32::try_from(needed_units).map_err(|_| TargetError::ReserveOutOfBounds {
                    target: target_name.to_string(),
                    requested_kib: requested_tail_kib,
                    flash_bytes: total_bytes,
                    reason: "reserved page count exceeds u32::MAX".to_string(),
                })?;
            let reserved_bytes = needed_units * (*page_size);
            let usable_bytes = total_bytes - reserved_bytes;
            return Ok(ReserveLayout {
                usable_bytes,
                reserved_bytes,
                reserved_start_address: flash_base + usable_bytes,
                unit_count,
                banks_touched: Vec::new(),
            });
        }

        let units = self.collect_units()?;
        if units.len() <= 1 {
            return Err(TargetError::ReserveOutOfBounds {
                target: target_name.to_string(),
                requested_kib: requested_tail_kib,
                flash_bytes: total_bytes,
                reason: "single-sector flash cannot partition a tail reserve while keeping sector 0 for firmware".to_string(),
            });
        }

        let mut reserved_bytes = 0u64;
        let mut unit_count = 0u32;
        let mut banks_touched = Vec::new();
        for unit in units.iter().skip(1).rev() {
            reserved_bytes += unit.size;
            unit_count += 1;
            if let Some(bank) = unit.bank
                && !banks_touched.contains(&bank)
            {
                banks_touched.push(bank);
            }
            if reserved_bytes >= requested_bytes {
                break;
            }
        }
        banks_touched.sort_unstable();

        if reserved_bytes < requested_bytes {
            return Err(TargetError::ReserveOutOfBounds {
                target: target_name.to_string(),
                requested_kib: requested_tail_kib,
                flash_bytes: total_bytes,
                reason: format!(
                    "maximum reservable tail while keeping unit 0 free is {} KiB ({reserved_bytes} bytes)",
                    reserved_bytes / 1024
                ),
            });
        }

        if reserved_bytes != requested_bytes {
            return Err(TargetError::ReserveOutOfBounds {
                target: target_name.to_string(),
                requested_kib: requested_tail_kib,
                flash_bytes: total_bytes,
                reason: format!(
                    "requested tail reserve of {requested_tail_kib} KiB ({requested_bytes} bytes) is not aligned to whole tail erase unit boundary (next boundary is {} KiB / {reserved_bytes} bytes)",
                    reserved_bytes / 1024
                ),
            });
        }

        let usable_bytes = total_bytes - reserved_bytes;
        Ok(ReserveLayout {
            usable_bytes,
            reserved_bytes,
            reserved_start_address: flash_base + usable_bytes,
            unit_count,
            banks_touched,
        })
    }

    /// Returns all exact erase-unit-aligned tail reservation sizes in KiB that leave unit 0 free,
    /// matching `nodu-embedded/src/reserve.rs::options_kib`.
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::InvalidFlashGeometry`] if the geometry is malformed.
    pub fn reserve_options_kib(&self) -> Result<Vec<u64>, TargetError> {
        let _total_bytes = self.validate(None)?;
        if let Self::UniformPages {
            page_size,
            page_count,
        } = self
        {
            if *page_count <= 1 {
                return Ok(Vec::new());
            }
            let g = gcd_u64(*page_size, 1024);
            let step_pages = 1024 / g;
            let step_kib = (*page_size / g).max(1);
            let max_reservable_units = u64::from(*page_count - 1);
            let max_steps = max_reservable_units / step_pages;
            return Ok((1..=max_steps).map(|n| n * step_kib).collect());
        }

        let units = self.collect_units()?;
        let mut total = 0u64;
        let mut out = Vec::with_capacity(units.len().saturating_sub(1));
        for unit in units.iter().skip(1).rev() {
            total += unit.size;
            if total.is_multiple_of(1024) {
                out.push(total / 1024);
            }
        }
        Ok(out)
    }

    /// Plans the minimal prefix of erase units covering `[0, image_bytes)` within `usable_limit`.
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::InvalidFlashGeometry`] if the geometry is malformed,
    /// [`TargetError::ReserveOutOfBounds`] if `usable_limit` exceeds total Flash size, or
    /// [`TargetError::ImageTooLarge`] if `image_bytes` or the required erase span exceeds `usable_limit`.
    pub fn erase_plan_for(
        &self,
        target_name: &str,
        image_bytes: u64,
        usable_limit: Option<u64>,
    ) -> Result<ErasePlan, TargetError> {
        let total_bytes = self.validate(None)?;
        let limit = usable_limit.unwrap_or(total_bytes);
        if limit > total_bytes {
            return Err(TargetError::ReserveOutOfBounds {
                target: target_name.to_string(),
                requested_kib: 0,
                flash_bytes: total_bytes,
                reason: format!("usable_limit {limit} exceeds total flash {total_bytes} bytes"),
            });
        }
        if image_bytes > limit {
            return Err(TargetError::ImageTooLarge {
                target: target_name.to_string(),
                image_bytes,
                limit_bytes: limit,
            });
        }

        let unit_kind = self.unit_kind();
        if image_bytes == 0 {
            let label = match unit_kind {
                EraseUnitKind::Page => "0 页（0 KB）".to_string(),
                EraseUnitKind::Sector => "0 扇区".to_string(),
            };
            return Ok(ErasePlan {
                unit_kind,
                image_bytes: 0,
                covered_bytes: 0,
                unit_count: 0,
                first_unit: None,
                last_unit: None,
                banks_touched: Vec::new(),
                label,
            });
        }

        // Fast O(1) path for UniformPages.
        if let Self::UniformPages {
            page_size,
            page_count,
        } = self
        {
            let needed = image_bytes.div_ceil(*page_size);
            let covered_bytes =
                needed
                    .checked_mul(*page_size)
                    .ok_or_else(|| TargetError::ImageTooLarge {
                        target: target_name.to_string(),
                        image_bytes,
                        limit_bytes: limit,
                    })?;
            if covered_bytes > limit || needed > u64::from(*page_count) {
                return Err(TargetError::ImageTooLarge {
                    target: target_name.to_string(),
                    image_bytes,
                    limit_bytes: limit,
                });
            }
            let unit_count = u32::try_from(needed).map_err(|_| TargetError::ImageTooLarge {
                target: target_name.to_string(),
                image_bytes,
                limit_bytes: limit,
            })?;
            let last_idx = unit_count - 1;
            let first_unit = EraseUnitRef {
                global_index: 0,
                bank: None,
                unit_index: 0,
                offset: 0,
                size: *page_size,
            };
            let last_unit = EraseUnitRef {
                global_index: last_idx,
                bank: None,
                unit_index: last_idx,
                offset: u64::from(last_idx) * (*page_size),
                size: *page_size,
            };
            let label = format!("{unit_count} 页（{} KB）", covered_bytes / 1024);
            return Ok(ErasePlan {
                unit_kind: EraseUnitKind::Page,
                image_bytes,
                covered_bytes,
                unit_count,
                first_unit: Some(first_unit),
                last_unit: Some(last_unit),
                banks_touched: Vec::new(),
                label,
            });
        }

        let units = self.collect_units()?;
        let mut covered_bytes = 0u64;
        let mut unit_count = 0u32;
        let mut first_unit = None;
        let mut last_unit = None;
        let mut banks_touched = Vec::new();

        for &unit in &units {
            if covered_bytes >= image_bytes {
                break;
            }
            if first_unit.is_none() {
                first_unit = Some(unit);
            }
            last_unit = Some(unit);
            covered_bytes += unit.size;
            unit_count += 1;
            if let Some(bank) = unit.bank
                && !banks_touched.contains(&bank)
            {
                banks_touched.push(bank);
            }
        }

        if covered_bytes < image_bytes || covered_bytes > limit {
            return Err(TargetError::ImageTooLarge {
                target: target_name.to_string(),
                image_bytes,
                limit_bytes: limit,
            });
        }

        let label = format_non_uniform_label(unit_kind, unit_count, covered_bytes, &banks_touched);
        Ok(ErasePlan {
            unit_kind,
            image_bytes,
            covered_bytes,
            unit_count,
            first_unit,
            last_unit,
            banks_touched,
            label,
        })
    }

    fn collect_units(&self) -> Result<Vec<EraseUnitRef>, TargetError> {
        match self {
            Self::UniformPages {
                page_size,
                page_count,
            } => {
                let cap = usize::try_from(*page_count).map_err(|_| {
                    TargetError::InvalidFlashGeometry {
                        reason: "page_count exceeds usize".to_string(),
                    }
                })?;
                let mut out = Vec::with_capacity(cap);
                for idx in 0..*page_count {
                    out.push(EraseUnitRef {
                        global_index: idx,
                        bank: None,
                        unit_index: idx,
                        offset: u64::from(idx) * (*page_size),
                        size: *page_size,
                    });
                }
                Ok(out)
            }
            Self::VariableSectors(sectors) => {
                let mut out = Vec::with_capacity(sectors.len());
                for (idx, sector) in sectors.iter().enumerate() {
                    let global_index =
                        u32::try_from(idx).map_err(|_| TargetError::InvalidFlashGeometry {
                            reason: "sector count exceeds u32::MAX".to_string(),
                        })?;
                    out.push(EraseUnitRef {
                        global_index,
                        bank: None,
                        unit_index: u32::from(sector.index()),
                        offset: sector.offset(),
                        size: sector.size(),
                    });
                }
                Ok(out)
            }
            Self::Banks(banks) => {
                let total_len: usize = banks.iter().map(|b| b.sectors().len()).sum();
                let mut out = Vec::with_capacity(total_len);
                let mut global_index = 0u32;
                for bank in banks {
                    for sector in bank.sectors() {
                        out.push(EraseUnitRef {
                            global_index,
                            bank: Some(bank.bank()),
                            unit_index: u32::from(sector.index()),
                            offset: bank.offset() + sector.offset(),
                            size: sector.size(),
                        });
                        global_index = global_index.checked_add(1).ok_or_else(|| {
                            TargetError::InvalidFlashGeometry {
                                reason: "total bank sector count exceeds u32::MAX".to_string(),
                            }
                        })?;
                    }
                }
                Ok(out)
            }
        }
    }
}

fn format_non_uniform_label(
    unit_kind: EraseUnitKind,
    unit_count: u32,
    covered_bytes: u64,
    banks_touched: &[u8],
) -> String {
    if banks_touched.is_empty() {
        // Exact match with `nodu-embedded/src/catalog.rs` for single-bank VariableSectors (e.g. STM32F407ZGTx).
        return if unit_count == 1 {
            "第 0 扇区".to_string()
        } else {
            format!("第 0–{} 扇区", unit_count - 1)
        };
    }

    let bank_prefix = match banks_touched {
        [only] => format!("Bank {only}"),
        [first, .., last] => format!("Bank {first}–{last}"),
        [] => String::new(),
    };
    match unit_kind {
        EraseUnitKind::Page => {
            format!(
                "{bank_prefix}：{unit_count} 页（{} KB）",
                covered_bytes / 1024
            )
        }
        EraseUnitKind::Sector => {
            if unit_count == 1 {
                format!("{bank_prefix}：1 扇区（{} KB）", covered_bytes / 1024)
            } else {
                format!(
                    "{bank_prefix}：{unit_count} 扇区（{} KB）",
                    covered_bytes / 1024
                )
            }
        }
    }
}

const fn gcd_u64(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}
