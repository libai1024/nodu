// SPDX-License-Identifier: MIT
//! Host-bound AI agent hardware tool authorization and execution (`hardware.cjs` parity).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{Value, json};

use crate::digest::{canonical_json, hex_id_32, is_lower_hex, now_ms, read_json, sha256_hex};
use crate::error::RpcFailure;

const APPROVAL_TTL_MS: u64 = 120_000;
const PLAN_TTL_MS: u64 = 120_000;
const GRANT_TTL_MS: u64 = 15 * 60 * 1_000;
const MAX_EXPECT_TIMEOUT_MS: u64 = 30_000;
const MAX_EXPECT_TEXT_CHARS: usize = 4_096;
const MAX_EXPECT_WINDOW_BYTES: usize = 65_536;

/// Callback interface allowing [`HardwareAuthorizer`] to invoke coordinator handlers and native RPCs
/// without circular locking.
pub(crate) trait HostToolBackend: Send + Sync + 'static {
    fn rpc(&self, method: &str, args: Value) -> Result<Value, RpcFailure>;
    fn handle_authorized(
        &self,
        client_id: &str,
        app: &str,
        method: &str,
        args: Value,
    ) -> Result<Value, RpcFailure>;
    fn spawn_authorized_device_op(
        &self,
        client_id: &str,
        app: &str,
        method: &str,
        args: Value,
    ) -> Result<(), RpcFailure>;
    fn check_editors(&self, project: &Path) -> Result<(), RpcFailure>;
    fn linked_input_digest(&self, project: &Path) -> Result<String, RpcFailure>;
}

#[derive(Debug, Clone)]
struct Binding {
    session_id: String,
    project_id: String,
    path: PathBuf,
}

impl Binding {
    fn to_json(&self) -> Value {
        json!({
            "sessionId": self.session_id,
            "projectId": self.project_id,
            "path": self.path.to_string_lossy(),
        })
    }
}

#[derive(Debug, Clone)]
struct ApprovalRequest {
    id: String,
    key: String,
    binding: Binding,
    kind: String,
    target: Value,
    details: Value,
    expires_ms: u64,
}

#[derive(Debug, Clone)]
struct ApprovalGrant {
    details: Value,
    session_scope: bool,
    expires_ms: u64,
}

#[derive(Debug, Clone)]
struct BoardPlan {
    plan_id: String,
    binding: Binding,
    uid: String,
    method: String,
    probe: String,
    port: String,
    built: Value,
    artifact: Value,
    expires_ms: u64,
    operation_id: Option<String>,
}

#[derive(Debug, Clone)]
struct SerialBinding {
    session_id: String,
    project_id: String,
    path: PathBuf,
}

#[derive(Debug, Default)]
struct AuthTables {
    plans: HashMap<String, BoardPlan>,
    approvals: HashMap<String, ApprovalRequest>,
    grants: HashMap<String, ApprovalGrant>,
    serial_bindings: HashMap<String, SerialBinding>,
}

/// Manages pending desktop hardware approvals, session grants, and `agentCall` execution (`hardware.cjs`).
#[derive(Debug, Default)]
pub(crate) struct HardwareAuthorizer {
    tables: Mutex<AuthTables>,
}

impl HardwareAuthorizer {
    pub(crate) fn on_client_disconnect(&self, client_id: &str) {
        self.tables
            .lock()
            .expect("hardware auth lock poisoned")
            .serial_bindings
            .remove(client_id);
    }

    /// Returns all unexpired pending approval requests for `hardwareApprovals` (`hardware.cjs:119`).
    #[must_use]
    pub(crate) fn pending(&self) -> Value {
        let now = now_ms();
        let guard = self.tables.lock().expect("hardware auth lock poisoned");
        let items: Vec<Value> = guard
            .approvals
            .values()
            .filter(|r| r.expires_ms > now)
            .map(|r| {
                json!({
                    "id": r.id,
                    "binding": r.binding.to_json(),
                    "kind": r.kind,
                    "target": r.target,
                    "details": r.details,
                    "expires": r.expires_ms,
                })
            })
            .collect();
        Value::Array(items)
    }

