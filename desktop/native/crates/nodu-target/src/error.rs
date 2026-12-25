// SPDX-License-Identifier: MIT
//! Structured error types for target specification loading, invariant validation, and erase planning.

use std::path::PathBuf;

use thiserror::Error;

use crate::flash::FlashBankMode;
use crate::spec::{Architecture, FloatAbi, Fpu, TargetId};

/// Errors produced while loading, validating, or planning operations on a [`crate::TargetSpec`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum TargetError {
    /// Target identifier is empty, exceeds length limits, or contains path traversal / unsafe characters.
    #[error("invalid target id `{id}`: {reason}")]
    InvalidTargetId {
        /// Raw identifier string that failed validation.
        id: String,
        /// Explanation of which identifier rule was violated.
        reason: &'static str,
    },

    /// Reading a target directory or JSON definition from disk failed.
    #[error("failed to read target resource `{path}`")]
    Io {
        /// Filesystem path associated with the I/O failure.
        path: PathBuf,
        /// Underlying operating-system I/O error.
        #[source]
        source: std::io::Error,
    },

    /// Parsing or deserializing a target JSON payload failed.
    #[error("invalid target JSON{}", format_optional_path(path.as_ref()))]
    Json {
        /// Optional source file path when loaded from disk.
        path: Option<PathBuf>,
        /// Underlying `serde_json` parse or deserialization error.
        #[source]
        source: serde_json::Error,
    },

    /// Required field is missing or has an unexpected JSON value kind.
    #[error("missing or malformed field `{field}`{}", format_optional_target(target.as_deref()))]
    MissingField {
        /// Target identifier if already known when the field failed to parse.
        target: Option<String>,
        /// JSON field path that was missing or had the wrong type.
        field: &'static str,
    },

    /// Field value failed domain validation.
    #[error("invalid value for `{field}`{}: {detail}", format_optional_target(target.as_deref()))]
    InvalidFieldValue {
        /// Target identifier if already known when validation failed.
        target: Option<String>,
        /// Field path or logical attribute name.
        field: &'static str,
        /// Specific domain constraint that failed.
        detail: String,
    },

    /// CPU architecture, FPU hardware, or Float ABI form an invalid structural combination.
    #[error(
        "incompatible compile target ({architecture}, fpu={fpu}, float_abi={float_abi}): {detail}"
    )]
    IncompatibleCompileTarget {
        /// Declared target architecture.
        architecture: Architecture,
        /// Declared floating-point unit.
        fpu: Fpu,
        /// Declared floating-point calling convention.
        float_abi: FloatAbi,
        /// Explanation of the incompatibility.
        detail: String,
    },

    /// Compiler `cpu_flags` contain duplicate, missing, or conflicting architecture/FPU/ABI flags.
    #[error(
        "invalid compile flags for ({architecture}, fpu={fpu}, float_abi={float_abi}): {detail}"
    )]
    InvalidCompileFlags {
        /// Declared target architecture.
        architecture: Architecture,
        /// Declared floating-point unit.
        fpu: Fpu,
        /// Declared floating-point calling convention.
        float_abi: FloatAbi,
        /// Explanation of the flag conflict or mismatch.
        detail: String,
    },

    /// Target memory map is empty or lacks a mandatory Flash or primary RAM region.
    #[error("target `{target}` has an incomplete memory map: {reason}")]
    IncompleteMemoryMap {
        /// Target identifier.
        target: String,
        /// Missing mandatory region description.
        reason: &'static str,
    },

    /// Single memory region has zero size, empty name, or overflows 64-bit address arithmetic.
    #[error("invalid memory region `{name}` (base=0x{base:08x}, size={size}): {reason}")]
    InvalidMemoryRegion {
        /// Region name.
        name: String,
        /// Start address of the region.
        base: u64,
        /// Byte length of the region.
        size: u64,
        /// Specific invariant violation.
        reason: &'static str,
    },

    /// Two memory regions overlap in physical address space.
    #[error(
        "overlapping memory regions `{first}` [0x{first_base:08x}, 0x{first_end:08x}) and `{second}` [0x{second_base:08x}, 0x{second_end:08x})"
    )]
    OverlappingMemoryRegions {
        /// First overlapping region name.
        first: String,
        /// Start address of the first region.
        first_base: u64,
        /// Exclusive end address of the first region.
        first_end: u64,
        /// Second overlapping region name.
        second: String,
        /// Start address of the second region.
        second_base: u64,
        /// Exclusive end address of the second region.
        second_end: u64,
    },

    /// Flash page, sector, or bank layout is empty, non-contiguous, or disagrees with `flash_size`.
    #[error("invalid flash geometry: {reason}")]
    InvalidFlashGeometry {
        /// Explanation of the Flash geometry defect.
        reason: String,
    },

    /// Target does not support switching to the requested [`FlashBankMode`].
    #[error("target `{target}` does not support `{requested}` flash bank mode")]
    UnsupportedFlashBankMode {
        /// Target identifier.
        target: String,
        /// Requested bank organization mode.
        requested: FlashBankMode,
    },

    /// OpenOCD debug specification contains unsafe script path characters or zero adapter speed.
    #[error("invalid debug specification (`{target}`): {reason}")]
    InvalidDebugSpec {
        /// Raw `openocd_target` string or target name.
        target: String,
        /// Security or invariant violation description.
        reason: &'static str,
    },

    /// Registering a target failed because its [`TargetId`] is already present in the registry.
    #[error("duplicate target id `{id}` in registry")]
    DuplicateTarget {
        /// Duplicate target identifier.
        id: TargetId,
    },

    /// Requested target identifier does not exist in the registry.
    #[error("unknown target `{id}`")]
    UnknownTarget {
        /// Requested target identifier.
        id: String,
    },

    /// Requested tail reservation exceeds erasable tail capacity or leaves no space for firmware.
    #[error(
        "tail reservation of {requested_kib} KiB is out of bounds for `{target}` ({flash_bytes} bytes flash): {reason}"
    )]
    ReserveOutOfBounds {
        /// Target identifier.
        target: String,
        /// Requested tail reservation in KiB.
        requested_kib: u64,
        /// Total Flash size in bytes.
        flash_bytes: u64,
        /// Reason the reservation cannot be satisfied.
        reason: String,
    },

    /// Firmware image or erase range exceeds usable Flash capacity.
    #[error(
        "image of {image_bytes} bytes exceeds usable flash limit of {limit_bytes} bytes on `{target}`"
    )]
    ImageTooLarge {
        /// Target identifier.
        target: String,
        /// Firmware image length in bytes.
        image_bytes: u64,
        /// Usable Flash limit in bytes.
        limit_bytes: u64,
    },
}

fn format_optional_path(path: Option<&PathBuf>) -> String {
    match path {
        Some(p) => format!(" in `{}`", p.display()),
        None => String::new(),
    }
}

fn format_optional_target(target: Option<&str>) -> String {
    match target {
        Some(id) => format!(" on target `{id}`"),
        None => String::new(),
    }
}

const _: () = {
    const fn assert_error_bounds<T: std::error::Error + Send + Sync + 'static>() {}
    assert_error_bounds::<TargetError>();
};
