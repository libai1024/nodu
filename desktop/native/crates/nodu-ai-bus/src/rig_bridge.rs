// SPDX-License-Identifier: MIT
//! `rig-core` (`0xPlaygrounds/rig`) `Tool` adapter, streaming [`SecretGuard`], and multi-provider [`ModelGatewayConfig`].

use std::fmt;
use std::sync::Arc;

use rig_core::DynModel;
use rig_core::completion::{CompletionRequest, Message, ToolAnnotations, ToolDefinition};
use rig_core::message::ToolName;
use rig_core::operation::Completion;
use rig_core::providers::anthropic::{Anthropic, AnthropicConfig};
use rig_core::providers::deepseek;
use rig_core::providers::gemini::{Gemini, GeminiConfig};
use rig_core::providers::ollama::{Ollama, OllamaConfig};
use rig_core::providers::openai::wire::DEEPSEEK;
use rig_core::providers::openai::{OpenAI, OpenAIConfig, Route};
use rig_core::tool::{DynamicTool, Tool, ToolContext, ToolExecutionError, ToolOutput};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::BusError;
use crate::policy::{ApprovalPolicy, CapabilitySet, OperationClass};
use crate::tools::{ToolBus, ToolDescriptor, ToolInvocationContext};

/// Redaction placeholder emitted by `Debug` and `Serialize` implementations for secret credentials.
pub const REDACTED_SECRET_LITERAL: &str = "[REDACTED]";

// ============================================================================
// RigHilTool & ToolBus::rig_tools
// ============================================================================

/// `rig_core::tool::Tool` adapter backed by [`ToolBus`], `schemars` JSON Schemas, and hardware capability guards.
#[derive(Debug, Clone)]
pub struct RigHilTool {
    bus: ToolBus,
    descriptor: ToolDescriptor,
    tool_name: ToolName,
    capabilities: CapabilitySet,
    policy: Arc<dyn ApprovalPolicy>,
    invocation_context: ToolInvocationContext,
}

impl RigHilTool {
    /// Creates a [`RigHilTool`] binding `descriptor` to `bus`, `capabilities`, and `context`.
    ///
    /// # Errors
    ///
    /// Returns [`BusError::InvalidArguments`] if `descriptor.name` is empty.
    pub fn new(
        bus: ToolBus,
        descriptor: ToolDescriptor,
        capabilities: CapabilitySet,
        context: ToolInvocationContext,
    ) -> Result<Self, BusError> {
        let tool_name = ToolName::new(descriptor.name.clone()).map_err(|_| {
            BusError::invalid_arguments(&descriptor.name, "rig ToolName must not be empty")
        })?;
        let policy = Arc::clone(&context.approval_policy);
        Ok(Self {
            bus,
            descriptor,
            tool_name,
            capabilities,
            policy,
            invocation_context: context,
        })
    }

    /// Returns the runtime canonical tool name (such as `"c_ast_inspect"`).
    #[must_use]
    pub fn name(&self) -> &str {
        &self.descriptor.name
    }

    /// Returns the [`OperationClass`] bound to this tool.
    #[must_use]
    pub const fn operation_class(&self) -> OperationClass {
        self.descriptor.operation_class
    }

    /// Borrows the underlying [`ToolDescriptor`].
    #[must_use]
    pub const fn descriptor(&self) -> &ToolDescriptor {
        &self.descriptor
    }

    /// Builds a `rig_core::completion::ToolDefinition` directly reusing the `schemars`-derived JSON Schema.
    #[must_use]
    pub fn definition(&self) -> ToolDefinition {
        ToolDefinition::new(
            self.tool_name.clone(),
            self.descriptor.description.clone(),
            self.parameters(),
        )
        .with_annotations(self.annotations())
    }

