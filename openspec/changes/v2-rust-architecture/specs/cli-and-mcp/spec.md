# Spec Delta

## ADDED Requirements

### Requirement: Unified HIL Debug Context MCP Tool and Capability Introspection
`nodu mcp` MUST 在默认只读安全姿态下新增 `nodu_debug_context` 工具（底层调用原生侧车 `aiDebugSnapshot` / `aiListTools`），为 AI 调试助手一次性返回受限且带 `untrusted: true` 标记的工程目标规格、构建新鲜度、Flash/RAM 与保留区容量、符号概览及活动观测状态，同时保持全部既有 CLI 与 MCP 工具名称、参数和退出码 100% 不变。

#### Scenario: MCP client inspects project debug context without device mutation
- **WHEN** MCP 客户端在不开启 `--allow-device-write` 的情况下调用 `nodu_debug_context`
- **THEN** 服务端返回包含目标芯片架构、内存域、构建产物新鲜度与活动会话状态的只读快照且 `untrusted: true`
