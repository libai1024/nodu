// SPDX-License-Identifier: MIT
//! Structured error hierarchy for [`crate::ToolBus`], MCP transport, and `rig-core` model gateways.

use std::error::Error;
use std::io;
use std::path::PathBuf;

use crate::policy::OperationClass;

/// Boxed thread-safe upstream error preserved as an [`Error::source`].
pub type BoxedSourceError = Box<dyn Error + Send + Sync + 'static>;

/// Alias for [`BusError`] matching workspace-wide crate error naming conventions.
pub type AiBusError = BusError;

/// Structured failures produced by [`crate::ToolBus`], [`crate::NoduMcpServer`], or [`crate::ModelGatewayConfig`].
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
#[must_use]
pub enum BusError {
    /// Requested tool identifier is not registered on the bus.
    #[error("unknown tool `{name}`")]
    UnknownTool {
        /// Unrecognized tool identifier.
        name: String,
    },

    /// Attempted to register two tools under the same canonical identifier.
    #[error("duplicate tool registration `{name}`")]
    DuplicateTool {
        /// Conflicting tool identifier.
        name: String,
    },

    /// Session capability set or approval policy rejected the operation.
    #[error("permission denied for tool `{tool}` ({required}): {reason}")]
    PermissionDenied {
        /// Tool identifier that was blocked.
        tool: String,
        /// Hardware operation class required by the tool.
        required: OperationClass,
        /// Policy explanation for the rejection.
        reason: String,
    },

    /// Operation requires explicit interactive confirmation from a human operator.
    #[error("interactive approval required for tool `{tool}` (request `{request_id}`): {summary}")]
    ApprovalRequired {
        /// Tool identifier awaiting confirmation.
        tool: String,
        /// Unique interactive approval ticket identifier.
        request_id: String,
        /// Human-readable summary of the pending action.
        summary: String,
    },

    /// Tool arguments failed JSON deserialization or domain validation.
    #[error("invalid arguments for tool `{tool}`: {message}")]
    InvalidArguments {
        /// Tool identifier whose input failed validation.
        tool: String,
        /// Validation diagnostic message.
        message: String,
        /// Optional underlying JSON decoding failure.
        #[source]
        source: Option<serde_json::Error>,
    },

    /// Tool handler started after passing authorization but failed during execution.
    #[error("tool `{tool}` execution failed: {message}")]
    ExecutionFailed {
        /// Tool identifier that failed.
        tool: String,
        /// Failure diagnostic message.
        message: String,
        /// Optional underlying cause.
        #[source]
        source: Option<BoxedSourceError>,
    },

    /// Project C source scan or snapshot construction failed, such as encountering a symlink.
    #[error("snapshot scan failed{}: {message}", format_optional_path(path.as_ref()))]
    SnapshotScan {
        /// Offending filesystem path when applicable.
        path: Option<PathBuf>,
        /// Diagnostic message explaining why scanning stopped.
        message: String,
        /// Optional underlying filesystem I/O error.
        #[source]
        source: Option<io::Error>,
    },

    /// [`crate::SecretGuard`] detected a configured credential in streamed model output.
    #[error("secret guard aborted output stream: {detail}")]
    SecretLeakDetected {
        /// Redacted description of the interception event.
        detail: String,
    },

    /// Standard MCP server initialization or transport loop failed.
    #[error("mcp transport failed: {message}")]
    McpTransport {
        /// Transport diagnostic summary.
        message: String,
        /// Optional underlying `rmcp` or runtime cause.
        #[source]
        source: Option<BoxedSourceError>,
    },

    /// LLM provider gateway configuration or dry-run request validation failed.
    #[error("provider `{provider}` configuration error: {message}")]
    ProviderConfig {
        /// Provider kind label.
        provider: String,
        /// Configuration validation message.
        message: String,
        /// Optional underlying `rig-core` error.
        #[source]
        source: Option<BoxedSourceError>,
    },
}

fn format_optional_path(path: Option<&PathBuf>) -> String {
    match path {
        Some(p) => format!(" at `{}`", p.display()),
        None => String::new(),
    }
}

impl BusError {
    /// Constructs [`BusError::UnknownTool`].
    pub fn unknown_tool(name: impl Into<String>) -> Self {
        Self::UnknownTool { name: name.into() }
    }

