// SPDX-License-Identifier: MIT
//! Hardware-in-the-loop AI bus integration (`nodu-ai-bus`: `rmcp`, `rig-core`, `schemars`)
//! exposed via `Service` RPC methods (`aiListTools`, `aiDebugSnapshot`, `aiCallTool`, `aiCheckProvider`).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use nodu_ai_bus::{
    ApiKeySecret, ArtifactSummary, BuildProjectArgs, BusError, CAstInspectArgs, CSourceHealth,
    CapabilitySet, DebugSnapshotArgs, FlashBuildMode, FlashFirmwareArgs, FramebufferSnapshotArgs,
    FreshnessState, HardwareDebugSnapshot, HostUnitTestArgs, LineEnding, ListSymbolsArgs,
    MAX_SCANNED_SOURCE_FILES, MemoryAddress, MemoryRegionSummary, ModelGatewayConfig,
    MonitorConnectionState, MonitorReadArgs, MonitorSessionSummary, MonitorSourceKind,
    MonitorWriteArgs, NoduMcpServer, ProbeOperatingMode, ProjectStatusArgs, ProviderKind,
    REDACTED_SECRET_LITERAL, ReadMemoryArgs, ReadSymbolsArgs, ResetTargetArgs, RuntimeToolBackend,
    SecretGuard, SizeReportArgs, StaticCapabilityPolicy, TOOL_C_AST_INSPECT, TOOL_DEBUG_SNAPSHOT,
    TargetSummary, ToolBus, ToolDescriptor, ToolInvocationContext, ToolPayload, UntrustedEnvelope,
    WriteSymbolArgs, execute_builtin_c_ast_inspect,
};
use nodu_target::Architecture;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use crate::project::Project;
use crate::proto::{Failure, Outcome, arg_opt_str, arg_str};
use crate::reserve;
use crate::service::{Inner as ServiceInner, Queue as ServiceQueue, Service};
use crate::toolkit::Toolkit;
use crate::util::{check_path_in_project, read_json};

/// Conventional C/H source subdirectories scanned when `sourceSubdir` is omitted.
const USER_SOURCE_DIRS: [&str; 7] = [
    "App", "Core/Src", "Core/Inc", "Board", "src", "include", "Inc",
];

/// Runtime state inputs needed to assemble a [`HardwareDebugSnapshot`].
#[derive(Debug)]
pub struct SnapshotRuntime<'a> {
    pub project: &'a Project,
    pub trusted: bool,
    pub toolkit: Option<&'a Toolkit>,
    pub observe_status: Value,
    pub rtt_status: Value,
    pub serial_status: Value,
    pub device_busy: bool,
}

fn capability_set_from_args(args: &Value) -> Outcome<(CapabilitySet, bool)> {
    let allow_device_write = match args.get("allowDeviceWrite") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => {
            return Err(Failure::new(
                "badRequest",
                "参数 allowDeviceWrite 必须是布尔值。",
            ));
        }
    };
    let capabilities = if allow_device_write {
        CapabilitySet::mcp_with_device_write()
    } else {
        CapabilitySet::mcp_default()
    };
    Ok((capabilities, allow_device_write))
}

fn map_bus_error(error: BusError) -> Failure {
    match error {
        BusError::UnknownTool { .. } => Failure::new("unknownTool", error.to_string()),
        BusError::PermissionDenied { .. } => Failure::new("permissionDenied", error.to_string()),
        BusError::ApprovalRequired { .. } => Failure::new("approvalRequired", error.to_string()),
        BusError::InvalidArguments { .. } => Failure::new("badRequest", error.to_string()),
        BusError::SecretLeakDetected { .. } => Failure::new("secretLeak", error.to_string()),
        BusError::SnapshotScan { .. } => Failure::new("badPath", error.to_string()),
        BusError::ProviderConfig { .. } => Failure::new("badProvider", error.to_string()),
        _ => Failure::new("toolFailed", error.to_string()),
    }
}

/// Lists standard HIL tools filtered by `CapabilitySet` (`schemars`-derived JSON Schemas).
///
/// # Errors
///
/// Returns `badRequest` if `allowDeviceWrite` in `args` is neither omitted, `null`, nor a boolean.
pub fn list_tools(bus: &ToolBus, args: &Value) -> Outcome<Value> {
    let (capabilities, allow_device_write) = capability_set_from_args(args)?;
    let tools = bus.list_tools(&capabilities);
    Ok(json!({
        "tools": tools,
        "allowDeviceWrite": allow_device_write,
        "capabilities": capabilities,
    }))
}

fn build_target_summary(project: &Project) -> TargetSummary {
    let spec = project.chip.spec();
    let architecture = match spec.compile().architecture() {
        Architecture::CortexM(core) => core.to_string().to_ascii_lowercase(),
        Architecture::KendryteK210 => "riscv64".to_owned(),
        other => other.to_string(),
    };
    let memory_regions = spec
        .memory()
        .iter()
        .map(|r| MemoryRegionSummary {
            name: r.name().to_owned(),
            base_address: r.base(),
            size_bytes: r.size(),
        })
        .collect();
    TargetSummary {
        chip_id: spec.id().as_str().to_owned(),
        family: spec.family().to_string(),
        architecture,
        board_id: Some(project.board.reference()),
        flash_bytes: spec.flash_size(),
        ram_bytes: spec.main_ram().size(),
        reserved_flash_bytes: reserve::bytes(project),
        memory_regions,
    }
}

