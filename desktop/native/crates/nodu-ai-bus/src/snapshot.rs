// SPDX-License-Identifier: MIT
//! Freshness-aware hardware-in-the-loop debug context snapshots and bounded C AST directory scanning.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};

use nodu_tutor::{
    FunctionSpan, MAX_INSPECT_SOURCE_BYTES, SourceStructureSummary, SourceSyntaxStatus,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::error::BusError;
use crate::untrusted::UntrustedText;

/// Current wire schema version for [`HardwareDebugSnapshot`].
pub const SNAPSHOT_SCHEMA_VERSION: u32 = 1;

/// Maximum number of `.c` and `.h` files inspected when scanning a project directory.
pub const MAX_SCANNED_SOURCE_FILES: usize = 32;

/// Maximum directory recursion depth permitted during C source scanning.
const MAX_SCAN_DEPTH: usize = 16;

/// Directories skipped automatically when scanning a project workspace for C sources.
const IGNORED_SCAN_DIRS: [&str; 8] = [
    ".git",
    ".nodu",
    ".cache",
    ".theia",
    ".vscode",
    "build",
    "CMakeFiles",
    "target",
];

/// Current operating state of the physical SWD/JTAG debug probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ProbeOperatingMode {
    /// Probe is idle with no active debug or flash session.
    #[default]
    Idle,
    /// Non-halting SWD/RTT observation is reading memory while the target CPU runs freely.
    NonHaltingObserve,
    /// Exclusive halting GDB/OpenOCD session owns the probe.
    HaltingDebug,
    /// Destructive Flash erase/program/verify cycle is active.
    Flashing,
}

/// Build artifact freshness relative to current project source and configuration files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum FreshnessState {
    /// Built ELF/binary matches current source and configuration inputs (`buildStale == false`).
    Fresh,
    /// Source or configuration files changed after the last successful build (`buildStale == true`).
    StaleInputs,
    /// Project has no completed build artifact yet.
    #[default]
    NoBuild,
    /// Project has not been trusted by the user; build hooks and hardware writes are disabled.
    UntrustedProject,
}

/// Named physical memory region in a [`TargetSummary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryRegionSummary {
    /// Region identifier (for example `"FLASH"`, `"RAM"`, `"DTCM"`, `"CCMRAM"`).
    pub name: String,
    /// Base physical address in target memory space.
    pub base_address: u64,
    /// Region capacity in bytes.
    pub size_bytes: u64,
}

/// Value-type summary of the project's configured MCU/board target.
///
/// Decoupled from `nodu-target` internal representations so downstream sidecars can project any
/// validated `TargetSpec` in a single conversion step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TargetSummary {
    /// Canonical chip identifier (for example `"STM32F103C8Tx"`, `"GD32F303CCTx"`, `"K210"`).
    pub chip_id: String,
    /// Target family label (for example `"STM32F1"`, `"STM32H7"`, `"GD32F3"`, `"K210"`).
    pub family: String,
    /// CPU core or ISA label (for example `"cortex-m3"`, `"cortex-m7"`, `"riscv64"`).
    pub architecture: String,
    /// Optional board preset identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_id: Option<String>,
    /// Total addressable Flash capacity in bytes.
    pub flash_bytes: u64,
    /// Total primary SRAM capacity in bytes.
    pub ram_bytes: u64,
    /// Tail Flash reservation in bytes (for example Nodu metadata/bridge sector reservation).
    #[serde(default)]
    pub reserved_flash_bytes: u64,
    /// Declared memory regions in target address order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub memory_regions: Vec<MemoryRegionSummary>,
}