    /// Converts this adapter into a runtime-named `rig_core::tool::DynamicTool` for multi-tool `Serve` dispatch.
    #[must_use]
    pub fn to_dynamic_tool(&self) -> DynamicTool {
        let this = self.clone();
        let name = self.tool_name.clone();
        let description = self.descriptor.description.clone();
        let parameters = self.parameters();
        let annotations = self.annotations();
        DynamicTool::new_with_context(name, description, parameters, move |ctx, args| {
            let tool = this.clone();
            Box::pin(async move {
                match <Self as Tool>::call(&tool, ctx, args).await {
                    Ok(val) => Ok(ToolOutput::json(val)),
                    Err(err) => Err(tool.map_error(err)),
                }
            })
        })
        .with_annotations(annotations)
    }

    /// Consumes this adapter into a `rig_core::tool::DynamicTool`.
    #[must_use]
    pub fn into_dynamic_tool(self) -> DynamicTool {
        self.to_dynamic_tool()
    }
}

impl Tool for RigHilTool {
    const NAME: &'static str = "nodu_hil_tool";
    type Args = Value;
    type Output = Value;
    type Error = BusError;

    fn description(&self) -> String {
        self.descriptor.description.clone()
    }

    fn parameters(&self) -> Value {
        Value::Object((*self.descriptor.input_schema).clone())
    }

    fn annotations(&self) -> ToolAnnotations {
        let is_read_only = self.descriptor.operation_class.is_read_only();
        let is_destructive = matches!(
            self.descriptor.operation_class,
            OperationClass::DeviceWrite
                | OperationClass::DebugHalt
                | OperationClass::ToolingMaintenance
        );
        ToolAnnotations::default()
            .with_title(self.descriptor.title.clone())
            .with_read_only(is_read_only)
            .with_destructive(is_destructive)
            .with_idempotent(is_read_only)
            .with_open_world(false)
    }

    fn map_error(&self, error: Self::Error) -> ToolExecutionError {
        match &error {
            BusError::PermissionDenied { .. } | BusError::ApprovalRequired { .. } => {
                ToolExecutionError::refused(error.to_string()).with_source(error)
            }
            BusError::InvalidArguments { .. } => {
                ToolExecutionError::invalid_args(error.to_string()).with_source(error)
            }
            BusError::UnknownTool { .. } => {
                ToolExecutionError::not_found(error.to_string()).with_source(error)
            }
            _ => ToolExecutionError::other(error.to_string()).with_source(error),
        }
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        args: Self::Args,
    ) -> Result<Self::Output, Self::Error> {
        let payload = self
            .bus
            .call_tool(
                &self.descriptor.name,
                args,
                &self.capabilities,
                self.policy.as_ref(),
                &self.invocation_context,
            )
            .await?;
        Ok(payload.into_json_value())
    }
}

impl ToolBus {
    /// Exports all capability-permitted tools on this [`ToolBus`] as [`RigHilTool`] adapters.
    #[must_use]
    pub fn rig_tools(
        &self,
        capabilities: &CapabilitySet,
        ctx: &ToolInvocationContext,
    ) -> Vec<RigHilTool> {
        self.list_tools(capabilities)
            .into_iter()
            .filter_map(|desc| {
                RigHilTool::new(self.clone(), desc, capabilities.clone(), ctx.clone()).ok()
            })
            .collect()
    }

    /// Creates a [`RigHilTool`] handle for a specific registered tool name bound to `capabilities` and `ctx`.
    ///
    /// Even if `capabilities` does not grant the tool's [`OperationClass`], the handle can be
    /// constructed so direct `<RigHilTool as rig_core::tool::Tool>::call` invocations deterministically
    /// enforce the [`ToolBus`] capability and approval guard.
    ///
    /// # Errors
    ///
    /// Returns [`BusError::UnknownTool`] if `name` is not registered on this [`ToolBus`].
    pub fn rig_tool(
        &self,
        name: &str,
        capabilities: &CapabilitySet,
        ctx: &ToolInvocationContext,
    ) -> Result<RigHilTool, BusError> {
        let Some(desc) = self.descriptor(name) else {
            return Err(BusError::unknown_tool(name));
        };
        RigHilTool::new(self.clone(), desc, capabilities.clone(), ctx.clone())
    }
}

// ============================================================================
// ApiKeySecret & Sliding-Window SecretGuard
// ============================================================================

/// Secret API credential wrapper whose `Debug` and `Serialize` outputs are always `"[REDACTED]"`.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct ApiKeySecret {
    raw: String,
}