fn scan_prefixed_subdir(project_root: &Path, rel_subdir: &str) -> Outcome<Option<CSourceHealth>> {
    crate::manifest::check_path(rel_subdir, "sourceSubdir")
        .map_err(|f| Failure::new("badRequest", f.message))?;
    let target = project_root.join(rel_subdir);
    check_path_in_project(project_root, &target, rel_subdir, "badPath")?;
    let meta = match fs::symlink_metadata(&target) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(Failure::io(&format!("检查源码目录 {rel_subdir}"), &err)),
    };
    if meta.file_type().is_symlink() {
        return Err(Failure::new(
            "badPath",
            format!("{rel_subdir} 是符号链接，拒绝扫描。"),
        ));
    }
    if !meta.is_dir() {
        return Err(Failure::new("badPath", format!("{rel_subdir} 不是目录。")));
    }
    let mut health = CSourceHealth::scan_directory(&target).map_err(map_bus_error)?;
    let prefix = rel_subdir.trim_end_matches('/');
    for file in &mut health.files {
        file.relative_path = if file.relative_path.is_empty() {
            prefix.to_owned()
        } else {
            format!("{prefix}/{}", file.relative_path)
        };
    }
    Ok(Some(health))
}

fn scan_project_sources(
    project_root: &Path,
    source_subdir: Option<&str>,
) -> Outcome<CSourceHealth> {
    if let Some(subdir) = source_subdir {
        return scan_prefixed_subdir(project_root, subdir)?
            .ok_or_else(|| Failure::new("badPath", format!("工程源码子目录 {subdir} 不存在。")));
    }

    let mut merged = CSourceHealth::default();
    let mut found_standard_dir = false;
    let mut all_functions = BTreeSet::new();

    for subdir in USER_SOURCE_DIRS {
        let Some(part) = scan_prefixed_subdir(project_root, subdir)? else {
            continue;
        };
        found_standard_dir = true;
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

    if !found_standard_dir && !project_root.join("Drivers").exists() {
        return CSourceHealth::scan_directory(project_root).map_err(map_bus_error);
    }

    merged
        .files
        .sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    merged.inspected_file_count = merged.files.len();
    merged.defined_functions = all_functions.into_iter().collect();
    Ok(merged)
}

/// Builds a freshness-aware [`HardwareDebugSnapshot`] wrapped in [`UntrustedEnvelope`].
///
/// # Errors
///
/// Returns an error if `sourceSubdir` is invalid or outside the project root, if scanning C
/// source files fails, or if snapshot serialization fails.
pub fn build_debug_snapshot(runtime: &SnapshotRuntime<'_>, args: &Value) -> Outcome<Value> {
    let project = runtime.project;
    let target = build_target_summary(project);
    let current = read_json(&project.state_dir().join("current-build.json")).ok();
    let freshness = if runtime.trusted {
        match (&current, runtime.toolkit) {
            (None, _) => FreshnessState::NoBuild,
            (Some(cur), Some(tk)) => {
                if project
                    .input_digest(tk)
                    .is_ok_and(|digest| crate::inputs::fresh(project, cur, &digest))
                {
                    FreshnessState::Fresh
                } else {
                    FreshnessState::StaleInputs
                }
            }
            (Some(_), None) => FreshnessState::StaleInputs,
        }
    } else {
        FreshnessState::UntrustedProject
    };

    let project_path = project.root.display().to_string();
    let observe_running = runtime.observe_status["state"] == "running"
        && runtime.observe_status["path"]
            .as_str()
            .is_none_or(|p| p == project_path);
    let rtt_open = runtime.rtt_status["open"] == true
        && runtime.rtt_status["path"]
            .as_str()
            .is_none_or(|p| p == project_path);
    let probe_mode = if observe_running || rtt_open {
        ProbeOperatingMode::NonHaltingObserve
    } else if runtime.device_busy {
        ProbeOperatingMode::Flashing
    } else {
        ProbeOperatingMode::Idle
    };

    let source_subdir = arg_opt_str(args, "sourceSubdir");
    let source_health = scan_project_sources(&project.root, source_subdir)?;

    let mut snapshot = HardwareDebugSnapshot::new(target, freshness, probe_mode, source_health);

    if let Some(cur) = &current {
        let reserved = reserve::bytes(project);
        let usable_flash = project.chip.flash_size().saturating_sub(reserved);
        let flash_used = cur
            .pointer("/capacity/FLASH/used")
            .and_then(Value::as_u64)
            .or_else(|| cur.get("binaryBytes").and_then(Value::as_u64))
            .unwrap_or(0);
        let ram_used = cur
            .pointer("/capacity/RAM/used")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let headroom = usable_flash.saturating_sub(flash_used);
        snapshot = snapshot.with_artifact(ArtifactSummary {
            preset: project.preset().to_owned(),
            bundle_digest: cur.get("bundle").and_then(Value::as_str).map(str::to_owned),
            flash_used_bytes: flash_used,
            flash_free_bytes: headroom,
            reserved_flash_headroom_bytes: headroom,
            ram_used_bytes: ram_used,
            ram_free_bytes: project.chip.ram_size().saturating_sub(ram_used),
            error_count: 0,
            warning_count: 0,
            recent_diagnostics: Vec::new(),
        });
    }

    let monitor = if rtt_open {
        MonitorSessionSummary {
            state: MonitorConnectionState::Controlling,
            transport: Some("rtt".to_owned()),
            endpoint: runtime.rtt_status["port"].as_str().map(str::to_owned),
            buffered_bytes: 0,
            recent_output: None,
        }
    } else if runtime.serial_status["open"] == true {
        MonitorSessionSummary {
            state: MonitorConnectionState::Controlling,
            transport: Some("serial".to_owned()),
            endpoint: runtime.serial_status["port"].as_str().map(str::to_owned),
            buffered_bytes: 0,
            recent_output: None,
        }
    } else {
        MonitorSessionSummary::default()
    };
    snapshot = snapshot.with_monitor(monitor);

    let envelope = UntrustedEnvelope::new(snapshot);
    serde_json::to_value(envelope)
        .map_err(|err| Failure::new("internal", format!("序列化调试快照失败：{err}")))
}

/// Dispatches a tool on [`ToolBus`] with `CapabilitySet` enforcement.
///
/// # Errors
///
/// Returns an error if tool arguments or `allowDeviceWrite` are malformed, if the project
/// directory cannot be canonicalized, if the async runtime fails to initialize, or if tool
/// execution is rejected or fails on `bus`.
pub fn call_tool(bus: &ToolBus, args: &Value) -> Outcome<Value> {
    let tool_name = match arg_opt_str(args, "name").or_else(|| arg_opt_str(args, "tool")) {
        Some(name) => name,
        None => arg_str(args, "name")?,
    };
    let tool_args = match args.get("arguments").or_else(|| args.get("args")) {
        None | Some(Value::Null) => Value::Object(Map::new()),
        Some(Value::Object(map)) => Value::Object(map.clone()),
        Some(_) => {
            return Err(Failure::new(
                "badRequest",
                "参数 arguments 必须是 JSON 对象。",
            ));
        }
    };
    let (capabilities, _) = capability_set_from_args(args)?;
    let policy = StaticCapabilityPolicy::new();
    let mut inv_ctx = ToolInvocationContext::new();
    if let Some(raw_root) = arg_opt_str(args, "path")
        .or_else(|| arg_opt_str(args, "projectRoot"))
        .or_else(|| tool_args.get("project").and_then(Value::as_str))
    {
        let canon: PathBuf = fs::canonicalize(raw_root)
            .map_err(|e| Failure::io(&format!("检查工程目录 {raw_root}"), &e))?;
        inv_ctx = inv_ctx.with_project_root(canon);
    }

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| Failure::io("初始化异步工具运行时", &e))?;
    let payload = runtime
        .block_on(bus.call_tool(tool_name, tool_args, &capabilities, &policy, &inv_ctx))
        .map_err(map_bus_error)?;
    Ok(payload.into_json_value())
}