impl TargetSummary {
    /// Projects a validated [`nodu_target::TargetSpec`] into a [`TargetSummary`].
    #[must_use]
    pub fn from_target_spec(
        spec: &nodu_target::TargetSpec,
        board_id: Option<String>,
        reserved_flash_bytes: u64,
    ) -> Self {
        let architecture = match spec.compile().architecture() {
            nodu_target::Architecture::CortexM(core) => core.to_string().to_ascii_lowercase(),
            nodu_target::Architecture::KendryteK210 => "riscv64".to_owned(),
            other => other.to_string(),
        };
        let memory_regions = spec
            .memory()
            .iter()
            .map(|region| MemoryRegionSummary {
                name: region.name().to_owned(),
                base_address: region.base(),
                size_bytes: region.size(),
            })
            .collect();
        Self {
            chip_id: spec.id().as_str().to_owned(),
            family: spec.family().to_string(),
            architecture,
            board_id,
            flash_bytes: spec.flash_size(),
            ram_bytes: spec.main_ram().size(),
            reserved_flash_bytes,
            memory_regions,
        }
    }
}

/// Summary of the most recent compiled firmware artifact, memory occupancy, and diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactSummary {
    /// Active build preset name (for example `"debug"` or `"release"`).
    pub preset: String,
    /// Hex SHA-256 bundle identifier of the compiled ELF/image, if available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_digest: Option<String>,
    /// Flash bytes consumed by firmware sections.
    pub flash_used_bytes: u64,
    /// Remaining usable Flash bytes after firmware and reserved-tail deductions.
    pub flash_free_bytes: u64,
    /// Remaining headroom before encroaching on the reserved Flash tail region.
    #[serde(default)]
    pub reserved_flash_headroom_bytes: u64,
    /// Static RAM bytes consumed by `.data`, `.bss`, and static buffers.
    pub ram_used_bytes: u64,
    /// Remaining static RAM bytes available for stack/heap.
    pub ram_free_bytes: u64,
    /// Error diagnostic count from the latest build attempt.
    #[serde(default)]
    pub error_count: usize,
    /// Warning diagnostic count from the latest build attempt.
    #[serde(default)]
    pub warning_count: usize,
    /// Bounded untrusted compiler or build-hook diagnostic excerpts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_diagnostics: Vec<UntrustedText>,
}

/// Syntax parse classification of an inspected C/H file, mirroring [`SourceSyntaxStatus`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum AstSyntaxStatus {
    /// Parsed within budget with zero syntax errors.
    Valid,
    /// Parsed within budget with one or more syntax or file-scope errors.
    SyntaxError,
    /// Exceeded byte, NUL, parse timeout, or AST node budgets.
    BudgetExceeded,
}

impl From<SourceSyntaxStatus> for AstSyntaxStatus {
    fn from(status: SourceSyntaxStatus) -> Self {
        match status {
            SourceSyntaxStatus::Valid => Self::Valid,
            SourceSyntaxStatus::SyntaxError => Self::SyntaxError,
            SourceSyntaxStatus::BudgetExceeded => Self::BudgetExceeded,
        }
    }
}

/// 1-based line span of a C function definition, mirroring [`FunctionSpan`] with `JsonSchema`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AstFunctionSpan {
    /// C identifier of the defined function.
    pub name: String,
    /// 1-based starting line of the function definition.
    pub start_line: usize,
    /// 1-based inclusive ending line of the function definition.
    pub end_line: usize,
}

impl From<FunctionSpan> for AstFunctionSpan {
    fn from(span: FunctionSpan) -> Self {
        Self {
            name: span.name,
            start_line: span.start_line,
            end_line: span.end_line,
        }
    }
}

/// `tree-sitter` C AST structure and syntax health summary for a single source or header file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FileAstSummary {
    /// Forward-slash relative path from the scanned directory (or `"<inline>"` for snippet checks).
    pub relative_path: String,
    /// Lowercase hex SHA-256 digest of the source bytes.
    pub source_digest: String,
    /// Size of the source buffer in bytes.
    pub byte_len: usize,
    /// Number of lines in the source buffer.
    pub line_count: usize,
    /// Parse health classification.
    pub status: AstSyntaxStatus,
    /// `true` when syntax error nodes, missing tokens, or invalid top-level statements exist.
    pub has_syntax_errors: bool,
    /// Sorted, deduplicated 1-based line numbers containing syntax errors.
    pub error_lines: Vec<usize>,
    /// Function names defined in the translation unit, in source order.
    pub functions: Vec<String>,
    /// Detailed 1-based line spans for each defined function.
    pub function_spans: Vec<AstFunctionSpan>,
    /// Count of `#include` directives in the file.
    pub include_count: usize,
}

