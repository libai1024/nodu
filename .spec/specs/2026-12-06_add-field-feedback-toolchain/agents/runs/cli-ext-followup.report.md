# cli-ext-followup lane 报告（cli-ext 续作）

## 结论
按第一波独立评审（`review-wave1.md`）与 `contracts.md` §4、§5 完成了 CLI / MCP 的全部 7 项改进及 PATH 状态说明补充，严格限定在 `src/node/cli/**`、`test/cli-*.cjs`、`resources/cli/**` 范围内（未修改 `nodu-embedded-server.ts` 及任何范围外文件）。已重新生成单文件产物 `resources/cli/nodu-cli.cjs`，lane Verification 全量 **75/75 通过（0 跳过）**，相邻回归 **79/79 通过**，品牌与许可证检查通过。全程使用临时 `NODU_DACIR_HOME` / `NODU_EMBEDDED_HOME`，未执行任何 git 写操作，未访问下载器或实板。

## 做了什么
1. **兼容芯片确认移至 MCP 启动参数（R-M7）**
   - 从 `nodu_flash` 的工具参数 schema 中移除兼容确认参数（`confirmCompatible` / `compatibleConfirmed` 均不作为工具入参，模型传入时被 `additionalProperties: false` 以 `badArguments` 拦截）。
   - `nodu mcp` 新增启动参数 `--confirm-compatible`，仅在与 `--allow-device-write` 同时传入时生效（`McpServer.confirmCompatible = Boolean(allowDeviceWrite && confirmCompatible)`）；单独传 `--confirm-compatible` 时设备写工具仍不注册并在 stderr 注明不生效。
   - `nodu_flash` 工具描述与 `compatibilityConfirmation` 错误提示均如实指向启动参数 `nodu mcp --allow-device-write --confirm-compatible`。
2. **MCP 工程范围显式说明与无工程兜底**
   - 未传 `--project` 且启动目录位于工程（含子目录）内时，维持真实路径工程根缺省，并在 `initialize.result.instructions` 与启动 stderr 中明确写出允许的工程路径及“未指定 `--project`，缺省为当前目录所在工程”。
   - 未传 `--project` 且当前目录不在任何工程内时，`projects` 为空列表，不允许操作任何工程（即便工具入参显式传 `project` 也以 `projectNotAllowed` 拒绝），并在 `initialize.result.instructions` 与 stderr 中明确写明“不允许任何工程”。
3. **统一 `untrusted` 标注（单一实现复用）**
   - 新增 `src/node/cli/mcp/untrusted.ts`，集中提供 `untrustedText`、`untrustedEnvelope`、`markIdentity`、`markBuild`、`markReadSymbols`、`markMonitorRead`、`markTest`、`markFailureDetail`，由 `mcp/server.ts` 与 `mcp/tools.ts` 全部工具统一调用：
     - `nodu_identify` 的 `probe`（以及 `nodu_flash` 返回的 `flash.identity.probe`）包装为 `{untrusted: true, text}`，顶层同时带 `untrusted: true`；
     - 工具失败结果的 `detail.output`、钩子诊断 `detail.diagnostics[].output` 统一经 `markFailureDetail` 包装为 `{untrusted: true, text}`（上限 16000 / 4000 字符）；
     - `nodu_build` 的 `output`、`hooks[].output` 与钩子诊断 `diagnostics[].output` 统一经 `markBuild` 包装为 `{untrusted: true, text}`（钩子诊断项另标 `untrusted: true`）；
     - `nodu_read_symbols` 读到的顶层 `char[]` 文本 `values[].text` 包装为 `{untrusted: true, text}`，顶层带 `untrusted: true`；
     - `nodu_monitor_read`（串口与 RTT）、`nodu_probes`、`nodu_ports`、`nodu_read_memory`、`nodu_framebuffer`、`nodu_test` 均在返回对象上统一标注 `untrusted: true` 与说明。
