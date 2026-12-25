// SPDX-License-Identifier: MIT
//! Official `rmcp` (`modelcontextprotocol/rust-sdk`) server adapter over [`crate::ToolBus`].

use std::sync::Arc;

use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorCode, ErrorData,
    Implementation, JsonObject, ListToolsResult, PaginatedRequestParams, ServerCapabilities,
    ServerConfig, Tool, ToolAnnotations,
};
use rmcp::service::{QuitReason, RequestContext};
use rmcp::transport::IntoTransport;
use rmcp::{RoleServer, ServerHandler, ServiceExt as _};
use serde_json::{Map, Value};

use crate::error::BusError;
use crate::policy::{ApprovalPolicy, CapabilitySet, OperationClass, StaticCapabilityPolicy};
use crate::tools::{ToolBus, ToolDescriptor, ToolInvocationContext, ToolPayload};
use crate::untrusted::UNTRUSTED_DATA_NOTE;

/// Standard MCP server routing `tools/list` and `tools/call` through [`ToolBus`] capability and approval guards.
#[derive(Debug, Clone)]
pub struct NoduMcpServer {
    bus: Arc<ToolBus>,
    capabilities: CapabilitySet,
    policy: Arc<dyn ApprovalPolicy>,
    invocation_context: ToolInvocationContext,
}

impl NoduMcpServer {
    /// Constructs a new [`NoduMcpServer`] with explicit `bus`, `capabilities`, and `policy`.
    #[must_use]
    pub fn new(
        bus: Arc<ToolBus>,
        capabilities: CapabilitySet,
        policy: Arc<dyn ApprovalPolicy>,
    ) -> Self {
        let invocation_context = ToolInvocationContext::new().with_policy(Arc::clone(&policy));
        Self {
            bus,
            capabilities,
            policy,
            invocation_context,
        }
    }

    /// Constructs a [`NoduMcpServer`] using [`CapabilitySet::mcp_default`] (`{ReadOnly, Compile}`)
    /// and [`StaticCapabilityPolicy`].
    #[must_use]
    pub fn with_mcp_defaults(bus: Arc<ToolBus>) -> Self {
        Self::new(
            bus,
            CapabilitySet::mcp_default(),
            Arc::new(StaticCapabilityPolicy::new()),
        )
    }

    /// Attaches a controlled project directory for relative file inspection and snapshot tools.
    #[must_use]
    pub fn with_project_root(mut self, project_root: impl Into<std::path::PathBuf>) -> Self {
        self.invocation_context = self.invocation_context.with_project_root(project_root);
        self
    }

    /// Replaces the [`ToolInvocationContext`] used when dispatching tools.
    #[must_use]
    pub fn with_invocation_context(mut self, context: ToolInvocationContext) -> Self {
        self.invocation_context = context;
        self
    }

    /// Borrows the underlying [`ToolBus`].
    #[must_use]
    pub fn bus(&self) -> &ToolBus {
        &self.bus
    }

    /// Borrows the active session [`CapabilitySet`].
    pub const fn capabilities(&self) -> &CapabilitySet {
        &self.capabilities
    }

    /// Borrows the active [`ApprovalPolicy`].
    #[must_use]
    pub fn policy(&self) -> &dyn ApprovalPolicy {
        self.policy.as_ref()
    }

    /// Builds the capability-filtered list of `rmcp::model::Tool` definitions from `schemars` schemas.
    #[must_use]
    pub fn mcp_tools(&self) -> Vec<Tool> {
        self.bus
            .list_tools(&self.capabilities)
            .into_iter()
            .map(descriptor_to_mcp_tool)
            .collect()
    }

