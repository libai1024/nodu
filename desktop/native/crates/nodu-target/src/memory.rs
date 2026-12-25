// SPDX-License-Identifier: MIT
//! Strongly-typed target memory domains, capability bitmasks, and range containment queries.

use std::fmt;
use std::ops::{BitAnd, BitOr, BitOrAssign};

use serde::de::{SeqAccess, Visitor};
use serde::ser::SerializeSeq;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::TargetError;

/// Classification of an on-chip or board-level addressable memory region.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum MemoryKind {
    /// Non-volatile program Flash (internal MCU Flash or external SPI Flash).
    Flash,
    /// Primary general-purpose SRAM accessible by the CPU and system bus.
    MainRam,
    /// Core-coupled memory (CCM SRAM), typically excluded from general peripheral DMA.
    Ccm,
    /// Data Tightly-Coupled Memory on Cortex-M7 cores.
    Dtcm,
    /// Instruction Tightly-Coupled Memory on Cortex-M7 cores.
    Itcm,
    /// D1-domain AXI SRAM on STM32H7 devices (DMA-capable).
    AxiSram,
    /// Battery-backed retention SRAM.
    BackupRam,
    /// Factory system bootloader / option ROM.
    SystemRom,
}

impl MemoryKind {
    /// Returns `true` when this memory kind represents volatile read/write RAM.
    #[must_use]
    pub const fn is_ram(self) -> bool {
        matches!(
            self,
            Self::MainRam | Self::Ccm | Self::Dtcm | Self::Itcm | Self::AxiSram | Self::BackupRam
        )
    }
}

impl fmt::Display for MemoryKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Flash => "Flash",
            Self::MainRam => "MainRam",
            Self::Ccm => "Ccm",
            Self::Dtcm => "Dtcm",
            Self::Itcm => "Itcm",
            Self::AxiSram => "AxiSram",
            Self::BackupRam => "BackupRam",
            Self::SystemRom => "SystemRom",
        };
        f.write_str(label)
    }
}

/// Compact bitmask describing bus access and DMA capabilities of a [`MemoryRegion`].
///
/// Serializes as an ordered array of capability names (`["read", "write", "execute", "dma"]`)
/// rather than multiple boolean fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct MemoryCapabilities(u8);

/// Alias for [`MemoryCapabilities`] emphasizing bus access permissions.
pub type AccessFlags = MemoryCapabilities;

impl MemoryCapabilities {
    /// Empty capability set.
    pub const NONE: Self = Self(0);
    /// Region supports CPU data reads without bus side effects.
    pub const READ: Self = Self(1 << 0);
    /// Region supports byte/word RAM writes without Flash erase sequences.
    pub const WRITE: Self = Self(1 << 1);
    /// Region supports instruction fetch (`XIP` / `ITCM` / executable SRAM).
    pub const EXECUTE: Self = Self(1 << 2);
    /// Region is reachable by general-purpose bus-matrix DMA controllers.
    pub const DMA: Self = Self(1 << 3);

    /// Default capabilities for program Flash (`READ | EXECUTE`).
    pub const FLASH_DEFAULT: Self = Self(Self::READ.0 | Self::EXECUTE.0);

    /// Default capabilities for standard main/AXI SRAM (`READ | WRITE | EXECUTE | DMA`).
    pub const MAIN_RAM_DEFAULT: Self =
        Self(Self::READ.0 | Self::WRITE.0 | Self::EXECUTE.0 | Self::DMA.0);

    /// Default capabilities for executable tightly-coupled RAM without general DMA (`READ | WRITE | EXECUTE`).
    pub const EXEC_RAM_NO_DMA: Self = Self(Self::READ.0 | Self::WRITE.0 | Self::EXECUTE.0);

    /// Default capabilities for data-only tightly-coupled RAM without DMA (`READ | WRITE`).
    pub const DATA_RAM_NO_DMA: Self = Self(Self::READ.0 | Self::WRITE.0);

    const ALL_MASK: u8 = Self::READ.0 | Self::WRITE.0 | Self::EXECUTE.0 | Self::DMA.0;

    /// Returns an empty capability set.
    #[must_use]
    pub const fn empty() -> Self {
        Self::NONE
    }

    /// Combines two capability sets.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Removes capabilities present in `other` from `self`.
    #[must_use]
    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// Returns `true` if every capability bit in `other` is set in `self`.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Returns `true` if the region is readable.
    #[must_use]
    pub const fn is_readable(self) -> bool {
        self.contains(Self::READ)
    }