fn parse_provider_kind(raw: &str) -> Outcome<ProviderKind> {
    match raw {
        "openai-chat" | "open-ai-chat" => Ok(ProviderKind::OpenAiChat),
        "openai-responses" | "open-ai-responses" => Ok(ProviderKind::OpenAiResponses),
        "anthropic" => Ok(ProviderKind::Anthropic),
        "gemini" => Ok(ProviderKind::Gemini),
        "deepseek" | "deep-seek" => Ok(ProviderKind::DeepSeek),
        "ollama" => Ok(ProviderKind::Ollama),
        other => Err(Failure::new(
            "badRequest",
            format!("不支持的模型供应商：{other}"),
        )),
    }
}

fn scrub_secret(text: &str, raw_secret: Option<&str>) -> String {
    match raw_secret.filter(|s| !s.is_empty()) {
        Some(secret) => text.replace(secret, REDACTED_SECRET_LITERAL),
        None => text.to_owned(),
    }
}

/// Validates a multi-provider `rig-core` [`ModelGatewayConfig`] and returns a redacted echo.
///
/// # Errors
///
/// Returns `badRequest` if required fields (`provider`, `modelId`) are missing or options have
/// invalid types, `badProvider` if constructing the provider completion model fails, or
/// `secretLeak` if a secret guard check fails.
pub fn check_provider(args: &Value) -> Outcome<Value> {
    let provider_str = arg_str(args, "provider")?;
    let provider = parse_provider_kind(provider_str)?;
    let model_id = args
        .get("modelId")
        .and_then(Value::as_str)
        .ok_or_else(|| Failure::new("badRequest", "缺少参数 modelId"))?;

    let mut config = ModelGatewayConfig::new(provider, model_id);
    if let Some(base_val) = args.get("baseUrl").filter(|v| !v.is_null()) {
        let base_url = base_val
            .as_str()
            .ok_or_else(|| Failure::new("badRequest", "参数 baseUrl 必须是字符串。"))?;
        config = config.with_base_url(base_url);
    }
    if let Some(max_val) = args.get("maxTokens").filter(|v| !v.is_null()) {
        let max_tokens = max_val
            .as_u64()
            .ok_or_else(|| Failure::new("badRequest", "参数 maxTokens 必须是非负整数。"))?;
        config = config.with_max_tokens(max_tokens);
    }

    let raw_key_opt = match args.get("apiKey").filter(|v| !v.is_null()) {
        None => None,
        Some(Value::String(s)) => Some(s.as_str()),
        Some(_) => return Err(Failure::new("badRequest", "参数 apiKey 必须是字符串。")),
    };
    if let Some(raw_key) = raw_key_opt {
        config = config.with_api_key(ApiKeySecret::new(raw_key));
    }

    let mut guard: SecretGuard = config.secret_guard();
    if let Err(err) = config.build_completion_model() {
        let safe_msg = scrub_secret(&err.to_string(), raw_key_opt);
        guard.inspect_chunk(&safe_msg).map_err(map_bus_error)?;
        return Err(Failure::new("badProvider", safe_msg));
    }

    let response = json!({
        "ok": true,
        "provider": config.provider.as_str(),
        "modelId": config.model_id,
        "baseUrl": config.base_url,
        "maxTokens": config.max_tokens,
        "hasApiKey": config.has_api_key(),
        "apiKey": if config.has_api_key() { json!(REDACTED_SECRET_LITERAL) } else { Value::Null },
    });
    let serialized = response.to_string();
    guard.inspect_chunk(&serialized).map_err(map_bus_error)?;
    Ok(response)
}