impl ApiKeySecret {
    /// Wraps a raw API key string.
    #[must_use]
    pub fn new(raw: impl Into<String>) -> Self {
        Self { raw: raw.into() }
    }

    /// Returns `true` if the secret is empty or whitespace-only.
    #[must_use]
    pub fn is_blank(&self) -> bool {
        self.raw.trim().is_empty()
    }

    /// Explicitly exposes the raw credential slice for outbound HTTP authentication headers or [`SecretGuard`] matching.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.raw
    }
}

impl From<&str> for ApiKeySecret {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for ApiKeySecret {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl fmt::Debug for ApiKeySecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED_SECRET_LITERAL)
    }
}

impl Serialize for ApiKeySecret {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(REDACTED_SECRET_LITERAL)
    }
}

impl<'de> Deserialize<'de> for ApiKeySecret {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        if s.trim() == REDACTED_SECRET_LITERAL {
            return Err(serde::de::Error::custom(
                "cannot deserialize redacted placeholder '[REDACTED]' as an API key; supply the real secret or omit api_key",
            ));
        }
        Ok(Self { raw: s })
    }
}

/// Sliding-window stream filter that detects and aborts if an API key is echoed in LLM output chunks.
///
/// Retains a bounded overlap tail of `max_secret_bytes - 1` across chunk boundaries so credentials
/// split across arbitrarily small SSE token deltas are still caught immediately.
#[derive(Clone)]
pub struct SecretGuard {
    secrets: Vec<ApiKeySecret>,
    max_secret_bytes: usize,
    overlap_tail: String,
    holdback_buffer: String,
    tripped: bool,
}

impl fmt::Debug for SecretGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let redacted_slots: Vec<&str> = self
            .secrets
            .iter()
            .map(|_| REDACTED_SECRET_LITERAL)
            .collect();
        f.debug_struct("SecretGuard")
            .field("secrets", &redacted_slots)
            .field("max_secret_bytes", &self.max_secret_bytes)
            .field("overlap_tail", &REDACTED_SECRET_LITERAL)
            .field("holdback_buffer", &REDACTED_SECRET_LITERAL)
            .field("tripped", &self.tripped)
            .finish()
    }
}

impl Default for SecretGuard {
    fn default() -> Self {
        Self::empty()
    }
}

