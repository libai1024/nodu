
---

## 主会话补充（优先于上文）

### 第一波结果
六条 lane 与续作均已通过主会话的独立验证。集成请求台账在任务包 `integration-requests.md`，其中标注“→ integration”的由你处理。`contracts.md` 在第一波期间有更新（§1 字体字段与显存格式 `ssd1306-col`、§2 准备阶段 `prepare`/`prepared` 与保留区编译宏、§3.2 错误码与 `listSymbols.expression`、§3.3 字体警告），以它为准。

### 第一步：先交付类型
开工后先完成 `src/common/nodu-observe.ts` 与 `src/common/nodu-embedded-protocol.ts` 的类型和 `EMBEDDED_METHODS` 允许列表（按 contracts §3.1–§3.3，加上 core-build 报告“集成请求 2”列出的字段），使 `npm run compile --workspace @scope/studio-extension` 通过，然后创建空文件 `agents/runs/integration.types-ready`（任务包目录下）。界面 lane 与命令行 lane 会在这个标记出现后开始，并以这些类型为准；之后如果必须改动这些类型，在报告里逐条列出。

### 范围的增补
除 assignments.md 所列，另外允许：
- `desktop/scope-extension/src/node/nodu-keil-build.ts` 与 `test/keil-build.cjs`：仅为第 3 条；
- `desktop/scripts/stm32-host.test.cjs`：仅为第 7 条；
- `desktop/scope-extension/src/node/nodu-delivery.ts` 等工作台后端文件：仅当新字段（库目录、钩子脚本、保留区）让交付或联动快照漏掉文件时做必要修补，并补测试。

### 需要你落实的事项
1. `nodu-embedded-server.ts`：调用 `buildWithKeil` 时转发其余构建参数（keil-libs 已为它加了第 4 个参数 `buildArgs`）；保留 cli-mcp 加的 `detachTransport` 字段与 `extensionDir()` 里的 try/catch。
2. 暴露命令行安装入口给前端：新增后端方法（建议名 `cliStatus`、`cliInstall`），内部调用 `src/node/cli/install.ts` 的 `cliShimStatus()` / `installCliShim()`（macOS 传 `{loginShell: true}`），加入允许列表与类型。
3. Keil 门禁按 contracts §2“准备阶段”调用：`configure{prepare:true}` → 生成与检查 Keil → `build{prepared:true, expectedInputDigest}`（侧车一侧由 core-build 续作实现，见其报告“续作”一节）。更新 `keil-build.cjs` 的断言。
4. 观测：按 probe 报告“集成请求 1”的方式接入；RTT 控制块地址优先取 ELF 的 `_SEGGER_RTT`（`Firmware::rtt_control_block()`），找不到再扫描 RAM。显存格式含 `ssd1306-col`。
5. 组件与主机测试：按 `docs/stm32-components.md` 的清单格式、安装规则与输出协议实现（firmware-kits 报告“集成请求 1、2”）。`scripts/stm32-components.test.cjs` 里的 `install()` 可作为对照，新增测试断言侧车实现与它对同一输入的结果一致。
6. 字体：`nodu_font::generate_project`；`setProjectOptions.fonts` 用 `parse_value` + `validate_all`；警告进入诊断但不使构建失败；可在根 `Cargo.toml` 加 `[profile.dev.package.nodu-font] opt-level = 3`。
7. `scripts/stm32-host.test.cjs` 的 “unknown LED is hidden” 断言放宽为“没有已核对 LED 的板卡不提供 blink”（新板卡包会提供 blink）。
8. 共同服务的联动快照构建（`service.cjs` 的 `inputs()`，见 core-build 报告“集成请求 3”）：快照要包含 `build.libraries` 解析出的库目录与 `build.includeDirs`，规范化后的清单保留 `flash.reserveTailKiB`；带 `build.hooks` 或 `fonts` 的联动工程，在快照构建路径上以明确的错误码拒绝并说明原因（钩子不在快照目录里执行）。`flashImage` 路径确保带上 `projectPath`，使保留区检查生效。
9. 共同服务的核心摘要因 `profiles.json` 与你的改动而变化：确认握手不一致时的提示仍然正确，测试一律用临时 `NODU_DACIR_HOME`。

### 关于 OpenOCD 替身
测试需要让侧车启动假 OpenOCD。不要给发行路径留下“用环境变量替换 OpenOCD 可执行文件”的入口。可行做法：测试用一个临时的“工具包目录”（真实工具包的浅拷贝或符号链接树，其中 `openocd` 换成 `nodu-probe` 的假程序），经现有的 `--toolkit` 参数传给侧车；工具包完整性检查对开发档工具包的行为先读 `toolkit.rs` 再定。把你采用的做法写进报告。

### 实板
ST-LINK 已被用户拔掉。不要运行任何访问下载器的命令；`listProbes` 返回空是预期。
