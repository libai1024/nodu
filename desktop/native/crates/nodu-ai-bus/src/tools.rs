// SPDX-License-Identifier: MIT
//! Strongly typed `schemars`-backed hardware-in-the-loop tool catalog and capability-guarded [`ToolBus`].

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File};
use std::future::Future;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, RwLock};

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::BusError;
use crate::policy::{
    ApprovalDecision, ApprovalPolicy, ApprovalRequest, CapabilitySet, OperationClass,
    StaticCapabilityPolicy,
};
use crate::snapshot::{
    ArtifactSummary, CSourceHealth, FileAstSummary, FreshnessState, HardwareDebugSnapshot,
    MAX_SCANNED_SOURCE_FILES, ProbeOperatingMode, TargetSummary, inspect_controlled_project_file,
};
use crate::untrusted::UntrustedEnvelope;

/// Canonical name of the built-in offline C AST inspection tool.
pub const TOOL_C_AST_INSPECT: &str = "c_ast_inspect";

/// Canonical name of the read-only hardware-in-the-loop debug context snapshot tool.
pub const TOOL_DEBUG_SNAPSHOT: &str = "debug_snapshot";

/// Canonical names of the standalone HIL tools that run completely offline without a sidecar backend.
pub const STANDALONE_TOOL_NAMES: [&str; 2] = [TOOL_DEBUG_SNAPSHOT, TOOL_C_AST_INSPECT];

/// Canonical names of all 15 standard Nodu HIL tools in deterministic registration order.
pub const STANDARD_TOOL_NAMES: [&str; 15] = [
    "project_status",
    TOOL_DEBUG_SNAPSHOT,
    TOOL_C_AST_INSPECT,
    "size_report",
    "list_symbols",
    "read_symbols",
    "read_memory",
    "framebuffer_snapshot",
    "monitor_read",
    "build_project",
    "host_unit_test",
    "write_symbol",
    "flash_firmware",
    "reset_target",
    "monitor_write",
];

/// Derives a JSON Schema object for a strongly typed parameter struct `T` using `schemars::schema_for!`.
#[must_use]
pub fn schema_object_for<T: JsonSchema>() -> Arc<Map<String, Value>> {
    let mut schema = schemars::schema_for!(T);
    let mut obj = schema.ensure_object().clone();
    // Strip Rust struct wrapper title/description noise while keeping `$schema`, `type`, `properties`, `required`, and `$defs`.
    obj.remove("title");
    obj.remove("description");
    Arc::new(obj)
}

// ============================================================================
// ReadOnly Tool Parameter Structs (9 tools)
// ============================================================================

/// Arguments for the `project_status` (`ReadOnly`) tool.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectStatusArgs {
    /// Optional allow-listed project directory path; defaults to the single active workspace project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

/// Arguments for the `debug_snapshot` (`ReadOnly`) tool.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DebugSnapshotArgs {
    /// Optional allow-listed project directory path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Optional relative subdirectory inside the project to scan for `.c`/`.h` AST health.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_subdir: Option<String>,
}

/// Arguments for the built-in `c_ast_inspect` (`ReadOnly`) tool.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CAstInspectArgs {
    /// Inline UTF-8 C translation unit text to inspect in memory (mutually exclusive with `file`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Relative `.c` or `.h` path inside the controlled project root (mutually exclusive with `source`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

/// Arguments for the `size_report` (`ReadOnly`) tool.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SizeReportArgs {
    /// Optional allow-listed project directory path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Maximum number of largest symbols and object files to list (`1..=200`, default `20`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top: Option<u32>,
    /// Optional 64-character hex SHA-256 artifact bundle identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle: Option<String>,
}

/// Arguments for the `list_symbols` (`ReadOnly`) tool.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListSymbolsArgs {
    /// Optional allow-listed project directory path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Case-insensitive symbol name filter substring.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    /// Maximum number of static DWARF variables to return (`1..=1000`, default `100`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// Arguments for the `read_symbols` (`ReadOnly`) non-halting SWD variable observation tool.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadSymbolsArgs {
    /// Optional allow-listed project directory path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Watch expressions (`g_count`, `g_scale.raw`, `main.c::s_state`); defaults to `nodu.json` `debug.watch`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expressions: Option<Vec<String>>,
    /// When `false`, skips comparing on-chip Flash digest against the current build artifact.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify: Option<bool>,
    /// Optional ST-LINK probe serial number when multiple probes are attached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<String>,
}

/// Target 32-bit physical address accepted as either an integer or a `"0x..."` string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum MemoryAddress {
    /// Unsigned 32-bit integer address.
    Numeric(u32),
    /// Hexadecimal or decimal string representation (such as `"0x20000000"`).
    Formatted(String),
}

/// Arguments for the `read_memory` (`ReadOnly`) non-halting RAM/Flash byte read tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadMemoryArgs {
    /// Optional allow-listed project directory path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Starting physical RAM or Flash address (peripheral MMIO ranges are rejected).
    pub address: MemoryAddress,
    /// Number of bytes to read (`1..=4096`).
    pub length: u32,
    /// Optional ST-LINK probe serial number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<String>,
}

/// Supported OLED/LCD framebuffer pixel memory layouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum FramebufferPixelFormat {
    /// Page-major SSD1306 monochrome (`buf[x + page * width]`).
    Ssd1306,
    /// Column-major SSD1306 monochrome (`GRAM[x][page]`).
    Ssd1306Col,
    /// Row-major monochrome, MSB on the left.
    MonoHmsb,
    /// Little-endian 16-bit RGB565.
    Rgb565,
    /// Big-endian 16-bit RGB565.
    Rgb565Be,
}

/// Arguments for the `framebuffer_snapshot` (`ReadOnly`) non-halting display capture tool.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FramebufferSnapshotArgs {
    /// Optional allow-listed project directory path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Named framebuffer entry in `nodu.json` (`debug.framebuffers`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Explicit RAM buffer symbol expression when not using `name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    /// Display width in pixels (`1..=1024`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    /// Display height in pixels (`1..=1024`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// Pixel buffer encoding layout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<FramebufferPixelFormat>,
    /// Nearest-neighbor integer upscale factor (`1..=8`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<u8>,
    /// Optional ST-LINK probe serial number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<String>,
}

/// Transport source for monitor read/write tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum MonitorSourceKind {
    /// UART / USB-CDC serial port.
    #[default]
    Serial,
    /// Non-halting SEGGER RTT channel over ST-LINK SWD.
    Rtt,
}

/// Arguments for the `monitor_read` (`ReadOnly`) bounded serial/RTT log reader tool.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MonitorReadArgs {
    /// Optional allow-listed project directory path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Stream transport (`serial` or `rtt`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<MonitorSourceKind>,
    /// Serial port path (for `source: "serial"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    /// Serial baud rate (for `source: "serial"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baud: Option<u32>,
    /// SEGGER RTT up-channel index (for `source: "rtt"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<u8>,
    /// ST-LINK probe serial number (for `source: "rtt"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<String>,
    /// Text decoding charset (`"utf-8"` or `"gbk"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
    /// Milliseconds to wait for fresh output before returning (`0..=10000`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u32>,
    /// Maximum byte count to return (`64..=65536`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u32>,
    /// Incremental stream cursor returned by a previous `monitor_read` call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<u64>,
}

// ============================================================================
// Compile Tool Parameter Structs (2 tools)
// ============================================================================

/// Arguments for the `build_project` (`Compile`) tool.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BuildProjectArgs {
    /// Optional allow-listed project directory path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Perform a clean rebuild from scratch when `true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clean: Option<bool>,
    /// Optional build preset to activate before building (`"debug"` or `"release"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    /// Include an ELF Flash/RAM size breakdown in the build result when `true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<bool>,
}