impl SecretGuard {
    /// Creates a no-op [`SecretGuard`] tracking zero secrets.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            secrets: Vec::new(),
            max_secret_bytes: 0,
            overlap_tail: String::new(),
            holdback_buffer: String::new(),
            tripped: false,
        }
    }

    /// Creates a [`SecretGuard`] watching a single API key. Blank keys are ignored.
    #[must_use]
    pub fn new(secret: impl Into<ApiKeySecret>) -> Self {
        Self::from_secrets([secret.into()])
    }

    /// Creates a [`SecretGuard`] watching multiple credentials simultaneously.
    #[must_use]
    pub fn from_secrets(secrets: impl IntoIterator<Item = ApiKeySecret>) -> Self {
        let filtered: Vec<ApiKeySecret> = secrets
            .into_iter()
            .filter(|s| !s.expose().is_empty())
            .collect();
        let max_secret_bytes = filtered.iter().map(|s| s.expose().len()).max().unwrap_or(0);
        Self {
            secrets: filtered,
            max_secret_bytes,
            overlap_tail: String::new(),
            holdback_buffer: String::new(),
            tripped: false,
        }
    }

    /// Returns `true` if a secret leak has already tripped this guard.
    #[must_use]
    pub const fn is_tripped(&self) -> bool {
        self.tripped
    }

    /// Resets the sliding window state and clears any prior tripped flag for a fresh stream.
    pub fn reset(&mut self) {
        self.overlap_tail.clear();
        self.holdback_buffer.clear();
        self.tripped = false;
    }

    /// Inspects `chunk` against the sliding window, immediately aborting on any secret match.
    ///
    /// Once tripped, all subsequent calls on the same guard also return [`BusError::SecretLeakDetected`].
    ///
    /// # Errors
    ///
    /// Returns [`BusError::SecretLeakDetected`] (without echoing the secret) if any configured
    /// credential appears within `chunk` or across the boundary from the previous chunk.
    pub fn inspect_chunk(&mut self, chunk: &str) -> Result<(), BusError> {
        if self.tripped {
            return Err(BusError::secret_leak_detected(
                "stream already aborted due to earlier API key leak",
            ));
        }
        if self.secrets.is_empty() || chunk.is_empty() {
            return Ok(());
        }

        let mut window = String::with_capacity(self.overlap_tail.len() + chunk.len());
        window.push_str(&self.overlap_tail);
        window.push_str(chunk);

        if self.contains_any_secret(&window) {
            self.trip();
            return Err(BusError::secret_leak_detected(
                "configured API key plaintext detected in streamed output",
            ));
        }

        let keep_bytes = self.max_secret_bytes.saturating_sub(1);
        self.overlap_tail.clear();
        if keep_bytes > 0 {
            let start = floor_char_boundary(&window, window.len().saturating_sub(keep_bytes));
            self.overlap_tail.push_str(&window[start..]);
        }
        Ok(())
    }

    /// Feeds `chunk` through a holdback sliding window and returns only the prefix guaranteed free of partial secrets.
    ///
    /// Call [`SecretGuard::finish`] at end-of-stream to flush the remaining held-back tail.
    ///
    /// # Errors
    ///
    /// Returns [`BusError::SecretLeakDetected`] immediately if a configured secret matches.
    pub fn filter_chunk(&mut self, chunk: &str) -> Result<String, BusError> {
        if self.tripped {
            return Err(BusError::secret_leak_detected(
                "stream already aborted due to earlier API key leak",
            ));
        }
        if self.secrets.is_empty() {
            return Ok(chunk.to_owned());
        }
        if chunk.is_empty() {
            return Ok(String::new());
        }

        self.holdback_buffer.push_str(chunk);
        if self.contains_any_secret(&self.holdback_buffer) {
            self.trip();
            return Err(BusError::secret_leak_detected(
                "configured API key plaintext detected in streamed output",
            ));
        }

        let holdback = self.max_secret_bytes.saturating_sub(1);
        if self.holdback_buffer.len() <= holdback {
            return Ok(String::new());
        }
        let split_at =
            floor_char_boundary(&self.holdback_buffer, self.holdback_buffer.len() - holdback);
        let safe_prefix = self.holdback_buffer[..split_at].to_owned();
        self.holdback_buffer.drain(..split_at);
        Ok(safe_prefix)
    }

    /// Flushes any remaining held-back characters at the end of a stream after a final secret check.
    ///
    /// # Errors
    ///
    /// Returns [`BusError::SecretLeakDetected`] if the stream was tripped or the trailing buffer contains a secret.
    pub fn finish(&mut self) -> Result<String, BusError> {
        if self.tripped {
            return Err(BusError::secret_leak_detected(
                "stream already aborted due to earlier API key leak",
            ));
        }
        if self.contains_any_secret(&self.holdback_buffer) {
            self.trip();
            return Err(BusError::secret_leak_detected(
                "configured API key plaintext detected in trailing output",
            ));
        }
        self.overlap_tail.clear();
        Ok(std::mem::take(&mut self.holdback_buffer))
    }

    fn contains_any_secret(&self, haystack: &str) -> bool {
        self.secrets
            .iter()
            .any(|secret| haystack.contains(secret.expose()))
    }

    fn trip(&mut self) {
        self.tripped = true;
        self.overlap_tail.clear();
        self.holdback_buffer.clear();
    }
}

fn floor_char_boundary(text: &str, mut index: usize) -> usize {
    if index >= text.len() {
        return text.len();
    }
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

// ============================================================================
// Multi-Provider ModelGatewayConfig (`rig-core` Provider Factory)
// ============================================================================

/// Supported LLM provider backends routed through `rig-core`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderKind {
    /// OpenAI `/v1/chat/completions` (and OpenAI-compatible gateways).
    OpenAiChat,
    /// OpenAI `/v1/responses` API.
    OpenAiResponses,
    /// Anthropic `/v1/messages` API.
    Anthropic,
    /// Google Gemini `generateContent` / `streamGenerateContent` API.
    Gemini,
    /// DeepSeek Chat Completions dialect (`rig_core::providers::deepseek`).
    DeepSeek,
    /// Local or remote Ollama daemon (`rig_core::providers::ollama`).
    Ollama,
}