    /// Invokes a tool on the underlying [`ToolBus`] and formats the response as an MCP [`CallToolResult`].
    ///
    /// Preserves the typed [`BusError`] (including [`BusError::PermissionDenied`]) before JSON-RPC error mapping.
    ///
    /// # Errors
    ///
    /// Propagates any [`BusError`] returned by [`ToolBus::call_tool`] or JSON payload serialization.
    pub async fn call_bus_tool(
        &self,
        name: &str,
        arguments: Option<JsonObject>,
    ) -> Result<CallToolResult, BusError> {
        let args_value = Value::Object(arguments.unwrap_or_else(Map::new));
        let payload = self
            .bus
            .call_tool(
                name,
                args_value,
                &self.capabilities,
                self.policy.as_ref(),
                &self.invocation_context,
            )
            .await?;
        payload_to_call_tool_result(name, payload)
    }

    /// Serves the MCP protocol over standard input/output (`rmcp::transport::io::stdio()`) until EOF or cancellation.
    ///
    /// # Errors
    ///
    /// Returns [`BusError::McpTransport`] if handshake initialization or transport execution fails.
    pub async fn serve_stdio(self) -> Result<(), BusError> {
        self.serve_transport(rmcp::transport::io::stdio()).await
    }

    /// Serves the MCP protocol over an arbitrary `rmcp` transport (such as `stdio()` or an in-memory duplex stream).
    ///
    /// # Errors
    ///
    /// Returns [`BusError::McpTransport`] if the MCP handshake or background service task fails.
    pub async fn serve_transport<T, E, A>(self, transport: T) -> Result<(), BusError>
    where
        T: IntoTransport<RoleServer, E, A>,
        E: std::error::Error + Send + Sync + 'static,
    {
        let running = self
            .serve(transport)
            .await
            .map_err(|err| BusError::mcp_transport("failed to initialize mcp server", err))?;
        let quit = running
            .waiting()
            .await
            .map_err(|err| BusError::mcp_transport("mcp server task panicked", err))?;
        map_quit_reason(quit)
    }
}

pub(crate) fn map_quit_reason(quit: QuitReason) -> Result<(), BusError> {
    match quit {
        QuitReason::Closed => Ok(()),
        QuitReason::Cancelled => Err(BusError::mcp_transport_message(
            "mcp transport loop was cancelled before clean EOF",
        )),
        QuitReason::JoinError(err) => Err(BusError::mcp_transport(
            "mcp transport task join error",
            err,
        )),
        other => Err(BusError::mcp_transport_message(format!(
            "mcp transport terminated with unexpected reason: {other:?}"
        ))),
    }
}

impl ServerHandler for NoduMcpServer {
    fn get_info(&self) -> ServerConfig {
        let capabilities = ServerCapabilities::builder().enable_tools().build();
        let server_info = Implementation::new("nodu-ai-bus", env!("CARGO_PKG_VERSION"))
            .with_title("Nodu Hardware-in-the-Loop AI Bus")
            .with_description(
                "Capability-scoped embedded hardware-in-the-loop MCP server for Nodu 2.0.",
            );
        let mut config = ServerConfig::default();
        config.capabilities = capabilities;
        config.server_info = server_info;
        config.instructions = Some(UNTRUSTED_DATA_NOTE.to_owned());
        config
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        let desc = self.bus.authorized_descriptor(name, &self.capabilities)?;
        Some(descriptor_to_mcp_tool(desc))
    }

    fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = Result<ListToolsResult, ErrorData>> + Send + '_ {
        std::future::ready(Ok(ListToolsResult::with_all_items(self.mcp_tools())))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        match self.call_bus_tool(&request.name, request.arguments).await {
            Ok(result) => Ok(CallToolResponse::from(result)),
            Err(err) => map_bus_error_to_mcp(err),
        }
    }
}

