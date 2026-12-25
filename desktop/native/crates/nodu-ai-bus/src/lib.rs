// SPDX-License-Identifier: MIT
//! Transport-agnostic hardware-in-the-loop AI debug `ToolBus`, authorization classes, untrusted text envelopes, and debug context snapshots.

#![forbid(unsafe_code)]
#![warn(
    missing_docs,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::needless_pass_by_value,
    clippy::struct_excessive_bools
)]

pub mod error;
pub mod mcp_bridge;
pub mod policy;
pub mod rig_bridge;
pub mod snapshot;
pub mod tools;
pub mod untrusted;

pub use error::{AiBusError, BoxedSourceError, BusError};
pub use mcp_bridge::{NoduMcpServer, descriptor_to_mcp_tool, payload_to_call_tool_result};
pub use policy::{
    ApprovalDecision, ApprovalPolicy, ApprovalRequest, CapabilitySet, OperationClass,
    StaticCapabilityPolicy,
};
pub use rig_bridge::{
    ApiKeySecret, HttpTransportPolicy, ModelGatewayConfig, ProviderKind, REDACTED_SECRET_LITERAL,
    RigHilTool, RigProviderClient, SecretGuard,
};
pub use snapshot::{
    ArtifactSummary, AstFunctionSpan, AstSyntaxStatus, CSourceHealth, FileAstSummary,
    FreshnessState, HardwareDebugSnapshot, MAX_SCANNED_SOURCE_FILES, MemoryRegionSummary,
    MonitorConnectionState, MonitorSessionSummary, ProbeOperatingMode, SNAPSHOT_SCHEMA_VERSION,
    TargetSummary,
};
pub use tools::{
    BoxToolFuture, BuildProjectArgs, CAstInspectArgs, DebugSnapshotArgs, FlashBuildMode,
    FlashFirmwareArgs, FlashMethod, FramebufferPixelFormat, FramebufferSnapshotArgs, HilToolSpec,
    HostUnitTestArgs, ImageAttachment, LineEnding, ListSymbolsArgs, MemoryAddress, MonitorReadArgs,
    MonitorSourceKind, MonitorWriteArgs, ProjectStatusArgs, ReadMemoryArgs, ReadSymbolsArgs,
    ResetTargetArgs, RuntimeToolBackend, STANDALONE_TOOL_NAMES, STANDARD_TOOL_NAMES,
    ScalarWriteValue, SizeReportArgs, TOOL_C_AST_INSPECT, TOOL_DEBUG_SNAPSHOT, ToolBus,
    ToolCallOutput, ToolDescriptor, ToolHandler, ToolInvocationContext, ToolPayload,
    WriteSymbolArgs, execute_builtin_c_ast_inspect, schema_object_for, standard_catalog_specs,
};
pub use untrusted::{UNTRUSTED_DATA_NOTE, UntrustedEnvelope, UntrustedText};
