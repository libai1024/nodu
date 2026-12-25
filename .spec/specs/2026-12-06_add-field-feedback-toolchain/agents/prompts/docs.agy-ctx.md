# 你的 lane：docs（通过 agy Carbon High 运行）

重要边界与补充：
- 只写 `assignments.md`「docs」Scope 允许的文档文件：`docs/cli.md`、`docs/nodu-json.md`、`docs/embedded-workbench.md`、`docs/guides/f103-field-workflow.md`、`docs/README.md`、`desktop/README.md`。**严禁修改 `docs/keil-projects.md`、`docs/stm32-components.md`、`docs/build/**`、`docs/design/**`、历史版本目录或任何源码文件。**
- 先阅读 `contracts.md` 以及 `agents/runs/` 下的各 lane 报告（含 `integration.report.md`、`cli-ext.report.md`、`cli-ext-followup.report.md`、`gui.report.md`、`core-build.report.md`、`font.report.md`、`probe.report.md`）。
- 额外补充已定稿的 CLI / MCP 细节（与代码一致）：
  - `nodu mcp` 支持 `[--project <目录>...]`、`[--port <串口>...]`（在工程未配置串口或无工程但有多个串口时显式授权串口）、`[--allow-device-write]`、`[--confirm-compatible]`。
  - `nodu monitor`（含 `--rtt`）人读模式在交互终端默认过滤终端控制字符，传 `--raw` 保留原始字节输出。
- 结束时把最终报告写入 `agents/runs/docs.report.md`，并作为最后一条回复输出。

---
