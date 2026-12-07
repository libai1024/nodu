# 交接指南：Nodu 实战反馈改进（2026-12-07 01:05 CST）

接手者是新的**编排者（主会话）**：负责分派实现者、独立复跑验证、处理集成请求、最终验收。实现工作由后台 Opus 5.5 XHigh 会话完成，也可以由你直接动手。

## 1. 一句话现状

计划与契约已定稿；第一波 6 条 lane 及其 4 次续作全部完成并经主会话独立复跑通过；第二波 `integration`、`cli-ext` 与第三波 `gui` 交接时**仍在后台运行**；另有 5 份续作/评审/文档提示词已写好未启动。没有提交任何代码。

## 2. 先读这些（按顺序）

| 文件 | 用途 |
| --- | --- |
| `handoff.md` | spec 工具维护的交接快照与条目（`spec_handoff.py show/validate`） |
| `spec.md` | 目标、范围、用户决定（§2.4，带 authority） |
| `contracts.md` | 跨 lane 接口契约（运行期间更新过多次，以当前内容为准） |
| `assignments.md` | 共同规则与各 lane 的 Goal/Scope/Excluded/Verification |
| `tasks.md` | 任务与 verify 命令（勾选 = 主会话已复跑通过） |
| `integration-requests.md` | 集成请求台账 + 第一波评审问题的分派表 |
| `review-wave1.md` | 第一波独立评审（高 1、中 8、低 15；已勾 4 项） |
| `manual-todo.md` | 需要用户授权或现场的验收 |
| `agents/runs/*.report.md` | 各 lane 的最终报告（含“续作”节） |
| `agents/sessions.md` | lane ↔ Devin 会话 ID |

本文件所在目录：`/Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/`（下称“任务包”）。

## 3. 不可违反的约束

1. **工作区有大量未提交改动，且是唯一副本。** 开工前状态保存在 Git 引用 `refs/nodu/snapshots/2026-12-06-pre-field-feedback`（`69c24973`，不含 `artifacts/`）。分支 `spec/2026-12-06_add-field-feedback-toolchain`，HEAD 仍是 `29ae2017`。禁止 `checkout/restore/stash/reset/clean/commit/push`；误改单个文件可用 `git show <快照>:<路径>` 取回。**提交与推送需要用户明确授权。**
2. **不碰用户环境。** 测试一律 `export NODU_DACIR_HOME=$(mktemp -d) NODU_EMBEDDED_HOME=$(mktemp -d)`；不读写 `~/.nodu`、`~/.nodu-dacir`；不启动 `/Applications/Nodu.app`；不修改 `/Users/wangwei/Project/**`（用户毕设工程，只能复制到临时目录使用）。
3. **实板。** 用户已拔掉 ST-LINK。收尾时请用户接回，只做不停机只读验证；**烧写测试固件未获授权**。
4. 环境：`export PATH=/opt/homebrew/opt/node@24/bin:$HOME/.cargo/bin:$PATH`；开发工具包 `desktop/.tools/stm32/darwin`。

## 4. 实现者怎么跑

- 模型 `claude-opus-5-5-xhigh`，以后台 `devin -p` 运行（`.devin/agents/opus55-xhigh.md` 自定义档案在原会话里启动失败，保留备用）。
- 权限：`agents/worker-config.json`（dangerous 模式 + 61 条禁止规则：git 写操作含 `git -C`、sudo、openocd/st-flash/stm32flash、写用户工程/`~/.nodu`/`.git`/`.devin`/`artifacts` 等）。
- 脚本（都在 `agents/`）：
  - `./launch.sh <lane> [补充提示文件]`：新会话，提示 = `prompts/_common.md` + `prompts/<lane>.md` + 补充。
  - `./launch.sh <名称> --resume <会话ID> <提示文件>`：在原会话上续作。
  - `./launch-review.sh <名称> <补充文件>`：只读评审。
  - `./wait.sh <秒> <lane>...`：等待；输出每条 lane 的状态与是否有报告。
  - 输出：`runs/<名称>.<时间>.out`、状态 `runs/<名称>.status`、报告 `runs/<lane>.report.md`。
- **注意**：`.status` 里的 `finished=` 由 `launch.sh` 在 `devin` 退出后写入。原主会话结束后，这些后台进程可能已被一并结束——判断是否仍在跑用 `pgrep -fl "devin -p"`；进程不在且没有 `finished=`、没有报告，就用 `resume-generic.md` 续作（见 §6）。
- 分派建议：同一文件同一时刻只给一条 lane；Cargo 工作区与 tsc 共用，并行时偶发的暂时性编译失败让实现者重试即可。

## 5. 进度与已验证结果

基线（开工前）：`cargo test -p nodu-embedded --lib` 54/54；tsc 通过；Node 全量 1183 项 1178 通过 / 0 失败 / 5 环境跳过（`evidence/baseline/`）。

