# Spec Delta

## ADDED Requirements

### Requirement: CLI Update Lifecycle Subcommands With Structured JSON Output
`nodu` CLI MUST 提供检查远端更新、下载合成增量暂存包与触发更新应用的子命令入口，同时支持人类可读终端进度摘要与 `--json` 确定性结构化输出及错误退出码。

#### Scenario: CLI check and stage commands emit deterministic JSON summaries
- **WHEN** 用户携带 `--json` 运行更新检查或增量暂存命令
- **THEN** 标准输出最后一行输出包含当前版本、目标版本、需要下载的增量字节数、应用策略及 `ok` 状态的合法 JSON 对象

### Requirement: Exclusion of Application Self-Update Execution From MCP Tools
`nodu mcp` 在默认只读模式及显式开启 `--allow-device-write` 模式下均 MUST 禁止向外部 AI 模型注册或暴露触发客户端应用二进制替换、降级或修改更新源公钥的工具，确保提示词注入无法篡改宿主 IDE 可执行文件。

#### Scenario: MCP tool listing omits self-update mutation tools even with device-write enabled
- **WHEN** 外部 Agent 连接携带 `--allow-device-write` 启动的 `nodu mcp` 并枚举或尝试调用自更新应用工具
- **THEN** 工具列表不包含任何宿主应用自更新写工具，直接调用亦被拒绝
