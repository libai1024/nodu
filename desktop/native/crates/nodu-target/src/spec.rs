// SPDX-License-Identifier: MIT
//! Strongly-typed target specifications (`TargetSpec`), CPU/FPU/ABI compile descriptors,
//! OpenOCD debug descriptors, and bidirectional chip JSON conversion.

use std::borrow::Borrow;
use std::fmt;
use std::fs;
use std::path::Path;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::error::TargetError;
use crate::flash::{
    ErasePlan, FlashAlternateSpec, FlashBank, FlashBankMode, FlashGeometry, FlashOptionGuard,
    FlashSector, ReserveLayout,
};
use crate::identity::{CompatibleId, IdentitySpec, RdpSpec};
use crate::memory::{
    MemoryCapabilities, MemoryKind, MemoryRegion, regions_cover, validate_disjoint_regions,
};

/// Maximum byte length of a [`TargetId`].
const MAX_TARGET_ID_LEN: usize = 64;

/// Maximum byte length of an OpenOCD target script relative path.
const MAX_OPENOCD_PATH_LEN: usize = 128;

/// Default ST-LINK SWD adapter speed in kHz when not overridden by a chip or board descriptor.
const DEFAULT_SWD_SPEED_KHZ: u32 = 1000;

/// Validated non-empty target identifier free of path separators, `..`, and control characters.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TargetId(String);