#[derive(Debug, Clone)]
enum ServiceRef {
    Strong(Arc<ServiceInner>),
    Weak(Weak<ServiceInner>),
}

impl ServiceRef {
    fn upgrade(&self, tool_name: &str) -> Result<Arc<ServiceInner>, BusError> {
        match self {
            Self::Strong(arc) => Ok(Arc::clone(arc)),
            Self::Weak(weak) => weak.upgrade().ok_or_else(|| {
                BusError::execution_failed(tool_name, "nodu-embedded service has shut down")
            }),
        }
    }
}

/// Real [`RuntimeToolBackend`] routing all 15 standard HIL tools to [`Service`] without lock re-entrancy.
#[derive(Debug, Clone)]
pub struct ServiceToolBackend {
    service: ServiceRef,
}

impl ServiceToolBackend {
    pub(crate) const fn from_weak(inner: Weak<ServiceInner>) -> Self {
        Self {
            service: ServiceRef::Weak(inner),
        }
    }

    pub(crate) const fn from_strong(inner: Arc<ServiceInner>) -> Self {
        Self {
            service: ServiceRef::Strong(inner),
        }
    }
}

fn decode_typed_args<T: DeserializeOwned>(tool: &str, raw: Value) -> Result<T, BusError> {
    serde_json::from_value(raw).map_err(|err| {
        BusError::invalid_arguments_with_source(
            tool,
            format!("failed to decode arguments: {err}"),
            err,
        )
    })
}

fn map_service_failure(tool: &str, failure: Failure) -> BusError {
    match failure.code {
        "badRequest" => BusError::invalid_arguments(tool, failure.message),
        _ => BusError::execution_failed(tool, format!("[{}] {}", failure.code, failure.message)),
    }
}

fn resolve_project_path(
    context: &ToolInvocationContext,
    explicit: Option<&str>,
    tool: &str,
) -> Result<String, BusError> {
    let explicit_clean = explicit.map(str::trim).filter(|s| !s.is_empty());
    match (context.project_root(), explicit_clean) {
        (Some(bound_root), Some(arg_path)) => {
            let canon_bound = fs::canonicalize(bound_root).map_err(|err| {
                BusError::invalid_arguments(
                    tool,
                    format!(
                        "unable to access controlled project root `{}`: {err}",
                        bound_root.display()
                    ),
                )
            })?;
            let canon_arg = fs::canonicalize(arg_path).map_err(|err| {
                BusError::invalid_arguments(
                    tool,
                    format!("`project` directory `{arg_path}` cannot be accessed: {err}"),
                )
            })?;
            if canon_arg != canon_bound {
                return Err(BusError::invalid_arguments(
                    tool,
                    "`project` argument must match the controlled `project_root` bound to this session",
                ));
            }
            Ok(canon_bound.display().to_string())
        }
        (Some(bound_root), None) => Ok(bound_root.display().to_string()),
        (None, Some(arg_path)) => Ok(arg_path.to_owned()),
        (None, None) => Err(BusError::invalid_arguments(
            tool,
            "missing `project` argument and no controlled `project_root` is bound",
        )),
    }
}