/// Converts a [`ToolDescriptor`] and its `schemars`-generated schema into an `rmcp::model::Tool`.
#[must_use]
pub fn descriptor_to_mcp_tool(descriptor: ToolDescriptor) -> Tool {
    let is_read_only = descriptor.operation_class.is_read_only();
    let is_destructive = matches!(
        descriptor.operation_class,
        OperationClass::DeviceWrite
            | OperationClass::DebugHalt
            | OperationClass::ToolingMaintenance
    );
    let annotations = ToolAnnotations::with_title(descriptor.title.clone())
        .read_only(is_read_only)
        .destructive(is_destructive)
        .idempotent(is_read_only)
        .open_world(false);

    Tool::new(
        descriptor.name,
        descriptor.description,
        descriptor.input_schema,
    )
    .with_title(descriptor.title)
    .with_annotations(annotations)
}

/// Converts a [`ToolPayload`] into a standard MCP [`CallToolResult`] with JSON text, `structured_content`,
/// and any base64 PNG [`ContentBlock::Image`] attachments.
///
/// # Errors
///
/// Returns [`BusError::ExecutionFailed`] if serializing `payload.data` to JSON text fails.
pub fn payload_to_call_tool_result(
    tool_name: &str,
    payload: ToolPayload,
) -> Result<CallToolResult, BusError> {
    let json_text = serde_json::to_string(&payload.data).map_err(|err| {
        BusError::execution_failed_with_source(
            tool_name,
            "failed to serialize tool JSON response",
            err,
        )
    })?;
    let mut content = Vec::with_capacity(1 + payload.images.len());
    content.push(ContentBlock::text(json_text));
    for image in payload.images {
        content.push(ContentBlock::image(image.base64_data, image.mime_type));
    }
    let mut result = CallToolResult::success(content);
    result.structured_content = Some(payload.data);
    Ok(result)
}

fn map_bus_error_to_mcp(error: BusError) -> Result<CallToolResponse, ErrorData> {
    match error {
        BusError::UnknownTool { ref name } => Err(ErrorData::new(
            ErrorCode::METHOD_NOT_FOUND,
            error.to_string(),
            Some(serde_json::json!({
                "code": "unknown_tool",
                "tool": name,
            })),
        )),
        BusError::PermissionDenied {
            ref tool,
            required,
            ref reason,
        } => Err(ErrorData::invalid_request(
            error.to_string(),
            Some(serde_json::json!({
                "code": "permission_denied",
                "tool": tool,
                "requiredClass": required,
                "reason": reason,
            })),
        )),
        BusError::ApprovalRequired {
            ref tool,
            ref request_id,
            ref summary,
        } => Err(ErrorData::invalid_request(
            error.to_string(),
            Some(serde_json::json!({
                "code": "approval_required",
                "tool": tool,
                "requestId": request_id,
                "summary": summary,
            })),
        )),
        BusError::InvalidArguments {
            ref tool,
            ref message,
            ..
        } => Err(ErrorData::invalid_params(
            error.to_string(),
            Some(serde_json::json!({
                "code": "invalid_arguments",
                "tool": tool,
                "detail": message,
            })),
        )),
        other => Ok(CallToolResponse::from(CallToolResult::structured_error(
            serde_json::json!({
                "code": "execution_failed",
                "message": other.to_string(),
            }),
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_reason_closed_is_ok_and_cancelled_or_join_error_fails_closed() {
        assert!(map_quit_reason(QuitReason::Closed).is_ok());

        let cancelled_err =
            map_quit_reason(QuitReason::Cancelled).expect_err("Cancelled must return McpTransport");
        assert!(matches!(cancelled_err, BusError::McpTransport { .. }));
    }

    #[tokio::test]
    async fn quit_reason_join_error_preserves_transport_failure() {
        let handle = tokio::spawn(async {
            panic!("simulated transport worker panic");
        });
        let join_err = handle.await.expect_err("task panicked");
        let mapped = map_quit_reason(QuitReason::JoinError(join_err))
            .expect_err("JoinError must map to McpTransport");
        assert!(matches!(mapped, BusError::McpTransport { .. }));
        assert!(std::error::Error::source(&mapped).is_some());
    }
}