impl TargetId {
    /// Validates and constructs a [`TargetId`].
    ///
    /// Allowed characters are ASCII alphanumerics, `'-'`, and `'_'` (1..=64 bytes).
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::InvalidTargetId`] if `raw` is empty, exceeds 64 bytes, or contains
    /// path separators, `..`, dots, whitespace, or non-ASCII characters.
    pub fn try_new(raw: &str) -> Result<Self, TargetError> {
        if raw.is_empty() {
            return Err(TargetError::InvalidTargetId {
                id: raw.to_string(),
                reason: "target id must not be empty",
            });
        }
        if raw.len() > MAX_TARGET_ID_LEN {
            return Err(TargetError::InvalidTargetId {
                id: raw.to_string(),
                reason: "target id exceeds 64 characters",
            });
        }
        if raw.contains('/') || raw.contains('\\') || raw.contains("..") {
            return Err(TargetError::InvalidTargetId {
                id: raw.to_string(),
                reason: "target id must not contain path separators or `..`",
            });
        }
        if !raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(TargetError::InvalidTargetId {
                id: raw.to_string(),
                reason: "target id may only contain ASCII letters, digits, `-`, and `_`",
            });
        }
        Ok(Self(raw.to_string()))
    }

    /// Borrows the underlying validated string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for TargetId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for TargetId {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TargetId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for TargetId {
    type Err = TargetError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::try_new(s)
    }
}

impl TryFrom<&str> for TargetId {
    type Error = TargetError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::try_new(value)
    }
}

impl TryFrom<String> for TargetId {
    type Error = TargetError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::try_new(&value)
    }
}

impl From<TargetId> for String {
    fn from(value: TargetId) -> Self {
        value.0
    }
}

/// Silicon manufacturer of a [`TargetSpec`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Vendor {
    /// STMicroelectronics (`STM32` families).
    StMicroelectronics,
    /// GigaDevice Semiconductor (`GD32` families).
    GigaDevice,
    /// Canaan Kendryte (`K210` RISC-V SoC).
    Kendryte,
}

impl Vendor {
    fn from_json_str(raw: &str, target: Option<&str>) -> Result<Self, TargetError> {
        match raw {
            "StMicroelectronics" | "STMicroelectronics" => Ok(Self::StMicroelectronics),
            "GigaDevice" => Ok(Self::GigaDevice),
            "Kendryte" => Ok(Self::Kendryte),
            other => Err(TargetError::InvalidFieldValue {
                target: target.map(str::to_string),
                field: "vendor",
                detail: format!("unsupported silicon vendor `{other}`"),
            }),
        }
    }

    const fn as_json_str(self) -> &'static str {
        match self {
            Self::StMicroelectronics => "StMicroelectronics",
            Self::GigaDevice => "GigaDevice",
            Self::Kendryte => "Kendryte",
        }
    }
}

impl fmt::Display for Vendor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_json_str())
    }
}

/// Product family grouping sharing bus architecture, peripheral lineage, and Flash controller model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum TargetFamily {
    /// STMicroelectronics `STM32F1` (Cortex-M3).
    Stm32F1,
    /// STMicroelectronics `STM32F4` (Cortex-M4F).
    Stm32F4,
    /// STMicroelectronics `STM32G0` (Cortex-M0+).
    Stm32G0,
    /// STMicroelectronics `STM32G4` (Cortex-M4F).
    Stm32G4,
    /// STMicroelectronics `STM32H7` (Cortex-M7).
    Stm32H7,
    /// GigaDevice `GD32F1` (Cortex-M3).
    Gd32F1,
    /// GigaDevice `GD32F3` (Cortex-M4F).
    Gd32F3,
    /// Canaan Kendryte `K210` (dual-core RV64GC).
    KendryteK210,
}

impl TargetFamily {
    /// Returns the canonical silicon vendor for this product family.
    #[must_use]
    pub const fn expected_vendor(self) -> Vendor {
        match self {
            Self::Stm32F1 | Self::Stm32F4 | Self::Stm32G0 | Self::Stm32G4 | Self::Stm32H7 => {
                Vendor::StMicroelectronics
            }
            Self::Gd32F1 | Self::Gd32F3 => Vendor::GigaDevice,
            Self::KendryteK210 => Vendor::Kendryte,
        }
    }

    /// Returns the expected CPU architecture for this product family.
    #[must_use]
    pub const fn expected_architecture(self) -> Architecture {
        match self {
            Self::Stm32G0 => Architecture::CortexM(CortexCore::M0Plus),
            Self::Stm32F1 | Self::Gd32F1 => Architecture::CortexM(CortexCore::M3),
            Self::Stm32F4 | Self::Stm32G4 | Self::Gd32F3 => Architecture::CortexM(CortexCore::M4),
            Self::Stm32H7 => Architecture::CortexM(CortexCore::M7),
            Self::KendryteK210 => Architecture::KendryteK210,
        }
    }

    /// Returns the short lowercase family code stored in schema v1 chip JSON files.
    #[must_use]
    pub const fn legacy_code(self) -> &'static str {
        match self {
            Self::Stm32F1 => "f1",
            Self::Stm32F4 => "f4",
            Self::Stm32G0 => "g0",
            Self::Stm32G4 => "g4",
            Self::Stm32H7 => "h7",
            Self::Gd32F1 => "gd32f1",
            Self::Gd32F3 => "gd32f3",
            Self::KendryteK210 => "k210",
        }
    }

    fn from_json_str(raw: &str, target: Option<&str>) -> Result<Self, TargetError> {
        match raw {
            "f1" | "stm32f1" | "Stm32F1" => Ok(Self::Stm32F1),
            "f4" | "stm32f4" | "Stm32F4" => Ok(Self::Stm32F4),
            "g0" | "stm32g0" | "Stm32G0" => Ok(Self::Stm32G0),
            "g4" | "stm32g4" | "Stm32G4" => Ok(Self::Stm32G4),
            "h7" | "stm32h7" | "Stm32H7" => Ok(Self::Stm32H7),
            "gd32f1" | "Gd32F1" => Ok(Self::Gd32F1),
            "gd32f3" | "Gd32F3" => Ok(Self::Gd32F3),
            "k210" | "KendryteK210" => Ok(Self::KendryteK210),
            other => Err(TargetError::InvalidFieldValue {
                target: target.map(str::to_string),
                field: "family",
                detail: format!("unsupported target family `{other}`"),
            }),
        }
    }
}

impl fmt::Display for TargetFamily {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Stm32F1 => "STM32F1",
            Self::Stm32F4 => "STM32F4",
            Self::Stm32G0 => "STM32G0",
            Self::Stm32G4 => "STM32G4",
            Self::Stm32H7 => "STM32H7",
            Self::Gd32F1 => "GD32F1",
            Self::Gd32F3 => "GD32F3",
            Self::KendryteK210 => "KendryteK210",
        };
        f.write_str(name)
    }
}

/// Arm Cortex-M processor core generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum CortexCore {
    /// Armv6-M `Cortex-M0+`.
    M0Plus,
    /// Armv7-M `Cortex-M3`.
    M3,
    /// Armv7E-M `Cortex-M4` / `Cortex-M4F`.
    M4,
    /// Armv7E-M `Cortex-M7` / `Cortex-M7F`.
    M7,
}

impl CortexCore {
    const fn expected_mcpu_flag(self) -> &'static str {
        match self {
            Self::M0Plus => "-mcpu=cortex-m0plus",
            Self::M3 => "-mcpu=cortex-m3",
            Self::M4 => "-mcpu=cortex-m4",
            Self::M7 => "-mcpu=cortex-m7",
        }
    }

    const fn expected_march_flag(self) -> &'static str {
        match self {
            Self::M0Plus => "-march=armv6-m",
            Self::M3 => "-march=armv7-m",
            Self::M4 | Self::M7 => "-march=armv7e-m",
        }
    }
}

impl fmt::Display for CortexCore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::M0Plus => "Cortex-M0+",
            Self::M3 => "Cortex-M3",
            Self::M4 => "Cortex-M4",
            Self::M7 => "Cortex-M7",
        };
        f.write_str(label)
    }
}

/// Instruction-set architecture of a [`TargetSpec`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Architecture {
    /// 32-bit Arm Cortex-M microcontroller core.
    CortexM(CortexCore),
    /// 64-bit dual-core RISC-V (`RV64GC`) Kendryte K210 SoC.
    KendryteK210,
}

impl fmt::Display for Architecture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CortexM(core) => fmt::Display::fmt(core, f),
            Self::KendryteK210 => f.write_str("RISC-V RV64GC (KendryteK210)"),
        }
    }
}

/// Hardware floating-point unit implementation on the target core.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Fpu {
    /// No hardware floating-point unit (requires [`FloatAbi::Soft`]).
    None,
    /// Single-precision VFPv4 (`-mfpu=fpv4-sp-d16`, Cortex-M4F).
    Fpv4SpD16,
    /// Single-precision VFPv5 (`-mfpu=fpv5-sp-d16`, single-precision Cortex-M7).
    Fpv5SpD16,
    /// Double-precision VFPv5 (`-mfpu=fpv5-d16`, double-precision Cortex-M7).
    Fpv5D16,
    /// Standard RISC-V single- and double-precision `F` + `D` extensions (`RV64GC` on K210).
    Riscv64D,
}

impl fmt::Display for Fpu {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::None => "none",
            Self::Fpv4SpD16 => "fpv4-sp-d16",
            Self::Fpv5SpD16 => "fpv5-sp-d16",
            Self::Fpv5D16 => "fpv5-d16",
            Self::Riscv64D => "rv64d",
        };
        f.write_str(s)
    }
}

/// Floating-point register and calling-convention ABI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum FloatAbi {
    /// Software floating-point library calls and integer register passing.
    Soft,
    /// Hardware FPU instructions with integer register argument passing (`-mfloat-abi=softfp`).
    SoftFp,
    /// Hardware FPU instructions and FPU register argument passing (`-mfloat-abi=hard` / `lp64d`).
    Hard,
}

impl fmt::Display for FloatAbi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::Soft => "soft",
            Self::SoftFp => "softfp",
            Self::Hard => "hard",
        };
        f.write_str(s)
    }
}

/// Validated compiler architecture, FPU, ABI, and preprocessor target metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawCompileTarget")]
pub struct CompileTarget {
    architecture: Architecture,
    fpu: Fpu,
    float_abi: FloatAbi,
    cpu_flags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    elf_cpu_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    define: Option<String>,
}

#[derive(Deserialize)]
struct RawCompileTarget {
    architecture: Architecture,
    fpu: Fpu,
    float_abi: FloatAbi,
    cpu_flags: Vec<String>,
    #[serde(default)]
    elf_cpu_name: Option<String>,
    #[serde(default)]
    define: Option<String>,
}

impl TryFrom<RawCompileTarget> for CompileTarget {
    type Error = TargetError;

    fn try_from(raw: RawCompileTarget) -> Result<Self, Self::Error> {
        Self::try_new(
            raw.architecture,
            raw.fpu,
            raw.float_abi,
            raw.cpu_flags,
            raw.elf_cpu_name,
            raw.define,
        )
    }
}

impl CompileTarget {
    /// Constructs and cross-validates a [`CompileTarget`].
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::IncompatibleCompileTarget`] when `(architecture, fpu, float_abi)` form
    /// an invalid structural combination (such as `Fpu::None` paired with [`FloatAbi::Hard`] or
    /// [`FloatAbi::SoftFp`], an FPU unsupported by the core, or `FloatAbi::SoftFp` on `KendryteK210`),
    /// or [`TargetError::InvalidCompileFlags`] when `cpu_flags` contain duplicate, missing, or
    /// conflicting `-mcpu=*`, `-mfpu=*`, `-mfloat-abi=*`, `-march=*`, or `-mabi=*` flags.
    pub fn try_new(
        architecture: Architecture,
        fpu: Fpu,
        float_abi: FloatAbi,
        cpu_flags: Vec<String>,
        elf_cpu_name: Option<String>,
        define: Option<String>,
    ) -> Result<Self, TargetError> {
        let reject_target = |detail: String| TargetError::IncompatibleCompileTarget {
            architecture,
            fpu,
            float_abi,
            detail,
        };
        let reject_flags = |detail: String| TargetError::InvalidCompileFlags {
            architecture,
            fpu,
            float_abi,
            detail,
        };

        if fpu == Fpu::None && float_abi != FloatAbi::Soft {
            return Err(reject_target(
                "targets without a hardware FPU must use FloatAbi::Soft".to_string(),
            ));
        }

        match architecture {
            Architecture::CortexM(core) => match (core, fpu) {
                (CortexCore::M0Plus | CortexCore::M3, Fpu::None)
                | (CortexCore::M4, Fpu::None | Fpu::Fpv4SpD16)
                | (CortexCore::M7, Fpu::None | Fpu::Fpv5SpD16 | Fpu::Fpv5D16) => {}
                (_, Fpu::Riscv64D) => {
                    return Err(reject_target(
                        "Riscv64D FPU is invalid on Cortex-M".to_string(),
                    ));
                }
                _ => {
                    return Err(reject_target(format!(
                        "fpu `{fpu}` is not valid on `{core}`"
                    )));
                }
            },
            Architecture::KendryteK210 => {
                if !matches!(fpu, Fpu::None | Fpu::Riscv64D) {
                    return Err(reject_target(format!(
                        "Arm Cortex-M FPU `{fpu}` is invalid on KendryteK210"
                    )));
                }
                if float_abi == FloatAbi::SoftFp {
                    return Err(reject_target(
                        "FloatAbi::SoftFp is invalid on KendryteK210 RV64 targets".to_string(),
                    ));
                }
            }
        }

        if cpu_flags.is_empty() {
            return Err(reject_flags("cpu_flags must not be empty".to_string()));
        }

        let mut mcpu_flags = Vec::new();
        let mut mfpu_flags = Vec::new();
        let mut mfloat_abi_flags = Vec::new();
        let mut march_flags = Vec::new();
        let mut mabi_flags = Vec::new();

        for flag in &cpu_flags {
            if flag.is_empty() || flag.chars().any(|c| c.is_whitespace() || c.is_control()) {
                return Err(reject_flags(format!(
                    "cpu flag `{flag}` must not be empty or contain whitespace/control characters"
                )));
            }
            if matches!(
                flag.as_str(),
                "-mcpu" | "-mfpu" | "-mfloat-abi" | "-march" | "-mabi"
            ) {
                return Err(reject_flags(format!(
                    "compiler flag `{flag}` must use `key=value` syntax"
                )));
            }
            if flag.starts_with("-mcpu=") {
                mcpu_flags.push(flag.as_str());
            } else if flag.starts_with("-mfpu=") {
                mfpu_flags.push(flag.as_str());
            } else if flag.starts_with("-mfloat-abi=") {
                mfloat_abi_flags.push(flag.as_str());
            } else if flag.starts_with("-march=") {
                march_flags.push(flag.as_str());
            } else if flag.starts_with("-mabi=") {
                mabi_flags.push(flag.as_str());
            }
        }

        for (prefix, collected) in [
            ("-mcpu=*", mcpu_flags.as_slice()),
            ("-mfpu=*", mfpu_flags.as_slice()),
            ("-mfloat-abi=*", mfloat_abi_flags.as_slice()),
            ("-march=*", march_flags.as_slice()),
            ("-mabi=*", mabi_flags.as_slice()),
        ] {
            if collected.len() > 1 {
                return Err(reject_flags(format!(
                    "multiple conflicting `{prefix}` flags specified: {collected:?}"
                )));
            }
        }

        match architecture {
            Architecture::CortexM(core) => {
                if !mabi_flags.is_empty() {
                    return Err(reject_flags(format!(
                        "RISC-V `-mabi=*` flags ({mabi_flags:?}) are invalid on Cortex-M"
                    )));
                }
                let expected_mcpu = core.expected_mcpu_flag();
                if mcpu_flags.as_slice() != [expected_mcpu] {
                    return Err(reject_flags(format!(
                        "expected exactly `{expected_mcpu}` for `{core}`, got {mcpu_flags:?}"
                    )));
                }
                if let [march] = march_flags.as_slice() {
                    let expected_march = core.expected_march_flag();
                    if *march != expected_march {
                        return Err(reject_flags(format!(
                            "`{march}` conflicts with `{core}` (expected `{expected_march}`)"
                        )));
                    }
                }

                let expected_abi_flag = format!("-mfloat-abi={float_abi}");
                if mfloat_abi_flags.as_slice() != [expected_abi_flag.as_str()] {
                    return Err(reject_flags(format!(
                        "expected `{expected_abi_flag}`, got {mfloat_abi_flags:?}"
                    )));
                }

                match fpu {
                    Fpu::None => {
                        if !mfpu_flags.is_empty() {
                            return Err(reject_flags(
                                "Fpu::None must not carry an `-mfpu=...` compiler flag".to_string(),
                            ));
                        }
                    }
                    Fpu::Fpv4SpD16 | Fpu::Fpv5SpD16 | Fpu::Fpv5D16 => {
                        let expected_mfpu = format!("-mfpu={fpu}");
                        if mfpu_flags.as_slice() != [expected_mfpu.as_str()] {
                            return Err(reject_flags(format!(
                                "expected `{expected_mfpu}`, got {mfpu_flags:?}"
                            )));
                        }
                    }
                    Fpu::Riscv64D => {
                        unreachable!("checked above");
                    }
                }
            }
            Architecture::KendryteK210 => {
                if !mcpu_flags.is_empty()
                    || !mfpu_flags.is_empty()
                    || !mfloat_abi_flags.is_empty()
                    || cpu_flags.iter().any(|f| f == "-mthumb")
                {
                    return Err(reject_flags(
                        "Arm Cortex-M compiler flags (`-mcpu=*`, `-mfpu=*`, `-mthumb`, `-mfloat-abi=*`) are invalid on KendryteK210".to_string(),
                    ));
                }

                let [march] = march_flags.as_slice() else {
                    return Err(reject_flags(
                        "KendryteK210 requires a `-march=rv64...` flag".to_string(),
                    ));
                };
                match fpu {
                    Fpu::Riscv64D => {
                        if !matches!(*march, "-march=rv64imafdc" | "-march=rv64gc") {
                            return Err(reject_flags(format!(
                                "KendryteK210 with `Fpu::Riscv64D` requires `-march=rv64imafdc` or `-march=rv64gc`, got `{march}`"
                            )));
                        }
                    }
                    Fpu::None => {
                        if !matches!(*march, "-march=rv64imac" | "-march=rv64i") {
                            return Err(reject_flags(format!(
                                "KendryteK210 with `Fpu::None` requires `-march=rv64imac` or `-march=rv64i`, got `{march}`"
                            )));
                        }
                    }
                    _ => unreachable!("checked above"),
                }

                let [mabi] = mabi_flags.as_slice() else {
                    return Err(reject_flags(
                        "KendryteK210 requires a `-mabi=...` flag".to_string(),
                    ));
                };
                let expected_mabi = match float_abi {
                    FloatAbi::Hard => "-mabi=lp64d",
                    FloatAbi::Soft => "-mabi=lp64",
                    FloatAbi::SoftFp => unreachable!("checked above"),
                };
                if *mabi != expected_mabi {
                    return Err(reject_flags(format!(
                        "KendryteK210 with `FloatAbi::{float_abi:?}` requires `{expected_mabi}`, got `{mabi}`"
                    )));
                }

                if let Some(elf_cpu) = &elf_cpu_name
                    && (elf_cpu.ends_with("-M") || elf_cpu.to_ascii_lowercase().contains("cortex"))
                {
                    return Err(reject_flags(format!(
                        "Arm ELF CPU tag `{elf_cpu}` is invalid on KendryteK210"
                    )));
                }
            }
        }

        if define.as_deref().is_some_and(|d| d.trim().is_empty()) {
            return Err(reject_target(
                "define must not be blank when provided".to_string(),
            ));
        }

        Ok(Self {
            architecture,
            fpu,
            float_abi,
            cpu_flags,
            elf_cpu_name,
            define,
        })
    }

    /// Returns the instruction-set architecture.
    #[must_use]
    pub const fn architecture(&self) -> Architecture {
        self.architecture
    }

    /// Returns the hardware FPU configuration.
    #[must_use]
    pub const fn fpu(&self) -> Fpu {
        self.fpu
    }

    /// Returns the floating-point calling convention.
    #[must_use]
    pub const fn float_abi(&self) -> FloatAbi {
        self.float_abi
    }

    /// Returns the validated list of architecture/ABI compiler flags.
    #[must_use]
    pub fn cpu_flags(&self) -> &[String] {
        &self.cpu_flags
    }

    /// Returns the optional expected `Tag_CPU_name` string emitted into ELF build attributes.
    #[must_use]
    pub fn elf_cpu_name(&self) -> Option<&str> {
        self.elf_cpu_name.as_deref()
    }

    /// Returns the optional C preprocessor device macro (for example `"STM32G474xx"`).
    #[must_use]
    pub fn define(&self) -> Option<&str> {
        self.define.as_deref()
    }

    fn legacy_core_label(&self) -> &'static str {
        match (self.architecture, self.fpu) {
            (Architecture::CortexM(CortexCore::M0Plus), _) => "Cortex-M0+",
            (Architecture::CortexM(CortexCore::M3), _) => "Cortex-M3",
            (Architecture::CortexM(CortexCore::M4), Fpu::None) => "Cortex-M4",
            (Architecture::CortexM(CortexCore::M4), _) => "Cortex-M4F",
            (Architecture::CortexM(CortexCore::M7), _) => "Cortex-M7",
            (Architecture::KendryteK210, _) => "RISC-V RV64GC",
        }
    }
}