    /// Constructs [`BusError::DuplicateTool`].
    pub fn duplicate_tool(name: impl Into<String>) -> Self {
        Self::DuplicateTool { name: name.into() }
    }

    /// Constructs [`BusError::PermissionDenied`].
    pub fn permission_denied(
        tool: impl Into<String>,
        required: OperationClass,
        reason: impl Into<String>,
    ) -> Self {
        Self::PermissionDenied {
            tool: tool.into(),
            required,
            reason: reason.into(),
        }
    }

    /// Constructs [`BusError::ApprovalRequired`].
    pub fn approval_required(
        tool: impl Into<String>,
        request_id: impl Into<String>,
        summary: impl Into<String>,
    ) -> Self {
        Self::ApprovalRequired {
            tool: tool.into(),
            request_id: request_id.into(),
            summary: summary.into(),
        }
    }

    /// Constructs [`BusError::InvalidArguments`] without an underlying `serde_json` error.
    pub fn invalid_arguments(tool: impl Into<String>, message: impl Into<String>) -> Self {
        Self::InvalidArguments {
            tool: tool.into(),
            message: message.into(),
            source: None,
        }
    }

    /// Constructs [`BusError::InvalidArguments`] preserving a `serde_json::Error` cause.
    pub fn invalid_arguments_with_source(
        tool: impl Into<String>,
        message: impl Into<String>,
        source: serde_json::Error,
    ) -> Self {
        Self::InvalidArguments {
            tool: tool.into(),
            message: message.into(),
            source: Some(source),
        }
    }

    /// Constructs [`BusError::ExecutionFailed`] without a wrapped cause.
    pub fn execution_failed(tool: impl Into<String>, message: impl Into<String>) -> Self {
        Self::ExecutionFailed {
            tool: tool.into(),
            message: message.into(),
            source: None,
        }
    }

    /// Constructs [`BusError::ExecutionFailed`] preserving an upstream error cause.
    pub fn execution_failed_with_source<E>(
        tool: impl Into<String>,
        message: impl Into<String>,
        source: E,
    ) -> Self
    where
        E: Error + Send + Sync + 'static,
    {
        Self::ExecutionFailed {
            tool: tool.into(),
            message: message.into(),
            source: Some(Box::new(source)),
        }
    }

    /// Constructs [`BusError::SnapshotScan`].
    pub fn snapshot_scan(
        path: Option<PathBuf>,
        message: impl Into<String>,
        source: Option<io::Error>,
    ) -> Self {
        Self::SnapshotScan {
            path,
            message: message.into(),
            source,
        }
    }

    /// Constructs [`BusError::SecretLeakDetected`].
    pub fn secret_leak_detected(detail: impl Into<String>) -> Self {
        Self::SecretLeakDetected {
            detail: detail.into(),
        }
    }

    /// Constructs [`BusError::McpTransport`] without an upstream error cause.
    pub fn mcp_transport_message(message: impl Into<String>) -> Self {
        Self::McpTransport {
            message: message.into(),
            source: None,
        }
    }

    /// Constructs [`BusError::McpTransport`] preserving an upstream transport error.
    pub fn mcp_transport<E>(message: impl Into<String>, source: E) -> Self
    where
        E: Error + Send + Sync + 'static,
    {
        Self::McpTransport {
            message: message.into(),
            source: Some(Box::new(source)),
        }
    }

    /// Constructs [`BusError::ProviderConfig`] without an upstream error cause.
    pub fn provider_config(provider: impl Into<String>, message: impl Into<String>) -> Self {
        Self::ProviderConfig {
            provider: provider.into(),
            message: message.into(),
            source: None,
        }
    }

    /// Constructs [`BusError::ProviderConfig`] preserving an upstream error cause.
    pub fn provider_config_with_source<E>(
        provider: impl Into<String>,
        message: impl Into<String>,
        source: E,
    ) -> Self
    where
        E: Error + Send + Sync + 'static,
    {
        Self::ProviderConfig {
            provider: provider.into(),
            message: message.into(),
            source: Some(Box::new(source)),
        }
    }
}

const _: () = {
    const fn assert_error_bounds<T: Error + Send + Sync + 'static>() {}
    assert_error_bounds::<BusError>();
};
