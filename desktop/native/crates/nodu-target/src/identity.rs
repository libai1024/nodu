// SPDX-License-Identifier: MIT
//! Chip identity registers, read-out protection descriptors, and positive compatibility evidence.

use serde::{Deserialize, Serialize};

use crate::error::TargetError;
use crate::spec::Vendor;

/// Read-Out Protection (`RDP`) option-byte register layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "RawRdpSpec")]
pub struct RdpSpec {
    address: u64,
    mask: u64,
    level0: u64,
}

#[derive(Deserialize)]
struct RawRdpSpec {
    address: u64,
    mask: u64,
    level0: u64,
}

impl TryFrom<RawRdpSpec> for RdpSpec {
    type Error = TargetError;

    fn try_from(raw: RawRdpSpec) -> Result<Self, Self::Error> {
        Self::try_new(raw.address, raw.mask, raw.level0)
    }
}

impl RdpSpec {
    /// Constructs a validated `RDP` register descriptor.
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::InvalidFieldValue`] if `address == 0`, `mask == 0`, or `level0`
    /// contains bits outside `mask`.
    pub fn try_new(address: u64, mask: u64, level0: u64) -> Result<Self, TargetError> {
        if address == 0 {
            return Err(TargetError::InvalidFieldValue {
                target: None,
                field: "registers.rdp.address",
                detail: "rdp register address must be non-zero".to_string(),
            });
        }
        if mask == 0 {
            return Err(TargetError::InvalidFieldValue {
                target: None,
                field: "registers.rdp.mask",
                detail: "rdp bitmask must be non-zero".to_string(),
            });
        }
        if (level0 & !mask) != 0 {
            return Err(TargetError::InvalidFieldValue {
                target: None,
                field: "registers.rdp.level0",
                detail: format!("rdp level0 value 0x{level0:x} has bits outside mask 0x{mask:x}"),
            });
        }
        Ok(Self {
            address,
            mask,
            level0,
        })
    }

    /// Returns the memory-mapped option register address holding the `RDP` field.
    #[must_use]
    pub const fn address(&self) -> u64 {
        self.address
    }

    /// Returns the bitmask isolating the `RDP` field from a 32-bit read.
    #[must_use]
    pub const fn mask(&self) -> u64 {
        self.mask
    }

    /// Returns the masked register value representing Level 0 (unprotected).
    #[must_use]
    pub const fn level0(&self) -> u64 {
        self.level0
    }

    /// Evaluates whether a raw 32-bit register read indicates active read protection.
    #[must_use]
    pub const fn is_read_protected(&self, raw_value: u64) -> bool {
        (raw_value & self.mask) != self.level0
    }
}

/// Positive datasheet/silicon evidence for a compatible or vendor-specific device ID.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "RawCompatibleId")]
pub struct CompatibleId {
    vendor: Vendor,
    id: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    cpn_hint: Option<String>,
    evidence: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCompatibleId {
    vendor: Vendor,
    id: u32,
    #[serde(default, alias = "cpn_hint")]
    cpn_hint: Option<String>,
    evidence: String,
}

impl TryFrom<RawCompatibleId> for CompatibleId {
    type Error = TargetError;

    fn try_from(raw: RawCompatibleId) -> Result<Self, Self::Error> {
        Self::try_new(raw.vendor, raw.id, raw.cpn_hint, raw.evidence)
    }
}

impl CompatibleId {
    /// Constructs a validated compatible-silicon identity entry requiring non-empty `evidence`.
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::InvalidFieldValue`] if `id == 0`, `evidence` is blank, or an optional
    /// `cpn_hint` is blank.
    pub fn try_new(
        vendor: Vendor,
        id: u32,
        cpn_hint: Option<String>,
        evidence: String,
    ) -> Result<Self, TargetError> {
        if id == 0 {
            return Err(TargetError::InvalidFieldValue {
                target: None,
                field: "compatibleIds.id",
                detail: "compatible device id must be non-zero".to_string(),
            });
        }
        if evidence.trim().is_empty() {
            return Err(TargetError::InvalidFieldValue {
                target: None,
                field: "compatibleIds.evidence",
                detail: "compatible device id requires non-empty positive evidence".to_string(),
            });
        }
        if cpn_hint
            .as_deref()
            .is_some_and(|hint| hint.trim().is_empty())
        {
            return Err(TargetError::InvalidFieldValue {
                target: None,
                field: "compatibleIds.cpnHint",
                detail: "cpnHint must not be blank when provided".to_string(),
            });
        }
        Ok(Self {
            vendor,
            id,
            cpn_hint,
            evidence,
        })
    }

    /// Returns the silicon vendor associated with this compatible ID.
    #[must_use]
    pub const fn vendor(&self) -> Vendor {
        self.vendor
    }

    /// Returns the 12-bit/32-bit silicon device identifier (`DBGMCU_IDCODE` / `DBG_ID`).
    #[must_use]
    pub const fn id(&self) -> u32 {
        self.id
    }

    /// Returns the optional commercial part-number hint (for example `"GD32F103C8T6"`).
    #[must_use]
    pub fn cpn_hint(&self) -> Option<&str> {
        self.cpn_hint.as_deref()
    }

    /// Returns the reference manual or silicon verification note justifying compatibility.
    #[must_use]
    pub fn evidence(&self) -> &str {
        &self.evidence
    }
}