/// Arguments for the `host_unit_test` (`Compile`) tool.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HostUnitTestArgs {
    /// Optional allow-listed project directory path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Optional test case substring filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
    /// Per-run timeout in seconds (`1..=600`, default `120`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_sec: Option<u32>,
}

// ============================================================================
// DeviceWrite Tool Parameter Structs (4 tools)
// ============================================================================

/// Scalar literal written to a live RAM symbol by `write_symbol`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ScalarWriteValue {
    /// Boolean value (`true` / `false`).
    Bool(bool),
    /// Signed 64-bit integer value.
    Integer(i64),
    /// IEEE-754 floating-point value.
    Float(f64),
    /// Formatted numeric literal (`"0x1F"`, `"0b101"`) or C enum variant identifier.
    Text(String),
}

/// Arguments for the `write_symbol` (`DeviceWrite`) live RAM variable mutation tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WriteSymbolArgs {
    /// Optional allow-listed project directory path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Target RAM scalar variable expression (for example `"g_pid.kp"`).
    pub expression: String,
    /// New scalar value to write and verify via read-back.
    pub value: ScalarWriteValue,
    /// Optional ST-LINK probe serial number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<String>,
}

/// Build preparation mode before programming Flash in `flash_firmware`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum FlashBuildMode {
    /// Compile automatically when artifacts are missing or stale.
    #[default]
    Auto,
    /// Force a fresh compile before programming Flash.
    Always,
    /// Program only an existing up-to-date artifact without compiling.
    Never,
}

/// Physical programming transport for `flash_firmware`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum FlashMethod {
    /// SWD programming via ST-LINK / OpenOCD.
    Stlink,
    /// Bootloader ISP programming over UART.
    Uart,
}

/// Arguments for the `flash_firmware` (`DeviceWrite`) Flash programming tool.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FlashFirmwareArgs {
    /// Optional allow-listed project directory path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Pre-flash compilation behavior (`auto`, `always`, or `never`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<FlashBuildMode>,
    /// Programming transport override (`stlink` or `uart`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<FlashMethod>,
    /// Optional ST-LINK probe serial number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<String>,
    /// Optional UART bootloader serial port path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
}

/// Arguments for the `reset_target` (`DeviceWrite`) MCU reset tool.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResetTargetArgs {
    /// Optional allow-listed project directory path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Optional ST-LINK probe serial number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<String>,
}

/// Line ending appended by `monitor_write`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum LineEnding {
    /// Append `\n` (default).
    #[default]
    Lf,
    /// Append `\r\n`.
    Crlf,
    /// Append `\r`.
    Cr,
    /// Send exact text with no trailing line ending.
    None,
}

/// Arguments for the `monitor_write` (`DeviceWrite`) serial/RTT transmit tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MonitorWriteArgs {
    /// Optional allow-listed project directory path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Stream transport (`serial` or `rtt`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<MonitorSourceKind>,
    /// Serial port path (for `source: "serial"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    /// Serial baud rate (for `source: "serial"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baud: Option<u32>,
    /// SEGGER RTT down-channel index (for `source: "rtt"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<u8>,
    /// ST-LINK probe serial number (for `source: "rtt"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<String>,
    /// Text encoding (`"utf-8"` or `"gbk"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
    /// Payload text to transmit to the target device.
    pub text: String,
    /// Line ending appended to `text`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eol: Option<LineEnding>,
    /// Acquire serial transmit ownership from another local window when `true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub take_control: Option<bool>,
}

// ============================================================================
// Tool Descriptors, Outputs, Handlers, and ToolBus
// ============================================================================

/// Base64-encoded binary image block attached to a [`ToolPayload`] (such as an OLED/LCD PNG capture).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImageAttachment {
    /// Base64-encoded image bytes.
    pub base64_data: String,
    /// Standard MIME type (such as `"image/png"`).
    pub mime_type: String,
}

impl ImageAttachment {
    /// Constructs a `image/png` attachment from base64-encoded PNG data.
    #[must_use]
    pub fn png(base64_data: impl Into<String>) -> Self {
        Self {
            base64_data: base64_data.into(),
            mime_type: "image/png".to_owned(),
        }
    }
}

/// Structured tool execution output carrying JSON data and optional multimodal image blocks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[must_use]
pub struct ToolPayload {
    /// Structured JSON result returned by the tool.
    pub data: Value,
    /// Optional binary image blocks (for example `framebuffer_snapshot` PNG frames).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ImageAttachment>,
}

impl ToolPayload {
    /// Wraps a JSON value with no attached images.
    pub const fn json(data: Value) -> Self {
        Self {
            data,
            images: Vec::new(),
        }
    }

    /// Serializes `value` into a JSON [`ToolPayload`].
    ///
    /// # Errors
    ///
    /// Returns [`BusError::ExecutionFailed`] if `value` fails to serialize.
    pub fn from_serializable<T: Serialize>(tool: &str, value: &T) -> Result<Self, BusError> {
        let data = serde_json::to_value(value).map_err(|err| {
            BusError::execution_failed_with_source(
                tool,
                "failed to serialize tool output to JSON",
                err,
            )
        })?;
        Ok(Self::json(data))
    }

    /// Appends a `image/png` block to this payload.
    pub fn with_png(mut self, base64_png: impl Into<String>) -> Self {
        self.images.push(ImageAttachment::png(base64_png));
        self
    }

    /// Appends an arbitrary [`ImageAttachment`] to this payload.
    pub fn with_image(mut self, image: ImageAttachment) -> Self {
        self.images.push(image);
        self
    }

    /// Projects this payload into a single `serde_json::Value` for JSON-only callers.
    #[must_use]
    pub fn into_json_value(self) -> Value {
        if self.images.is_empty() {
            return self.data;
        }
        match self.data {
            Value::Object(mut map) => {
                if !map.contains_key("images")
                    && let Ok(images_val) = serde_json::to_value(&self.images)
                {
                    map.insert("images".to_owned(), images_val);
                }
                Value::Object(map)
            }
            other => serde_json::json!({
                "data": other,
                "images": self.images,
            }),
        }
    }
}

/// Metadata and derived JSON Schema describing one tool registered on [`ToolBus`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDescriptor {
    /// Canonical snake_case tool identifier.
    pub name: String,
    /// Human-readable short title.
    pub title: String,
    /// Detailed model-facing description and safety notes.
    pub description: String,
    /// Required hardware [`OperationClass`] capability.
    pub operation_class: OperationClass,
    /// Object JSON Schema automatically derived via `schemars::schema_for!`.
    pub input_schema: Arc<Map<String, Value>>,
}

impl ToolDescriptor {
    /// Creates a [`ToolDescriptor`] deriving its input JSON Schema automatically from `Args`.
    #[must_use]
    pub fn for_args<Args: JsonSchema>(
        name: impl Into<String>,
        title: impl Into<String>,
        description: impl Into<String>,
        operation_class: OperationClass,
    ) -> Self {
        Self {
            name: name.into(),
            title: title.into(),
            description: description.into(),
            operation_class,
            input_schema: schema_object_for::<Args>(),
        }
    }
}

/// Execution scope supplied to tool invocations (controlled project root and approval policy).
#[derive(Debug, Clone)]
pub struct ToolInvocationContext {
    /// Optional allow-listed project directory for workspace-scoped tools.
    pub project_root: Option<PathBuf>,
    /// Approval policy consulted before dispatching a tool handler.
    pub approval_policy: Arc<dyn ApprovalPolicy>,
}