impl ProviderKind {
    /// Stable lowercase identifier for diagnostics and telemetry.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenAiChat => "openai-chat",
            Self::OpenAiResponses => "openai-responses",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::DeepSeek => deepseek::PROVIDER_NAME,
            Self::Ollama => "ollama",
        }
    }

    /// Returns `true` when the provider requires an API key credential.
    #[must_use]
    pub const fn requires_api_key(self) -> bool {
        !matches!(self, Self::Ollama)
    }
}

impl fmt::Display for ProviderKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Typed `rig-core` provider client constructed by [`ModelGatewayConfig::build_provider_client`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum RigProviderClient {
    /// OpenAI client configured for Chat Completions (`Route::Chat`).
    OpenAiChat(OpenAI),
    /// OpenAI client configured for the Responses API (`Route::Responses`).
    OpenAiResponses(OpenAI),
    /// Anthropic Messages client.
    Anthropic(Anthropic),
    /// Google Gemini client.
    Gemini(Gemini),
    /// DeepSeek dialect client on OpenAI's wire.
    DeepSeek(OpenAI),
    /// Ollama daemon client.
    Ollama(Ollama),
}

impl RigProviderClient {
    /// Returns the [`ProviderKind`] variant corresponding to this client.
    #[must_use]
    pub const fn kind(&self) -> ProviderKind {
        match self {
            Self::OpenAiChat(_) => ProviderKind::OpenAiChat,
            Self::OpenAiResponses(_) => ProviderKind::OpenAiResponses,
            Self::Anthropic(_) => ProviderKind::Anthropic,
            Self::Gemini(_) => ProviderKind::Gemini,
            Self::DeepSeek(_) => ProviderKind::DeepSeek,
            Self::Ollama(_) => ProviderKind::Ollama,
        }
    }
}

/// Transport security policy for custom [`ModelGatewayConfig::base_url`] overrides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum HttpTransportPolicy {
    /// Requires `https://` for any authenticated endpoint unless the host is loopback (`localhost`, `127.0.0.1`, `[::1]`).
    #[default]
    HttpsOrLoopbackOnly,
    /// Explicitly permits plaintext `http://` to non-loopback hosts even when sending an API key.
    AllowInsecureHttp,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if requires fn(&bool) -> bool signature"
)]
const fn is_false(flag: &bool) -> bool {
    !*flag
}

/// Strongly typed multi-provider LLM gateway configuration backed by `rig-core`.
///
/// Hand-implements [`fmt::Debug`] so `api_key` is always rendered as `"[REDACTED]"`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelGatewayConfig {
    /// Target LLM provider wire dialect.
    pub provider: ProviderKind,
    /// Provider model identifier (such as `"gpt-4o"`, `"claude-sonnet-4-6"`, `"deepseek-v4-flash"`, `"qwen3"`).
    pub model_id: String,
    /// Optional custom HTTP/HTTPS base URL override (for enterprise proxies or remote Ollama daemons).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Optional output token ceiling applied to generated [`CompletionRequest`]s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    /// Explicitly opt in to plaintext `http://` for non-loopback hosts when credentials are present (defaults to `false`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub allow_insecure_http: bool,
    /// Redacted API credential (`None` allowed for unauthenticated local [`ProviderKind::Ollama`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    api_key: Option<ApiKeySecret>,
}

impl fmt::Debug for ModelGatewayConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let redacted_key = self.api_key.as_ref().map(|_| REDACTED_SECRET_LITERAL);
        f.debug_struct("ModelGatewayConfig")
            .field("provider", &self.provider)
            .field("model_id", &self.model_id)
            .field("base_url", &self.base_url)
            .field("max_tokens", &self.max_tokens)
            .field("allow_insecure_http", &self.allow_insecure_http)
            .field("api_key", &redacted_key)
            .finish()
    }
}