/// Silicon identification and protection register specification for pre-erase safety checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentitySpec {
    idcode_address: u64,
    device_id: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    compatible_ids: Vec<CompatibleId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    flash_size_reg: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    uid_reg: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rdp: Option<RdpSpec>,
}

impl IdentitySpec {
    /// Constructs an [`IdentitySpec`] from validated register addresses and compatible ID evidence.
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::InvalidFieldValue`] if `flash_size_reg` or `uid_reg` is `Some(0)`.
    pub fn try_new(
        idcode_address: u64,
        device_id: u32,
        compatible_ids: Vec<CompatibleId>,
        flash_size_reg: Option<u64>,
        uid_reg: Option<u64>,
        rdp: Option<RdpSpec>,
    ) -> Result<Self, TargetError> {
        if flash_size_reg == Some(0) {
            return Err(TargetError::InvalidFieldValue {
                target: None,
                field: "registers.flashSize",
                detail: "flashSize register address must not be zero when specified".to_string(),
            });
        }
        if uid_reg == Some(0) {
            return Err(TargetError::InvalidFieldValue {
                target: None,
                field: "registers.uid",
                detail: "uid register address must not be zero when specified".to_string(),
            });
        }
        Ok(Self {
            idcode_address,
            device_id,
            compatible_ids,
            flash_size_reg,
            uid_reg,
            rdp,
        })
    }

    /// Returns the `DBGMCU_IDCODE` / `DBG_ID` register address (`0` for non-SWD heterogeneous targets).
    #[must_use]
    pub const fn idcode_address(&self) -> u64 {
        self.idcode_address
    }

    /// Returns the primary expected device identifier (`DBGMCU_IDCODE[11:0]`).
    #[must_use]
    pub const fn device_id(&self) -> u32 {
        self.device_id
    }

    /// Returns the list of explicitly evidenced compatible IDs.
    #[must_use]
    pub fn compatible_ids(&self) -> &[CompatibleId] {
        &self.compatible_ids
    }

    /// Returns the optional factory Flash size register address.
    #[must_use]
    pub const fn flash_size_reg(&self) -> Option<u64> {
        self.flash_size_reg
    }

    /// Returns the optional 96-bit unique device ID (`UID`) base register address.
    #[must_use]
    pub const fn uid_reg(&self) -> Option<u64> {
        self.uid_reg
    }

    /// Returns the optional Read-Out Protection (`RDP`) register specification.
    #[must_use]
    pub const fn rdp(&self) -> Option<&RdpSpec> {
        self.rdp.as_ref()
    }
}