/// Hardware reset strategy configured for OpenOCD sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ResetMode {
    /// `reset_config none` (leaves `NRST` untouched unless software reset is requested).
    None,
    /// Hardware `SRST` line control (`reset_config srst_only`).
    Srst,
    /// Assert `SRST` while establishing SWD connection (`connect_assert_srst`).
    ConnectUnderReset,
    /// ARM `SYSRESETREQ` software system reset via AIRCR.
    SoftwareSystemReset,
}

/// Validated OpenOCD SWD debug configuration for Cortex-M targets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawDebugSpec")]
pub struct DebugSpec {
    openocd_target: String,
    reset_mode: ResetMode,
    default_speed_khz: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDebugSpec {
    #[serde(alias = "openocd_target")]
    openocd_target: String,
    #[serde(default = "default_reset_mode", alias = "reset_mode")]
    reset_mode: ResetMode,
    #[serde(default = "default_swd_speed", alias = "default_speed_khz")]
    default_speed_khz: u32,
}

const fn default_reset_mode() -> ResetMode {
    ResetMode::None
}

const fn default_swd_speed() -> u32 {
    DEFAULT_SWD_SPEED_KHZ
}

impl TryFrom<RawDebugSpec> for DebugSpec {
    type Error = TargetError;

    fn try_from(raw: RawDebugSpec) -> Result<Self, Self::Error> {
        Self::try_new(raw.openocd_target, raw.reset_mode, raw.default_speed_khz)
    }
}

impl DebugSpec {
    /// Constructs a validated [`DebugSpec`].
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::InvalidDebugSpec`] if `openocd_target` is empty, exceeds 128 bytes,
    /// does not end with `.cfg`, starts with `/` or `.`, contains `..`, `//`, `\`, whitespace,
    /// Tcl metacharacters, or control characters, or if `default_speed_khz == 0`.
    pub fn try_new(
        openocd_target: String,
        reset_mode: ResetMode,
        default_speed_khz: u32,
    ) -> Result<Self, TargetError> {
        if openocd_target.is_empty() || openocd_target.len() > MAX_OPENOCD_PATH_LEN {
            return Err(TargetError::InvalidDebugSpec {
                target: openocd_target,
                reason: "openocd_target must be 1..=128 characters",
            });
        }
        if openocd_target.starts_with('/')
            || openocd_target.starts_with('.')
            || openocd_target.contains('\\')
            || openocd_target.contains("..")
            || openocd_target.contains("//")
        {
            return Err(TargetError::InvalidDebugSpec {
                target: openocd_target,
                reason: "openocd_target must be a normalized relative script path",
            });
        }
        if !std::path::Path::new(&openocd_target)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cfg"))
        {
            return Err(TargetError::InvalidDebugSpec {
                target: openocd_target,
                reason: "openocd_target must end with `.cfg`",
            });
        }
        if !openocd_target
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '.'))
        {
            return Err(TargetError::InvalidDebugSpec {
                target: openocd_target,
                reason: "openocd_target contains whitespace, control, or unsafe characters",
            });
        }
        if default_speed_khz == 0 {
            return Err(TargetError::InvalidDebugSpec {
                target: openocd_target,
                reason: "default_speed_khz must be greater than zero",
            });
        }
        Ok(Self {
            openocd_target,
            reset_mode,
            default_speed_khz,
        })
    }

    /// Returns the validated relative OpenOCD script path (for example `"target/stm32g4x.cfg"`).
    #[must_use]
    pub fn openocd_target(&self) -> &str {
        &self.openocd_target
    }

    /// Returns the default reset strategy for OpenOCD connections.
    #[must_use]
    pub const fn reset_mode(&self) -> ResetMode {
        self.reset_mode
    }

    /// Returns the default SWD clock frequency in kHz.
    #[must_use]
    pub const fn default_speed_khz(&self) -> u32 {
        self.default_speed_khz
    }
}

/// Optional vendor HAL / firmware library bundle metadata associated with a [`TargetSpec`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawHalPackSpec")]
pub struct HalPackSpec {
    id: String,
    dir: String,
    version: String,
    startup: String,
}

#[derive(Deserialize)]
struct RawHalPackSpec {
    id: String,
    dir: String,
    version: String,
    startup: String,
}

impl TryFrom<RawHalPackSpec> for HalPackSpec {
    type Error = TargetError;

    fn try_from(raw: RawHalPackSpec) -> Result<Self, Self::Error> {
        Self::try_new(raw.id, raw.dir, raw.version, raw.startup)
    }
}

impl HalPackSpec {
    /// Constructs a validated [`HalPackSpec`].
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::InvalidFieldValue`] if any field is empty or contains path traversal.
    pub fn try_new(
        id: String,
        dir: String,
        version: String,
        startup: String,
    ) -> Result<Self, TargetError> {
        for (field, value) in [
            ("sdk.id", id.as_str()),
            ("sdk.dir", dir.as_str()),
            ("sdk.version", version.as_str()),
            ("startup", startup.as_str()),
        ] {
            if value.trim().is_empty()
                || value.contains('/')
                || value.contains('\\')
                || value.contains("..")
            {
                return Err(TargetError::InvalidFieldValue {
                    target: None,
                    field,
                    detail: format!("invalid HAL pack token `{value}`"),
                });
            }
        }
        Ok(Self {
            id,
            dir,
            version,
            startup,
        })
    }

    /// Returns the HAL package identifier (for example `"stm32cube-f4"`).
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Returns the toolkit subdirectory name holding the HAL SDK (for example `"cube-f4"`).
    #[must_use]
    pub fn dir(&self) -> &str {
        &self.dir
    }

    /// Returns the HAL SDK version string (for example `"1.28.3"`).
    #[must_use]
    pub fn version(&self) -> &str {
        &self.version
    }

    /// Returns the assembly startup filename (for example `"startup_stm32f407xx.s"`).
    #[must_use]
    pub fn startup(&self) -> &str {
        &self.startup
    }
}

/// Optional factory ROM UART ISP pinout metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootUartSpec {
    instance: String,
    tx: String,
    rx: String,
}

impl BootUartSpec {
    /// Constructs a validated ROM bootloader UART pinout descriptor.
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::InvalidFieldValue`] if any field is empty.
    pub fn try_new(instance: String, tx: String, rx: String) -> Result<Self, TargetError> {
        if instance.trim().is_empty() || tx.trim().is_empty() || rx.trim().is_empty() {
            return Err(TargetError::InvalidFieldValue {
                target: None,
                field: "bootUart",
                detail: "bootUart instance, tx, and rx must be non-empty".to_string(),
            });
        }
        Ok(Self { instance, tx, rx })
    }

    /// Returns the peripheral instance name (for example `"USART1"`).
    #[must_use]
    pub fn instance(&self) -> &str {
        &self.instance
    }

    /// Returns the TX pin name (for example `"PA9"`).
    #[must_use]
    pub fn tx(&self) -> &str {
        &self.tx
    }

    /// Returns the RX pin name (for example `"PA10"`).
    #[must_use]
    pub fn rx(&self) -> &str {
        &self.rx
    }
}

/// Optional auxiliary metadata preserved for lossless legacy chip JSON export.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetMetadata {
    /// Human-readable erase unit summary (for example `"1 KB 页"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub erase_unit_label: Option<String>,
    /// Available GPIO port letters (for example `"ABCDEFGH"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpio_ports: Option<String>,
    /// Silicon errata or linker notes shown to users.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// Optional ROM UART bootloader pinout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boot_uart: Option<BootUartSpec>,
}

/// Complete load-time validated target specification unifying MCU and K210 facts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawTargetSpec")]
pub struct TargetSpec {
    id: TargetId,
    name: String,
    vendor: Vendor,
    family: TargetFamily,
    series: String,
    compile: CompileTarget,
    flash_base: u64,
    flash_size: u64,
    flash: FlashGeometry,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    flash_option_guard: Option<FlashOptionGuard>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    flash_alternate: Option<FlashAlternateSpec>,
    memory: Vec<MemoryRegion>,
    identity: IdentitySpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    debug: Option<DebugSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    debug_unavailable_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hal_pack: Option<HalPackSpec>,
    #[serde(default)]
    metadata: TargetMetadata,
}

#[derive(Deserialize)]
struct RawTargetSpec {
    id: TargetId,
    name: String,
    vendor: Vendor,
    family: TargetFamily,
    series: String,
    compile: CompileTarget,
    flash_base: u64,
    flash_size: u64,
    flash: FlashGeometry,
    #[serde(default)]
    flash_option_guard: Option<FlashOptionGuard>,
    #[serde(default)]
    flash_alternate: Option<FlashAlternateSpec>,
    memory: Vec<MemoryRegion>,
    identity: IdentitySpec,
    #[serde(default)]
    debug: Option<DebugSpec>,
    #[serde(default)]
    debug_unavailable_reason: Option<String>,
    #[serde(default)]
    hal_pack: Option<HalPackSpec>,
    #[serde(default)]
    metadata: TargetMetadata,
}