impl Default for ToolInvocationContext {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolInvocationContext {
    /// Creates an invocation context with no bound project directory and [`StaticCapabilityPolicy`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            project_root: None,
            approval_policy: Arc::new(StaticCapabilityPolicy::new()),
        }
    }

    /// Binds a controlled project root directory to this invocation context.
    #[must_use]
    pub fn with_project_root(mut self, project_root: impl Into<PathBuf>) -> Self {
        self.project_root = Some(project_root.into());
        self
    }

    /// Overrides the [`ApprovalPolicy`] used by adapters constructed from this context.
    #[must_use]
    pub fn with_policy(mut self, policy: Arc<dyn ApprovalPolicy>) -> Self {
        self.approval_policy = policy;
        self
    }

    /// Borrows the controlled project directory path, if configured.
    #[must_use]
    pub fn project_root(&self) -> Option<&Path> {
        self.project_root.as_deref()
    }
}

/// Boxed `Send` future returned by an asynchronous [`ToolHandler`].
pub type BoxToolFuture<'a> =
    Pin<Box<dyn Future<Output = Result<ToolPayload, BusError>> + Send + 'a>>;

/// Object-safe synchronous or asynchronous execution backend for a [`ToolBus`] tool.
pub trait ToolHandler: Send + Sync + fmt::Debug {
    /// Executes the tool with `arguments` after capability and approval checks have passed.
    fn handle<'a>(
        &'a self,
        context: &'a ToolInvocationContext,
        arguments: Value,
    ) -> BoxToolFuture<'a>;
}

struct TypedSyncHandler<Args, F> {
    tool_name: String,
    func: F,
    _marker: std::marker::PhantomData<fn(Args)>,
}

impl<Args, F> fmt::Debug for TypedSyncHandler<Args, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TypedSyncHandler")
            .field("tool_name", &self.tool_name)
            .finish_non_exhaustive()
    }
}

impl<Args, F> ToolHandler for TypedSyncHandler<Args, F>
where
    Args: DeserializeOwned + Send + Sync + 'static,
    F: Fn(&ToolInvocationContext, Args) -> Result<ToolPayload, BusError> + Send + Sync + 'static,
{
    fn handle<'a>(
        &'a self,
        context: &'a ToolInvocationContext,
        arguments: Value,
    ) -> BoxToolFuture<'a> {
        let result = serde_json::from_value::<Args>(arguments)
            .map_err(|err| {
                BusError::invalid_arguments_with_source(
                    &self.tool_name,
                    format!("failed to decode arguments: {err}"),
                    err,
                )
            })
            .and_then(|typed_args| (self.func)(context, typed_args));
        Box::pin(std::future::ready(result))
    }
}

struct TypedAsyncHandler<Args, F> {
    tool_name: String,
    func: F,
    _marker: std::marker::PhantomData<fn(Args)>,
}

impl<Args, F> fmt::Debug for TypedAsyncHandler<Args, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TypedAsyncHandler")
            .field("tool_name", &self.tool_name)
            .finish_non_exhaustive()
    }
}

impl<Args, F, Fut> ToolHandler for TypedAsyncHandler<Args, F>
where
    Args: DeserializeOwned + Send + Sync + 'static,
    F: Fn(ToolInvocationContext, Args) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<ToolPayload, BusError>> + Send + 'static,
{
    fn handle<'a>(
        &'a self,
        context: &'a ToolInvocationContext,
        arguments: Value,
    ) -> BoxToolFuture<'a> {
        match serde_json::from_value::<Args>(arguments) {
            Ok(typed_args) => {
                let fut = (self.func)(context.clone(), typed_args);
                Box::pin(fut)
            }
            Err(err) => {
                let bus_err = BusError::invalid_arguments_with_source(
                    &self.tool_name,
                    format!("failed to decode arguments: {err}"),
                    err,
                );
                Box::pin(std::future::ready(Err(bus_err)))
            }
        }
    }
}

/// Alias for [`ToolPayload`] representing structured tool call output.
pub type ToolCallOutput = ToolPayload;

/// Alias for [`ToolDescriptor`] representing a standard HIL tool specification and schema.
pub type HilToolSpec = ToolDescriptor;

/// Live hardware/coordinator execution backend attached via [`ToolBus::with_runtime_backend`].
///
/// Implementing this trait binds all 15 standard HIL tools (with `schemars`-derived JSON Schemas
/// and typed argument decoding guards) to a concrete sidecar or coordinator runtime without ever
/// exposing placeholder unbound handlers.
pub trait RuntimeToolBackend: Send + Sync + 'static {
    /// Executes a standard HIL tool after capability, approval, and typed argument decoding pass.
    ///
    /// # Errors
    ///
    /// Returns [`BusError`] when argument domain validation or runtime execution fails.
    fn execute(
        &self,
        spec: &ToolDescriptor,
        context: &ToolInvocationContext,
        args: Value,
    ) -> Result<ToolPayload, BusError>;

    /// Asynchronous dispatch hook defaulting to [`Self::execute`].
    ///
    /// Override this method when the runtime backend communicates over asynchronous IPC sockets.
    fn execute_async<'a>(
        &'a self,
        spec: &'a ToolDescriptor,
        context: &'a ToolInvocationContext,
        args: Value,
    ) -> BoxToolFuture<'a> {
        Box::pin(std::future::ready(self.execute(spec, context, args)))
    }

    /// Executes `c_ast_inspect`; defaults to [`execute_builtin_c_ast_inspect`] so runtime backends
    /// inherit offline `tree-sitter` C AST inspection automatically.
    ///
    /// # Errors
    ///
    /// Returns [`BusError`] if the inline snippet or controlled project file cannot be inspected.
    fn execute_c_ast_inspect(
        &self,
        context: &ToolInvocationContext,
        args: CAstInspectArgs,
    ) -> Result<ToolPayload, BusError> {
        execute_builtin_c_ast_inspect(context, args)
    }
}

struct RuntimeBackendToolHandler<Args> {
    descriptor: ToolDescriptor,
    backend: Arc<dyn RuntimeToolBackend>,
    _marker: std::marker::PhantomData<fn(Args)>,
}

impl<Args> fmt::Debug for RuntimeBackendToolHandler<Args> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RuntimeBackendToolHandler")
            .field("tool_name", &self.descriptor.name)
            .finish_non_exhaustive()
    }
}

impl<Args> ToolHandler for RuntimeBackendToolHandler<Args>
where
    Args: DeserializeOwned + Send + Sync + 'static,
{
    fn handle<'a>(
        &'a self,
        context: &'a ToolInvocationContext,
        arguments: Value,
    ) -> BoxToolFuture<'a> {
        if let Err(err) = serde_json::from_value::<Args>(arguments.clone()) {
            let bus_err = BusError::invalid_arguments_with_source(
                &self.descriptor.name,
                format!("failed to decode arguments: {err}"),
                err,
            );
            return Box::pin(std::future::ready(Err(bus_err)));
        }
        self.backend
            .execute_async(&self.descriptor, context, arguments)
    }
}

struct RuntimeBackendAstHandler {
    backend: Arc<dyn RuntimeToolBackend>,
}

impl fmt::Debug for RuntimeBackendAstHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RuntimeBackendAstHandler")
            .field("tool_name", &TOOL_C_AST_INSPECT)
            .finish_non_exhaustive()
    }
}

impl ToolHandler for RuntimeBackendAstHandler {
    fn handle<'a>(
        &'a self,
        context: &'a ToolInvocationContext,
        arguments: Value,
    ) -> BoxToolFuture<'a> {
        let outcome = serde_json::from_value::<CAstInspectArgs>(arguments)
            .map_err(|err| {
                BusError::invalid_arguments_with_source(
                    TOOL_C_AST_INSPECT,
                    format!("failed to decode arguments: {err}"),
                    err,
                )
            })
            .and_then(|typed_args| self.backend.execute_c_ast_inspect(context, typed_args));
        Box::pin(std::future::ready(outcome))
    }
}