impl RuntimeToolBackend for ServiceToolBackend {
    fn execute(
        &self,
        spec: &ToolDescriptor,
        context: &ToolInvocationContext,
        args: Value,
    ) -> Result<ToolPayload, BusError> {
        let tool = spec.name.as_str();
        let inner = self.service.upgrade(tool)?;

        match tool {
            "project_status" => {
                let typed: ProjectStatusArgs = decode_typed_args(tool, args)?;
                let path = resolve_project_path(context, typed.project.as_deref(), tool)?;
                let status = inner
                    .open_project_status(&path)
                    .map_err(|f| map_service_failure(tool, f))?;
                Ok(ToolPayload::json(status))
            }
            TOOL_DEBUG_SNAPSHOT => {
                let typed: DebugSnapshotArgs = decode_typed_args(tool, args)?;
                let path = resolve_project_path(context, typed.project.as_deref(), tool)?;
                let mut rpc_args = json!({ "path": path });
                if let Some(sub) = typed.source_subdir {
                    rpc_args["sourceSubdir"] = json!(sub);
                }
                let snapshot = inner
                    .ai_debug_snapshot_value(&rpc_args)
                    .map_err(|f| map_service_failure(tool, f))?;
                Ok(ToolPayload::json(snapshot))
            }
            TOOL_C_AST_INSPECT => {
                let typed: CAstInspectArgs = decode_typed_args(tool, args)?;
                execute_builtin_c_ast_inspect(context, typed)
            }
            "size_report" => {
                let typed: SizeReportArgs = decode_typed_args(tool, args)?;
                let path = resolve_project_path(context, typed.project.as_deref(), tool)?;
                let mut rpc_args = json!({
                    "path": path,
                    "top": typed.top.unwrap_or(20),
                });
                if let Some(bundle) = typed.bundle {
                    rpc_args["bundle"] = json!(bundle);
                }
                let report = inner
                    .execute_quick("sizeReport", &rpc_args)
                    .map_err(|f| map_service_failure(tool, f))?;
                Ok(ToolPayload::json(report))
            }
            "list_symbols" => {
                let typed: ListSymbolsArgs = decode_typed_args(tool, args)?;
                let path = resolve_project_path(context, typed.project.as_deref(), tool)?;
                let mut rpc_args = json!({
                    "path": path,
                    "limit": typed.limit.unwrap_or(100),
                });
                if let Some(query) = typed.query {
                    rpc_args["query"] = json!(query);
                }
                let symbols = inner
                    .execute_quick("listSymbols", &rpc_args)
                    .map_err(|f| map_service_failure(tool, f))?;
                Ok(ToolPayload::json(symbols))
            }
            "read_symbols" => {
                let typed: ReadSymbolsArgs = decode_typed_args(tool, args)?;
                let path = resolve_project_path(context, typed.project.as_deref(), tool)?;
                let expressions = match typed.expressions {
                    Some(exprs) => json!(exprs),
                    None => inner
                        .project_watch_expressions(&path)
                        .map_err(|f| map_service_failure(tool, f))?,
                };
                let mut rpc_args = json!({
                    "path": path,
                    "expressions": expressions,
                });
                if let Some(verify) = typed.verify {
                    rpc_args["verify"] = json!(verify);
                }
                if let Some(probe) = typed.probe {
                    rpc_args["probe"] = json!(probe);
                }
                let result = inner
                    .execute_queued(ServiceQueue::Device, "readSymbols", &rpc_args)
                    .map_err(|f| map_service_failure(tool, f))?;
                ToolPayload::from_serializable(tool, &UntrustedEnvelope::new(result))
            }
            "read_memory" => {
                let typed: ReadMemoryArgs = decode_typed_args(tool, args)?;
                let path = resolve_project_path(context, typed.project.as_deref(), tool)?;
                let address_val = match typed.address {
                    MemoryAddress::Numeric(addr) => json!(addr),
                    MemoryAddress::Formatted(text) => json!(text),
                };
                let mut rpc_args = json!({
                    "path": path,
                    "address": address_val,
                    "length": typed.length,
                });
                if let Some(probe) = typed.probe {
                    rpc_args["probe"] = json!(probe);
                }
                let result = inner
                    .execute_queued(ServiceQueue::Device, "readMemory", &rpc_args)
                    .map_err(|f| map_service_failure(tool, f))?;
                ToolPayload::from_serializable(tool, &UntrustedEnvelope::new(result))
            }
            "framebuffer_snapshot" => {
                let typed: FramebufferSnapshotArgs = decode_typed_args(tool, args)?;
                let path = resolve_project_path(context, typed.project.as_deref(), tool)?;
                let mut rpc_args = json!({ "path": path });
                if let Some(name) = typed.name {
                    rpc_args["name"] = json!(name);
                }
                if let Some(symbol) = typed.symbol {
                    rpc_args["symbol"] = json!(symbol);
                }
                if let Some(width) = typed.width {
                    rpc_args["width"] = json!(width);
                }
                if let Some(height) = typed.height {
                    rpc_args["height"] = json!(height);
                }
                if let Some(format) = typed.format {
                    rpc_args["format"] = serde_json::to_value(format)
                        .expect("FramebufferPixelFormat serialization is infallible");
                }
                if let Some(scale) = typed.scale {
                    rpc_args["scale"] = json!(scale);
                }
                if let Some(probe) = typed.probe {
                    rpc_args["probe"] = json!(probe);
                }
                let result = inner
                    .execute_queued(ServiceQueue::Device, "readFramebuffer", &rpc_args)
                    .map_err(|f| map_service_failure(tool, f))?;
                let png_b64 = result
                    .get("png")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let mut payload =
                    ToolPayload::from_serializable(tool, &UntrustedEnvelope::new(result))?;
                if let Some(png) = png_b64 {
                    payload = payload.with_png(png);
                }
                Ok(payload)
            }
            "monitor_read" => {
                let typed: MonitorReadArgs = decode_typed_args(tool, args)?;
                if let Some(explicit_proj) = typed.project.as_deref() {
                    let _ = resolve_project_path(context, Some(explicit_proj), tool)?;
                }
                let snapshot = match typed.source.unwrap_or_default() {
                    MonitorSourceKind::Rtt => {
                        let rtt = inner
                            .execute_quick("rttStatus", &json!({}))
                            .map_err(|f| map_service_failure(tool, f))?;
                        let observe = inner
                            .execute_quick("observeStatus", &json!({}))
                            .map_err(|f| map_service_failure(tool, f))?;
                        json!({
                            "source": "rtt",
                            "channel": typed.channel.unwrap_or(0),
                            "cursor": typed.cursor.unwrap_or(0),
                            "rtt": rtt,
                            "observe": observe,
                        })
                    }
                    MonitorSourceKind::Serial => {
                        let monitor = inner
                            .execute_quick("monitorStatus", &json!({}))
                            .map_err(|f| map_service_failure(tool, f))?;
                        json!({
                            "source": "serial",
                            "cursor": typed.cursor.unwrap_or(0),
                            "monitor": monitor,
                        })
                    }
                };
                ToolPayload::from_serializable(tool, &UntrustedEnvelope::new(snapshot))
            }
            "build_project" => {
                let typed: BuildProjectArgs = decode_typed_args(tool, args)?;
                let path = resolve_project_path(context, typed.project.as_deref(), tool)?;
                if let Some(preset) = typed.preset {
                    inner
                        .execute_quick(
                            "setProjectOption",
                            &json!({
                                "path": path,
                                "key": "preset",
                                "value": preset,
                            }),
                        )
                        .map_err(|f| map_service_failure(tool, f))?;
                }
                let rpc_args = json!({
                    "path": path,
                    "clean": typed.clean.unwrap_or(false),
                    "size": typed.size.unwrap_or(false),
                });
                let result = inner
                    .execute_queued(ServiceQueue::Build, "build", &rpc_args)
                    .map_err(|f| map_service_failure(tool, f))?;
                ToolPayload::from_serializable(tool, &UntrustedEnvelope::new(result))
            }
            "host_unit_test" => {
                let typed: HostUnitTestArgs = decode_typed_args(tool, args)?;
                let path = resolve_project_path(context, typed.project.as_deref(), tool)?;
                let mut rpc_args = json!({ "path": path });
                if let Some(filter) = typed.filter {
                    rpc_args["filter"] = json!(filter);
                }
                if let Some(timeout_sec) = typed.timeout_sec {
                    rpc_args["timeoutSec"] = json!(timeout_sec);
                }
                let result = inner
                    .execute_queued(ServiceQueue::Build, "test", &rpc_args)
                    .map_err(|f| map_service_failure(tool, f))?;
                ToolPayload::from_serializable(tool, &UntrustedEnvelope::new(result))
            }
            "write_symbol" => {
                let typed: WriteSymbolArgs = decode_typed_args(tool, args)?;
                let path = resolve_project_path(context, typed.project.as_deref(), tool)?;
                let scalar_val = serde_json::to_value(typed.value)
                    .expect("ScalarWriteValue serialization is infallible");
                let mut rpc_args = json!({
                    "path": path,
                    "expression": typed.expression,
                    "value": scalar_val,
                });
                if let Some(probe) = typed.probe {
                    rpc_args["probe"] = json!(probe);
                }
                let result = inner
                    .execute_queued(ServiceQueue::Device, "writeSymbol", &rpc_args)
                    .map_err(|f| map_service_failure(tool, f))?;
                Ok(ToolPayload::json(result))
            }
            "flash_firmware" => {
                let typed: FlashFirmwareArgs = decode_typed_args(tool, args)?;
                let path = resolve_project_path(context, typed.project.as_deref(), tool)?;
                match typed.build.unwrap_or_default() {
                    FlashBuildMode::Always => {
                        inner
                            .execute_queued(ServiceQueue::Build, "build", &json!({ "path": path }))
                            .map_err(|f| map_service_failure(tool, f))?;
                    }
                    FlashBuildMode::Auto => {
                        let status = inner
                            .open_project_status(&path)
                            .map_err(|f| map_service_failure(tool, f))?;
                        if status["buildStale"] == true || status["currentBuild"].is_null() {
                            inner
                                .execute_queued(
                                    ServiceQueue::Build,
                                    "build",
                                    &json!({ "path": path }),
                                )
                                .map_err(|f| map_service_failure(tool, f))?;
                        }
                    }
                    FlashBuildMode::Never => {}
                }
                let mut flash_args = json!({ "path": path });
                if let Some(method) = typed.method {
                    flash_args["method"] = serde_json::to_value(method)
                        .expect("FlashMethod serialization is infallible");
                }
                if let Some(probe) = typed.probe {
                    flash_args["probe"] = json!(probe);
                }
                if let Some(port) = typed.port {
                    flash_args["port"] = json!(port);
                }
                let result = inner
                    .execute_queued(ServiceQueue::Device, "flash", &flash_args)
                    .map_err(|f| map_service_failure(tool, f))?;
                Ok(ToolPayload::json(result))
            }
            "reset_target" => {
                let typed: ResetTargetArgs = decode_typed_args(tool, args)?;
                let path = resolve_project_path(context, typed.project.as_deref(), tool)?;
                let mut rpc_args = json!({ "path": path });
                if let Some(probe) = typed.probe {
                    rpc_args["probe"] = json!(probe);
                }
                let result = inner
                    .execute_queued(ServiceQueue::Device, "reset", &rpc_args)
                    .map_err(|f| map_service_failure(tool, f))?;
                Ok(ToolPayload::json(result))
            }
            "monitor_write" => {
                let typed: MonitorWriteArgs = decode_typed_args(tool, args)?;
                if let Some(explicit_proj) = typed.project.as_deref() {
                    let _ = resolve_project_path(context, Some(explicit_proj), tool)?;
                }
                let suffix = match typed.eol.unwrap_or_default() {
                    LineEnding::Lf => "\n",
                    LineEnding::Crlf => "\r\n",
                    LineEnding::Cr => "\r",
                    LineEnding::None => "",
                };
                let mut payload_bytes = typed.text.into_bytes();
                payload_bytes.extend_from_slice(suffix.as_bytes());
                let encoded = B64.encode(&payload_bytes);
                let result = match typed.source.unwrap_or_default() {
                    MonitorSourceKind::Rtt => inner
                        .execute_quick("rttWrite", &json!({ "data": encoded }))
                        .map_err(|f| map_service_failure(tool, f))?,
                    MonitorSourceKind::Serial => {
                        if typed.take_control == Some(true)
                            && let Some(port) = typed.port.as_deref()
                        {
                            let mut open_args = json!({
                                "port": port,
                                "baud": typed.baud.unwrap_or(115_200),
                            });
                            if let Some(proj) = typed
                                .project
                                .as_deref()
                                .or_else(|| context.project_root().and_then(Path::to_str))
                            {
                                open_args["path"] = json!(proj);
                            }
                            inner
                                .execute_quick("openMonitor", &open_args)
                                .map_err(|f| map_service_failure(tool, f))?;
                        }
                        inner
                            .execute_quick("writeMonitor", &json!({ "data": encoded }))
                            .map_err(|f| map_service_failure(tool, f))?
                    }
                };
                Ok(ToolPayload::json(result))
            }
            other => Err(BusError::unknown_tool(other)),
        }
    }
}