    /// Returns `true` if the region is directly writable as RAM.
    #[must_use]
    pub const fn is_writable(self) -> bool {
        self.contains(Self::WRITE)
    }

    /// Returns `true` if instructions may execute from this region.
    #[must_use]
    pub const fn is_executable(self) -> bool {
        self.contains(Self::EXECUTE)
    }

    /// Returns `true` if standard DMA controllers can access this region.
    #[must_use]
    pub const fn is_dma_capable(self) -> bool {
        self.contains(Self::DMA)
    }

    /// Parses a single capability token (`"read"`, `"write"`, `"execute"`, `"dma"`).
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::InvalidFieldValue`] if `token` is not a known capability name.
    pub fn from_token(token: &str) -> Result<Self, TargetError> {
        match token {
            "read" => Ok(Self::READ),
            "write" => Ok(Self::WRITE),
            "execute" => Ok(Self::EXECUTE),
            "dma" => Ok(Self::DMA),
            other => Err(TargetError::InvalidFieldValue {
                target: None,
                field: "capabilities",
                detail: format!("unknown memory capability `{other}`"),
            }),
        }
    }
}

impl BitOr for MemoryCapabilities {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

impl BitOrAssign for MemoryCapabilities {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0 & Self::ALL_MASK;
    }
}

impl BitAnd for MemoryCapabilities {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self::Output {
        Self(self.0 & rhs.0)
    }
}

impl Serialize for MemoryCapabilities {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let flags = [
            (Self::READ, "read"),
            (Self::WRITE, "write"),
            (Self::EXECUTE, "execute"),
            (Self::DMA, "dma"),
        ];
        let count = flags.iter().filter(|(bit, _)| self.contains(*bit)).count();
        let mut seq = serializer.serialize_seq(Some(count))?;
        for (bit, label) in flags {
            if self.contains(bit) {
                seq.serialize_element(label)?;
            }
        }
        seq.end()
    }
}

impl<'de> Deserialize<'de> for MemoryCapabilities {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct CapabilitiesVisitor;

        impl<'de> Visitor<'de> for CapabilitiesVisitor {
            type Value = MemoryCapabilities;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter
                    .write_str("an array of capability names (`read`, `write`, `execute`, `dma`)")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut acc = MemoryCapabilities::NONE;
                while let Some(token) = seq.next_element::<String>()? {
                    let flag =
                        MemoryCapabilities::from_token(&token).map_err(serde::de::Error::custom)?;
                    acc |= flag;
                }
                Ok(acc)
            }
        }

        deserializer.deserialize_seq(CapabilitiesVisitor)
    }
}

/// Validated non-empty half-open address range `[base, base + size)` on a target device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawMemoryRegion")]
pub struct MemoryRegion {
    kind: MemoryKind,
    name: String,
    base: u64,
    size: u64,
    capabilities: MemoryCapabilities,
}

#[derive(Deserialize)]
struct RawMemoryRegion {
    kind: MemoryKind,
    name: String,
    base: u64,
    size: u64,
    capabilities: MemoryCapabilities,
}

impl TryFrom<RawMemoryRegion> for MemoryRegion {
    type Error = TargetError;

    fn try_from(raw: RawMemoryRegion) -> Result<Self, Self::Error> {
        Self::try_new(raw.kind, raw.name, raw.base, raw.size, raw.capabilities)
    }
}

impl MemoryRegion {
    /// Constructs a validated memory region with `size > 0`, non-empty `name`, and non-overflowing end address.
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::InvalidMemoryRegion`] if `name` is empty/whitespace, `size == 0`,
    /// or `base + size` overflows `u64`.
    pub fn try_new(
        kind: MemoryKind,
        name: String,
        base: u64,
        size: u64,
        capabilities: MemoryCapabilities,
    ) -> Result<Self, TargetError> {
        if name.trim().is_empty() {
            return Err(TargetError::InvalidMemoryRegion {
                name,
                base,
                size,
                reason: "region name must not be empty",
            });
        }
        if size == 0 {
            return Err(TargetError::InvalidMemoryRegion {
                name,
                base,
                size,
                reason: "region size must be greater than zero",
            });
        }
        if base.checked_add(size).is_none() {
            return Err(TargetError::InvalidMemoryRegion {
                name,
                base,
                size,
                reason: "base + size overflows u64 address space",
            });
        }
        Ok(Self {
            kind,
            name,
            base,
            size,
            capabilities,
        })
    }

    /// Returns the domain classification of this memory region.
    #[must_use]
    pub const fn kind(&self) -> MemoryKind {
        self.kind
    }

    /// Returns the human-readable name of this region (for example `"SRAM"`, `"DTCM"`, `"AXI_SRAM"`).
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the starting byte address of this region.
    #[must_use]
    pub const fn base(&self) -> u64 {
        self.base
    }

    /// Returns the size of this region in bytes (guaranteed `> 0`).
    #[must_use]
    pub const fn size(&self) -> u64 {
        self.size
    }

    /// Returns the exclusive end address `base + size` (guaranteed not to overflow).
    #[must_use]
    pub const fn end(&self) -> u64 {
        self.base + self.size
    }

    /// Returns the access and DMA capability flags of this region.
    #[must_use]
    pub const fn capabilities(&self) -> MemoryCapabilities {
        self.capabilities
    }

    /// Returns `true` when this region is a volatile RAM domain.
    #[must_use]
    pub const fn is_ram(&self) -> bool {
        self.kind.is_ram()
    }

    /// Returns `true` when general-purpose DMA controllers can access this region.
    #[must_use]
    pub const fn is_dma_capable(&self) -> bool {
        self.capabilities.is_dma_capable()
    }

    /// Returns `true` when general-purpose DMA controllers can access this region.
    #[must_use]
    pub const fn dma_capable(&self) -> bool {
        self.capabilities.is_dma_capable()
    }

    /// Returns `true` when instructions can execute directly from this region.
    #[must_use]
    pub const fn is_executable(&self) -> bool {
        self.capabilities.is_executable()
    }

    /// Returns `true` when CPU writes are directly permitted without Flash programming.
    #[must_use]
    pub const fn is_writable(&self) -> bool {
        self.capabilities.is_writable()
    }

    /// Returns `true` when CPU reads are permitted.
    #[must_use]
    pub const fn is_readable(&self) -> bool {
        self.capabilities.is_readable()
    }

    /// Returns `true` when `[addr, addr + len)` lies completely within this single region.
    ///
    /// When `len == 0`, returns `true` if `addr` is in `[base, end]` (inclusive of `end`
    /// so descending initial stack pointers at `_estack == end` are accepted).
    #[must_use]
    pub const fn contains_range(&self, addr: u64, len: u64) -> bool {
        let Some(range_end) = addr.checked_add(len) else {
            return false;
        };
        if len == 0 {
            addr >= self.base && addr <= self.end()
        } else {
            addr >= self.base && range_end <= self.end()
        }
    }
}