impl FileAstSummary {
    /// Converts a [`nodu_tutor::SourceStructureSummary`] into a [`FileAstSummary`] labeled with `relative_path`.
    #[must_use]
    pub fn from_tutor_summary(
        relative_path: impl Into<String>,
        summary: SourceStructureSummary,
    ) -> Self {
        Self {
            relative_path: relative_path.into(),
            source_digest: summary.source_digest,
            byte_len: summary.byte_len,
            line_count: summary.line_count,
            status: AstSyntaxStatus::from(summary.status),
            has_syntax_errors: summary.has_syntax_errors,
            error_lines: summary.error_lines,
            functions: summary.functions,
            function_spans: summary
                .function_spans
                .into_iter()
                .map(AstFunctionSpan::from)
                .collect(),
            include_count: summary.include_count,
        }
    }
}

/// Aggregated C/H AST health across a project's source tree.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CSourceHealth {
    /// Per-file AST summaries sorted lexicographically by `relative_path`.
    pub files: Vec<FileAstSummary>,
    /// Number of `.c`/`.h` files inspected (capped at [`MAX_SCANNED_SOURCE_FILES`]).
    pub inspected_file_count: usize,
    /// Number of additional `.c`/`.h` candidate files skipped due to the 32-file cap.
    pub truncated_file_count: usize,
    /// Number of candidate files skipped because their size exceeded [`MAX_INSPECT_SOURCE_BYTES`] or UTF-8 decoding failed.
    pub skipped_oversized_or_binary_count: usize,
    /// Number of inspected files containing syntax errors.
    pub files_with_syntax_errors: usize,
    /// Sorted, deduplicated union of C function names defined across all inspected files.
    pub defined_functions: Vec<String>,
}

impl CSourceHealth {
    /// Scans `source_dir` for `.c` and `.h` files and summarizes their C AST structure via [`nodu_tutor::inspect_c_source`].
    ///
    /// Enforces a strict ceiling of [`MAX_SCANNED_SOURCE_FILES`] (32) inspected files, caps
    /// per-file reads at [`MAX_INSPECT_SOURCE_BYTES`] (256 KiB), and fails closed if `source_dir`
    /// or any traversed entry is a symbolic link.
    ///
    /// # Errors
    ///
    /// Returns [`BusError::SnapshotScan`] if `source_dir` does not exist, is not a directory,
    /// cannot be read, or contains any symbolic link.
    pub fn scan_directory(source_dir: impl AsRef<Path>) -> Result<Self, BusError> {
        let root = source_dir.as_ref();
        let root_meta = fs::symlink_metadata(root).map_err(|err| {
            BusError::snapshot_scan(
                Some(root.to_path_buf()),
                "unable to stat C source directory",
                Some(err),
            )
        })?;
        if root_meta.file_type().is_symlink() {
            return Err(BusError::snapshot_scan(
                Some(root.to_path_buf()),
                "refusing symbolic link as C source root",
                None,
            ));
        }
        if !root_meta.is_dir() {
            return Err(BusError::snapshot_scan(
                Some(root.to_path_buf()),
                "C source root is not a directory",
                None,
            ));
        }

        let mut candidates: Vec<(String, PathBuf)> = Vec::new();
        collect_c_candidates(root, root, 0, &mut candidates)?;
        candidates.sort_by(|a, b| a.0.cmp(&b.0));

        let mut files = Vec::with_capacity(candidates.len().min(MAX_SCANNED_SOURCE_FILES));
        let mut truncated_file_count = 0usize;
        let mut skipped_oversized_or_binary_count = 0usize;
        let mut files_with_syntax_errors = 0usize;
        let mut all_functions = BTreeSet::new();

        for (rel_path, full_path) in candidates {
            if files.len() >= MAX_SCANNED_SOURCE_FILES {
                truncated_file_count += 1;
                continue;
            }
            let Some(source) = read_bounded_c_file(&full_path)? else {
                skipped_oversized_or_binary_count += 1;
                continue;
            };
            let summary = nodu_tutor::inspect_c_source(&source);
            let file_summary = FileAstSummary::from_tutor_summary(rel_path, summary);
            if file_summary.has_syntax_errors {
                files_with_syntax_errors += 1;
            }
            for func in &file_summary.functions {
                all_functions.insert(func.clone());
            }
            files.push(file_summary);
        }

        let inspected_file_count = files.len();
        Ok(Self {
            files,
            inspected_file_count,
            truncated_file_count,
            skipped_oversized_or_binary_count,
            files_with_syntax_errors,
            defined_functions: all_functions.into_iter().collect(),
        })
    }
}