#[derive(Debug, Clone)]
struct RegisteredTool {
    descriptor: ToolDescriptor,
    handler: Arc<dyn ToolHandler>,
}

#[derive(Debug, Default)]
struct ToolBusRegistry {
    order: Vec<String>,
    entries: BTreeMap<String, RegisteredTool>,
}

/// Returns pure schema and [`OperationClass`] metadata for all 15 standard Nodu HIL tools
/// without creating a [`ToolBus`] or registering any placeholder handlers.
#[must_use]
pub fn standard_catalog_specs() -> Vec<ToolDescriptor> {
    vec![
        ToolDescriptor::for_args::<ProjectStatusArgs>(
            "project_status",
            "工程状态",
            "读取当前受信任工程的目标芯片、板卡、构建档位、产物摘要与工具包状态（只读，不访问设备）。",
            OperationClass::ReadOnly,
        ),
        ToolDescriptor::for_args::<DebugSnapshotArgs>(
            TOOL_DEBUG_SNAPSHOT,
            "硬件在环调试快照",
            "一次性只读汇总当前工程目标芯片内存模型、构建新鲜度（buildStale）、Flash/RAM 余量、C 语法树健康度与观测会话状态。",
            OperationClass::ReadOnly,
        ),
        ToolDescriptor::for_args::<CAstInspectArgs>(
            TOOL_C_AST_INSPECT,
            "C 语法结构检查",
            "基于 tree-sitter 离线解析内联 C 源码或受控工程内 .c/.h 文件，返回函数定义行跨度列表与语法错误行号。",
            OperationClass::ReadOnly,
        ),
        ToolDescriptor::for_args::<SizeReportArgs>(
            "size_report",
            "固件体积报告",
            "离线读取最近一次成功编译的 ELF/Map 容量报告：Flash/RAM 占用、末尾保留区余量与最大符号。",
            OperationClass::ReadOnly,
        ),
        ToolDescriptor::for_args::<ListSymbolsArgs>(
            "list_symbols",
            "静态变量列表",
            "离线枚举当前构建 ELF 中的全局与 static 变量及其无歧义 DWARF 观察表达式。",
            OperationClass::ReadOnly,
        ),
        ToolDescriptor::for_args::<ReadSymbolsArgs>(
            "read_symbols",
            "不停机读取变量",
            "经 ST-LINK SWD 不停核读取正在运行固件中的 DWARF 变量值（外部结果标注 untrusted）。",
            OperationClass::ReadOnly,
        ),
        ToolDescriptor::for_args::<ReadMemoryArgs>(
            "read_memory",
            "不停机读取内存",
            "经 ST-LINK SWD 不停核读取目标芯片合法 RAM/Flash 地址区间的原始字节（拒绝外设寄存器读取）。",
            OperationClass::ReadOnly,
        ),
        ToolDescriptor::for_args::<FramebufferSnapshotArgs>(
            "framebuffer_snapshot",
            "显存画面快照",
            "经 ST-LINK SWD 不停核抓取 OLED/LCD 帧缓冲变量并返回 JSON 元数据与 base64 PNG 图像内容块。",
            OperationClass::ReadOnly,
        ),
        ToolDescriptor::for_args::<MonitorReadArgs>(
            "monitor_read",
            "读取串口或 RTT 输出",
            "增量有界读取共享串口或 SEGGER RTT 上行通道日志（输出文本标注 untrusted）。",
            OperationClass::ReadOnly,
        ),
        ToolDescriptor::for_args::<BuildProjectArgs>(
            "build_project",
            "编译工程",
            "执行工程 CMake/编译与钩子流程并返回结构化编译诊断与容量摘要（工具原始输出标注 untrusted）。",
            OperationClass::Compile,
        ),
        ToolDescriptor::for_args::<HostUnitTestArgs>(
            "host_unit_test",
            "主机单元测试",
            "在宿主机编译并运行工程 tests/ 单元测试（可用时启用 ASan/UBSan），不访问目标硬件。",
            OperationClass::Compile,
        ),
        ToolDescriptor::for_args::<WriteSymbolArgs>(
            "write_symbol",
            "不停机写入变量",
            "经 ST-LINK SWD 不停核修改目标芯片 RAM 中的单个标量变量并读回校验（直接改变运行态）。",
            OperationClass::DeviceWrite,
        ),
        ToolDescriptor::for_args::<FlashFirmwareArgs>(
            "flash_firmware",
            "烧写固件",
            "经 ST-LINK 或串口将当前工程固件擦除并烧写到目标芯片 Flash（破坏性设备写操作）。",
            OperationClass::DeviceWrite,
        ),
        ToolDescriptor::for_args::<ResetTargetArgs>(
            "reset_target",
            "复位目标芯片",
            "经 ST-LINK SWD 触发目标芯片硬件复位。",
            OperationClass::DeviceWrite,
        ),
        ToolDescriptor::for_args::<MonitorWriteArgs>(
            "monitor_write",
            "串口或 RTT 发送",
            "向目标设备串口或 SEGGER RTT 下行通道发送指令文本。",
            OperationClass::DeviceWrite,
        ),
    ]
}

/// Transport-agnostic hardware-in-the-loop tool registry and capability-enforcing dispatcher.
///
/// Every tool registered on a [`ToolBus`] carries a concrete executable [`ToolHandler`]; placeholder
/// unbound handlers cannot be constructed. Cloning [`ToolBus`] shares the underlying thread-safe
/// registry cheaply.
#[derive(Debug, Clone)]
pub struct ToolBus {
    capabilities: CapabilitySet,
    registry: Arc<RwLock<ToolBusRegistry>>,
}

impl Default for ToolBus {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolBus {
    /// Creates an empty [`ToolBus`] with zero registered tools.
    ///
    /// Use [`Self::with_standalone_tools`] for offline local inspection or
    /// [`Self::with_runtime_backend`] when attaching a real hardware/coordinator backend.
    #[must_use]
    pub fn new() -> Self {
        Self::empty()
    }

    /// Creates an empty [`ToolBus`] with zero registered tools and [`CapabilitySet::desktop_full`] ceiling.
    #[must_use]
    pub fn empty() -> Self {
        Self::empty_with_capabilities(CapabilitySet::desktop_full())
    }

    /// Creates an empty [`ToolBus`] whose maximum permitted operations are capped by `capabilities`.
    #[must_use]
    pub fn empty_with_capabilities(capabilities: CapabilitySet) -> Self {
        Self {
            capabilities,
            registry: Arc::new(RwLock::new(ToolBusRegistry::default())),
        }
    }

    /// Creates a standalone [`ToolBus`] registering **only** tools that have complete local
    /// offline implementations (`debug_snapshot` and `c_ast_inspect`), capped by `capabilities`.
    ///
    /// Hardware and coordinator tools that require an external sidecar are never registered on a
    /// standalone bus, eliminating any discrepancy between `tools/list` and executable capabilities.
    #[must_use]
    pub fn with_standalone_tools(capabilities: CapabilitySet) -> Self {
        let bus = Self::empty_with_capabilities(capabilities);
        register_standalone_catalog(&bus);
        bus
    }

    /// Creates a [`ToolBus`] binding all 15 standard Nodu HIL tools (with `schemars`-derived
    /// JSON Schemas) to `backend`, capped by `capabilities`.
    #[must_use]
    pub fn with_runtime_backend(
        capabilities: CapabilitySet,
        backend: Arc<dyn RuntimeToolBackend>,
    ) -> Self {
        let bus = Self::empty_with_capabilities(capabilities);
        register_runtime_catalog(&bus, backend);
        bus
    }

