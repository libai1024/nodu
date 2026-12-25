# 你的 lane：polish-followup（修复第二轮评审低风险界面/CLI/打包许可收尾项）

先阅读 `/Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/review.md`（低风险第 2、4、5 条）以及 `integration-requests.md`（IR-24）。

你的范围（**严禁触碰范围外文件**，此刻 `integration-followup` 正在修改 `crates/nodu-embedded/**`、`service.cjs`、`nodu-embedded-server.ts`、`test/observe-*.cjs`、`test/components-*.cjs`）：
- `desktop/scope-extension/src/browser/nodu-project-tools.tsx`
- `desktop/scope-extension/test/gui-tools-rtt.cjs`
- `desktop/scope-extension/src/node/cli/commands/project-tools.ts`
- `desktop/scope-extension/test/cli-project-tools.cjs`（仅在需要同步 `upSize` 帮助或测试时修改）
- `desktop/scripts/package-electron.cjs` 与 `desktop/scripts/package-electron.test.cjs`
- `desktop/scripts/package-licenses.cjs` 与 `desktop/scripts/package-licenses.test.cjs`

请完成以下 4 项修改并跑通对应测试：

1. **[低 4] PATH 安装对话框 `conflict` 分支不给强制覆盖命令 `ln -sf`**（`nodu-project-tools.tsx`、`gui-tools-rtt.cjs`）：
   - 当前在检测到同名非 Nodu 命令冲突（`action: 'conflict'` 或状态冲突）时，对话框提供了 `ln -sf <launcher> <target>`，用户复制执行会覆盖机器上原有的同名程序。
   - 改为：仅在 `manual`（或无冲突但目录无写权限需手动创建链接）时提供不带 `-f` 的 `ln -s <launcher> <target>`（或引导使用 `~/.local/bin`）；`conflict` 分支不给 `ln -sf` 覆盖命令，改为提示用户先核实/移走冲突路径上的已有命令，或将 `~/.local/bin` 置于 `PATH` 更前位置。
   - 同步更新 `desktop/scope-extension/test/gui-tools-rtt.cjs` 中对应断言并补充冲突分支不含 `ln -sf` 的断言。

2. **[低 5] 修正 `nodu component --help` 示例中的 RTT 选项名笔误**（`src/node/cli/commands/project-tools.ts:99`）：
   - 将第 99 行帮助示例中的 `--set upBuffer=1024` 改为 `--set upSize=1024`（与 `resources/stm32/components/manifest.json` 中 `rtt` 组件真实选项 `upSize` 一致）。

3. **[低 2 部分] `package-electron.cjs` 在隔离工作区现编 `nodu-cli.cjs`**：
   - 阅读 `desktop/scripts/package-electron.cjs`（690 行与 865–905 行附近）及 `desktop/scripts/build-cli.cjs`：确保 `package-electron.cjs` 在隔离工作区 `workDesktop` 编译完 `@scope/studio-extension` 之后，基于 `workDesktop` 的编译产物执行 `build-cli.cjs`（若 `build-cli.cjs` 需要支持传入目标目录或环境变量而不必改 `build-cli.cjs`，也可以给 `desktop/scripts/build-cli.cjs` 增加可选参数/环境变量支持，本条允许顺带小改 `desktop/scripts/build-cli.cjs`），避免把主工作树中可能过期的 `nodu-cli.cjs` 打进安装包。注意不要破坏 `desktop/scripts/package-electron.test.cjs` 的现有测试，并补一条相应检查。

4. **[IR-24] 在 `package-licenses.cjs` 登记两套内置点阵字体**（`package-licenses.cjs`、`package-licenses.test.cjs`）：
   - 阅读 `desktop/scope-extension/resources/fonts/fonts.json` 与 `desktop/scripts/package-licenses.cjs` 第 200–209 行（`IBM Plex` 登记方式）。
   - 当 `path.join(desktop, 'scope-extension/resources/fonts/fonts.json')` 存在时，读取其中的 `fonts` 数组（当前为 `Fusion Pixel Font` `2026.11.10` 与 `GNU Unifont` `18.0.01`，许可均为 `OFL-1.1`），仿照 `IBM Plex` 调用 `record('font', ...)` 并将其 `licenseFiles`（位于 `scope-extension/resources/fonts/licenses/...`）通过 `saveMaterial` 保存到发布包的 `licenses/font/...` 下，使生成的 `licenses/INDEX.json` 与 `SUMMARY.md` 完整收录这两套内置点阵字体的版本、来源 URL 与全部上游许可文件。
   - 注意：`package-licenses.test.cjs` 中的最小 `fixture(t)` 默认不创建 `scope-extension/resources/fonts/fonts.json`，因此不存在 `fonts.json` 时保持原行为（不影响已有 10 条单测）；并在 `package-licenses.test.cjs` 新增一条测试，验证存在 `resources/fonts/fonts.json` 时两套内置点阵字体及其全部 `licenseFiles` 被正确收集且若缺少任一许可文件会阻断发布。
   - （注：`resources/licenses/native-dependencies/manifest.json` 将在 `integration-followup` 结束后由主会话统一重采导出，你无需修改 `native-dependencies/`。）

验证要求（真实运行并全部通过）：
- `cd desktop && npm run compile --workspace @scope/studio-extension && npm run check:brand && npm run check:licenses`
- `cd desktop && node --test scope-extension/test/gui-tools-rtt.cjs scope-extension/test/cli-project-tools.cjs scope-extension/test/cli-contract.cjs scripts/package-licenses.test.cjs scripts/package-electron.test.cjs`

结束时将报告写入 `agents/runs/polish-followup.report.md`，并作为最后一条回复输出。