/// CLI options parsed for `nodu-embedded --mcp-stdio`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpStdioOptions {
    pub allow_device_write: bool,
    pub project_root: Option<PathBuf>,
    pub resources: Option<PathBuf>,
    pub toolkit: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub fonts: Option<PathBuf>,
}

impl McpStdioOptions {
    /// Parses CLI arguments passed alongside `--mcp-stdio`.
    ///
    /// # Errors
    ///
    /// Returns an error string if a directory flag is missing its path value or if an unrecognized
    /// CLI argument is supplied.
    pub fn parse_cli(args: &[String]) -> Result<Self, String> {
        let mut opts = Self::default();
        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--mcp-stdio" => {
                    i += 1;
                }
                "--allow-device-write" => {
                    opts.allow_device_write = true;
                    i += 1;
                }
                flag @ ("--project" | "--resources" | "--toolkit" | "--data-dir" | "--fonts") => {
                    let Some(val) = args.get(i + 1).filter(|s| !s.is_empty()) else {
                        return Err(format!("{flag} requires a directory path"));
                    };
                    let path = PathBuf::from(val);
                    match flag {
                        "--project" => opts.project_root = Some(path),
                        "--resources" => opts.resources = Some(path),
                        "--toolkit" => opts.toolkit = Some(path),
                        "--data-dir" => opts.data_dir = Some(path),
                        "--fonts" => opts.fonts = Some(path),
                        _ => unreachable!(),
                    }
                    i += 2;
                }
                other => {
                    return Err(format!("unknown --mcp-stdio argument {other:?}"));
                }
            }
        }
        Ok(opts)
    }
}