    /// Borrows the bus-level [`CapabilitySet`] ceiling configured when this [`ToolBus`] was built.
    pub const fn capabilities(&self) -> &CapabilitySet {
        &self.capabilities
    }

    /// Registers a tool descriptor and raw [`ToolHandler`].
    ///
    /// # Errors
    ///
    /// Returns [`BusError::InvalidArguments`] if `descriptor.name` is empty, or
    /// [`BusError::DuplicateTool`] if a tool with the same name is already registered.
    ///
    /// # Panics
    ///
    /// Panics if the internal registry lock is poisoned.
    pub fn register_tool(
        &self,
        descriptor: ToolDescriptor,
        handler: Arc<dyn ToolHandler>,
    ) -> Result<(), BusError> {
        if descriptor.name.trim().is_empty() {
            return Err(BusError::invalid_arguments(
                "<unnamed>",
                "tool name must not be empty",
            ));
        }
        let mut reg = self
            .registry
            .write()
            .expect("ToolBus registry lock poisoned");
        if reg.entries.contains_key(&descriptor.name) {
            return Err(BusError::duplicate_tool(descriptor.name));
        }
        let name = descriptor.name.clone();
        reg.order.push(name.clone());
        reg.entries.insert(
            name,
            RegisteredTool {
                descriptor,
                handler,
            },
        );
        Ok(())
    }

    /// Registers a synchronous strongly typed tool whose JSON Schema is derived from `Args`.
    ///
    /// # Errors
    ///
    /// Returns [`BusError::DuplicateTool`] if `name` is already registered.
    pub fn register_sync<Args, F>(
        &self,
        name: impl Into<String>,
        title: impl Into<String>,
        description: impl Into<String>,
        operation_class: OperationClass,
        handler: F,
    ) -> Result<(), BusError>
    where
        Args: JsonSchema + DeserializeOwned + Send + Sync + 'static,
        F: Fn(&ToolInvocationContext, Args) -> Result<ToolPayload, BusError>
            + Send
            + Sync
            + 'static,
    {
        let name = name.into();
        let descriptor =
            ToolDescriptor::for_args::<Args>(name.clone(), title, description, operation_class);
        let wrapped = Arc::new(TypedSyncHandler {
            tool_name: name,
            func: handler,
            _marker: std::marker::PhantomData,
        });
        self.register_tool(descriptor, wrapped)
    }

    /// Registers an asynchronous strongly typed tool whose JSON Schema is derived from `Args`.
    ///
    /// # Errors
    ///
    /// Returns [`BusError::DuplicateTool`] if `name` is already registered.
    pub fn register_async<Args, F, Fut>(
        &self,
        name: impl Into<String>,
        title: impl Into<String>,
        description: impl Into<String>,
        operation_class: OperationClass,
        handler: F,
    ) -> Result<(), BusError>
    where
        Args: JsonSchema + DeserializeOwned + Send + Sync + 'static,
        F: Fn(ToolInvocationContext, Args) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<ToolPayload, BusError>> + Send + 'static,
    {
        let name = name.into();
        let descriptor =
            ToolDescriptor::for_args::<Args>(name.clone(), title, description, operation_class);
        let wrapped = Arc::new(TypedAsyncHandler {
            tool_name: name,
            func: handler,
            _marker: std::marker::PhantomData,
        });
        self.register_tool(descriptor, wrapped)
    }

    /// Replaces the execution handler of an already-registered tool while keeping its [`ToolDescriptor`] intact.
    ///
    /// # Errors
    ///
    /// Returns [`BusError::UnknownTool`] if `name` is not registered.
    ///
    /// # Panics
    ///
    /// Panics if the internal registry lock is poisoned.
    pub fn bind_handler(&self, name: &str, handler: Arc<dyn ToolHandler>) -> Result<(), BusError> {
        let mut reg = self
            .registry
            .write()
            .expect("ToolBus registry lock poisoned");
        let Some(entry) = reg.entries.get_mut(name) else {
            return Err(BusError::unknown_tool(name));
        };
        entry.handler = handler;
        Ok(())
    }

    /// Replaces the execution handler of an already-registered tool with a typed synchronous closure.
    ///
    /// # Errors
    ///
    /// Returns [`BusError::UnknownTool`] if `name` is not registered.
    pub fn bind_sync<Args, F>(&self, name: &str, handler: F) -> Result<(), BusError>
    where
        Args: DeserializeOwned + Send + Sync + 'static,
        F: Fn(&ToolInvocationContext, Args) -> Result<ToolPayload, BusError>
            + Send
            + Sync
            + 'static,
    {
        let wrapped = Arc::new(TypedSyncHandler {
            tool_name: name.to_owned(),
            func: handler,
            _marker: std::marker::PhantomData,
        });
        self.bind_handler(name, wrapped)
    }

    /// Replaces the execution handler of an already-registered tool with a typed asynchronous closure.
    ///
    /// # Errors
    ///
    /// Returns [`BusError::UnknownTool`] if `name` is not registered.
    pub fn bind_async<Args, F, Fut>(&self, name: &str, handler: F) -> Result<(), BusError>
    where
        Args: DeserializeOwned + Send + Sync + 'static,
        F: Fn(ToolInvocationContext, Args) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<ToolPayload, BusError>> + Send + 'static,
    {
        let wrapped = Arc::new(TypedAsyncHandler {
            tool_name: name.to_owned(),
            func: handler,
            _marker: std::marker::PhantomData,
        });
        self.bind_handler(name, wrapped)
    }

    /// Returns the total number of registered tools regardless of capability filtering.
    ///
    /// # Panics
    ///
    /// Panics if the internal registry lock is poisoned.
    #[must_use]
    pub fn len(&self) -> usize {
        self.registry
            .read()
            .expect("ToolBus registry lock poisoned")
            .entries
            .len()
    }

    /// Returns `true` if no tools are registered on this bus.
    ///
    /// # Panics
    ///
    /// Panics if the internal registry lock is poisoned.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Looks up a [`ToolDescriptor`] by name without capability filtering.
    ///
    /// # Panics
    ///
    /// Panics if the internal registry lock is poisoned.
    #[must_use]
    pub fn descriptor(&self, name: &str) -> Option<ToolDescriptor> {
        self.registry
            .read()
            .expect("ToolBus registry lock poisoned")
            .entries
            .get(name)
            .map(|entry| entry.descriptor.clone())
    }

    /// Looks up a [`ToolDescriptor`] by name and returns `Some` only when permitted by both
    /// this bus's configured [`Self::capabilities`] ceiling and `session_capabilities`.
    ///
    /// # Panics
    ///
    /// Panics if the internal registry lock is poisoned.
    #[must_use]
    pub fn authorized_descriptor(
        &self,
        name: &str,
        session_capabilities: &CapabilitySet,
    ) -> Option<ToolDescriptor> {
        let desc = self.descriptor(name)?;
        if !self.capabilities.allows(desc.operation_class)
            || !session_capabilities.allows(desc.operation_class)
        {
            return None;
        }
        Some(desc)
    }

    /// Lists all registered [`ToolDescriptor`]s whose [`OperationClass`] is permitted by both
    /// this bus's [`Self::capabilities`] ceiling and `capabilities`.
    ///
    /// Preserves deterministic registration order and hides unauthorized mutation/debug tools.
    ///
    /// # Panics
    ///
    /// Panics if the internal registry lock is poisoned.
    #[must_use]
    pub fn list_tools(&self, capabilities: &CapabilitySet) -> Vec<ToolDescriptor> {
        let reg = self
            .registry
            .read()
            .expect("ToolBus registry lock poisoned");
        reg.order
            .iter()
            .filter_map(|name| reg.entries.get(name))
            .filter(|entry| {
                let class = entry.descriptor.operation_class;
                self.capabilities.allows(class) && capabilities.allows(class)
            })
            .map(|entry| entry.descriptor.clone())
            .collect()
    }

