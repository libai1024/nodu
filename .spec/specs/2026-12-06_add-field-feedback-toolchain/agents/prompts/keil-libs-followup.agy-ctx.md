# 你的 lane：keil-libs-followup（通过 agy Carbon High 运行的新会话）

你接续完成 `keil-libs` 的续作（`keil-libs-followup`）。由于本轮是新会话启动，请先阅读：
- `/Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/agents/runs/keil-libs.report.md`（了解第一波 keil-libs 的实现）
- `/Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/agents/runs/integration.report.md`（了解 integration 对 `nodu-keil-build.ts` 和 `test/keil-build.cjs` 的改动）
- 同目录 `contracts.md` §2（“准备阶段”和“保留区”）

补充注意事项：
1. 只修改你 Scope 内的文件：`desktop/scope-extension/src/node/nodu-keil-project.ts`、`nodu-keil-layout.ts`、`nodu-keil-compatibility.ts`、`nodu-keil-build.ts`、`src/common/nodu-keil.ts`、`resources/stm32/keil/**`、`test/keil-*.cjs`、`desktop/scripts/stm32-keil*.test.cjs`、`docs/keil-projects.md`。不要修改 `nodu-embedded-server.ts`、`src/common/nodu-embedded-protocol.ts`、CMake 模板或 Rust 代码。
2. 此刻 `core-build-followup2` 与 `cli-ext-followup` 正在并行运行，它们可能会修改别的 `.ts` 或 Rust 侧车代码。若 `npm run compile` 因范围外文件瞬时报错，稍等几秒重试即可。另外注意：若 `core-build-followup2` 尚未编完新的 Rust 侧车，真实侧车测试里 `configure{clean:true}` 在未传 `clean:true`（即 `clean:false`）时不影响现有用例；若你新增了真实侧车 `clean:true` 用例而侧车暂时还未合入，先跑通所有单测与现有真实侧车用例并在报告中注明。
3. 结束时：既要把本轮报告作为 `## 续作` 一节追加到 `agents/runs/keil-libs.report.md` 末尾，也要写一份相同内容到 `agents/runs/keil-libs-followup.report.md`，并作为最后一条回复输出。

---
