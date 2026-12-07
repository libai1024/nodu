// SPDX-License-Identifier: MIT
//! Non-halting observation of a running Cortex-M target through OpenOCD.
//!
//! - [`Firmware`]: `firmware.elf` symbols, sections, load image and DWARF type layouts.
//! - [`Expression`] / [`expr::plan`]: watch expressions to addresses and types.
//! - [`value`]: target bytes to JSON (contracts §3.2) and scalar JSON to bytes.
//! - [`Session`]: OpenOCD process plus Tcl client — memory, expressions, scalar
//!   writes, Flash verification, framebuffers and RTT. Only whitelisted
//!   commands reach OpenOCD ([`tcl::check_command`], [`openocd::check_config`]).
//! - [`framebuffer`]: `ssd1306`, `ssd1306-col`, `mono-hmsb`, `rgb565`, `rgb565-be` to PNG.

pub mod dwarf;
pub mod elf;
pub mod error;
pub mod expr;
pub mod framebuffer;
pub mod memory;
#[cfg(any(test, feature = "mock"))]
pub mod mock;
pub mod openocd;
pub mod png;
pub mod program;
pub mod rtt;
pub mod session;
pub mod tcl;
pub mod types;
pub mod value;

pub use elf::{Firmware, SymbolInfo};
pub use error::{ProbeError, Result, code};
pub use expr::{Expression, Plan, Target};
pub use framebuffer::{Bitmap, Format, Frame, FramebufferSpec};
pub use memory::{MemoryMap, Region};
pub use openocd::Launch;
pub use program::{Program, Variable};
pub use rtt::{RttBuffer, RttChannel, RttControlBlock, RttOptions};
pub use session::{ExpressionValue, Session, SessionOptions, Verification, WriteOutcome};
pub use tcl::{RttChannelInfo, RttChannels, TclClient};
pub use types::{Type, TypeId, TypeTable};

#[cfg(test)]
mod tests;