/// Inspects a single controlled relative `.c`/`.h` file inside `project_root`, rejecting path
/// traversal, symlinks, and files larger than [`MAX_INSPECT_SOURCE_BYTES`].
///
/// # Errors
///
/// Returns [`BusError::InvalidArguments`] for absolute or parent-traversal paths,
/// [`BusError::SnapshotScan`] for symlinks or unreadable files, or [`BusError::InvalidArguments`]
/// when the file exceeds [`MAX_INSPECT_SOURCE_BYTES`] or is not valid UTF-8.
pub(crate) fn inspect_controlled_project_file(
    project_root: &Path,
    relative_file: &str,
    tool_name: &str,
) -> Result<FileAstSummary, BusError> {
    if relative_file.trim().is_empty() {
        return Err(BusError::invalid_arguments(
            tool_name,
            "file path must not be empty",
        ));
    }
    let rel_path = Path::new(relative_file);
    if rel_path.is_absolute() {
        return Err(BusError::invalid_arguments(
            tool_name,
            "file path must be relative to the controlled project root",
        ));
    }

    let root_meta = fs::symlink_metadata(project_root).map_err(|err| {
        BusError::snapshot_scan(
            Some(project_root.to_path_buf()),
            "unable to stat controlled project root",
            Some(err),
        )
    })?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Err(BusError::snapshot_scan(
            Some(project_root.to_path_buf()),
            "controlled project root must be a real directory, not a symlink",
            None,
        ));
    }

    let mut cursor = project_root.to_path_buf();
    let mut normalized_parts = Vec::new();
    for component in rel_path.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => {
                cursor.push(part);
                let meta = fs::symlink_metadata(&cursor).map_err(|err| {
                    BusError::snapshot_scan(
                        Some(cursor.clone()),
                        "unable to stat project source path",
                        Some(err),
                    )
                })?;
                if meta.file_type().is_symlink() {
                    return Err(BusError::snapshot_scan(
                        Some(cursor),
                        "refusing symbolic link inside project source path",
                        None,
                    ));
                }
                normalized_parts.push(part.to_string_lossy().into_owned());
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(BusError::invalid_arguments(
                    tool_name,
                    "file path must not contain `..` or root prefixes",
                ));
            }
        }
    }

    if normalized_parts.is_empty() {
        return Err(BusError::invalid_arguments(
            tool_name,
            "file path must name a file inside the project",
        ));
    }

    let meta = fs::symlink_metadata(&cursor).map_err(|err| {
        BusError::snapshot_scan(
            Some(cursor.clone()),
            "unable to stat target C source file",
            Some(err),
        )
    })?;
    if !meta.is_file() {
        return Err(BusError::invalid_arguments(
            tool_name,
            "target path is not a regular file",
        ));
    }

    let Some(source) = read_bounded_c_file(&cursor)? else {
        return Err(BusError::invalid_arguments(
            tool_name,
            format!(
                "file exceeds maximum inspectable C source size ({MAX_INSPECT_SOURCE_BYTES} bytes) or is not valid UTF-8"
            ),
        ));
    };

    let normalized_rel = normalized_parts.join("/");
    let summary = nodu_tutor::inspect_c_source(&source);
    Ok(FileAstSummary::from_tutor_summary(normalized_rel, summary))
}