4. **`nodu_monitor_read`（及 `nodu_monitor_write`）串口范围约束**
   - `nodu mcp` 新增可重复启动参数 `--port <串口>`。
   - 有工程时：仅允许工程 `nodu.json` 中配置的 `flash.port`（及启动参数 `--port` 列表）或 RTT（`source: "rtt"`，也兼容 `port: "rtt:<通道>"`）；请求其他串口或工程未设串口且未给 `--port` 时直接拒绝（`portNotAllowed` / `portRequired`），不再回退枚举任意串口。
   - 没有工程时：未给启动 `--port` 时仅允许唯一检测到的那个串口（`ports.length === 1`）；检测到 0 个或多个串口时（即便模型传了 `port`）一律拒绝并提示用户在启动参数中给出 `--port`。
   - 订阅复用逻辑按 `projectPath`、目标端口与编码严格隔离。
5. **`nodu_build` 注解与执行说明**
   - 去掉 `nodu_build.annotations` 中的 `idempotentHint`。
   - 在 `initialize.result.instructions`、`nodu_build` 描述、`nodu_flash` 描述及 `nodu mcp --help` 中明确写明“编译会运行工程中的 CMake 脚本与构建钩子”。
6. **`monitor`（含 `--rtt`）终端控制字符过滤与 `--raw`**
   - `output.ts` 新增 `stripTerminalControls` 与 `Output.stream(text, raw)`，过滤 C0（保留 `\n`、`\r`、`\t`）、DEL（`0x7f`）与 C1（`0x80`–`0x9f`）控制字符，同时保留 `Output.raw` 供 `watch` 原地重绘使用。
   - `monitor`（串口与 `--rtt`）人读模式在交互终端（`tty.stdout`）下默认过滤控制字符；新增 `--raw` 参数保留原样输出；非 TTY 重定向与 `--json` 模式完全不受影响。
7. **macOS App Translocation 检测与 PATH 状态说明完善**
   - `install.ts` 检测启动脚本路径或其 `realpath` 含 `/AppTranslocation/` 时：`cliShimStatus` 返回 `installed: false`、`target: undefined` 并提示临时安全路径重启后失效；`installCliShim` 返回 `action: 'manual'` 并给出先将 Nodu 移到“应用程序”文件夹的步骤，不创建失效链接。
   - 顺带核查并完善 `gui` 报告提及的情况：当 `~/.local/bin` 不存在或不在 `PATH` 中、且系统目录（如 `/usr/local/bin`）无写权限时，`cliShimStatus` 直接返回明确说明（指出无写权限且点击安装将给出无需管理员权限的 `~/.local/bin` 步骤），不再误导为可直接写入 `/usr/local/bin`。

## 新增与修改的文件清单
均在 `desktop/scope-extension/` 下：

- **新增**：
  - `src/node/cli/mcp/untrusted.ts`：统一的 `untrusted` 文本包装与结果标注模块。
- **修改**：
  - `src/node/cli/commands/mcp.ts`：新增 `--confirm-compatible`、`--port`；完善默认工程与无工程启动日志。
  - `src/node/cli/mcp/server.ts`：动态 `instructions`（写明允许工程与 CMake/钩子执行说明）、兼容确认门禁、串口范围约束、错误 `detail` 统一 `untrusted` 包装。
  - `src/node/cli/mcp/tools.ts`：移除 `nodu_flash` 兼容确认参数、移除 `nodu_build.annotations.idempotentHint`、接入 `untrusted.ts`、支持 `port: "rtt:<通道>"` 并更新工具说明。
  - `src/node/cli/operations.ts`：`FlashOptions` 支持自定义 `confirmHint`，区分 CLI 与 MCP 提示语。
  - `src/node/cli/output.ts`：新增 `stripTerminalControls` 与 `Output.stream`，接收 `stdoutTTY`。
  - `src/node/cli/main.ts`：向 `Output` 传入 `io.tty.stdout`。
  - `src/node/cli/commands/monitor.ts`：新增 `--raw`，人读模式经 `out.stream` 输出。
  - `src/node/cli/install.ts`：新增 `/AppTranslocation/` 检测（返回 `action: 'manual'`）及系统目录不可写时的 `cliShimStatus` 说明。
  - `resources/cli/nodu-cli.cjs`：通过 `node scripts/build-cli.cjs` 重新打包（gitignore 忽略项）。
  - 测试文件：`test/cli-mcp.cjs`、`test/cli-mcp-tools.cjs`、`test/cli-mcp-observe.cjs`、`test/cli-contract.cjs`、`test/cli-observe.cjs`、`test/cli-install.cjs`（新增 6 组回归用例并同步断言）。