| 任务 | 状态 | 主会话复跑结果（证据 `evidence/wave1/`） |
| --- | --- | --- |
| task-core-build（+续作） | ✅ | nodu-embedded 78/78；`stm32-build-model.test.cjs` 11/11 |
| task-probe（+续作 1、2） | ✅ | nodu-probe 47/47（续作 2 复跑结果未存文件） |
| task-cli-mcp | ✅ | tsc、build-cli、`cli-*.cjs` 35/35 |
| task-keil-libs | ✅ | `keil-*.cjs` + `stm32-keil*.test.cjs` 42/42 |
| task-firmware-kits（+续作） | ✅ | `stm32-components.test.cjs` 13/13 |
| task-font | ✅ | nodu-font 39/39；check:licenses 通过 |
| task-integration | ⏳ 运行中 | 会话 `spotty-pendulum`，00:16 启动；已交付类型（`runs/integration.types-ready`） |
| task-cli-ext | ⏳ 运行中 | 会话 `smart-silene`，00:24 启动 |
| task-gui | ⏳ 运行中 | 会话 `luck-suit`，00:24 启动 |
| task-core-build-followup2 | 未启动 | 依赖 integration |
| task-keil-libs-followup | 未启动 | 依赖 integration |
| task-cli-ext-followup | 未启动 | 依赖 cli-ext |
| task-review（第二轮） | 未启动 | 依赖上面全部 |
| task-docs | 未启动 | 依赖 cli-ext（最好在续作之后） |
| task-acceptance / task-hardware | 未启动 | 见 §8、§9 |

已实现的能力（详见各报告）：`nodu.json` v2 字段与校验、构建文件版本 2（外部 `cmake --preset` 零配置、库扫描与声明、`preBuild` 钩子、Flash 末尾保留区三处拦截与编译宏、`size-debug`、体积报告、升级构建文件含 `notes`、准备阶段 `prepare/prepared`）；`nodu-probe`（DWARF 布局、不停机读写白名单、RTT、五种显存格式、确定性 PNG、严格启动）；`nodu` CLI 与 MCP（现有设备能力、NDJSON、退出码、PATH 安装函数、单文件打包）；Keil 按库分组；组件 `rtt`/`printf-lite`/`host-test`/`clock-hse72` 与 BluePill、立创地阔星板卡包；`nodu-font`（扫描、BDF/HEX、内置 12/16px 字体、确定性输出）。

## 6. 接手后第一件事

```sh
cd /Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/agents
pgrep -fl "devin -p"                       # 三条 lane 还在不在
./wait.sh 30 integration cli-ext gui       # 看状态与报告
ls runs/*.report.md
```

- **仍在运行**：等待（`./wait.sh 580 integration cli-ext gui`，可反复调用）。
- **进程已不在、没有报告**：在原会话上续作，例如
  `./launch.sh integration-resume --resume spotty-pendulum "$PWD/prompts/resume-generic.md"`
  （cli-ext → `smart-silene`，gui → `luck-suit`）。续作的状态文件名是 `<名称>.status`，等待时用这个名称。
- **已有报告**：读报告 → 复跑该任务在 `tasks.md` 的 verify → 通过才勾选 → 把报告里的“集成请求”登记进 `integration-requests.md` 并分派。

## 7. 后续分派顺序（提示词都已写好）

1. **integration 完成并复跑通过后**，并行启动（文件不重叠）：
   - `./launch.sh core-build-followup2 --resume courageous-shaker "$PWD/prompts/core-build-followup2.md"`（R-H1、R-M1 hostPath、R-M2、R-M4、一组 R-L；会小改 `nodu-embedded-server.ts`）
   - `./launch.sh keil-libs-followup --resume innovative-line "$PWD/prompts/keil-libs-followup.md"`（R-M5、门禁 clean 时机；改 `nodu-keil-build.ts`）
   - 同时确认 integration 报告是否处理了台账里标“→ integration”的项（IR-2、3、8、12、16、17、18、22、25、IR-20 的 `stm32-host.test.cjs`），未处理的补派。
2. **cli-ext 完成并复跑通过后**：`./launch.sh cli-ext-followup --resume smart-silene "$PWD/prompts/cli-ext-followup.md"`（R-M7 与 MCP/CLI 的 R-L 项）。它和 core-build-followup2 都可能涉及 `nodu-embedded-server.ts`——cli-ext-followup 提示里已禁止它动该文件。
3. **gui 完成后**：复跑 `tasks.md` 中 task-gui 的 verify；检查 `evidence/gui/` 截图；IR-1、IR-9、IR-21 是否落实。若 integration 在 gui 结束后才暴露 `cliStatus/cliInstall` 等接口，给 gui 续作接线（`luck-suit`）。
4. **以上全部完成后**：
   - 第二轮评审：`./launch-review.sh review-w2 "$PWD/prompts/review-w2.supplement.md"` → 产出任务包 `review.md`；高/严重项转为修复任务（按问题所属 lane 续作）。task-review 的 verify 要求 `review.md` 中没有未勾选的“高/严重”。
   - 文档：`./launch.sh docs "$PWD/prompts/docs.supplement.md"`。
