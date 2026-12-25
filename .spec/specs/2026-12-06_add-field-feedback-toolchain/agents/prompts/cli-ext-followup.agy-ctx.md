# 你的 lane：cli-ext-followup（通过 agy Carbon High 运行的新会话）

你接续完成 `cli-ext` 的续作（`cli-ext-followup`）。由于本轮是新会话启动，请先阅读：
- `/Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/agents/runs/cli-mcp.report.md` 与 `agents/runs/cli-ext.report.md`（了解 CLI 与 MCP 的完整实现）
- 同目录 `contracts.md` §4、§5

补充注意事项：
1. 只修改你 Scope 内的文件：`desktop/scope-extension/src/node/cli/**`、`desktop/scope-extension/test/cli-*.cjs`、`desktop/scope-extension/resources/cli/**`。**严禁修改 `nodu-embedded-server.ts`** 或任何范围外文件。
2. 此刻 `core-build-followup2` 与 `keil-libs-followup` 正在并行运行。若 `npm run compile` 因范围外文件瞬时报错，稍等几秒重试即可。
3. 顺带确认 `gui` 报告提到的一个小点（若顺手且合理可检查）：`install.ts` 的 `cliShimStatus` 在 `~/.local/bin` 不存在或不在 PATH、且 `/usr/local/bin` 不可写时是否已返回合理的状态说明，同时务必按下面第 7 条实现 macOS `/AppTranslocation/` 检测（返回 `action: 'manual'`，提示先把 Nodu 移到“应用程序”文件夹）。
4. 结束时：既要把本轮报告作为 `## 续作` 一节追加到 `agents/runs/cli-ext.report.md` 末尾，也要写一份相同内容到 `agents/runs/cli-ext-followup.report.md`，并作为最后一条回复输出。

---