/// Input fields consumed and cross-validated by [`TargetSpec::try_new`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetSpecParams {
    /// Validated target identifier.
    pub id: TargetId,
    /// Commercial/display part name.
    pub name: String,
    /// Silicon manufacturer.
    pub vendor: Vendor,
    /// Product family.
    pub family: TargetFamily,
    /// Series identifier (for example `"STM32G4xx"`).
    pub series: String,
    /// Validated compiler/architecture flags.
    pub compile: CompileTarget,
    /// Program Flash start address.
    pub flash_base: u64,
    /// Program Flash byte capacity.
    pub flash_size: u64,
    /// Hardware Flash erase organization.
    pub flash: FlashGeometry,
    /// Non-overlapping addressable memory map.
    pub memory: Vec<MemoryRegion>,
    /// Silicon identity and protection register rules.
    pub identity: IdentitySpec,
    /// Optional OpenOCD SWD debug specification (`Some` for Cortex-M, `None` for K210).
    pub debug: Option<DebugSpec>,
    /// Optional bundled vendor HAL SDK metadata.
    pub hal_pack: Option<HalPackSpec>,
    /// Optional auxiliary metadata for legacy export.
    pub metadata: TargetMetadata,
}

impl TryFrom<RawTargetSpec> for TargetSpec {
    type Error = TargetError;

    fn try_from(raw: RawTargetSpec) -> Result<Self, Self::Error> {
        Self::build_validated(
            TargetSpecParams {
                id: raw.id,
                name: raw.name,
                vendor: raw.vendor,
                family: raw.family,
                series: raw.series,
                compile: raw.compile,
                flash_base: raw.flash_base,
                flash_size: raw.flash_size,
                flash: raw.flash,
                memory: raw.memory,
                identity: raw.identity,
                debug: raw.debug,
                hal_pack: raw.hal_pack,
                metadata: raw.metadata,
            },
            raw.flash_option_guard,
            raw.flash_alternate,
            raw.debug_unavailable_reason,
        )
    }
}

impl TargetSpec {
    /// Constructs a fully validated [`TargetSpec`] from [`TargetSpecParams`].
    ///
    /// # Errors
    ///
    /// Returns [`TargetError`] if vendor/family/architecture disagree, Flash geometry does not sum
    /// to `flash_size`, memory regions are empty or overlap, or mandatory identity/debug specs are invalid.
    pub fn try_new(params: TargetSpecParams) -> Result<Self, TargetError> {
        Self::build_validated(params, None, None, None)
    }

    /// Constructs a validated Cortex-M [`TargetSpec`] whose OpenOCD SWD target is explicitly unavailable.
    ///
    /// `params.debug` must be `None` and `reason` must be non-blank.
    ///
    /// # Errors
    ///
    /// Returns [`TargetError`] if `reason` is blank, `params.debug` is `Some`, or any other target
    /// invariant fails.
    pub fn try_new_debug_unavailable(
        params: TargetSpecParams,
        reason: impl Into<String>,
    ) -> Result<Self, TargetError> {
        Self::build_validated(params, None, None, Some(reason.into()))
    }

    fn build_validated(
        params: TargetSpecParams,
        flash_option_guard: Option<FlashOptionGuard>,
        flash_alternate: Option<FlashAlternateSpec>,
        debug_unavailable_reason: Option<String>,
    ) -> Result<Self, TargetError> {
        let TargetSpecParams {
            id,
            name,
            vendor,
            family,
            series,
            compile,
            flash_base,
            flash_size,
            flash,
            memory,
            identity,
            debug,
            hal_pack,
            metadata,
        } = params;
        if name.trim().is_empty() {
            return Err(TargetError::InvalidFieldValue {
                target: Some(id.to_string()),
                field: "name",
                detail: "target marketing name must not be empty".to_string(),
            });
        }
        if series.trim().is_empty() {
            return Err(TargetError::InvalidFieldValue {
                target: Some(id.to_string()),
                field: "series",
                detail: "target series must not be empty".to_string(),
            });
        }
        if vendor != family.expected_vendor() {
            return Err(TargetError::InvalidFieldValue {
                target: Some(id.to_string()),
                field: "vendor",
                detail: format!(
                    "vendor `{vendor}` does not match family `{family}` (expected `{}`)",
                    family.expected_vendor()
                ),
            });
        }
        if compile.architecture() != family.expected_architecture() {
            return Err(TargetError::IncompatibleCompileTarget {
                architecture: compile.architecture(),
                fpu: compile.fpu(),
                float_abi: compile.float_abi(),
                detail: format!(
                    "family `{family}` requires architecture `{}`, got `{}`",
                    family.expected_architecture(),
                    compile.architecture()
                ),
            });
        }
        if flash_size == 0 || flash_base.checked_add(flash_size).is_none() {
            return Err(TargetError::InvalidFlashGeometry {
                reason: format!(
                    "invalid flash range (base=0x{flash_base:08x}, size={flash_size}) on `{id}`"
                ),
            });
        }
        flash.validate(Some(flash_size))?;

        if let Some(alt) = &flash_alternate {
            alt.geometry.validate(Some(flash_size))?;
            if alt.geometry.bank_mode() != alt.mode || alt.mode == flash.bank_mode() {
                return Err(TargetError::InvalidFlashGeometry {
                    reason: format!(
                        "alternate flash mode `{}` must differ from primary `{}` and match its geometry bank layout",
                        alt.mode,
                        flash.bank_mode()
                    ),
                });
            }
            let Some(primary_guard) = &flash_option_guard else {
                return Err(TargetError::InvalidFlashGeometry {
                    reason: format!(
                        "target `{id}` declares alternate flash geometry without primary `flash.optionGuard`"
                    ),
                });
            };
            if primary_guard.register != alt.option_guard.register
                || primary_guard.mask != alt.option_guard.mask
                || primary_guard.expected == alt.option_guard.expected
            {
                return Err(TargetError::InvalidFlashGeometry {
                    reason: format!(
                        "primary and alternate optionGuard on `{id}` must inspect the same register/mask with distinct expected values"
                    ),
                });
            }
        }

        if memory.is_empty() {
            return Err(TargetError::IncompleteMemoryMap {
                target: id.to_string(),
                reason: "memory region list must not be empty",
            });
        }
        validate_disjoint_regions(&memory)?;

        let Some(flash_region) = memory.iter().find(|r| r.kind() == MemoryKind::Flash) else {
            return Err(TargetError::IncompleteMemoryMap {
                target: id.to_string(),
                reason: "memory map must include a MemoryKind::Flash region",
            });
        };
        if flash_region.base() != flash_base || flash_region.size() != flash_size {
            return Err(TargetError::InvalidFlashGeometry {
                reason: format!(
                    "Flash memory region [0x{:08x}, size={}) disagrees with flash_base=0x{flash_base:08x}, flash_size={flash_size}",
                    flash_region.base(),
                    flash_region.size()
                ),
            });
        }

        if select_primary_ram(&memory).is_none() {
            return Err(TargetError::IncompleteMemoryMap {
                target: id.to_string(),
                reason: "memory map must include at least one MainRam or AxiSram region",
            });
        }

        if let Some(reason) = &debug_unavailable_reason
            && reason.trim().is_empty()
        {
            return Err(TargetError::InvalidDebugSpec {
                target: id.to_string(),
                reason: "debugUnavailableReason must not be blank when provided",
            });
        }

        match compile.architecture() {
            Architecture::CortexM(_) => {
                if identity.idcode_address() == 0 || identity.device_id() == 0 {
                    return Err(TargetError::InvalidFieldValue {
                        target: Some(id.to_string()),
                        field: "identity",
                        detail: "Cortex-M targets require non-zero idcode_address and device_id"
                            .to_string(),
                    });
                }
                if debug.is_some() && debug_unavailable_reason.is_some() {
                    return Err(TargetError::InvalidDebugSpec {
                        target: id.to_string(),
                        reason: "openocdTarget and debugUnavailableReason are mutually exclusive",
                    });
                }
                if debug.is_none() && debug_unavailable_reason.is_none() {
                    return Err(TargetError::MissingField {
                        target: Some(id.to_string()),
                        field: "openocdTarget",
                    });
                }
            }
            Architecture::KendryteK210 => {
                if debug.is_some() {
                    return Err(TargetError::InvalidDebugSpec {
                        target: id.to_string(),
                        reason: "KendryteK210 must not carry a Cortex-M SWD OpenOCD debug spec",
                    });
                }
            }
        }

        Ok(Self {
            id,
            name,
            vendor,
            family,
            series,
            compile,
            flash_base,
            flash_size,
            flash,
            flash_option_guard,
            flash_alternate,
            memory,
            identity,
            debug,
            debug_unavailable_reason,
            hal_pack,
            metadata,
        })
    }

    /// Parses and validates a [`TargetSpec`] from a `resources/stm32/chips/*.json` [`Value`].
    ///
    /// Supports both legacy schema v1 files (`STM32F103C8Tx.json`, `STM32F407ZGTx.json`) and
    /// extended v1 definitions containing `vendor`, `flash.banks`, `memoryRegions`, and `compatibleIds`.
    ///
    /// # Errors
    ///
    /// Returns [`TargetError`] if any required field is missing, malformed, or violates target invariants.
    pub fn from_chip_json_value(value: &Value) -> Result<Self, TargetError> {
        let obj = value.as_object().ok_or(TargetError::MissingField {
            target: None,
            field: "<root object>",
        })?;

        if let Some(schema_val) = obj.get("schema") {
            let schema = schema_val
                .as_u64()
                .ok_or_else(|| TargetError::InvalidFieldValue {
                    target: None,
                    field: "schema",
                    detail: "schema must be an unsigned integer".to_string(),
                })?;
            if schema != 1 {
                return Err(TargetError::InvalidFieldValue {
                    target: None,
                    field: "schema",
                    detail: format!("unsupported chip schema version {schema} (expected 1)"),
                });
            }
        }

        let raw_id = required_str(obj, "id", None)?;
        let id = TargetId::try_new(raw_id)?;
        let target_key = Some(id.as_str());

        let name = required_str(obj, "name", target_key)?.to_string();
        let family_raw = required_str(obj, "family", target_key)?;
        let family = TargetFamily::from_json_str(family_raw, target_key)?;
        let vendor = if let Some(v) = optional_str(obj, "vendor", target_key)? {
            Vendor::from_json_str(v, target_key)?
        } else {
            // GD32 definitions must explicitly state vendor = "GigaDevice".
            if matches!(family, TargetFamily::Gd32F1 | TargetFamily::Gd32F3) {
                return Err(TargetError::MissingField {
                    target: target_key.map(str::to_string),
                    field: "vendor",
                });
            }
            family.expected_vendor()
        };
        let series = required_str(obj, "series", target_key)?.to_string();

        let compile = parse_compile_target(obj, target_key)?;
        let ParsedFlashSpec {
            base: flash_base,
            size: flash_size,
            geometry: flash,
            erase_unit_label,
            option_guard: flash_option_guard,
            alternate: flash_alternate,
        } = parse_flash_spec(obj, target_key)?;
        let memory = parse_memory_regions(obj, flash_base, flash_size, target_key)?;
        let identity = parse_identity_spec(obj, compile.architecture(), target_key)?;
        let (debug, debug_unavailable_reason) =
            parse_debug_spec(obj, compile.architecture(), target_key)?;
        let hal_pack = parse_hal_pack_spec(obj, target_key)?;

        let boot_uart = if let Some(bu_val) = obj.get("bootUart").filter(|v| !v.is_null()) {
            let bu_obj = bu_val
                .as_object()
                .ok_or_else(|| TargetError::MissingField {
                    target: target_key.map(str::to_string),
                    field: "bootUart",
                })?;
            Some(BootUartSpec::try_new(
                required_str(bu_obj, "instance", target_key)?.to_string(),
                required_str(bu_obj, "tx", target_key)?.to_string(),
                required_str(bu_obj, "rx", target_key)?.to_string(),
            )?)
        } else {
            None
        };

        let metadata = TargetMetadata {
            erase_unit_label,
            gpio_ports: optional_str(obj, "gpioPorts", target_key)?.map(str::to_string),
            notes: optional_str(obj, "notes", target_key)?.map(str::to_string),
            boot_uart,
        };

        Self::build_validated(
            TargetSpecParams {
                id,
                name,
                vendor,
                family,
                series,
                compile,
                flash_base,
                flash_size,
                flash,
                memory,
                identity,
                debug,
                hal_pack,
                metadata,
            },
            flash_option_guard,
            flash_alternate,
            debug_unavailable_reason,
        )
    }