    /// Approves a pending hardware request from a desktop client (`hardware.cjs:11-17`).
    pub(crate) fn approve(&self, is_desktop: bool, args: &Value) -> Result<Value, RpcFailure> {
        if !is_desktop {
            return Err(RpcFailure::new(
                "forbidden",
                "只有原生桌面可以批准硬件操作。",
            ));
        }
        let req_id = args.get("id").and_then(Value::as_str).unwrap_or("");
        let now = now_ms();
        let mut guard = self.tables.lock().expect("hardware auth lock poisoned");
        let Some(request) = guard.approvals.get(req_id).cloned() else {
            return Err(RpcFailure::new(
                "approvalExpired",
                "授权请求不存在或已过期。",
            ));
        };
        if request.expires_ms < now {
            return Err(RpcFailure::new(
                "approvalExpired",
                "授权请求不存在或已过期。",
            ));
        }
        let session_scope = request.kind != "restore"
            && args.get("sessionScope").and_then(Value::as_bool) == Some(true);
        let expires_ms = now + GRANT_TTL_MS;
        let session_id = request.binding.session_id.clone();
        guard.grants.insert(
            request.key,
            ApprovalGrant {
                details: request.details,
                session_scope,
                expires_ms,
            },
        );
        guard.approvals.remove(req_id);
        Ok(json!({
            "approved": true,
            "sessionId": session_id,
            "expires": expires_ms,
        }))
    }

    fn authorize(
        &self,
        binding: &Binding,
        kind: &str,
        target: &Value,
        details: &Value,
    ) -> Option<Value> {
        let key = grant_key(binding, kind, target);
        let norm_details = canonical_json(details);
        let now = now_ms();
        let mut guard = self.tables.lock().expect("hardware auth lock poisoned");

        if let Some(existing) = guard.grants.get(&key)
            && existing.expires_ms > now
            && (existing.session_scope || canonical_json(&existing.details) == norm_details)
        {
            if !existing.session_scope {
                guard.grants.remove(&key);
            }
            return None;
        }

        if let Some(existing_req) = guard.approvals.values().find(|r| {
            r.key == key && canonical_json(&r.details) == norm_details && r.expires_ms > now
        }) {
            return Some(json!({
                "approvalRequired": true,
                "requestId": existing_req.id,
                "projectId": binding.project_id,
                "target": target,
                "action": kind,
                "details": details,
            }));
        }

        let id = hex_id_32();
        let req = ApprovalRequest {
            id: id.clone(),
            key,
            binding: binding.clone(),
            kind: kind.to_owned(),
            target: target.clone(),
            details: details.clone(),
            expires_ms: now + APPROVAL_TTL_MS,
        };
        guard.approvals.insert(id.clone(), req);
        Some(json!({
            "approvalRequired": true,
            "requestId": id,
            "projectId": binding.project_id,
            "target": target,
            "action": kind,
            "details": details,
        }))
    }

