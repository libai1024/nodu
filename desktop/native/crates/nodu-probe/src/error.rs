// SPDX-License-Identifier: MIT
//! Errors with stable `code` strings (contracts §3.2) and Chinese messages.

use std::fmt;

use serde_json::Value;

/// Stable error codes. The sidecar forwards them unchanged.
pub mod code {
    /// The expression names no variable in the firmware's debug information.
    pub const NO_SYMBOL: &str = "noSymbol";
    /// Syntax error, unknown member, out-of-range index or unsupported access.
    pub const BAD_EXPRESSION: &str = "badExpression";
    /// A pointer target or write lies outside the configured RAM.
    pub const NOT_IN_RAM: &str = "notInRam";
    /// The firmware or target cannot be observed (no DWARF, not ARM, value too large).
    pub const OBSERVE_UNSUPPORTED: &str = "observeUnsupported";
    /// RAM contains no RTT control block.
    pub const RTT_NOT_FOUND: &str = "rttNotFound";
    /// The ELF file is unreadable or not a 32-bit little-endian ARM image.
    pub const BAD_ELF: &str = "badElf";
    /// A value cannot be encoded for the target type.
    pub const BAD_VALUE: &str = "badValue";
    /// Framebuffer geometry or format is invalid.
    pub const BAD_FRAMEBUFFER: &str = "badFramebuffer";
    /// A command outside the observation whitelist (contracts §6.1) was refused.
    pub const COMMAND_REJECTED: &str = "commandRejected";
    /// OpenOCD could not be started.
    pub const TOOL_START: &str = "toolStart";
    /// OpenOCD exited.
    pub const PROCESS_EXITED: &str = "processExited";
    /// OpenOCD reported that no debug probe could be opened.
    pub const NO_PROBE: &str = "noProbe";
    /// Another program holds the debug probe.
    pub const PROBE_BUSY: &str = "probeBusy";
    /// The probe is connected but the target does not answer (same code as the sidecar).
    pub const NO_TARGET: &str = "noTarget";
    /// The probe reports a target voltage near 0 V.
    pub const NO_POWER: &str = "noPower";
    /// The Tcl connection closed.
    pub const DISCONNECTED: &str = "disconnected";
    /// OpenOCD did not answer in time.
    pub const TIMEOUT: &str = "timeout";
    /// A memory read failed on the target.
    pub const READ_FAILED: &str = "readFailed";
    /// A memory write failed on the target.
    pub const WRITE_FAILED: &str = "writeFailed";
    /// OpenOCD sent a reply this crate cannot parse.
    pub const BAD_REPLY: &str = "badReply";
    /// Local I/O failure.
    pub const IO: &str = "io";
}

/// A failure with a stable `code`, a Chinese `message` and optional `detail`.
#[derive(Debug, Clone, PartialEq)]
pub struct ProbeError {
    pub code: &'static str,
    pub message: String,
    pub detail: Option<Value>,
}

impl ProbeError {
    #[must_use]
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            detail: None,
        }
    }

    #[must_use]
    pub fn with_detail(mut self, detail: Value) -> Self {
        self.detail = Some(detail);
        self
    }

    pub(crate) fn io(context: &str, error: &std::io::Error) -> Self {
        Self::new(code::IO, format!("{context}：{error}"))
    }

    pub(crate) fn expression(message: impl Into<String>) -> Self {
        Self::new(code::BAD_EXPRESSION, message)
    }
}

impl fmt::Display for ProbeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ProbeError {}

pub type Result<T, E = ProbeError> = std::result::Result<T, E>;