impl ModelGatewayConfig {
    /// Creates a new [`ModelGatewayConfig`] for `provider` and `model_id` enforcing HTTPS by default.
    #[must_use]
    pub fn new(provider: ProviderKind, model_id: impl Into<String>) -> Self {
        Self {
            provider,
            model_id: model_id.into(),
            base_url: None,
            max_tokens: None,
            allow_insecure_http: false,
            api_key: None,
        }
    }

    /// Attaches an API key credential (stored inside [`ApiKeySecret`]).
    #[must_use]
    pub fn with_api_key(mut self, api_key: impl Into<ApiKeySecret>) -> Self {
        self.api_key = Some(api_key.into());
        self
    }

    /// Overrides the provider's default HTTP/HTTPS base URL.
    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = Some(base_url.into());
        self
    }

    /// Sets the maximum output token budget (`max_tokens`).
    #[must_use]
    pub const fn with_max_tokens(mut self, max_tokens: u64) -> Self {
        self.max_tokens = Some(max_tokens);
        self
    }

    /// Configures the HTTP transport security policy without a bare boolean argument.
    #[must_use]
    pub const fn with_transport_policy(mut self, policy: HttpTransportPolicy) -> Self {
        self.allow_insecure_http = matches!(policy, HttpTransportPolicy::AllowInsecureHttp);
        self
    }

    /// Explicitly opts in to plaintext `http://` for non-loopback `base_url` endpoints.
    #[must_use]
    pub const fn with_insecure_http_allowed(mut self) -> Self {
        self.allow_insecure_http = true;
        self
    }

    /// Returns `true` if a non-blank API key is configured.
    #[must_use]
    pub fn has_api_key(&self) -> bool {
        self.api_key.as_ref().is_some_and(|k| !k.is_blank())
    }

    /// Builds a [`SecretGuard`] pre-loaded with this gateway's API key (if any).
    #[must_use]
    pub fn secret_guard(&self) -> SecretGuard {
        match &self.api_key {
            Some(key) if !key.is_blank() => SecretGuard::new(key.clone()),
            _ => SecretGuard::empty(),
        }
    }

    /// Validates `model_id`, `base_url`, `max_tokens`, transport TLS rules, and provider credential requirements.
    ///
    /// # Errors
    ///
    /// Returns [`BusError::ProviderConfig`] when any field violates provider or transport security invariants.
    pub fn validate(&self) -> Result<(), BusError> {
        let provider_label = self.provider.as_str();
        if self.model_id.trim().is_empty() {
            return Err(BusError::provider_config(
                provider_label,
                "`model_id` must not be empty",
            ));
        }

        if let Some(0) = self.max_tokens {
            return Err(BusError::provider_config(
                provider_label,
                "`max_tokens` must be greater than zero when specified",
            ));
        }

        match &self.api_key {
            Some(key) if key.is_blank() => {
                return Err(BusError::provider_config(
                    provider_label,
                    "`api_key` must not be empty or whitespace when provided",
                ));
            }
            Some(key)
                if key
                    .expose()
                    .chars()
                    .any(|ch| ch == '\r' || ch == '\n' || ch == '\0') =>
            {
                return Err(BusError::provider_config(
                    provider_label,
                    "`api_key` must not contain control characters",
                ));
            }
            None if self.provider.requires_api_key() => {
                return Err(BusError::provider_config(
                    provider_label,
                    format!("provider `{provider_label}` requires a non-empty `api_key`"),
                ));
            }
            Some(_) | None => {}
        }

        if let Some(url) = &self.base_url {
            let carries_credentials = self.provider.requires_api_key() || self.has_api_key();
            validate_http_base_url(
                provider_label,
                url,
                carries_credentials,
                self.allow_insecure_http,
            )?;
        }

        Ok(())
    }

    /// Validates this configuration and constructs the matching typed `rig-core` provider client.
    ///
    /// # Errors
    ///
    /// Returns [`BusError::ProviderConfig`] if [`Self::validate`] fails.
    pub fn build_provider_client(&self) -> Result<RigProviderClient, BusError> {
        self.validate()?;
        let client = match self.provider {
            ProviderKind::OpenAiChat => {
                let key = self.required_key()?;
                let mut cfg = OpenAIConfig::new(key).with_route(Route::Chat);
                if let Some(url) = &self.base_url {
                    cfg = cfg.with_base_url(url.clone());
                }
                RigProviderClient::OpenAiChat(cfg.client())
            }
            ProviderKind::OpenAiResponses => {
                let key = self.required_key()?;
                let mut cfg = OpenAIConfig::new(key).with_route(Route::Responses);
                if let Some(url) = &self.base_url {
                    cfg = cfg.with_base_url(url.clone());
                }
                RigProviderClient::OpenAiResponses(cfg.client())
            }
            ProviderKind::Anthropic => {
                let key = self.required_key()?;
                let mut cfg = AnthropicConfig::new(key);
                if let Some(url) = &self.base_url {
                    cfg = cfg.with_base_url(url);
                }
                RigProviderClient::Anthropic(cfg.client())
            }
            ProviderKind::Gemini => {
                let key = self.required_key()?;
                let mut cfg = GeminiConfig::new(key);
                if let Some(url) = &self.base_url {
                    cfg = cfg.with_base_url(url.clone());
                }
                RigProviderClient::Gemini(cfg.client())
            }
            ProviderKind::DeepSeek => {
                let key = self.required_key()?;
                let client = match &self.base_url {
                    None => deepseek::new(key),
                    Some(url) => OpenAIConfig::with_key(&DEEPSEEK, key)
                        .with_base_url(url.clone())
                        .client(),
                };
                RigProviderClient::DeepSeek(client)
            }
            ProviderKind::Ollama => {
                let mut cfg = OllamaConfig::new();
                if let Some(url) = &self.base_url {
                    cfg = cfg.with_base_url(url);
                }
                if let Some(key) = &self.api_key {
                    cfg = cfg.with_api_key(key.expose());
                }
                RigProviderClient::Ollama(cfg.client())
            }
        };
        Ok(client)
    }

    /// Validates this configuration and constructs a provider-erased `rig_core::DynModel<Completion>`.
    ///
    /// # Errors
    ///
    /// Returns [`BusError::ProviderConfig`] if [`Self::validate`] fails.
    pub fn build_completion_model(&self) -> Result<DynModel<Completion>, BusError> {
        let client = self.build_provider_client()?;
        let model = match client {
            RigProviderClient::OpenAiChat(openai) => openai.chat(&self.model_id).erase(),
            RigProviderClient::OpenAiResponses(openai) => openai.responses(&self.model_id).erase(),
            RigProviderClient::Anthropic(anthropic) => anthropic.completion(&self.model_id).erase(),
            RigProviderClient::Gemini(gemini) => gemini.completion(&self.model_id).erase(),
            RigProviderClient::DeepSeek(deepseek_client) => {
                deepseek_client.chat(&self.model_id).erase()
            }
            RigProviderClient::Ollama(ollama) => ollama.native_completion(&self.model_id).erase(),
        };
        Ok(model)
    }

    /// Builds a `rig_core::completion::CompletionRequest` carrying `prompt`, `tools`, and `self.max_tokens`,
    /// and verifies it offline via `DynModel::check` without performing any network I/O.
    ///
    /// # Errors
    ///
    /// Returns [`BusError::ProviderConfig`] if configuration validation or `rig-core`'s offline
    /// wire encoder dry-run rejects the request.
    pub fn build_checked_request(
        &self,
        prompt: impl Into<Message>,
        tools: Vec<ToolDefinition>,
    ) -> Result<CompletionRequest, BusError> {
        let model = self.build_completion_model()?;
        let mut request = CompletionRequest::new(prompt).tools(tools);
        request.max_tokens = self.max_tokens;
        model.check(&request).map_err(|err| {
            BusError::provider_config_with_source(
                self.provider.as_str(),
                format!("rig wire dry-run rejected completion request: {err}"),
                err,
            )
        })?;
        Ok(request)
    }

    fn required_key(&self) -> Result<&str, BusError> {
        self.api_key
            .as_ref()
            .filter(|k| !k.is_blank())
            .map(ApiKeySecret::expose)
            .ok_or_else(|| {
                BusError::provider_config(
                    self.provider.as_str(),
                    "missing required `api_key` credential",
                )
            })
    }
}

fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "[::1]"
}

fn validate_port_digits(provider: &str, port_str: &str) -> Result<(), BusError> {
    if port_str.is_empty()
        || !port_str.bytes().all(|b| b.is_ascii_digit())
        || port_str.parse::<u16>().is_err_and(|_| true)
        || port_str.parse::<u16>() == Ok(0)
    {
        return Err(BusError::provider_config(
            provider,
            "`base_url` specifies an invalid TCP port",
        ));
    }
    Ok(())
}

fn validate_optional_port(provider: &str, remainder: &str) -> Result<(), BusError> {
    if remainder.is_empty() {
        return Ok(());
    }
    let Some(port_str) = remainder.strip_prefix(':') else {
        return Err(BusError::provider_config(
            provider,
            "`base_url` contains invalid characters after bracketed IPv6 host",
        ));
    };
    validate_port_digits(provider, port_str)
}

fn validate_http_base_url(
    provider: &str,
    url: &str,
    carries_credentials: bool,
    allow_insecure_http: bool,
) -> Result<(), BusError> {
    if url.is_empty() {
        return Err(BusError::provider_config(
            provider,
            "`base_url` must not be empty",
        ));
    }
    if url
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control() || ch == '\\')
    {
        return Err(BusError::provider_config(
            provider,
            "`base_url` must not contain whitespace, control characters, or backslashes",
        ));
    }

    let (is_https, after_scheme) = if let Some(rest) = url.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = url.strip_prefix("http://") {
        (false, rest)
    } else {
        return Err(BusError::provider_config(
            provider,
            "`base_url` must start with `https://` or `http://`",
        ));
    };

    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let authority = &after_scheme[..authority_end];
    if authority.is_empty() {
        return Err(BusError::provider_config(
            provider,
            "`base_url` must specify a non-empty host",
        ));
    }
    if authority.contains('@') {
        return Err(BusError::provider_config(
            provider,
            "`base_url` must not contain userinfo credentials (`user:pass@host`)",
        ));
    }

    let host = if authority.starts_with('[') {
        let Some(close_idx) = authority.find(']') else {
            return Err(BusError::provider_config(
                provider,
                "`base_url` contains an unclosed IPv6 host bracket",
            ));
        };
        let ipv6_literal = &authority[1..close_idx];
        if ipv6_literal.is_empty() || ipv6_literal.parse::<std::net::Ipv6Addr>().is_err() {
            return Err(BusError::provider_config(
                provider,
                "`base_url` bracketed host is not a valid IPv6 address",
            ));
        }
        validate_optional_port(provider, &authority[close_idx + 1..])?;
        &authority[..=close_idx]
    } else {
        if authority.contains(['[', ']']) {
            return Err(BusError::provider_config(
                provider,
                "`base_url` authority contains invalid bracket characters",
            ));
        }
        match authority.split_once(':') {
            Some((h, port_str)) => {
                if port_str.contains(':') {
                    return Err(BusError::provider_config(
                        provider,
                        "`base_url` IPv6 literals must be enclosed in `[...]`",
                    ));
                }
                validate_port_digits(provider, port_str)?;
                h
            }
            None => authority,
        }
    };

    if host.is_empty() || host.trim_matches('.').is_empty() {
        return Err(BusError::provider_config(
            provider,
            "`base_url` must specify a non-empty host",
        ));
    }

    if !is_https && carries_credentials && !is_loopback_host(host) && !allow_insecure_http {
        return Err(BusError::provider_config(
            provider,
            "plaintext `http://` `base_url` is rejected for non-loopback hosts when API credentials are used; use `https://`, a loopback host (`localhost`, `127.0.0.1`, `[::1]`), or explicitly set `allow_insecure_http: true`",
        ));
    }

    Ok(())
}