    /// Dispatches a tool call after enforcing this bus's [`Self::capabilities`], `capabilities`, and `policy`.
    ///
    /// # Errors
    ///
    /// Returns:
    /// - [`BusError::UnknownTool`] if `name` is not registered,
    /// - [`BusError::PermissionDenied`] if the bus ceiling, `capabilities`, or `policy` denies the tool's [`OperationClass`],
    /// - [`BusError::ApprovalRequired`] if `policy` requests interactive confirmation,
    /// - [`BusError::InvalidArguments`] or [`BusError::ExecutionFailed`] from the tool handler.
    ///
    /// # Panics
    ///
    /// Panics if the internal registry lock is poisoned.
    pub async fn call_tool(
        &self,
        name: &str,
        arguments: Value,
        capabilities: &CapabilitySet,
        policy: &dyn ApprovalPolicy,
        context: &ToolInvocationContext,
    ) -> Result<ToolPayload, BusError> {
        let registered = {
            let reg = self
                .registry
                .read()
                .expect("ToolBus registry lock poisoned");
            reg.entries.get(name).cloned()
        };
        let Some(registered) = registered else {
            return Err(BusError::unknown_tool(name));
        };

        let required_class = registered.descriptor.operation_class;
        if !self.capabilities.allows(required_class) || !capabilities.allows(required_class) {
            return Err(BusError::permission_denied(
                name,
                required_class,
                format!("capability set does not permit `{required_class}` operations"),
            ));
        }

        let effective_capabilities: CapabilitySet = capabilities
            .iter()
            .copied()
            .filter(|&class| self.capabilities.allows(class))
            .collect();

        let normalized_args = if arguments.is_null() {
            Value::Object(Map::new())
        } else {
            arguments
        };

        let approval_req = ApprovalRequest {
            tool_name: name,
            operation_class: required_class,
            capabilities: &effective_capabilities,
            arguments: &normalized_args,
            project_root: context.project_root(),
        };
        match policy.evaluate(&approval_req) {
            ApprovalDecision::Allowed => {}
            ApprovalDecision::Denied { reason } => {
                return Err(BusError::permission_denied(name, required_class, reason));
            }
            ApprovalDecision::RequiresInteractiveApproval {
                request_id,
                summary,
            } => {
                return Err(BusError::approval_required(name, request_id, summary));
            }
        }

        registered.handler.handle(context, normalized_args).await
    }
}

/// Built-in offline `c_ast_inspect` execution backed by [`nodu_tutor::inspect_c_source`].
///
/// # Errors
///
/// Returns [`BusError::InvalidArguments`] for missing/conflicting inputs or path traversal, and
/// [`BusError::SnapshotScan`] for symbolic links or filesystem read errors.
pub fn execute_builtin_c_ast_inspect(
    context: &ToolInvocationContext,
    args: CAstInspectArgs,
) -> Result<ToolPayload, BusError> {
    let summary = match (args.source, args.file) {
        (Some(source), None) => {
            let raw = nodu_tutor::inspect_c_source(&source);
            FileAstSummary::from_tutor_summary("<inline>", raw)
        }
        (None, Some(rel_file)) => {
            let Some(project_root) = context.project_root() else {
                return Err(BusError::invalid_arguments(
                    TOOL_C_AST_INSPECT,
                    "inspecting a relative `file` requires `project_root` in ToolInvocationContext",
                ));
            };
            inspect_controlled_project_file(project_root, &rel_file, TOOL_C_AST_INSPECT)?
        }
        (Some(_), Some(_)) => {
            return Err(BusError::invalid_arguments(
                TOOL_C_AST_INSPECT,
                "provide either `source` or `file`, not both",
            ));
        }
        (None, None) => {
            return Err(BusError::invalid_arguments(
                TOOL_C_AST_INSPECT,
                "one of `source` or `file` is required",
            ));
        }
    };
    ToolPayload::from_serializable(TOOL_C_AST_INSPECT, &summary)
}

const STANDALONE_USER_SOURCE_DIRS: [&str; 7] = [
    "App", "Core/Src", "Core/Inc", "Board", "src", "include", "Inc",
];
const MAX_STANDALONE_METADATA_BYTES: usize = 256 * 1024;

fn read_optional_regular_json(path: &Path) -> Result<Option<Value>, BusError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(BusError::snapshot_scan(
                Some(path.to_path_buf()),
                "unable to stat project metadata file",
                Some(err),
            ));
        }
    };
    if meta.file_type().is_symlink() {
        return Err(BusError::snapshot_scan(
            Some(path.to_path_buf()),
            "refusing symbolic link for project metadata file",
            None,
        ));
    }
    if !meta.is_file() {
        return Ok(None);
    }
    let Ok(byte_len) = usize::try_from(meta.len()) else {
        return Ok(None);
    };
    if byte_len > MAX_STANDALONE_METADATA_BYTES {
        return Ok(None);
    }
    let file = File::open(path).map_err(|err| {
        BusError::snapshot_scan(
            Some(path.to_path_buf()),
            "unable to open project metadata file",
            Some(err),
        )
    })?;
    let cap = u64::try_from(MAX_STANDALONE_METADATA_BYTES)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let mut bytes = Vec::with_capacity(byte_len);
    file.take(cap).read_to_end(&mut bytes).map_err(|err| {
        BusError::snapshot_scan(
            Some(path.to_path_buf()),
            "unable to read project metadata file",
            Some(err),
        )
    })?;
    if bytes.len() > MAX_STANDALONE_METADATA_BYTES {
        return Ok(None);
    }
    serde_json::from_slice(&bytes).map(Some).map_err(|err| {
        BusError::execution_failed_with_source(
            TOOL_DEBUG_SNAPSHOT,
            format!("invalid JSON in `{}`", path.display()),
            err,
        )
    })
}

fn validate_relative_subdir(
    project_root: &Path,
    raw_subdir: &str,
) -> Result<(String, PathBuf), BusError> {
    if raw_subdir.trim().is_empty() {
        return Err(BusError::invalid_arguments(
            TOOL_DEBUG_SNAPSHOT,
            "`sourceSubdir` must not be empty",
        ));
    }
    let rel = Path::new(raw_subdir);
    if rel.is_absolute() {
        return Err(BusError::invalid_arguments(
            TOOL_DEBUG_SNAPSHOT,
            "`sourceSubdir` must be relative to the project root",
        ));
    }
    let mut cursor = project_root.to_path_buf();
    let mut parts = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(part) => {
                cursor.push(part);
                let meta = fs::symlink_metadata(&cursor).map_err(|err| {
                    BusError::snapshot_scan(
                        Some(cursor.clone()),
                        "unable to stat `sourceSubdir` component",
                        Some(err),
                    )
                })?;
                if meta.file_type().is_symlink() {
                    return Err(BusError::snapshot_scan(
                        Some(cursor),
                        "refusing symbolic link in `sourceSubdir`",
                        None,
                    ));
                }
                parts.push(part.to_string_lossy().into_owned());
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(BusError::invalid_arguments(
                    TOOL_DEBUG_SNAPSHOT,
                    "`sourceSubdir` must not contain `..` or root prefixes",
                ));
            }
        }
    }
    if parts.is_empty() {
        return Err(BusError::invalid_arguments(
            TOOL_DEBUG_SNAPSHOT,
            "`sourceSubdir` must name a subdirectory inside the project",
        ));
    }
    Ok((parts.join("/"), cursor))
}

