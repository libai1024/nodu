// SPDX-License-Identifier: MIT
//! Strongly-typed multi-chip target specifications, memory layouts, Flash geometries, and erase planning for Nodu.
//!
//! All chip and SoC definitions are validated once at load time into [`TargetSpec`] values:
//! - CPU/FPU/Float-ABI compatibility via [`CompileTarget`], [`Architecture`], [`Fpu`], and [`FloatAbi`].
//! - Non-empty, non-overlapping multi-domain memory maps via [`MemoryRegion`] and [`MemoryCapabilities`].
//! - Uniform pages, variable sectors, and multi-bank Flash erase layouts via [`FlashGeometry`],
//!   [`ReserveLayout`], and [`ErasePlan`].
//! - Silicon IDCODE, UID, RDP, and evidenced compatibility rules via [`IdentitySpec`] and [`CompatibleId`].
//! - Safe OpenOCD relative script paths and reset strategies via [`DebugSpec`] and [`ResetMode`].
//!
//! # Examples
//!
//! ```
//! use nodu_target::{kendryte_k210, TargetRegistry};
//!
//! # fn main() -> Result<(), nodu_target::TargetError> {
//! let registry = TargetRegistry::with_builtins();
//! let k210 = registry.get("K210")?;
//! assert_eq!(k210, &kendryte_k210());
//!
//! let reserve = k210.reserve_layout(64)?;
//! let plan = k210.erase_plan(12_000, Some(reserve.usable_bytes()))?;
//! assert!(plan.covered_bytes() >= 12_000);
//! assert!(plan.covered_bytes() <= reserve.usable_bytes());
//! # Ok(())
//! # }
//! ```

#![warn(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::needless_pass_by_value,
    clippy::struct_excessive_bools
)]

mod builtin;
mod catalog;
mod error;
mod flash;
mod identity;
mod memory;
mod spec;

pub use builtin::{K210_ALIAS_ID, K210_TARGET_ID, kendryte_k210};
pub use catalog::TargetRegistry;
pub use error::TargetError;
pub use flash::{
    ErasePlan, EraseUnitKind, EraseUnitRef, FlashBank, FlashBankMode, FlashGeometry,
    FlashOptionGuard, FlashSector, ReserveLayout,
};
pub use identity::{CompatibleId, IdentitySpec, RdpSpec};
pub use memory::{AccessFlags, MemoryCapabilities, MemoryKind, MemoryRegion};
pub use spec::{
    Architecture, BootUartSpec, CompileTarget, CortexCore, DebugSpec, FloatAbi, Fpu, HalPackSpec,
    ResetMode, TargetFamily, TargetId, TargetMetadata, TargetSpec, TargetSpecParams, Vendor,
};