## 运行过的验证命令与结果摘要
全部在临时 `NODU_DACIR_HOME` 与 `NODU_EMBEDDED_HOME` 下真实运行：

1. **lane Verification**：
   ```bash
   cd desktop && npm run compile --workspace @scope/studio-extension && node scripts/build-cli.cjs && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scope-extension/test/cli-*.cjs
   ```
   - `tsc` 编译通过，`build-cli.cjs` 生成 `scope-extension/resources/cli/nodu-cli.cjs`（2.6 MiB）。
   - 测试结果：**75/75 通过，0 失败，0 跳过**（耗时约 54.5 s，含真实侧车与 OpenOCD 替身端到端链路）。
2. **相邻回归与检查**：
   ```bash
   cd desktop && NODU_WORKBENCH_TOOLKIT="$PWD/.tools/stm32/darwin" NODU_PERIPHERAL_TOOLKIT="$PWD/.tools/stm32/darwin" node --test --test-concurrency=4 scope-extension/test/gui-tools-rtt.cjs scope-extension/test/embedded-server-lifecycle.cjs scope-extension/test/workbench-integration-*.cjs scope-extension/test/system-diagnostics.cjs scripts/package-electron.test.cjs && npm run check:brand && npm run check:licenses
   ```
   - 相邻测试：**79/79 通过**（含 `gui-tools-rtt.cjs` 中 PATH 安装对话框测试）。
   - `npm run check:brand`：通过（219 个 UI 源文件无违规）。
   - `npm run check:licenses`：通过（扫描 1843 个文件无违规）。
3. **打包产物帮助冒烟检查**：
   - `node scope-extension/resources/cli/nodu-cli.cjs mcp --help` 与 `monitor --help` 输出新参数及说明正常。

## 未完成或未验证的部分及原因
- **实板与真实串口**：按规则未连接 ST-LINK 或真实串口设备；兼容芯片门禁、串口约束、TTY 控制字符过滤均通过子进程假侧车、注入后端与 OpenOCD 替身验证。
- **macOS 真实 Gatekeeper App Translocation 挂载点与 Windows 实机**：App Translocation 通过模拟 `/private/var/folders/.../AppTranslocation/...` 路径及符号链接解析覆盖单测，未触发系统隔离属性挂载实测；Windows 未实机运行。

## 给主会话的集成请求
1. **`contracts.md` / `docs` 同步**：
   - `nodu mcp` 启动参数补充 `[--port <串口>...]`（用于在工程未配置串口或无工程存在多个串口时显式授权串口）。
   - MCP `untrusted` 形态说明补充：`nodu_identify.probe`、`nodu_flash.flash.identity.probe`、`nodu_build.output`、钩子诊断 `output`、`nodu_read_symbols` 的 `values[].text` 及错误 `detail.output` 均为 `{untrusted: true, text}`。
2. **打包前重新暂存原生侧车**：维持 `cli-ext` 请求，发行打包前执行 `npm run build:native` 更新 `resources/bin` 下的侧车二进制。

## 发现的范围外问题
- 初次运行全量测试时，`core-build-followup2` 正在修改 `crates/nodu-embedded/src/{build.rs,service.rs}`（`host_path` 字段），导致 `cli-ext-e2e.cjs` 编译 `test-doubles` 侧车瞬时报错跳过；几秒后待其落盘重跑，75 项测试全部一次通过，未遗留阻塞。
