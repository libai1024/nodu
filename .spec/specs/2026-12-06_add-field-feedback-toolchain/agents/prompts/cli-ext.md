# 你的 lane：cli-ext（第二波）

在 cli-mcp 已有的框架上补齐 contracts.md §4、§5 的其余命令与 MCP 工具。先读 `agents/runs/cli-mcp.report.md`（任务包目录下）了解命令注册、输出层、MCP 工具表的结构，再读 `agents/runs/integration.report.md` 与 `desktop/scope-extension/src/common/nodu-observe.ts`（integration lane 提供的类型；如果它还没出现，按 contracts.md 自行定义本地类型并在报告里说明，待主会话统一）。主会话在本提示末尾追加了“主会话补充”，其中的事项优先。

## 命令
`size [--top N]`、`read <表达式...>`、`watch <表达式...> [--interval ms]`（持续输出直到 Ctrl-C；`--json` 时每次采样一行事件）、`write <表达式> <值>`、`mem <地址> <长度>`（人读模式输出十六进制转储）、`symbols [查询]`、`fb <名称> [-o 文件.png]`（未给 `-o` 时人读模式用终端字符画预览，`--json` 输出 base64）、`monitor --rtt`、`test [--filter]`、`fonts`、`upgrade [--apply]`（先预览，列出将替换、保留与提案文件）、`component list|add <id> [--apply]`、`build --size`。

## MCP 工具
`nodu_size`、`nodu_list_symbols`、`nodu_read_symbols`、`nodu_read_memory`、`nodu_framebuffer`（返回 `image` 内容块与 JSON 元数据）、`nodu_test`、`nodu_monitor_read` 支持 RTT 来源；`--allow-device-write` 下增加 `nodu_write_symbol`。每个工具写清楚 `description`（面向 AI Agent：何时使用、是否停机、返回形态）与 `inputSchema`。

## 要点
- 人读输出面向正在联调的开发者：`read` 把结构体打印成缩进清晰的字段列表；`size` 打印各段、最大符号与文件表；`verified:false` 时醒目提示板内固件与当前构建不一致。
- 所有新命令的 `--json` 契约与退出码保持与 contracts §4 一致，并有测试（用假后端）。
- 一条真实链路测试：真实侧车加假 OpenOCD 替身（沿用 integration lane 的替身机制）跑 `nodu read`、`nodu fb`；真实工具包跑 `nodu size`、`nodu upgrade` 预览、`nodu test`（缺条件时跳过并说明）。
- 重新运行 `node scripts/build-cli.cjs`，确认单文件产物包含新命令。
