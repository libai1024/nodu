# Spec Delta

## Purpose

基于成熟开源生态 `rmcp`（MCP 官方 Rust SDK）、`rig-core`（模块化 Rust LLM/Agent 框架）与 `schemars`（自动 JSON Schema）构建 Nodu 原生硬件在环（HIL）AI 底座（`nodu-ai-bus`），使 Nodu 仅需维护嵌入式领域专属的硬件操作权限分级、不可信外部文本类型隔离与新鲜度感知的调试快照，即可同时支撑标准 MCP 服务与多厂商自主调试 Agent 循环。

## ADDED Requirements

### Requirement: Open-Source Backed Schema, MCP, and Multi-Provider Agent Foundation
`nodu-ai-bus` MUST 直接复用 `schemars::JsonSchema` 自动生成工具参数 Schema、复用 `rmcp` 协议模型/路由器暴露标准 MCP 工具与服务，并复用 `rig-core`（`rig::tool::Tool` 与统一 Provider 抽象）承接多厂商 LLM 流式调用与多轮 Agent 工具调用，禁止手写重复的 JSON Schema 生成器或各模型厂商 HTTP 协议栈。

#### Scenario: Rust tool input structs automatically derive JSON Schema and adapt to rmcp and rig
- **WHEN** 在 `nodu-ai-bus` 定义带 `#[derive(JsonSchema)]` 的嵌入式调试工具参数与实现
- **THEN** 系统自动产出标准 JSON Schema，并可同时作为 `rmcp` MCP 工具与 `rig::tool::Tool` 被发现和调用

### Requirement: Capability-Classified Hardware Policy Enforcement
`nodu-ai-bus` MUST 为每个工具绑定 `OperationClass`（`ReadOnly`、`Compile`、`DeviceWrite`、`DebugHalt`、`ToolingMaintenance`），并在 `rmcp` / `rig` 工具执行入口依据当前会话的 `CapabilitySet` 与 `ApprovalPolicy` 拦截越权请求。

#### Scenario: Read-only plus compile policy hides and blocks hardware mutation tools
- **WHEN** 仅授予 `{ReadOnly, Compile}` 权限的会话列举或调用 `DeviceWrite` / `DebugHalt` 类工具
- **THEN** 工具列表自动过滤写工具，直接调用写工具名在触达底层设备前即返回结构化权限拒绝错误

### Requirement: Type-Level Untrusted External Data Envelope
`nodu-ai-bus` MUST 提供实现 `JsonSchema` 的 `UntrustedText` 包装类型，强制将设备探针标识、串口/RTT 流、编译器诊断原文、构建钩子输出与主机测试输出封装为带长度截断与 `untrusted: true` 元数据的结构化载荷。

#### Scenario: Overlong compiler or serial output is truncated and marked untrusted
- **WHEN** 工具执行产生超过上下文预算的原始工具或串口文本
- **THEN** `UntrustedText` 保留尾部有效内容并序列化为 `{ "untrusted": true, "text": "..." }`

### Requirement: Freshness-Aware Hardware Debug Context Snapshot
`nodu-ai-bus` MUST 提供只读聚合能力（暴露为侧车 `aiDebugSnapshot`、`rmcp` 工具与 `rig::tool::Tool`），一次性汇总当前工程目标芯片规格、构建新鲜度（`buildStale`）、Flash/RAM 占用与保留区余量、最近诊断摘要、C 语法树结构检查（集成 `nodu-tutor`）及当前观测/串口会话状态。

#### Scenario: AI agent queries unified debug snapshot on a built project
- **WHEN** 调用方对受信任工程调用 `aiDebugSnapshot`
- **THEN** 系统在不触发烧写或停核的前提下返回包含目标内存模型、产物摘要、新鲜度标记与活动会话状态的完整快照