fn collect_c_candidates(
    root: &Path,
    dir: &Path,
    depth: usize,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<(), BusError> {
    if depth > MAX_SCAN_DEPTH {
        return Ok(());
    }
    let entries = fs::read_dir(dir).map_err(|err| {
        BusError::snapshot_scan(
            Some(dir.to_path_buf()),
            "unable to list directory during C source scan",
            Some(err),
        )
    })?;

    let mut dir_entries = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|err| {
            BusError::snapshot_scan(
                Some(dir.to_path_buf()),
                "unable to read directory entry during C source scan",
                Some(err),
            )
        })?;
        dir_entries.push(entry);
    }
    dir_entries.sort_by_key(fs::DirEntry::file_name);

    for entry in dir_entries {
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|err| {
            BusError::snapshot_scan(
                Some(path.clone()),
                "unable to stat entry during C source scan",
                Some(err),
            )
        })?;
        if meta.file_type().is_symlink() {
            return Err(BusError::snapshot_scan(
                Some(path),
                "refusing symbolic link inside scanned C source tree",
                None,
            ));
        }
        let file_name = entry.file_name();
        let name_str = file_name.to_string_lossy();
        if meta.is_dir() {
            if IGNORED_SCAN_DIRS.contains(&name_str.as_ref()) {
                continue;
            }
            collect_c_candidates(root, &path, depth + 1, out)?;
        } else if meta.is_file() && is_c_or_header_extension(&path) {
            let rel = relative_forward_slash(root, &path)?;
            out.push((rel, path));
        }
    }
    Ok(())
}

fn is_c_or_header_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("c") || ext.eq_ignore_ascii_case("h"))
}