    /// Executes an `agentCall` host-bound tool (`hardware.cjs:26-118`).
    pub(crate) fn execute<B: HostToolBackend>(
        &self,
        backend: &Arc<B>,
        client_id: &str,
        client_app: &str,
        args: &Value,
    ) -> Result<Value, RpcFailure> {
        let binding = parse_and_verify_binding(args.get("binding"))?;
        let tool = args.get("tool").and_then(Value::as_str).unwrap_or("");
        let tool_args = args.get("arguments").cloned().unwrap_or_else(|| json!({}));

        if tool == "studio_link" {
            let method = if tool_args.get("action").and_then(Value::as_str) == Some("open") {
                "linkOpen"
            } else {
                "linkResult"
            };
            return backend.handle_authorized(
                client_id,
                client_app,
                method,
                json!({
                    "path": binding.path.to_string_lossy(),
                    "target": tool_args.get("target").cloned().unwrap_or(Value::Null),
                }),
            );
        }

        if tool == "studio_firmware" {
            return backend.handle_authorized(
                client_id,
                client_app,
                "buildResult",
                json!({ "path": binding.path.to_string_lossy() }),
            );
        }

        if tool == "studio_board_inspect" {
            if tool_args.get("action").and_then(Value::as_str) == Some("list") {
                let probes = backend.rpc("listProbes", json!({}))?;
                let ports = backend.rpc("listPorts", json!({}))?;
                return Ok(json!({ "probes": probes, "ports": ports }));
            }
            let probe = tool_args.get("probe").and_then(Value::as_str).unwrap_or("");
            let port = tool_args.get("port").and_then(Value::as_str).unwrap_or("");
            if probe.is_empty() && port.is_empty() {
                return Err(RpcFailure::new(
                    "targetRequired",
                    "请明确选择目标下载设备。",
                ));
            }
            let method = tool_args
                .get("method")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("stlink");
            return backend.handle_authorized(
                client_id,
                client_app,
                "inspectBoard",
                json!({ "probe": probe, "method": method, "port": port }),
            );
        }

        if tool == "studio_board_prepare" {
            return self.execute_board_prepare(
                backend.as_ref(),
                client_id,
                client_app,
                &binding,
                &tool_args,
            );
        }

        if matches!(
            tool,
            "studio_board_flash" | "studio_board_restore" | "studio_board_reset"
        ) {
            return self.execute_board_mutation(
                backend, client_id, client_app, tool, &binding, &tool_args,
            );
        }

        if tool == "studio_serial_connect" {
            return self.execute_serial_connect(
                backend.as_ref(),
                client_id,
                client_app,
                &binding,
                &tool_args,
            );
        }

        if tool.starts_with("studio_serial_") {
            return self.execute_serial_io(
                backend.as_ref(),
                client_id,
                client_app,
                tool,
                &binding,
                &tool_args,
            );
        }

        Err(RpcFailure::new("unknownTool", "未注册的硬件工具。"))
    }

    fn execute_board_prepare<B: HostToolBackend>(
        &self,
        backend: &B,
        client_id: &str,
        client_app: &str,
        binding: &Binding,
        tool_args: &Value,
    ) -> Result<Value, RpcFailure> {
        backend.check_editors(&binding.path)?;
        let built = backend.handle_authorized(
            client_id,
            client_app,
            "buildResult",
            json!({ "path": binding.path.to_string_lossy() }),
        )?;
        let ok = built.get("ok").and_then(Value::as_bool) == Some(true);
        let stale = built.get("stale").and_then(Value::as_bool).unwrap_or(false);
        if !ok || stale {
            return Err(RpcFailure::new("staleBuild", "请先编译当前联动工程。"));
        }
        let probe = tool_args.get("probe").and_then(Value::as_str).unwrap_or("");
        let port = tool_args.get("port").and_then(Value::as_str).unwrap_or("");
        let method = tool_args
            .get("method")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("stlink");
        let identity = backend.handle_authorized(
            client_id,
            client_app,
            "inspectBoard",
            json!({ "probe": probe, "method": method, "port": port }),
        )?;
        let device_id = identity.get("deviceId").and_then(Value::as_u64);
        let uid = identity.get("uid").and_then(Value::as_str).unwrap_or("");
        let read_protected = identity.get("readProtected").and_then(Value::as_bool);
        let flash_kib = identity
            .get("flashKiB")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if device_id != Some(0x410)
            || !is_lower_hex(uid, 24)
            || read_protected != Some(false)
            || !(64..=128).contains(&flash_kib)
        {
            return Err(RpcFailure::new(
                "wrongChip",
                "目标身份或读保护状态不符合要求。",
            ));
        }

        let artifact = built.get("artifact").cloned().unwrap_or(Value::Null);
        let plan_id = hex_id_32();
        let expires_ms = now_ms() + PLAN_TTL_MS;
        let plan = BoardPlan {
            plan_id: plan_id.clone(),
            binding: binding.clone(),
            uid: uid.to_owned(),
            method: method.to_owned(),
            probe: probe.to_owned(),
            port: port.to_owned(),
            built,
            artifact: artifact.clone(),
            expires_ms,
            operation_id: None,
        };
        self.tables
            .lock()
            .expect("hardware auth lock poisoned")
            .plans
            .insert(plan_id.clone(), plan);

        let file_hashes = artifact.get("fileSha256");
        Ok(json!({
            "planId": plan_id,
            "identity": identity,
            "bundleId": artifact.get("bundleSha256"),
            "elfSHA256": file_hashes.and_then(|f| f.get("firmware.elf")),
            "binarySHA256": file_hashes.and_then(|f| f.get("firmware.bin")),
            "bytes": artifact.get("binaryBytes"),
            "expires": expires_ms,
        }))
    }