/// Returns `true` when `dir` is a valid `resources/stm32` directory containing chip, board, and template catalogs.
pub fn is_valid_stm32_resources_dir(dir: &Path) -> bool {
    dir.join("chips").is_dir()
        && dir.join("boards").is_dir()
        && dir.join("templates").join("templates.json").is_file()
}

/// Probes executable-relative and working-directory-relative locations for a packaged or
/// workspace `resources/stm32` directory.
pub fn discover_stm32_resources(exe_path: Option<&Path>, cwd: Option<&Path>) -> Option<PathBuf> {
    if let Some(exe_dir) = exe_path.and_then(Path::parent) {
        for rel in ["../../stm32", "../stm32"] {
            let candidate = exe_dir.join(rel);
            if is_valid_stm32_resources_dir(&candidate) {
                return Some(fs::canonicalize(&candidate).unwrap_or(candidate));
            }
        }
        for ancestor in exe_dir.ancestors().take(6) {
            for rel in [
                "scope-extension/resources/stm32",
                "desktop/scope-extension/resources/stm32",
            ] {
                let candidate = ancestor.join(rel);
                if is_valid_stm32_resources_dir(&candidate) {
                    return Some(fs::canonicalize(&candidate).unwrap_or(candidate));
                }
            }
        }
    }
    if let Some(work_dir) = cwd {
        for ancestor in work_dir.ancestors().take(6) {
            for rel in [
                "resources/stm32",
                "scope-extension/resources/stm32",
                "desktop/scope-extension/resources/stm32",
            ] {
                let candidate = ancestor.join(rel);
                if is_valid_stm32_resources_dir(&candidate) {
                    return Some(fs::canonicalize(&candidate).unwrap_or(candidate));
                }
            }
        }
    }
    None
}

