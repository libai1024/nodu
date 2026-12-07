
---

## 主会话补充（优先于上文）
- **时序**：后端接入（integration lane）此刻还在进行，它已经先交付了类型：`desktop/scope-extension/src/common/nodu-observe.ts` 与 `nodu-embedded-protocol.ts`（方法名、参数、事件形态以它们为准）。`agents/runs/integration.report.md` 要等它结束才出现，开工时读不到是正常的。命令与 MCP 工具先按类型实现并用假后端测试。需要真实侧车的链路测试放到最后：届时检查 `agents/runs/integration.status` 是否已有 `finished=`，没有就每隔几分钟看一次，最多等 40 分钟；仍未结束就把这些用例写好并标明运行条件，在报告里说明没有跑到。
- 另外两个实现者同时工作：integration 在后端与侧车文件里，gui 在 `src/browser/**`。你只写 `src/node/cli/**`、`test/cli-*.cjs`、`resources/cli/**`。
- 第一波已有的侧车能力可以立即用真实侧车测试：`sizeReport`（另接受可选的 `bundle`）、`upgradeProject`（结果带 `notes`，预览与应用都要展示）、`build` 的 `size: true`、`setProjectOptions` 的 `preset: "size-debug"`。真实链路测试用 `NODU_EMBEDDED_BIN=desktop/native/target/debug/nodu-embedded`（先 `cargo build -p nodu-embedded`；若此刻因 integration 的中间状态编译失败，稍后重试）。
- cli-mcp 报告“集成请求 5”说明了扩展点（`CommandSpec`、`ToolSpec`、`operations.ts`、`MonitorSession`），请沿用。
- 显存格式有五种：`ssd1306`、`ssd1306-col`、`mono-hmsb`、`rgb565`、`rgb565-be`。
- ST-LINK 已被用户拔掉；不要运行访问下载器的命令。