    fn execute_board_mutation<B: HostToolBackend>(
        &self,
        backend: &Arc<B>,
        client_id: &str,
        client_app: &str,
        tool: &str,
        binding: &Binding,
        tool_args: &Value,
    ) -> Result<Value, RpcFailure> {
        let action = tool_args.get("action").and_then(Value::as_str);
        if action == Some("cancel") {
            return backend.handle_authorized(
                client_id,
                client_app,
                "cancelOperation",
                json!({ "operationId": tool_args.get("operationId") }),
            );
        }
        if action == Some("status") {
            let record = backend.handle_authorized(
                client_id,
                client_app,
                "boardStatus",
                json!({ "operationId": tool_args.get("operationId") }),
            )?;
            if record.get("projectId").and_then(Value::as_str) != Some(&binding.project_id) {
                return Err(RpcFailure::new("scope", "操作不属于当前工程。"));
            }
            return Ok(record);
        }

        let plan_id = tool_args
            .get("planId")
            .and_then(Value::as_str)
            .unwrap_or("");
        let now = now_ms();
        let plan = {
            let guard = self.tables.lock().expect("hardware auth lock poisoned");
            guard.plans.get(plan_id).cloned()
        };
        let Some(plan) = plan else {
            return Err(RpcFailure::new(
                "planExpired",
                "计划不存在、已过期或不属于本会话。",
            ));
        };
        if plan.expires_ms < now
            || plan.binding.path != binding.path
            || plan.binding.session_id != binding.session_id
            || plan.binding.project_id != binding.project_id
        {
            return Err(RpcFailure::new(
                "planExpired",
                "计划不存在、已过期或不属于本会话。",
            ));
        }

        if tool == "studio_board_restore" && action == Some("backups") {
            return backend.rpc("listBackups", json!({ "uid": plan.uid }));
        }
        if let Some(existing_op) = &plan.operation_id {
            return backend.handle_authorized(
                client_id,
                client_app,
                "boardStatus",
                json!({ "operationId": existing_op }),
            );
        }

        backend.check_editors(&binding.path)?;
        let current_digest = backend.linked_input_digest(&binding.path)?;
        if plan.built.get("inputDigest").and_then(Value::as_str) != Some(&current_digest) {
            return Err(RpcFailure::new("staleBuild", "源码已变化，请重新准备。"));
        }

        let kind = match tool {
            "studio_board_restore" => "restore",
            "studio_board_reset" => "reset",
            _ => "flash",
        };
        let details = json!({
            "planId": plan.plan_id,
            "bundleId": plan.artifact.get("bundleSha256"),
            "backup": tool_args.get("backup").cloned().unwrap_or(Value::Null),
            "bytes": plan.artifact.get("binaryBytes"),
        });
        if let Some(approval_resp) =
            self.authorize(binding, kind, &Value::String(plan.uid.clone()), &details)
        {
            return Ok(approval_resp);
        }

        let operation_id = hex_id_32();
        let mut native_args = serde_json::Map::new();
        native_args.insert("operationId".to_owned(), json!(operation_id));
        native_args.insert("planId".to_owned(), json!(plan.plan_id));
        native_args.insert("uid".to_owned(), json!(plan.uid));
        native_args.insert("probe".to_owned(), json!(plan.probe));
        native_args.insert("port".to_owned(), json!(plan.port));
        native_args.insert("method".to_owned(), json!(plan.method));
        native_args.insert("projectId".to_owned(), json!(binding.project_id));
        native_args.insert(
            "projectPath".to_owned(),
            json!(binding.path.to_string_lossy()),
        );
        native_args.insert(
            "buildId".to_owned(),
            plan.built.get("buildId").cloned().unwrap_or(Value::Null),
        );

        let rpc_method = if kind == "restore" {
            let backups = backend.rpc("listBackups", json!({ "uid": plan.uid }))?;
            let req_backup = tool_args.get("backup").and_then(Value::as_str);
            let found = backups.as_array().and_then(|arr| {
                arr.iter().find(|item| {
                    item.get("id").and_then(Value::as_str) == req_backup
                        && item.get("uid").and_then(Value::as_str) == Some(&plan.uid)
                })
            });
            let Some(backup_item) = found else {
                return Err(RpcFailure::new(
                    "badBackup",
                    "只能恢复同一芯片的已登记备份。",
                ));
            };
            native_args.insert(
                "sha256".to_owned(),
                backup_item.get("sha256").cloned().unwrap_or(Value::Null),
            );
            native_args.insert(
                "backup".to_owned(),
                backup_item.get("id").cloned().unwrap_or(Value::Null),
            );
            "restoreImage"
        } else if kind == "reset" {
            "resetBoard"
        } else {
            let bundle_dir = plan
                .built
                .get("bundlePath")
                .and_then(Value::as_str)
                .unwrap_or("");
            let image = fs::read(Path::new(bundle_dir).join("firmware.bin"))
                .map_err(|_| RpcFailure::new("badArtifact", "固件摘要不匹配。"))?;
            let expected_sha = plan
                .artifact
                .get("fileSha256")
                .and_then(|f| f.get("firmware.bin"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if sha256_hex(&image) != expected_sha {
                return Err(RpcFailure::new("badArtifact", "固件摘要不匹配。"));
            }
            native_args.insert("sha256".to_owned(), json!(expected_sha));
            native_args.insert(
                "data".to_owned(),
                json!(base64::engine::general_purpose::STANDARD.encode(&image)),
            );
            "flashImage"
        };

        {
            let mut guard = self.tables.lock().expect("hardware auth lock poisoned");
            if let Some(stored) = guard.plans.get_mut(&plan.plan_id) {
                stored.operation_id = Some(operation_id.clone());
            }
        }

        let args_val = Value::Object(native_args);
        backend.spawn_authorized_device_op(client_id, client_app, rpc_method, args_val)?;

        Ok(json!({
            "operationId": operation_id,
            "planId": plan.plan_id,
            "state": "running",
            "instruction": "Query status; never infer success from dispatch.",
        }))
    }

    fn execute_serial_connect<B: HostToolBackend>(
        &self,
        backend: &B,
        client_id: &str,
        client_app: &str,
        binding: &Binding,
        tool_args: &Value,
    ) -> Result<Value, RpcFailure> {
        let action = tool_args.get("action").and_then(Value::as_str);
        if action == Some("status") {
            return backend.handle_authorized(client_id, client_app, "monitorStatus", json!({}));
        }
        if action == Some("take_control") {
            let current = self
                .tables
                .lock()
                .expect("hardware auth lock poisoned")
                .serial_bindings
                .get(client_id)
                .cloned();
            let Some(sb) = current else {
                return Err(RpcFailure::new("scope", "请先订阅当前工程串口。"));
            };
            if sb.project_id != binding.project_id || sb.path != binding.path {
                return Err(RpcFailure::new("scope", "请先订阅当前工程串口。"));
            }
            if let Some(approval) = self.authorize(
                binding,
                "serialControl",
                &Value::String(sb.session_id.clone()),
                &json!({ "sessionId": sb.session_id }),
            ) {
                return Ok(approval);
            }
            return backend.handle_authorized(
                client_id,
                client_app,
                "takeMonitorControl",
                json!({ "confirm": true }),
            );
        }
        if action == Some("disconnect") {
            return backend.handle_authorized(client_id, client_app, "closeMonitor", json!({}));
        }

        let port_val = tool_args.get("port").cloned().unwrap_or(Value::Null);
        let baud = tool_args
            .get("baud")
            .and_then(Value::as_u64)
            .filter(|&b| b > 0)
            .unwrap_or(115_200);
        if let Some(approval) = self.authorize(
            binding,
            "serial",
            &port_val,
            &json!({ "port": port_val, "baud": baud }),
        ) {
            return Ok(approval);
        }

        let port_str = port_val.as_str().unwrap_or("");
        let ports = backend.rpc("listPorts", json!({}))?;
        let exists = ports.as_array().is_some_and(|arr| {
            arr.iter()
                .any(|item| item.get("path").and_then(Value::as_str) == Some(port_str))
        });
        if !exists {
            return Err(RpcFailure::new("noPort", "请选择当前检测到的端口。"));
        }

        let result = backend.handle_authorized(
            client_id,
            client_app,
            "openMonitor",
            json!({ "port": port_str, "baud": baud }),
        )?;
        if let Some(session_id) = result.get("sessionId").and_then(Value::as_str) {
            self.tables
                .lock()
                .expect("hardware auth lock poisoned")
                .serial_bindings
                .insert(
                    client_id.to_owned(),
                    SerialBinding {
                        session_id: session_id.to_owned(),
                        project_id: binding.project_id.clone(),
                        path: binding.path.clone(),
                    },
                );
        }
        Ok(result)
    }

    fn execute_serial_io<B: HostToolBackend>(
        &self,
        backend: &B,
        client_id: &str,
        client_app: &str,
        tool: &str,
        binding: &Binding,
        tool_args: &Value,
    ) -> Result<Value, RpcFailure> {
        let req_session = tool_args.get("sessionId").and_then(Value::as_str);
        let sb = self
            .tables
            .lock()
            .expect("hardware auth lock poisoned")
            .serial_bindings
            .get(client_id)
            .cloned();
        let Some(sb) = sb else {
            return Err(RpcFailure::new("serialScope", "串口会话不属于当前工程。"));
        };
        if Some(sb.session_id.as_str()) != req_session
            || sb.project_id != binding.project_id
            || sb.path != binding.path
        {
            return Err(RpcFailure::new("serialScope", "串口会话不属于当前工程。"));
        }

        if tool == "studio_serial_read" {
            let offset = tool_args.get("offset").cloned().unwrap_or_else(|| json!(0));
            return backend.handle_authorized(
                client_id,
                client_app,
                "readSerial",
                json!({ "sessionId": sb.session_id, "offset": offset }),
            );
        }

        if tool == "studio_serial_write" {
            let data = tool_args.get("data").cloned().unwrap_or(Value::Null);
            if let Some(approval) = self.authorize(
                binding,
                "serialWrite",
                &Value::String(sb.session_id.clone()),
                &json!({ "data": data }),
            ) {
                return Ok(approval);
            }
            return backend.handle_authorized(
                client_id,
                client_app,
                "writeMonitor",
                json!({ "data": data }),
            );
        }

        if tool == "studio_serial_expect" {
            let timeout_ms = match tool_args.get("timeoutMs") {
                None | Some(Value::Null) => 5_000_u64,
                Some(v) => v
                    .as_u64()
                    .ok_or_else(|| RpcFailure::new("badExpectation", "等待范围或匹配文本无效。"))?,
            };
            let Some(text) = tool_args.get("text").and_then(Value::as_str) else {
                return Err(RpcFailure::new(
                    "badExpectation",
                    "等待范围或匹配文本无效。",
                ));
            };
            if timeout_ms > MAX_EXPECT_TIMEOUT_MS
                || text.is_empty()
                || text.encode_utf16().count() > MAX_EXPECT_TEXT_CHARS
            {
                return Err(RpcFailure::new(
                    "badExpectation",
                    "等待范围或匹配文本无效。",
                ));
            }
            let Some(start_offset) = tool_args.get("offset").and_then(Value::as_u64) else {
                return Err(RpcFailure::new("badCursor", "必须提供本次观察的起始游标。"));
            };
            let needle = text.as_bytes();
            let deadline = now_ms() + timeout_ms;
            let mut offset = start_offset;
            let mut window = Vec::new();
            while now_ms() <= deadline {
                let Ok(chunk) = backend.handle_authorized(
                    client_id,
                    client_app,
                    "readSerial",
                    json!({ "sessionId": sb.session_id, "offset": offset }),
                ) else {
                    return Ok(json!({
                        "outcome": "inconclusive",
                        "reason": "session_changed",
                        "nextOffset": offset,
                    }));
                };
                let gap = chunk.get("gap").and_then(Value::as_bool).unwrap_or(false);
                let state = chunk
                    .get("status")
                    .and_then(|s| s.get("state"))
                    .and_then(Value::as_str);
                let next_offset = chunk
                    .get("nextOffset")
                    .and_then(Value::as_u64)
                    .unwrap_or(offset);
                if gap || state != Some("open") {
                    return Ok(json!({
                        "outcome": "inconclusive",
                        "reason": "gap_or_disconnect",
                        "nextOffset": next_offset,
                    }));
                }
                if let Some(b64) = chunk.get("data").and_then(Value::as_str)
                    && let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(b64)
                {
                    window.extend_from_slice(&decoded);
                }
                offset = next_offset;
                if window.len() > MAX_EXPECT_WINDOW_BYTES {
                    return Ok(json!({
                        "outcome": "inconclusive",
                        "reason": "window_limit",
                        "nextOffset": offset,
                    }));
                }
                if window.windows(needle.len()).any(|w| w == needle) {
                    return Ok(json!({
                        "outcome": "matched",
                        "acceptance": "not-evaluated",
                        "firmwareProvenance": "unproven",
                        "sessionId": sb.session_id,
                        "startOffset": start_offset,
                        "nextOffset": offset,
                        "data": base64::engine::general_purpose::STANDARD.encode(&window),
                    }));
                }
                thread::sleep(Duration::from_millis(100));
            }
            return Ok(json!({
                "outcome": "timeout",
                "sessionId": sb.session_id,
                "startOffset": start_offset,
                "nextOffset": offset,
            }));
        }

        Err(RpcFailure::new("unknownTool", "未注册的硬件工具。"))
    }
}

fn parse_and_verify_binding(raw: Option<&Value>) -> Result<Binding, RpcFailure> {
    let Some(obj) = raw.and_then(Value::as_object) else {
        return Err(RpcFailure::new("scope", "缺少宿主工程身份。"));
    };
    let Some(session_id) = obj.get("sessionId").and_then(Value::as_str) else {
        return Err(RpcFailure::new("scope", "缺少宿主工程身份。"));
    };
    let Some(project_id) = obj.get("projectId").and_then(Value::as_str) else {
        return Err(RpcFailure::new("scope", "缺少宿主工程身份。"));
    };
    let Some(raw_path) = obj.get("path").and_then(Value::as_str) else {
        return Err(RpcFailure::new("scope", "缺少宿主工程身份。"));
    };
    let canon_path =
        fs::canonicalize(raw_path).map_err(|_| RpcFailure::new("scope", "缺少宿主工程身份。"))?;
    let studio_json: Value = read_json(&canon_path.join("studio.project.json"))
        .map_err(|_| RpcFailure::new("scope", "缺少宿主工程身份。"))?;
    if studio_json.get("projectId").and_then(Value::as_str) != Some(project_id) {
        return Err(RpcFailure::new("scope", "活动工程身份已变化。"));
    }
    Ok(Binding {
        session_id: session_id.to_owned(),
        project_id: project_id.to_owned(),
        path: canon_path,
    })
}

fn grant_key(binding: &Binding, kind: &str, target: &Value) -> String {
    serde_json::to_string(&json!([
        binding.session_id,
        binding.project_id,
        binding.path.to_string_lossy(),
        kind,
        target,
    ]))
    .unwrap_or_default()
}