5. 每个续作完成：复跑 verify、勾选 `tasks.md`、勾选 `review-wave1.md` / `integration-requests.md` 对应项。

## 8. 主会话自己要做的事（未分派给实现者）

- **R-M6 侧车暂存过期**：`scope-extension/resources/bin/*/nodu-embedded` 是 11 月 5 日的版本，不含本轮改动；多数“真实侧车”测试缺省用它（可用 `NODU_EMBEDDED_BIN=desktop/native/target/debug/nodu-embedded` 覆盖）。总验收前在 `desktop` 执行 `npm run build:native` 重新暂存 macOS 二进制；Windows 的 `win32-x64` 二进制仍旧，记入 `manual-todo.md`。
- **IR-14 / IR-24 许可材料**：Cargo.lock 定稿后，按 `docs/build/package-licenses.md` 重新生成 `scope-extension/resources/licenses/native-dependencies/`（新增 gimli、object、stable_deref_trait、nodu-probe、nodu-font）；在 `desktop/scripts/package-licenses.cjs` 登记两套内置点阵字体（材料在 `resources/fonts/licenses/`）。`npm run check:licenses` 当前能过，但打包时会报 lock 摘要不一致。
- **task-acceptance**：跑 `tasks.md` 中该任务的 verify（全量 Node 回归 + 三个 crate 的 cargo test + 许可证 + 品牌）。再用毕设工程**副本**做端到端：复制 `/Users/wangwei/Project/BYSJ/2026/202613008N-基于STM32与颜色传感器的果实成熟度分级系统设计/stm32_firmware` 到临时目录 → `nodu upgrade --apply`（用户手改过 `CMakeLists.txt` 加了 `ThirdParty` 的 `target_sources`，改用 `build.libraries` 时要删掉这些手写行，否则重复编译）→ `fonts` 配置替换 `generate_font12.py` → `flash.reserveTailKiB: 1`（与板上 `0x0800FC00` 标定页对应）→ `nodu build --json`、`nodu size`、外部 `cmake --preset debug && cmake --build --preset debug` → `nodu test`（若加了 host-test）。结果写进新建的任务包 `RESULTS.md`，勾选 `spec.md` §6 对应项。
- **task-hardware**：请用户接回 ST-LINK，只读执行 `manual-todo.md`「实板只读验证」三项，并核对 `agents/runs/probe.report.md`「未完成或未验证」列出的 9 条 OpenOCD 行为假设（`read_memory` 回应格式、`init` 不停核、`shutdown` 后目标继续运行等）。烧写类项目保持未勾选，除非用户另行授权。
- **收尾**：`complete_spec_package.py` 等 spec 脚本可能不认这个手工建立的包（`init --adopt` 因仓库里另有 5 个活动包而被拒），可按需手工整理。提交需用户授权；提交时 `scope-extension/resources/cli/nodu` 要以 100755 入库（IR-10），提交信息带 `Spec: 2026-12-06_add-field-feedback-toolchain`。

## 9. 已知问题与风险

- **共同服务资源摘要**：服务运行期间 `resources/stm32` 有变化，新连接会 `versionMismatch`，而 `openProject` 会回落为“未信任”的冷态状态，容易误判。测试务必用新的临时 `NODU_DACIR_HOME`；`cli-e2e.cjs` 用冻结的扩展根副本规避。
- **`profiles.json` 与 `templates.json` 的摘要表**：每改一次 `templates/common` 下的构建文件，都要在两处**追加**新摘要（不能替换），否则旧 v2 工程被当成“用户改过”、HAL72 工程报 `unsupportedRecipe`（core-build-followup2 会补“只增不减”的测试）。
- **review-wave1 未关闭项**：高 1（`flashImage` fail-open）与中 7 项仍开放，已分派见 `integration-requests.md` 末表。
- **本机无法验证**：Windows（`nodu.cmd`、钩子进程树、`taskkill`、字体字节一致性、Keil AC5/AC6 实编）、实板（RTT、CSS 回退、两块新核心板、地阔星晶振频率未核对）。都在 `manual-todo.md` 或各报告“未验证”中。
- **其他未完成的 spec 包**：仓库里另有 5 个活动包（含 `2026-11-04_add-embedded-workbench`）。本任务不归档、不改动它们。

## 10. 用户决定（authority: user，2026-12-06 会话内问答）

- 实现者以后台 `devin -p --model claude-opus-5-5-xhigh` 运行，由主会话分派与验收。
- 实现者使用 dangerous 模式加禁止规则。
- 实现期间拔掉 ST-LINK；收尾只读验证；不授权烧写。
- 2026-12-07 01:00：主会话暂停，交给其他 AI 继续。