fn default_user_data_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map_or_else(std::env::temp_dir, PathBuf::from)
        .join(".nodu")
}

fn discover_toolkit_root(explicit: Option<PathBuf>, resources: &Path) -> PathBuf {
    if let Some(tk) = std::env::var_os("NODU_STM32_TOOLKIT")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or(explicit)
        .or_else(|| {
            std::env::var_os("NODU_STM32_TOOLKIT_DEV")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        })
    {
        return tk;
    }
    let platform_dir = if cfg!(windows) {
        "win32-x64"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    for ancestor in resources.ancestors().take(5) {
        let candidate = ancestor.join(".tools/stm32").join(platform_dir);
        if candidate.join("toolkit.json").is_file() {
            return candidate;
        }
    }
    PathBuf::new()
}

/// Assembles an MCP server for `--mcp-stdio`, binding a real [`Service`] (with `stdout` redirected
/// to [`std::io::sink`]) whenever `resources/stm32` is available, or falling back to
/// [`ToolBus::with_standalone_tools`] in bare binary environments so zero unbound tools ever appear.
///
/// # Errors
///
/// Returns an error string if an explicit `--resources` or `NODU_STM32_RESOURCES` directory is
/// missing required catalog subdirectories, or if `--project` cannot be canonicalized to an
/// existing directory.
pub fn build_mcp_server(
    options: McpStdioOptions,
    exe_path: Option<&Path>,
    cwd: Option<&Path>,
) -> Result<(NoduMcpServer, Option<Arc<Service>>), String> {
    let capabilities = if options.allow_device_write {
        CapabilitySet::mcp_with_device_write()
    } else {
        CapabilitySet::mcp_default()
    };

    let resolved_resources = if let Some(explicit) = options.resources {
        if !is_valid_stm32_resources_dir(&explicit) {
            return Err(format!(
                "--resources directory `{}` is missing chips/, boards/, or templates/templates.json",
                explicit.display()
            ));
        }
        Some(fs::canonicalize(&explicit).unwrap_or(explicit))
    } else if let Some(env_res) = std::env::var_os("NODU_STM32_RESOURCES").filter(|v| !v.is_empty())
    {
        let env_path = PathBuf::from(env_res);
        if !is_valid_stm32_resources_dir(&env_path) {
            return Err(format!(
                "NODU_STM32_RESOURCES `{}` is missing chips/, boards/, or templates/templates.json",
                env_path.display()
            ));
        }
        Some(fs::canonicalize(&env_path).unwrap_or(env_path))
    } else {
        discover_stm32_resources(exe_path, cwd)
    };

    let (bus, backing_service) = if let Some(resources) = resolved_resources {
        let toolkit = discover_toolkit_root(options.toolkit, &resources);
        let data_dir = options
            .data_dir
            .or_else(|| {
                std::env::var_os("NODU_EMBEDDED_HOME")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
            })
            .unwrap_or_else(default_user_data_dir);
        let fonts = options.fonts.or_else(|| {
            std::env::var_os("NODU_FONTS_DIR")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        });
        let service = Arc::new(Service::with_fonts(
            resources,
            toolkit,
            data_dir,
            fonts,
            Box::new(std::io::sink()),
        ));
        let bus = Arc::new(ToolBus::with_runtime_backend(
            capabilities.clone(),
            service.runtime_tool_backend(),
        ));
        (bus, Some(service))
    } else {
        (
            Arc::new(ToolBus::with_standalone_tools(capabilities.clone())),
            None,
        )
    };

    let policy = Arc::new(StaticCapabilityPolicy::new());
    let mut server = NoduMcpServer::new(bus, capabilities, policy);
    if let Some(raw_project) = options.project_root {
        let canon = fs::canonicalize(&raw_project).map_err(|err| {
            format!(
                "unable to canonicalize --project directory `{}`: {err}",
                raw_project.display()
            )
        })?;
        if !canon.is_dir() {
            return Err(format!(
                "--project path `{}` is not a directory",
                canon.display()
            ));
        }
        server = server.with_project_root(canon);
    }
    Ok((server, backing_service))
}