/// Validates that `regions` are pairwise disjoint in `[base, end)` address space.
pub(crate) fn validate_disjoint_regions(regions: &[MemoryRegion]) -> Result<(), TargetError> {
    for (idx, first) in regions.iter().enumerate() {
        for second in &regions[idx + 1..] {
            let disjoint = first.end() <= second.base() || second.end() <= first.base();
            if !disjoint {
                return Err(TargetError::OverlappingMemoryRegions {
                    first: first.name().to_string(),
                    first_base: first.base(),
                    first_end: first.end(),
                    second: second.name().to_string(),
                    second_base: second.base(),
                    second_end: second.end(),
                });
            }
        }
    }
    Ok(())
}

/// Zero-allocation range coverage check across a subset of regions matching `predicate`
/// (adjacent regions join seamlessly).
pub(crate) fn regions_cover<F>(regions: &[MemoryRegion], addr: u64, len: u64, predicate: F) -> bool
where
    F: Fn(&MemoryRegion) -> bool,
{
    let Some(end) = addr.checked_add(len) else {
        return false;
    };
    if len == 0 {
        return regions
            .iter()
            .filter(|r| predicate(r))
            .any(|r| addr >= r.base() && addr <= r.end());
    }
    let mut cursor = addr;
    while cursor < end {
        let next = regions
            .iter()
            .filter(|r| predicate(r) && cursor >= r.base() && cursor < r.end())
            .map(MemoryRegion::end)
            .max();
        match next {
            Some(step_end) => cursor = step_end,
            None => return false,
        }
    }
    true
}