    /// Parses and validates a [`TargetSpec`] from a raw JSON text string.
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::Json`] if `json_text` is not valid JSON, or any validation [`TargetError`].
    pub fn from_chip_json_str(json_text: &str) -> Result<Self, TargetError> {
        let value: Value = serde_json::from_str(json_text)
            .map_err(|source| TargetError::Json { path: None, source })?;
        Self::from_chip_json_value(&value)
    }

    /// Reads, parses, and validates a [`TargetSpec`] from a `*.json` file on disk.
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::Io`] if reading fails, [`TargetError::Json`] if JSON syntax fails,
    /// or any validation [`TargetError`].
    pub fn from_chip_json_file(path: &Path) -> Result<Self, TargetError> {
        let text = fs::read_to_string(path).map_err(|source| TargetError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let value: Value = serde_json::from_str(&text).map_err(|source| TargetError::Json {
            path: Some(path.to_path_buf()),
            source,
        })?;
        Self::from_chip_json_value(&value)
    }

    /// Exports a schema v1 compatible JSON object usable by legacy consumers and lossless round-tripping.
    ///
    /// # Panics
    ///
    /// Never panics in practice; internal `expect` calls cover infallible serialization of
    /// validated [`MemoryRegion`] and [`FlashOptionGuard`] sub-components.
    #[must_use]
    pub fn to_legacy_chip_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("schema".into(), json!(1));
        map.insert("id".into(), json!(self.id.as_str()));
        map.insert("name".into(), json!(&self.name));
        map.insert("vendor".into(), json!(self.vendor.as_json_str()));
        map.insert("family".into(), json!(self.family.legacy_code()));
        map.insert("series".into(), json!(&self.series));
        if let Some(define) = self.compile.define() {
            map.insert("define".into(), json!(define));
        }
        map.insert("core".into(), json!(self.compile.legacy_core_label()));
        map.insert("cpuFlags".into(), json!(self.compile.cpu_flags()));

        if let Some(hal) = &self.hal_pack {
            map.insert(
                "sdk".into(),
                json!({
                    "id": hal.id(),
                    "dir": hal.dir(),
                    "version": hal.version(),
                }),
            );
            map.insert("startup".into(), json!(hal.startup()));
        }

        let mut flash_obj = Map::new();
        flash_obj.insert("base".into(), json!(self.flash_base));
        flash_obj.insert("size".into(), json!(self.flash_size));
        if let Some(label) = &self.metadata.erase_unit_label {
            flash_obj.insert("eraseUnit".into(), json!(label));
        }
        insert_flash_geometry_fields(&mut flash_obj, &self.flash);
        if let Some(guard) = &self.flash_option_guard {
            flash_obj.insert(
                "optionGuard".into(),
                serde_json::to_value(guard)
                    .expect("TargetSpec sub-component JSON serialization is infallible"),
            );
        }
        if let Some(alt) = &self.flash_alternate {
            let mut alt_obj = Map::new();
            if let Some(label) = &alt.erase_unit_label {
                alt_obj.insert("eraseUnit".into(), json!(label));
            }
            insert_flash_geometry_fields(&mut alt_obj, &alt.geometry);
            alt_obj.insert(
                "optionGuard".into(),
                serde_json::to_value(&alt.option_guard)
                    .expect("TargetSpec sub-component JSON serialization is infallible"),
            );
            let alt_key = match alt.mode {
                FlashBankMode::SingleBank => "singleBankAlternate",
                FlashBankMode::DualBank => "dualBankAlternate",
            };
            flash_obj.insert(alt_key.into(), Value::Object(alt_obj));
        }
        map.insert("flash".into(), Value::Object(flash_obj));

        let primary_ram = self.main_ram();
        let mut ram_obj = Map::new();
        ram_obj.insert("base".into(), json!(primary_ram.base()));
        ram_obj.insert("size".into(), json!(primary_ram.size()));
        if let Some(ccm) = self.memory.iter().find(|r| r.kind() == MemoryKind::Ccm) {
            ram_obj.insert(
                "ccm".into(),
                json!({
                    "base": ccm.base(),
                    "size": ccm.size(),
                }),
            );
        }
        map.insert("ram".into(), Value::Object(ram_obj));
        map.insert(
            "memoryRegions".into(),
            serde_json::to_value(&self.memory)
                .expect("TargetSpec sub-component JSON serialization is infallible"),
        );

        if self.identity.device_id() != 0 {
            map.insert("deviceId".into(), json!(self.identity.device_id()));
        }
        if !self.identity.compatible_ids().is_empty() {
            let compat: Vec<Value> = self
                .identity
                .compatible_ids()
                .iter()
                .map(|c| {
                    let mut c_map = Map::new();
                    c_map.insert("vendor".into(), json!(c.vendor().as_json_str()));
                    c_map.insert("id".into(), json!(c.id()));
                    if let Some(hint) = c.cpn_hint() {
                        c_map.insert("cpnHint".into(), json!(hint));
                    }
                    c_map.insert("evidence".into(), json!(c.evidence()));
                    Value::Object(c_map)
                })
                .collect();
            map.insert("compatibleIds".into(), Value::Array(compat));
        }

        if self.identity.idcode_address() != 0 {
            let mut regs = Map::new();
            regs.insert("idcode".into(), json!(self.identity.idcode_address()));
            if let Some(flash_reg) = self.identity.flash_size_reg() {
                regs.insert("flashSize".into(), json!(flash_reg));
            }
            if let Some(uid_reg) = self.identity.uid_reg() {
                regs.insert("uid".into(), json!(uid_reg));
            }
            if let Some(rdp) = self.identity.rdp() {
                regs.insert(
                    "rdp".into(),
                    json!({
                        "address": rdp.address(),
                        "mask": rdp.mask(),
                        "level0": rdp.level0(),
                    }),
                );
            }
            map.insert("registers".into(), Value::Object(regs));
        }

        if let Some(debug) = &self.debug {
            map.insert("openocdTarget".into(), json!(debug.openocd_target()));
            map.insert(
                "debug".into(),
                json!({
                    "resetMode": debug.reset_mode(),
                    "defaultSpeedKhz": debug.default_speed_khz(),
                }),
            );
        } else if let Some(reason) = &self.debug_unavailable_reason {
            map.insert("debugUnavailableReason".into(), json!(reason));
        }

        if let Some(bu) = &self.metadata.boot_uart {
            map.insert(
                "bootUart".into(),
                json!({
                    "instance": bu.instance(),
                    "tx": bu.tx(),
                    "rx": bu.rx(),
                }),
            );
        }
        if let Some(notes) = &self.metadata.notes {
            map.insert("notes".into(), json!(notes));
        }
        if let Some(gpio) = &self.metadata.gpio_ports {
            map.insert("gpioPorts".into(), json!(gpio));
        }
        if let Some(elf_cpu) = self.compile.elf_cpu_name() {
            map.insert("elfCpu".into(), json!(elf_cpu));
        }
        map.insert("ramKiB".into(), json!(primary_ram.size() / 1024));

        Value::Object(map)
    }

    /// Returns the validated [`TargetId`].
    #[must_use]
    pub const fn id(&self) -> &TargetId {
        &self.id
    }

    /// Returns the full commercial/display part name (for example `"STM32G474RET6"`).
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the silicon vendor.
    #[must_use]
    pub const fn vendor(&self) -> Vendor {
        self.vendor
    }

    /// Returns the target family.
    #[must_use]
    pub const fn family(&self) -> TargetFamily {
        self.family
    }

    /// Returns the series identifier (for example `"STM32G4xx"` or `"GD32F30x"`).
    #[must_use]
    pub fn series(&self) -> &str {
        &self.series
    }

    /// Returns the validated [`CompileTarget`] descriptor.
    #[must_use]
    pub const fn compile(&self) -> &CompileTarget {
        &self.compile
    }

    /// Returns the base address of program Flash.
    #[must_use]
    pub const fn flash_base(&self) -> u64 {
        self.flash_base
    }

    /// Returns the total size of program Flash in bytes.
    #[must_use]
    pub const fn flash_size(&self) -> u64 {
        self.flash_size
    }

    /// Returns the Flash erase geometry.
    #[must_use]
    pub const fn flash(&self) -> &FlashGeometry {
        &self.flash
    }

    /// Returns the active [`FlashBankMode`] (`DualBank` vs `SingleBank`) of this specification.
    #[must_use]
    pub fn flash_bank_mode(&self) -> FlashBankMode {
        self.flash.bank_mode()
    }

    /// Returns the hardware option-byte guard (`FLASH_OPTR` / `DBANK`) that must be verified
    /// before erasing or programming Flash on dual/single-bank configurable targets.
    #[must_use]
    pub const fn flash_option_guard(&self) -> Option<&FlashOptionGuard> {
        self.flash_option_guard.as_ref()
    }

    /// Returns a validated [`TargetSpec`] configured for `mode` (`DualBank` or `SingleBank`),
    /// updating the Flash geometry, erase unit label, and [`FlashOptionGuard`] accordingly.
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::UnsupportedFlashBankMode`] if the target does not support switching
    /// to `mode`.
    pub fn with_flash_bank_mode(&self, mode: FlashBankMode) -> Result<Self, TargetError> {
        if self.flash.bank_mode() == mode {
            return Ok(self.clone());
        }
        let Some(alt) = &self.flash_alternate else {
            return Err(TargetError::UnsupportedFlashBankMode {
                target: self.id.to_string(),
                requested: mode,
            });
        };
        if alt.mode != mode {
            return Err(TargetError::UnsupportedFlashBankMode {
                target: self.id.to_string(),
                requested: mode,
            });
        }
        let Some(prev_guard) = &self.flash_option_guard else {
            return Err(TargetError::UnsupportedFlashBankMode {
                target: self.id.to_string(),
                requested: mode,
            });
        };
        let reverse_alt = FlashAlternateSpec {
            mode: self.flash.bank_mode(),
            geometry: self.flash.clone(),
            erase_unit_label: self.metadata.erase_unit_label.clone(),
            option_guard: prev_guard.clone(),
        };
        let mut next_metadata = self.metadata.clone();
        next_metadata
            .erase_unit_label
            .clone_from(&alt.erase_unit_label);

        Self::build_validated(
            TargetSpecParams {
                id: self.id.clone(),
                name: self.name.clone(),
                vendor: self.vendor,
                family: self.family,
                series: self.series.clone(),
                compile: self.compile.clone(),
                flash_base: self.flash_base,
                flash_size: self.flash_size,
                flash: alt.geometry.clone(),
                memory: self.memory.clone(),
                identity: self.identity.clone(),
                debug: self.debug.clone(),
                hal_pack: self.hal_pack.clone(),
                metadata: next_metadata,
            },
            Some(alt.option_guard.clone()),
            Some(reverse_alt),
            self.debug_unavailable_reason.clone(),
        )
    }

    /// Returns all validated, non-overlapping addressable memory regions.
    #[must_use]
    pub fn memory(&self) -> &[MemoryRegion] {
        &self.memory
    }

    /// Returns the silicon identity and protection register rules.
    #[must_use]
    pub const fn identity(&self) -> &IdentitySpec {
        &self.identity
    }

    /// Returns the OpenOCD SWD debug configuration (`Some` when bundled OpenOCD supports the target,
    /// `None` on K210 or Cortex-M targets with an explicit [`Self::debug_unavailable_reason`]).
    #[must_use]
    pub const fn debug(&self) -> Option<&DebugSpec> {
        self.debug.as_ref()
    }

    /// Returns the explicit reason why SWD OpenOCD debugging is unavailable on this target, if declared.
    #[must_use]
    pub fn debug_unavailable_reason(&self) -> Option<&str> {
        self.debug_unavailable_reason.as_deref()
    }

    /// Returns the optional bundled vendor HAL SDK specification.
    #[must_use]
    pub const fn hal_pack(&self) -> Option<&HalPackSpec> {
        self.hal_pack.as_ref()
    }

    /// Returns optional preserved metadata (`boot_uart`, `gpio_ports`, `notes`, `erase_unit_label`).
    #[must_use]
    pub const fn metadata(&self) -> &TargetMetadata {
        &self.metadata
    }

    /// Returns the primary application linker RAM region (`AxiSram` on STM32H7, or `MainRam` elsewhere).
    #[must_use]
    pub fn main_ram(&self) -> &MemoryRegion {
        select_primary_ram(&self.memory)
            .unwrap_or_else(|| unreachable!("TargetSpec invariant guarantees primary RAM exists"))
    }

    /// Returns the total byte capacity across all readable and writable volatile RAM domains on the target.
    #[must_use]
    pub fn total_ram_bytes(&self) -> u64 {
        self.memory
            .iter()
            .filter(|r| r.is_ram() && r.is_readable() && r.is_writable())
            .map(MemoryRegion::size)
            .fold(0u64, u64::saturating_add)
    }

    /// Returns the primary program Flash [`MemoryRegion`].
    #[must_use]
    pub fn flash_region(&self) -> &MemoryRegion {
        self.memory
            .iter()
            .find(|r| r.kind() == MemoryKind::Flash)
            .unwrap_or_else(|| unreachable!("TargetSpec invariant guarantees Flash region exists"))
    }

    /// Iterates over all volatile RAM regions (`MainRam`, `AxiSram`, `Dtcm`, `Itcm`, `Ccm`, `BackupRam`).
    pub fn all_ram_regions(&self) -> impl Iterator<Item = &MemoryRegion> {
        self.memory.iter().filter(|r| r.is_ram())
    }

    /// Iterates over all RAM regions accessible by general-purpose DMA controllers.
    pub fn dma_ram_regions(&self) -> impl Iterator<Item = &MemoryRegion> {
        self.memory
            .iter()
            .filter(|r| r.is_ram() && r.is_dma_capable())
    }

    /// Returns `true` when `[addr, addr + len)` is covered by one or more adjacent RAM regions.
    #[must_use]
    pub fn contains_ram(&self, addr: u64, len: u64) -> bool {
        regions_cover(&self.memory, addr, len, MemoryRegion::is_ram)
    }

    /// Returns `true` when `[addr, addr + len)` is covered by DMA-capable RAM regions.
    #[must_use]
    pub fn contains_dma_ram(&self, addr: u64, len: u64) -> bool {
        regions_cover(&self.memory, addr, len, |r| {
            r.is_ram() && r.is_dma_capable()
        })
    }

    /// Returns `true` when `[addr, addr + len)` lies within program Flash.
    #[must_use]
    pub fn contains_flash(&self, addr: u64, len: u64) -> bool {
        regions_cover(&self.memory, addr, len, |r| r.kind() == MemoryKind::Flash)
    }

    /// Computes the usable/reserved Flash split for `requested_tail_kib` KiB at the end of Flash,
    /// accumulating whole tail erase units while preserving at least the first unit for firmware.
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::ReserveOutOfBounds`] if `requested_tail_kib` cannot be satisfied
    /// without consuming the first erase unit.
    pub fn reserve_layout(&self, requested_tail_kib: u64) -> Result<ReserveLayout, TargetError> {
        self.flash
            .reserve_layout_at(self.id.as_str(), self.flash_base, requested_tail_kib)
    }

    /// Returns all exact erase-unit-aligned tail reservation sizes in KiB that leave unit 0 free.
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::InvalidFlashGeometry`] if the underlying geometry is invalid.
    pub fn reserve_options_kib(&self) -> Result<Vec<u64>, TargetError> {
        self.flash.reserve_options_kib()
    }

    /// Computes the minimal erase plan covering `[0, image_bytes)` bounded by `usable_limit`
    /// (defaults to `self.flash_size` when `usable_limit` is `None`).
    ///
    /// # Errors
    ///
    /// Returns [`TargetError::ImageTooLarge`] if `image_bytes` or the required erase units exceed
    /// `usable_limit`, or [`TargetError::ReserveOutOfBounds`] if `usable_limit > self.flash_size`.
    pub fn erase_plan(
        &self,
        image_bytes: u64,
        usable_limit: Option<u64>,
    ) -> Result<ErasePlan, TargetError> {
        self.flash
            .erase_plan_for(self.id.as_str(), image_bytes, usable_limit)
    }
}

fn required_str<'a>(
    obj: &'a Map<String, Value>,
    field: &'static str,
    target: Option<&str>,
) -> Result<&'a str, TargetError> {
    obj.get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| TargetError::MissingField {
            target: target.map(str::to_string),
            field,
        })
}

fn optional_str<'a>(
    obj: &'a Map<String, Value>,
    field: &'static str,
    target: Option<&str>,
) -> Result<Option<&'a str>, TargetError> {
    match obj.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        Some(_) => Err(TargetError::InvalidFieldValue {
            target: target.map(str::to_string),
            field,
            detail: "expected string".to_string(),
        }),
    }
}

fn required_u64(
    obj: &Map<String, Value>,
    field: &'static str,
    target: Option<&str>,
) -> Result<u64, TargetError> {
    obj.get(field)
        .and_then(Value::as_u64)
        .ok_or_else(|| TargetError::MissingField {
            target: target.map(str::to_string),
            field,
        })
}

fn parse_compile_target(
    obj: &Map<String, Value>,
    target: Option<&str>,
) -> Result<CompileTarget, TargetError> {
    let core_raw = required_str(obj, "core", target)?;
    let (architecture, core_implies_fpu) = match core_raw {
        "Cortex-M0+" => (Architecture::CortexM(CortexCore::M0Plus), false),
        "Cortex-M3" => (Architecture::CortexM(CortexCore::M3), false),
        "Cortex-M4" => (Architecture::CortexM(CortexCore::M4), false),
        "Cortex-M4F" => (Architecture::CortexM(CortexCore::M4), true),
        "Cortex-M7" | "Cortex-M7F" => (
            Architecture::CortexM(CortexCore::M7),
            core_raw == "Cortex-M7F",
        ),
        "RISC-V RV64GC" | "KendryteK210" => (Architecture::KendryteK210, false),
        other => {
            return Err(TargetError::InvalidFieldValue {
                target: target.map(str::to_string),
                field: "core",
                detail: format!("unsupported CPU core `{other}`"),
            });
        }
    };

    let flags_arr = obj
        .get("cpuFlags")
        .and_then(Value::as_array)
        .ok_or_else(|| TargetError::MissingField {
            target: target.map(str::to_string),
            field: "cpuFlags",
        })?;
    let mut cpu_flags = Vec::with_capacity(flags_arr.len());
    for item in flags_arr {
        let s = item.as_str().ok_or_else(|| TargetError::MissingField {
            target: target.map(str::to_string),
            field: "cpuFlags[]",
        })?;
        cpu_flags.push(s.to_string());
    }

    let (fpu, float_abi) = if architecture == Architecture::KendryteK210 {
        let has_rv64d = cpu_flags
            .iter()
            .any(|f| f.contains("rv64imafdc") || f.contains("rv64gc") || f == "-mabi=lp64d");
        let abi = if cpu_flags.iter().any(|f| f == "-mabi=lp64d") {
            FloatAbi::Hard
        } else {
            FloatAbi::Soft
        };
        let fpu = if has_rv64d { Fpu::Riscv64D } else { Fpu::None };
        (fpu, abi)
    } else {
        let mut parsed_fpu = Fpu::None;
        let mut parsed_abi = None;
        for flag in &cpu_flags {
            if let Some(mfpu) = flag.strip_prefix("-mfpu=") {
                parsed_fpu = match mfpu {
                    "fpv4-sp-d16" => Fpu::Fpv4SpD16,
                    "fpv5-sp-d16" => Fpu::Fpv5SpD16,
                    "fpv5-d16" => Fpu::Fpv5D16,
                    other => {
                        return Err(TargetError::InvalidCompileFlags {
                            architecture,
                            fpu: Fpu::None,
                            float_abi: FloatAbi::Soft,
                            detail: format!("unsupported `-mfpu={other}` flag"),
                        });
                    }
                };
            } else if let Some(mabi) = flag.strip_prefix("-mfloat-abi=") {
                parsed_abi = Some(match mabi {
                    "soft" => FloatAbi::Soft,
                    "softfp" => FloatAbi::SoftFp,
                    "hard" => FloatAbi::Hard,
                    other => {
                        return Err(TargetError::InvalidCompileFlags {
                            architecture,
                            fpu: parsed_fpu,
                            float_abi: FloatAbi::Soft,
                            detail: format!("unsupported `-mfloat-abi={other}` flag"),
                        });
                    }
                });
            }
        }
        let float_abi = parsed_abi.ok_or_else(|| TargetError::MissingField {
            target: target.map(str::to_string),
            field: "cpuFlags[-mfloat-abi]",
        })?;
        if core_implies_fpu && parsed_fpu == Fpu::None {
            return Err(TargetError::IncompatibleCompileTarget {
                architecture,
                fpu: parsed_fpu,
                float_abi,
                detail: format!("core `{core_raw}` implies FPU but `-mfpu=...` is missing"),
            });
        }
        (parsed_fpu, float_abi)
    };

    let elf_cpu_name = optional_str(obj, "elfCpu", target)?.map(str::to_string);
    let define = optional_str(obj, "define", target)?.map(str::to_string);

    CompileTarget::try_new(
        architecture,
        fpu,
        float_abi,
        cpu_flags,
        elf_cpu_name,
        define,
    )
}

struct ParsedFlashSpec {
    base: u64,
    size: u64,
    geometry: FlashGeometry,
    erase_unit_label: Option<String>,
    option_guard: Option<FlashOptionGuard>,
    alternate: Option<FlashAlternateSpec>,
}

fn insert_flash_geometry_fields(flash_obj: &mut Map<String, Value>, geom: &FlashGeometry) {
    match geom {
        FlashGeometry::UniformPages { page_size, .. } => {
            flash_obj.insert("pageSize".into(), json!(page_size));
        }
        FlashGeometry::VariableSectors(sectors) => {
            let sizes: Vec<u64> = sectors.iter().map(FlashSector::size).collect();
            flash_obj.insert("sectors".into(), json!(sizes));
        }
        FlashGeometry::Banks(banks) => {
            if geom.unit_kind() == crate::flash::EraseUnitKind::Page
                && let Some(page_size) = banks
                    .first()
                    .and_then(|b| b.sectors().first())
                    .map(FlashSector::size)
            {
                flash_obj.insert("pageSize".into(), json!(page_size));
                let bank_vals: Vec<Value> = banks
                    .iter()
                    .map(|b| {
                        json!({
                            "bank": b.bank(),
                            "offset": b.offset(),
                            "pageSize": page_size,
                            "pageCount": b.sectors().len(),
                        })
                    })
                    .collect();
                flash_obj.insert("banks".into(), json!(bank_vals));
            } else {
                let bank_vals: Vec<Value> = banks
                    .iter()
                    .map(|b| {
                        let sizes: Vec<u64> = b.sectors().iter().map(FlashSector::size).collect();
                        json!({
                            "bank": b.bank(),
                            "offset": b.offset(),
                            "sectors": sizes,
                        })
                    })
                    .collect();
                flash_obj.insert("banks".into(), json!(bank_vals));
            }
        }
    }
}

fn parse_flash_geometry_object(
    flash_obj: &Map<String, Value>,
    size: u64,
    target: Option<&str>,
) -> Result<FlashGeometry, TargetError> {
    let geometry = if let Some(banks_val) = flash_obj.get("banks") {
        let banks_arr = banks_val
            .as_array()
            .ok_or_else(|| TargetError::MissingField {
                target: target.map(str::to_string),
                field: "flash.banks",
            })?;
        let mut banks = Vec::with_capacity(banks_arr.len());
        for bank_item in banks_arr {
            let b_obj = bank_item
                .as_object()
                .ok_or_else(|| TargetError::MissingField {
                    target: target.map(str::to_string),
                    field: "flash.banks[]",
                })?;
            let bank_u64 = required_u64(b_obj, "bank", target)?;
            let bank_id =
                u8::try_from(bank_u64).map_err(|_| TargetError::InvalidFlashGeometry {
                    reason: format!("bank id {bank_u64} exceeds u8::MAX"),
                })?;
            let bank_offset = required_u64(b_obj, "offset", target)?;
            let bank = if let Some(sectors_val) = b_obj.get("sectors") {
                parse_bank_sectors(bank_id, bank_offset, sectors_val, target)?
            } else {
                let page_size = required_u64(b_obj, "pageSize", target)?;
                let page_count_u64 = required_u64(b_obj, "pageCount", target)?;
                let page_count = u32::try_from(page_count_u64).map_err(|_| {
                    TargetError::InvalidFlashGeometry {
                        reason: format!("bank {bank_id} pageCount {page_count_u64} exceeds u32"),
                    }
                })?;
                FlashBank::try_uniform_pages(bank_id, bank_offset, page_size, page_count)?
            };
            banks.push(bank);
        }
        FlashGeometry::Banks(banks)
    } else if let Some(sectors_val) = flash_obj.get("sectors") {
        let sectors = parse_sector_list(sectors_val, target)?;
        FlashGeometry::VariableSectors(sectors)
    } else if let Some(page_size_val) = flash_obj.get("pageSize") {
        let page_size = page_size_val
            .as_u64()
            .ok_or_else(|| TargetError::MissingField {
                target: target.map(str::to_string),
                field: "flash.pageSize",
            })?;
        if page_size == 0 || !size.is_multiple_of(page_size) {
            return Err(TargetError::InvalidFlashGeometry {
                reason: format!(
                    "flash.size ({size}) is not an exact positive multiple of flash.pageSize ({page_size})"
                ),
            });
        }
        let page_count =
            u32::try_from(size / page_size).map_err(|_| TargetError::InvalidFlashGeometry {
                reason: "computed page_count exceeds u32::MAX".to_string(),
            })?;
        FlashGeometry::UniformPages {
            page_size,
            page_count,
        }
    } else {
        return Err(TargetError::MissingField {
            target: target.map(str::to_string),
            field: "flash.pageSize|sectors|banks",
        });
    };

    geometry.validate(Some(size))?;
    Ok(geometry)
}

fn parse_flash_alternate(
    alt_val: &Value,
    mode: FlashBankMode,
    field_name: &'static str,
    size: u64,
    target: Option<&str>,
) -> Result<FlashAlternateSpec, TargetError> {
    let alt_obj = alt_val
        .as_object()
        .ok_or_else(|| TargetError::MissingField {
            target: target.map(str::to_string),
            field: field_name,
        })?;
    let erase_unit_label = optional_str(alt_obj, "eraseUnit", target)?.map(str::to_string);
    let geometry = parse_flash_geometry_object(alt_obj, size, target)?;
    let guard_val = alt_obj
        .get("optionGuard")
        .filter(|v| !v.is_null())
        .ok_or_else(|| TargetError::MissingField {
            target: target.map(str::to_string),
            field: "flash.alternate.optionGuard",
        })?;
    let option_guard: FlashOptionGuard = serde_json::from_value(guard_val.clone())
        .map_err(|source| TargetError::Json { path: None, source })?;
    Ok(FlashAlternateSpec {
        mode,
        geometry,
        erase_unit_label,
        option_guard,
    })
}

fn parse_flash_spec(
    obj: &Map<String, Value>,
    target: Option<&str>,
) -> Result<ParsedFlashSpec, TargetError> {
    let flash_obj =
        obj.get("flash")
            .and_then(Value::as_object)
            .ok_or_else(|| TargetError::MissingField {
                target: target.map(str::to_string),
                field: "flash",
            })?;
    let base = required_u64(flash_obj, "base", target)?;
    let size = required_u64(flash_obj, "size", target)?;
    if size == 0 {
        return Err(TargetError::InvalidFlashGeometry {
            reason: "flash.size must be greater than zero".to_string(),
        });
    }
    let erase_unit_label = optional_str(flash_obj, "eraseUnit", target)?.map(str::to_string);
    let geometry = parse_flash_geometry_object(flash_obj, size, target)?;

    let option_guard = match flash_obj.get("optionGuard").filter(|v| !v.is_null()) {
        None => None,
        Some(v) => Some(
            serde_json::from_value::<FlashOptionGuard>(v.clone())
                .map_err(|source| TargetError::Json { path: None, source })?,
        ),
    };

    let single_alt = flash_obj
        .get("singleBankAlternate")
        .filter(|v| !v.is_null());
    let dual_alt = flash_obj.get("dualBankAlternate").filter(|v| !v.is_null());
    if single_alt.is_some() && dual_alt.is_some() {
        return Err(TargetError::InvalidFlashGeometry {
            reason: "flash cannot declare both singleBankAlternate and dualBankAlternate"
                .to_string(),
        });
    }
    let alternate = if let Some(val) = single_alt {
        Some(parse_flash_alternate(
            val,
            FlashBankMode::SingleBank,
            "flash.singleBankAlternate",
            size,
            target,
        )?)
    } else if let Some(val) = dual_alt {
        Some(parse_flash_alternate(
            val,
            FlashBankMode::DualBank,
            "flash.dualBankAlternate",
            size,
            target,
        )?)
    } else {
        None
    };

    Ok(ParsedFlashSpec {
        base,
        size,
        geometry,
        erase_unit_label,
        option_guard,
        alternate,
    })
}

fn parse_bank_sectors(
    bank_id: u8,
    bank_offset: u64,
    sectors_val: &Value,
    target: Option<&str>,
) -> Result<FlashBank, TargetError> {
    let arr = sectors_val
        .as_array()
        .ok_or_else(|| TargetError::MissingField {
            target: target.map(str::to_string),
            field: "flash.banks[].sectors",
        })?;
    if arr.first().is_some_and(Value::is_object) {
        let mut sectors = Vec::with_capacity(arr.len());
        for item in arr {
            let s: FlashSector = serde_json::from_value(item.clone())
                .map_err(|source| TargetError::Json { path: None, source })?;
            sectors.push(s);
        }
        FlashBank::try_new(bank_id, bank_offset, sectors)
    } else {
        let mut sizes = Vec::with_capacity(arr.len());
        for item in arr {
            let sz = item.as_u64().ok_or_else(|| TargetError::MissingField {
                target: target.map(str::to_string),
                field: "flash.banks[].sectors[]",
            })?;
            sizes.push(sz);
        }
        FlashBank::try_from_sector_sizes(bank_id, bank_offset, &sizes)
    }
}

fn parse_sector_list(
    sectors_val: &Value,
    target: Option<&str>,
) -> Result<Vec<FlashSector>, TargetError> {
    let arr = sectors_val
        .as_array()
        .ok_or_else(|| TargetError::MissingField {
            target: target.map(str::to_string),
            field: "flash.sectors",
        })?;
    if arr.is_empty() {
        return Err(TargetError::InvalidFlashGeometry {
            reason: "flash.sectors must not be empty".to_string(),
        });
    }
    if arr.first().is_some_and(Value::is_object) {
        let mut sectors = Vec::with_capacity(arr.len());
        for item in arr {
            let s: FlashSector = serde_json::from_value(item.clone())
                .map_err(|source| TargetError::Json { path: None, source })?;
            sectors.push(s);
        }
        Ok(sectors)
    } else {
        let mut sectors = Vec::with_capacity(arr.len());
        let mut offset = 0u64;
        for (idx, item) in arr.iter().enumerate() {
            let sz = item.as_u64().ok_or_else(|| TargetError::MissingField {
                target: target.map(str::to_string),
                field: "flash.sectors[]",
            })?;
            let index = u16::try_from(idx).map_err(|_| TargetError::InvalidFlashGeometry {
                reason: "sector count exceeds u16::MAX".to_string(),
            })?;
            sectors.push(FlashSector::try_new(index, offset, sz)?);
            offset = offset
                .checked_add(sz)
                .ok_or_else(|| TargetError::InvalidFlashGeometry {
                    reason: "flash.sectors sum overflows u64".to_string(),
                })?;
        }
        Ok(sectors)
    }
}

fn select_primary_ram(regions: &[MemoryRegion]) -> Option<&MemoryRegion> {
    regions
        .iter()
        .find(|r| r.kind() == MemoryKind::AxiSram)
        .or_else(|| regions.iter().find(|r| r.kind() == MemoryKind::MainRam))
}

fn parse_memory_regions(
    obj: &Map<String, Value>,
    flash_base: u64,
    flash_size: u64,
    target: Option<&str>,
) -> Result<Vec<MemoryRegion>, TargetError> {
    let ram_obj =
        obj.get("ram")
            .and_then(Value::as_object)
            .ok_or_else(|| TargetError::MissingField {
                target: target.map(str::to_string),
                field: "ram",
            })?;
    let ram_base = required_u64(ram_obj, "base", target)?;
    let ram_size = required_u64(ram_obj, "size", target)?;

    if let Some(regions_val) = obj.get("memoryRegions") {
        let arr = regions_val
            .as_array()
            .ok_or_else(|| TargetError::MissingField {
                target: target.map(str::to_string),
                field: "memoryRegions",
            })?;
        let mut regions = Vec::with_capacity(arr.len());
        for item in arr {
            let region: MemoryRegion = serde_json::from_value(item.clone())
                .map_err(|source| TargetError::Json { path: None, source })?;
            regions.push(region);
        }
        let primary_ram =
            select_primary_ram(&regions).ok_or_else(|| TargetError::IncompleteMemoryMap {
                target: target.unwrap_or("<unknown>").to_string(),
                reason: "memoryRegions must include MainRam or AxiSram",
            })?;
        if primary_ram.base() != ram_base || primary_ram.size() != ram_size {
            return Err(TargetError::InvalidFieldValue {
                target: target.map(str::to_string),
                field: "ram",
                detail: format!(
                    "ram [0x{ram_base:08x}, size={ram_size}) disagrees with primary RAM region `{}` [0x{:08x}, size={})",
                    primary_ram.name(),
                    primary_ram.base(),
                    primary_ram.size()
                ),
            });
        }
        return Ok(regions);
    }

    let mut regions = vec![
        MemoryRegion::try_new(
            MemoryKind::Flash,
            "FLASH".to_string(),
            flash_base,
            flash_size,
            MemoryCapabilities::FLASH_DEFAULT,
        )?,
        MemoryRegion::try_new(
            MemoryKind::MainRam,
            "SRAM".to_string(),
            ram_base,
            ram_size,
            MemoryCapabilities::MAIN_RAM_DEFAULT,
        )?,
    ];

    if let Some(ccm_val) = ram_obj.get("ccm").filter(|v| !v.is_null()) {
        let ccm_obj = ccm_val
            .as_object()
            .ok_or_else(|| TargetError::MissingField {
                target: target.map(str::to_string),
                field: "ram.ccm",
            })?;
        let ccm_base = required_u64(ccm_obj, "base", target)?;
        let ccm_size = required_u64(ccm_obj, "size", target)?;
        regions.push(MemoryRegion::try_new(
            MemoryKind::Ccm,
            "CCM".to_string(),
            ccm_base,
            ccm_size,
            MemoryCapabilities::DATA_RAM_NO_DMA,
        )?);
    }

    Ok(regions)
}

fn parse_identity_spec(
    obj: &Map<String, Value>,
    architecture: Architecture,
    target: Option<&str>,
) -> Result<IdentitySpec, TargetError> {
    if architecture == Architecture::KendryteK210 && !obj.contains_key("registers") {
        return IdentitySpec::try_new(0, 0, Vec::new(), None, None, None);
    }

    let device_id_u64 = required_u64(obj, "deviceId", target)?;
    let device_id = u32::try_from(device_id_u64).map_err(|_| TargetError::InvalidFieldValue {
        target: target.map(str::to_string),
        field: "deviceId",
        detail: format!("deviceId {device_id_u64} exceeds u32::MAX"),
    })?;

    let regs_obj = obj
        .get("registers")
        .and_then(Value::as_object)
        .ok_or_else(|| TargetError::MissingField {
            target: target.map(str::to_string),
            field: "registers",
        })?;
    let idcode_address = required_u64(regs_obj, "idcode", target)?;
    let flash_size_reg = match regs_obj.get("flashSize") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_u64().ok_or_else(|| TargetError::MissingField {
            target: target.map(str::to_string),
            field: "registers.flashSize",
        })?),
    };
    let uid_reg = match regs_obj.get("uid") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_u64().ok_or_else(|| TargetError::MissingField {
            target: target.map(str::to_string),
            field: "registers.uid",
        })?),
    };
    let rdp = match regs_obj.get("rdp") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            serde_json::from_value::<RdpSpec>(v.clone())
                .map_err(|source| TargetError::Json { path: None, source })?,
        ),
    };

    let mut compatible_ids = Vec::new();
    if let Some(compat_val) = obj.get("compatibleIds").filter(|v| !v.is_null()) {
        let arr = compat_val
            .as_array()
            .ok_or_else(|| TargetError::MissingField {
                target: target.map(str::to_string),
                field: "compatibleIds",
            })?;
        for item in arr {
            let entry: CompatibleId = serde_json::from_value(item.clone())
                .map_err(|source| TargetError::Json { path: None, source })?;
            compatible_ids.push(entry);
        }
    }

    IdentitySpec::try_new(
        idcode_address,
        device_id,
        compatible_ids,
        flash_size_reg,
        uid_reg,
        rdp,
    )
}

fn parse_debug_spec(
    obj: &Map<String, Value>,
    architecture: Architecture,
    target: Option<&str>,
) -> Result<(Option<DebugSpec>, Option<String>), TargetError> {
    let unavailable_reason = optional_str(obj, "debugUnavailableReason", target)?;
    if let Some(reason) = unavailable_reason
        && reason.trim().is_empty()
    {
        return Err(TargetError::InvalidDebugSpec {
            target: target.unwrap_or("<unknown>").to_string(),
            reason: "debugUnavailableReason must not be blank when provided",
        });
    }

    let Some(openocd_target) = optional_str(obj, "openocdTarget", target)? else {
        if let Some(reason) = unavailable_reason {
            return Ok((None, Some(reason.to_string())));
        }
        if matches!(architecture, Architecture::CortexM(_)) {
            return Err(TargetError::MissingField {
                target: target.map(str::to_string),
                field: "openocdTarget",
            });
        }
        return Ok((None, None));
    };

    if unavailable_reason.is_some() {
        return Err(TargetError::InvalidDebugSpec {
            target: target.unwrap_or(openocd_target).to_string(),
            reason: "openocdTarget and debugUnavailableReason are mutually exclusive",
        });
    }

    let (reset_mode, default_speed_khz) =
        if let Some(dbg_val) = obj.get("debug").filter(|v| !v.is_null()) {
            let dbg_obj = dbg_val
                .as_object()
                .ok_or_else(|| TargetError::MissingField {
                    target: target.map(str::to_string),
                    field: "debug",
                })?;
            let reset_mode = match dbg_obj.get("resetMode") {
                None | Some(Value::Null) => ResetMode::None,
                Some(v) => serde_json::from_value::<ResetMode>(v.clone())
                    .map_err(|source| TargetError::Json { path: None, source })?,
            };
            let speed = match dbg_obj.get("defaultSpeedKhz") {
                None | Some(Value::Null) => DEFAULT_SWD_SPEED_KHZ,
                Some(v) => {
                    let raw = v.as_u64().ok_or_else(|| TargetError::MissingField {
                        target: target.map(str::to_string),
                        field: "debug.defaultSpeedKhz",
                    })?;
                    u32::try_from(raw).map_err(|_| TargetError::InvalidFieldValue {
                        target: target.map(str::to_string),
                        field: "debug.defaultSpeedKhz",
                        detail: format!("speed {raw} exceeds u32::MAX"),
                    })?
                }
            };
            (reset_mode, speed)
        } else {
            (ResetMode::None, DEFAULT_SWD_SPEED_KHZ)
        };

    Ok((
        Some(DebugSpec::try_new(
            openocd_target.to_string(),
            reset_mode,
            default_speed_khz,
        )?),
        None,
    ))
}

fn parse_hal_pack_spec(
    obj: &Map<String, Value>,
    target: Option<&str>,
) -> Result<Option<HalPackSpec>, TargetError> {
    let Some(sdk_val) = obj.get("sdk").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let sdk_obj = sdk_val
        .as_object()
        .ok_or_else(|| TargetError::MissingField {
            target: target.map(str::to_string),
            field: "sdk",
        })?;
    let startup = required_str(obj, "startup", target)?.to_string();
    Ok(Some(HalPackSpec::try_new(
        required_str(sdk_obj, "id", target)?.to_string(),
        required_str(sdk_obj, "dir", target)?.to_string(),
        required_str(sdk_obj, "version", target)?.to_string(),
        startup,
    )?))
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<TargetSpec>();
};