fn scan_standalone_sources(
    project_root: &Path,
    source_subdir: Option<&str>,
) -> Result<CSourceHealth, BusError> {
    if let Some(sub) = source_subdir {
        let (prefix, target_dir) = validate_relative_subdir(project_root, sub)?;
        let mut health = CSourceHealth::scan_directory(&target_dir)?;
        for file in &mut health.files {
            file.relative_path = if file.relative_path.is_empty() {
                prefix.clone()
            } else {
                format!("{prefix}/{}", file.relative_path)
            };
        }
        return Ok(health);
    }

    if !project_root.join("Drivers").exists() {
        return CSourceHealth::scan_directory(project_root);
    }

    let mut merged = CSourceHealth::default();
    let mut all_functions = BTreeSet::new();
    for subdir in STANDALONE_USER_SOURCE_DIRS {
        let candidate = project_root.join(subdir);
        let meta = match fs::symlink_metadata(&candidate) {
            Ok(m) => m,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => {
                return Err(BusError::snapshot_scan(
                    Some(candidate),
                    "unable to stat user source directory",
                    Some(err),
                ));
            }
        };
        if meta.file_type().is_symlink() {
            return Err(BusError::snapshot_scan(
                Some(candidate),
                "refusing symbolic link in project source tree",
                None,
            ));
        }
        if !meta.is_dir() {
            continue;
        }
        let mut part = CSourceHealth::scan_directory(&candidate)?;
        for file in &mut part.files {
            file.relative_path = format!("{subdir}/{}", file.relative_path);
        }
        merged.skipped_oversized_or_binary_count += part.skipped_oversized_or_binary_count;
        merged.truncated_file_count += part.truncated_file_count;
        for file in part.files {
            if merged.files.len() >= MAX_SCANNED_SOURCE_FILES {
                merged.truncated_file_count += 1;
                continue;
            }
            if file.has_syntax_errors {
                merged.files_with_syntax_errors += 1;
            }
            for func in &file.functions {
                all_functions.insert(func.clone());
            }
            merged.files.push(file);
        }
    }
    merged
        .files
        .sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    merged.inspected_file_count = merged.files.len();
    merged.defined_functions = all_functions.into_iter().collect();
    Ok(merged)
}

fn infer_family_and_arch(chip_id: &str) -> (String, String) {
    let upper = chip_id.to_ascii_uppercase();
    if upper == "K210" || upper == "KENDRYTEK210" {
        return ("K210".to_owned(), "riscv64".to_owned());
    }
    if upper.starts_with("STM32G0") {
        return ("STM32G0".to_owned(), "cortex-m0plus".to_owned());
    }
    if upper.starts_with("STM32F1") {
        return ("STM32F1".to_owned(), "cortex-m3".to_owned());
    }
    if upper.starts_with("STM32F4") {
        return ("STM32F4".to_owned(), "cortex-m4f".to_owned());
    }
    if upper.starts_with("STM32G4") {
        return ("STM32G4".to_owned(), "cortex-m4f".to_owned());
    }
    if upper.starts_with("STM32H7") {
        return ("STM32H7".to_owned(), "cortex-m7".to_owned());
    }
    if upper.starts_with("GD32F1") {
        return ("GD32F1".to_owned(), "cortex-m3".to_owned());
    }
    if upper.starts_with("GD32F3") {
        return ("GD32F3".to_owned(), "cortex-m4f".to_owned());
    }
    ("standalone".to_owned(), "unknown".to_owned())
}

