# CLI and MCP Server Specification

## Purpose

定义 `nodu` 命令行工具与 `nodu mcp` 模型上下文协议服务的命令契约、确定性退出码、NDJSON 事件流、默认只读安全姿态与不可信外部数据封装规范。

## Requirements

### Requirement: Deterministic CLI Output Modes and Exit Codes
`nodu` CLI MUST 同时支持面向人类的结构化终端输出与 `--json` 单行 JSON / 流式 NDJSON 输出，并将业务错误码稳定映射为确定性进程退出码。

#### Scenario: JSON mode emits structured result line on build or status
- **WHEN** 用户携带 `--json` 运行 `nodu status` 或 `nodu build`
- **THEN** 标准输出最后一行输出包含 `ok` 与 `result` 或 `error` 的合法 JSON 对象

### Requirement: Default Read-Only Plus Compile MCP Security Posture
`nodu mcp` 默认启动时 MUST 仅注册只读查询、离线分析、不停机观测与工程编译/主机测试工具；仅当显式传入 `--allow-device-write` 时才注册 `nodu_write_symbol`、`nodu_flash`、`nodu_reset` 与 `nodu_monitor_write`。

#### Scenario: Write tools are hidden when MCP starts without allow-device-write
- **WHEN** 客户端连接未带 `--allow-device-write` 启动的 `nodu mcp` 并请求 `tools/list`
- **THEN** 返回列表不包含任何硬件写或串口写工具，直接调用写工具名亦被拒绝

### Requirement: Untrusted External Data Marking Across MCP Responses
`nodu mcp` 对所有包含设备探针字符串、串口/RTT 文本、编译器输出、构建钩子输出或测试输出的工具响应 MUST 截断超长文本并包裹 `untrusted: true` 与安全提示说明。

#### Scenario: Serial monitor and symbol char-array reads carry untrusted markers
- **WHEN** 模型调用 `nodu_monitor_read` 或 `nodu_read_symbols` 读取包含字符数组的目标数据
- **THEN** 返回载荷顶层与对应文本字段携带 `untrusted: true` 标记