fn relative_forward_slash(root: &Path, path: &Path) -> Result<String, BusError> {
    let stripped = path.strip_prefix(root).map_err(|_| {
        BusError::snapshot_scan(
            Some(path.to_path_buf()),
            "scanned path escaped source root prefix",
            None,
        )
    })?;
    let parts: Vec<String> = stripped
        .components()
        .filter_map(|c| match c {
            Component::Normal(os) => Some(os.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    Ok(parts.join("/"))
}

/// Reads a regular file up to `MAX_INSPECT_SOURCE_BYTES`, returning `Ok(None)` if oversized or non-UTF-8.
fn read_bounded_c_file(path: &Path) -> Result<Option<String>, BusError> {
    let meta = fs::symlink_metadata(path).map_err(|err| {
        BusError::snapshot_scan(
            Some(path.to_path_buf()),
            "unable to stat C source file",
            Some(err),
        )
    })?;
    if meta.file_type().is_symlink() {
        return Err(BusError::snapshot_scan(
            Some(path.to_path_buf()),
            "refusing symbolic link for C source file",
            None,
        ));
    }
    let Ok(byte_len) = usize::try_from(meta.len()) else {
        return Ok(None);
    };
    if byte_len > MAX_INSPECT_SOURCE_BYTES {
        return Ok(None);
    }

    let file = File::open(path).map_err(|err| {
        BusError::snapshot_scan(
            Some(path.to_path_buf()),
            "unable to open C source file",
            Some(err),
        )
    })?;
    let max_read = u64::try_from(MAX_INSPECT_SOURCE_BYTES)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let mut buf = Vec::with_capacity(byte_len);
    file.take(max_read).read_to_end(&mut buf).map_err(|err| {
        BusError::snapshot_scan(
            Some(path.to_path_buf()),
            "unable to read C source file",
            Some(err),
        )
    })?;
    if buf.len() > MAX_INSPECT_SOURCE_BYTES {
        return Ok(None);
    }
    Ok(String::from_utf8(buf).ok())
}

/// Connection state of the project's serial or SEGGER RTT monitor stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MonitorConnectionState {
    /// No active serial or RTT monitor subscription.
    #[default]
    Disconnected,
    /// Monitor subscription is open in read-only observer mode.
    Observing,
    /// Monitor subscription is open and holds transmit ownership.
    Controlling,
}

/// Summary of active serial or SEGGER RTT monitor state included in [`HardwareDebugSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MonitorSessionSummary {
    /// Current connection/ownership state.
    pub state: MonitorConnectionState,
    /// Active channel kind (`"serial"` or `"rtt"`) when connected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
    /// Port path or RTT channel label when connected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// Bytes currently buffered in the monitor log window.
    #[serde(default)]
    pub buffered_bytes: usize,
    /// Optional bounded tail of recent serial/RTT output, isolated as [`UntrustedText`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recent_output: Option<UntrustedText>,
}

/// Unified, read-only, freshness-aware hardware-in-the-loop debug context snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[must_use]
pub struct HardwareDebugSnapshot {
    /// Snapshot wire schema version ([`SNAPSHOT_SCHEMA_VERSION`]).
    pub schema_version: u32,
    /// Target MCU and memory region facts.
    pub target: TargetSummary,
    /// Build artifact freshness state (`buildStale` tracking).
    pub freshness: FreshnessState,
    /// Current physical debug probe operating mode.
    pub probe_mode: ProbeOperatingMode,
    /// Latest compiled firmware occupancy and bounded diagnostics, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<ArtifactSummary>,
    /// `tree-sitter` C AST health across the project's source files.
    pub source_health: CSourceHealth,
    /// Serial / SEGGER RTT monitor session summary.
    #[serde(default)]
    pub monitor: MonitorSessionSummary,
}

impl HardwareDebugSnapshot {
    /// Creates a new [`HardwareDebugSnapshot`] with [`SNAPSHOT_SCHEMA_VERSION`].
    pub fn new(
        target: TargetSummary,
        freshness: FreshnessState,
        probe_mode: ProbeOperatingMode,
        source_health: CSourceHealth,
    ) -> Self {
        Self {
            schema_version: SNAPSHOT_SCHEMA_VERSION,
            target,
            freshness,
            probe_mode,
            artifact: None,
            source_health,
            monitor: MonitorSessionSummary::default(),
        }
    }

    /// Attaches compiled [`ArtifactSummary`] metadata to this snapshot.
    pub fn with_artifact(mut self, artifact: ArtifactSummary) -> Self {
        self.artifact = Some(artifact);
        self
    }

    /// Attaches [`MonitorSessionSummary`] state to this snapshot.
    pub fn with_monitor(mut self, monitor: MonitorSessionSummary) -> Self {
        self.monitor = monitor;
        self
    }

    /// Computes a deterministic 64-character lowercase hex SHA-256 digest of the canonical snapshot JSON.
    ///
    /// # Panics
    ///
    /// Panics only if internal JSON serialization of [`HardwareDebugSnapshot`] violates its
    /// infallible structural invariant.
    #[must_use]
    pub fn snapshot_digest(&self) -> String {
        let value =
            serde_json::to_value(self).expect("snapshot sub-component serialization is infallible");
        let canonical = canonicalize_json(value);
        let bytes = serde_json::to_vec(&canonical)
            .expect("canonical snapshot JSON serialization is infallible");
        format!("{:x}", Sha256::digest(&bytes))
    }
}

fn canonicalize_json(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map
                .into_iter()
                .map(|(k, v)| (k, canonicalize_json(v)))
                .collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            let mut sorted = Map::with_capacity(entries.len());
            for (k, v) in entries {
                sorted.insert(k, v);
            }
            Value::Object(sorted)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(canonicalize_json).collect()),
        other => other,
    }
}