fn execute_standalone_debug_snapshot(
    context: &ToolInvocationContext,
    args: DebugSnapshotArgs,
) -> Result<ToolPayload, BusError> {
    let DebugSnapshotArgs {
        project,
        source_subdir,
    } = args;
    let Some(project_root) = context.project_root() else {
        return Err(BusError::execution_failed(
            TOOL_DEBUG_SNAPSHOT,
            "standalone `debug_snapshot` requires a controlled `project_root` in ToolInvocationContext",
        ));
    };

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

    if let Some(explicit_project) = project {
        let canon_bound = fs::canonicalize(project_root).map_err(|err| {
            BusError::snapshot_scan(
                Some(project_root.to_path_buf()),
                "unable to canonicalize bound project root",
                Some(err),
            )
        })?;
        let canon_arg = fs::canonicalize(explicit_project).map_err(|_| {
            BusError::invalid_arguments(
                TOOL_DEBUG_SNAPSHOT,
                "`project` path does not exist or cannot be accessed",
            )
        })?;
        if canon_arg != canon_bound {
            return Err(BusError::invalid_arguments(
                TOOL_DEBUG_SNAPSHOT,
                "`project` must match the controlled `project_root` in standalone mode",
            ));
        }
    }

    let source_health = scan_standalone_sources(project_root, source_subdir.as_deref())?;
    let manifest_opt = read_optional_regular_json(&project_root.join("nodu.json"))?;
    let current_build_opt =
        read_optional_regular_json(&project_root.join(".nodu").join("current-build.json"))?;

    let flash_total_from_build = current_build_opt
        .as_ref()
        .and_then(|cur| cur.pointer("/capacity/FLASH/total"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let ram_total_from_build = current_build_opt
        .as_ref()
        .and_then(|cur| cur.pointer("/capacity/RAM/total"))
        .and_then(Value::as_u64)
        .unwrap_or(0);

    let (target, preset) = if let Some(manifest) = &manifest_opt {
        let chip_id = manifest
            .pointer("/target/mcu")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let board_id = manifest
            .pointer("/target/board")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let preset = manifest
            .pointer("/build/preset")
            .and_then(Value::as_str)
            .unwrap_or("debug")
            .to_owned();
        let builtins = nodu_target::TargetRegistry::with_builtins();
        let summary = if let Ok(spec) = builtins.get(chip_id) {
            TargetSummary::from_target_spec(spec, board_id, 0)
        } else {
            let (family, architecture) = infer_family_and_arch(chip_id);
            TargetSummary {
                chip_id: chip_id.to_owned(),
                family,
                architecture,
                board_id,
                flash_bytes: flash_total_from_build,
                ram_bytes: ram_total_from_build,
                reserved_flash_bytes: 0,
                memory_regions: Vec::new(),
            }
        };
        (summary, preset)
    } else {
        (
            TargetSummary {
                chip_id: "standalone-c-workspace".to_owned(),
                family: "standalone".to_owned(),
                architecture: "unknown".to_owned(),
                board_id: None,
                flash_bytes: flash_total_from_build,
                ram_bytes: ram_total_from_build,
                reserved_flash_bytes: 0,
                memory_regions: Vec::new(),
            },
            "debug".to_owned(),
        )
    };

    let (freshness, artifact_opt) = if let Some(cur) = &current_build_opt {
        let flash_used = cur
            .pointer("/capacity/FLASH/used")
            .and_then(Value::as_u64)
            .or_else(|| cur.get("binaryBytes").and_then(Value::as_u64))
            .unwrap_or(0);
        let ram_used = cur
            .pointer("/capacity/RAM/used")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let flash_free = target
            .flash_bytes
            .saturating_sub(target.reserved_flash_bytes)
            .saturating_sub(flash_used);
        let ram_free = target.ram_bytes.saturating_sub(ram_used);
        let artifact = ArtifactSummary {
            preset,
            bundle_digest: cur.get("bundle").and_then(Value::as_str).map(str::to_owned),
            flash_used_bytes: flash_used,
            flash_free_bytes: flash_free,
            reserved_flash_headroom_bytes: flash_free,
            ram_used_bytes: ram_used,
            ram_free_bytes: ram_free,
            error_count: 0,
            warning_count: 0,
            recent_diagnostics: Vec::new(),
        };
        (FreshnessState::StaleInputs, Some(artifact))
    } else {
        (FreshnessState::NoBuild, None)
    };

    let mut snapshot =
        HardwareDebugSnapshot::new(target, freshness, ProbeOperatingMode::Idle, source_health);
    if let Some(artifact) = artifact_opt {
        snapshot = snapshot.with_artifact(artifact);
    }

    let envelope = UntrustedEnvelope::new(snapshot);
    ToolPayload::from_serializable(TOOL_DEBUG_SNAPSHOT, &envelope)
}

fn register_standalone_catalog(bus: &ToolBus) {
    bus.register_sync(
        TOOL_DEBUG_SNAPSHOT,
        "硬件在环调试快照",
        "一次性只读汇总当前工程目标芯片内存模型、构建新鲜度（buildStale）、Flash/RAM 余量、C 语法树健康度与观测会话状态。",
        OperationClass::ReadOnly,
        execute_standalone_debug_snapshot,
    )
    .expect("standalone `debug_snapshot` registration cannot fail");

    bus.register_sync(
        TOOL_C_AST_INSPECT,
        "C 语法结构检查",
        "基于 tree-sitter 离线解析内联 C 源码或受控工程内 .c/.h 文件，返回函数定义行跨度列表与语法错误行号。",
        OperationClass::ReadOnly,
        execute_builtin_c_ast_inspect,
    )
    .expect("standalone `c_ast_inspect` registration cannot fail");
}

fn register_runtime_tool<Args>(
    bus: &ToolBus,
    backend: Arc<dyn RuntimeToolBackend>,
    name: &str,
    title: &str,
    description: &str,
    operation_class: OperationClass,
) where
    Args: JsonSchema + DeserializeOwned + Send + Sync + 'static,
{
    let descriptor = ToolDescriptor::for_args::<Args>(name, title, description, operation_class);
    let handler = Arc::new(RuntimeBackendToolHandler::<Args> {
        descriptor: descriptor.clone(),
        backend,
        _marker: std::marker::PhantomData,
    });
    bus.register_tool(descriptor, handler)
        .expect("standard tool catalog names are unique and non-empty");
}

fn register_runtime_catalog(bus: &ToolBus, backend: Arc<dyn RuntimeToolBackend>) {
    // 1..=9: ReadOnly class
    register_runtime_tool::<ProjectStatusArgs>(
        bus,
        Arc::clone(&backend),
        "project_status",
        "工程状态",
        "读取当前受信任工程的目标芯片、板卡、构建档位、产物摘要与工具包状态（只读，不访问设备）。",
        OperationClass::ReadOnly,
    );

    register_runtime_tool::<DebugSnapshotArgs>(
        bus,
        Arc::clone(&backend),
        TOOL_DEBUG_SNAPSHOT,
        "硬件在环调试快照",
        "一次性只读汇总当前工程目标芯片内存模型、构建新鲜度（buildStale）、Flash/RAM 余量、C 语法树健康度与观测会话状态。",
        OperationClass::ReadOnly,
    );

    let ast_descriptor = ToolDescriptor::for_args::<CAstInspectArgs>(
        TOOL_C_AST_INSPECT,
        "C 语法结构检查",
        "基于 tree-sitter 离线解析内联 C 源码或受控工程内 .c/.h 文件，返回函数定义行跨度列表与语法错误行号。",
        OperationClass::ReadOnly,
    );
    let ast_handler = Arc::new(RuntimeBackendAstHandler {
        backend: Arc::clone(&backend),
    });
    bus.register_tool(ast_descriptor, ast_handler)
        .expect("standard `c_ast_inspect` registration cannot fail");

    register_runtime_tool::<SizeReportArgs>(
        bus,
        Arc::clone(&backend),
        "size_report",
        "固件体积报告",
        "离线读取最近一次成功编译的 ELF/Map 容量报告：Flash/RAM 占用、末尾保留区余量与最大符号。",
        OperationClass::ReadOnly,
    );

    register_runtime_tool::<ListSymbolsArgs>(
        bus,
        Arc::clone(&backend),
        "list_symbols",
        "静态变量列表",
        "离线枚举当前构建 ELF 中的全局与 static 变量及其无歧义 DWARF 观察表达式。",
        OperationClass::ReadOnly,
    );

    register_runtime_tool::<ReadSymbolsArgs>(
        bus,
        Arc::clone(&backend),
        "read_symbols",
        "不停机读取变量",
        "经 ST-LINK SWD 不停核读取正在运行固件中的 DWARF 变量值（外部结果标注 untrusted）。",
        OperationClass::ReadOnly,
    );

    register_runtime_tool::<ReadMemoryArgs>(
        bus,
        Arc::clone(&backend),
        "read_memory",
        "不停机读取内存",
        "经 ST-LINK SWD 不停核读取目标芯片合法 RAM/Flash 地址区间的原始字节（拒绝外设寄存器读取）。",
        OperationClass::ReadOnly,
    );

    register_runtime_tool::<FramebufferSnapshotArgs>(
        bus,
        Arc::clone(&backend),
        "framebuffer_snapshot",
        "显存画面快照",
        "经 ST-LINK SWD 不停核抓取 OLED/LCD 帧缓冲变量并返回 JSON 元数据与 base64 PNG 图像内容块。",
        OperationClass::ReadOnly,
    );

    register_runtime_tool::<MonitorReadArgs>(
        bus,
        Arc::clone(&backend),
        "monitor_read",
        "读取串口或 RTT 输出",
        "增量有界读取共享串口或 SEGGER RTT 上行通道日志（输出文本标注 untrusted）。",
        OperationClass::ReadOnly,
    );

    // 10..=11: Compile class
    register_runtime_tool::<BuildProjectArgs>(
        bus,
        Arc::clone(&backend),
        "build_project",
        "编译工程",
        "执行工程 CMake/编译与钩子流程并返回结构化编译诊断与容量摘要（工具原始输出标注 untrusted）。",
        OperationClass::Compile,
    );

    register_runtime_tool::<HostUnitTestArgs>(
        bus,
        Arc::clone(&backend),
        "host_unit_test",
        "主机单元测试",
        "在宿主机编译并运行工程 tests/ 单元测试（可用时启用 ASan/UBSan），不访问目标硬件。",
        OperationClass::Compile,
    );

    // 12..=15: DeviceWrite class
    register_runtime_tool::<WriteSymbolArgs>(
        bus,
        Arc::clone(&backend),
        "write_symbol",
        "不停机写入变量",
        "经 ST-LINK SWD 不停核修改目标芯片 RAM 中的单个标量变量并读回校验（直接改变运行态）。",
        OperationClass::DeviceWrite,
    );

    register_runtime_tool::<FlashFirmwareArgs>(
        bus,
        Arc::clone(&backend),
        "flash_firmware",
        "烧写固件",
        "经 ST-LINK 或串口将当前工程固件擦除并烧写到目标芯片 Flash（破坏性设备写操作）。",
        OperationClass::DeviceWrite,
    );

    register_runtime_tool::<ResetTargetArgs>(
        bus,
        Arc::clone(&backend),
        "reset_target",
        "复位目标芯片",
        "经 ST-LINK SWD 触发目标芯片硬件复位。",
        OperationClass::DeviceWrite,
    );

    register_runtime_tool::<MonitorWriteArgs>(
        bus,
        backend,
        "monitor_write",
        "串口或 RTT 发送",
        "向目标设备串口或 SEGGER RTT 下行通道发送指令文本。",
        OperationClass::DeviceWrite,
    );
}
