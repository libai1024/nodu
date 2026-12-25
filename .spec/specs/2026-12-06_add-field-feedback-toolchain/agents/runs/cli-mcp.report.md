# cli-mcp lane 报告

## 结论
按 contracts §4、§5 实现了 `nodu` CLI 与 `nodu mcp` 中“现有侧车能力”的部分，并完成单文件打包、启动脚本、PATH 安装函数和测试。lane 的 Verification 命令真实运行通过：35 个测试全部通过，其中包括真实侧车、临时共同服务、开发工具包下的 F103 `nodu build --json` 端到端用例。

## 做了什么
- **命令框架（表驱动，便于 cli-ext 扩展）**
  - `commands/index.ts` 中的 `COMMANDS` 是命令表；每条命令是一个 `CommandSpec`（名称、说明、`options`、`positionals`、`run(context)`）。
  - 参数解析器支持：全局参数放在命令前后都可以、`--x=y`、单字母短参数（例如以后的 `-o`）、可重复参数、整数范围、可选值列表、`--`。
  - 帮助文本根据命令表生成。
- **输出契约**
  - `--json` 时标准输出只写 NDJSON：过程行是 `{"event","data"}`，最后一行是 `{"result":…}` 或 `{"error":{code,message,detail}}`。JSON 模式和 MCP 模式下，`console.log` 被改到标准错误。
  - 事件按工程关联：只接收带本工程 path 的事件，以及由 `build.started` / `flash.started` 宣告的 buildId / runId 的后续事件；别的工程和别的客户端的事件不输出。
  - 人读模式输出中文摘要：
    - 编译：错误数、警告数、耗时、各内存区占用（有保留区时一并显示）、Keil 结果、钩子、最大符号、诊断列表（含修复提示）。
    - 烧写：识别结果、首次备份、擦除范围、写入字节、读回校验、运行状态和 BOOT0 提示。
    - 失败时附带 `detail` 中的诊断或日志尾部。
  - 退出码：0 成功；1 操作失败；2 用法错误；3 环境问题。
    - 3 包括：未信任、服务或版本不一致、`toolkit*`、不在允许列表中的工程。
    - 2 包括：用法错误、找不到工程、串口不明确、需要交互、兼容芯片待确认。
- **命令**
  - `status`、`doctor [--full]`、`version`（不启动后台）、`trust`（只能在交互终端使用，必须输入 yes）。
  - `build [--clean] [--preset] [--size]`：`--preset` 先调用 `setProjectOptions`，档位相同时不重写。
  - `flash [--no-build] [--probe] [--method] [--port] [--confirm-compatible]`：产物缺失或过期时自动先编译；加 `--no-build` 时改为报错。
  - `run`：总是先编译再烧写。
  - `probes`、`ports`、`identify`、`reset`。
  - `monitor [--port] [--baud] [--encoding] [--eol] [--take-control] [--duration]`：持续输出到 Ctrl-C，标准输入逐行发送；与界面共享接收时默认只读。
  - `mcp`。
- **Ctrl-C**
  - 编译：第一次 Ctrl-C 中止后端调用（后端会转为 `cancel{queue:'build'}`），等调用收尾后才释放后端。第二次强制退出，退出码 130。
  - 设备操作：发送 `cancel{queue:'device'}`，等待在安全点停止。
  - 实测过：向整个进程组发送 SIGINT 后，结果为 `cancelled`、退出码 1，`.nodu/keil-check.lock` 没有残留，紧接着的一次编译正常。
- **确认不替用户做**
  - 兼容芯片：交互终端会询问 y/N；非交互模式报错，错误码 `compatibilityConfirmation`、退出码 2，`detail.flag = "--confirm-compatible"`。
  - 首次备份沿用后端行为：从不传 `skipBackup`。
- **MCP（不新增依赖，自己实现的 stdio JSON-RPC）**
  - 方法：`initialize`、`ping`、`tools/list`、`tools/call`、`notifications/initialized`、`notifications/cancelled`。也支持批量请求。
  - 协议版本协商支持 2025-06-18、2025-03-26、2024-11-05，不认识的版本回落到 2025-06-18。title 与 `structuredContent` 只在 2025-06-18 下返回；annotations 在 2025-03-26 及以后返回。
  - 带 progressToken 时发送 `notifications/progress`。
  - 默认工具：`nodu_status`、`nodu_build`、`nodu_probes`、`nodu_ports`、`nodu_identify`、`nodu_monitor_read`。
  - 加 `--allow-device-write` 才注册：`nodu_flash`、`nodu_reset`、`nodu_monitor_write`。
  - 每个工具都有 `inputSchema`（`additionalProperties: false`），在入口统一校验。
  - 工程检查在 `tools/call` 入口统一做，顺序为：真实路径解析 → 向上找工程根 → 与 `--project` 允许列表比对 → `openProject` → 信任检查。MCP 不提供信任操作。
  - 设备文本和串口文本标注 `untrusted: true`，并附一句说明。
  - `nodu_monitor_read` 从 256 KiB 环形缓冲返回有界输出（`maxBytes` ≤ 64 KiB），可用 cursor 增量读取。
- **PATH 安装**：`src/node/cli/install.ts` 导出 `cliShimStatus()` 和 `installCliShim()`，另导出 `loginShellPath()`。
  - macOS/Linux：在 `~/.local/bin`（存在且在 PATH 中时）或 `/usr/local/bin` 建符号链接，不使用 sudo。
    - 已有普通文件或指向别处的链接时，不覆盖并说明。
    - 指向其他位置的 Nodu 启动脚本（`…/resources/cli/nodu`）的旧链接，会改为指向当前安装。
    - 没有写权限时返回手动步骤。
  - Windows：只读检查 PATH 和 HKCU 用户 Path（`reg query`）。未加入时返回 `action:'manual'`、目录和操作步骤，**不自动修改 Path**。原因：`setx` 有 1024 字符截断，.NET 写回可能把 REG_EXPAND_SZ 变成 REG_SZ，本机又无法验证。
- **打包**
  - `scripts/build-cli.cjs` 用 esbuild 把 `lib/node/cli/bin.js` 打成 `resources/cli/nodu-cli.cjs`（约 2.5 MiB，未压缩，保留许可注释），并跑一次 `version --json` 冒烟检查。
  - 启动脚本 `resources/cli/nodu`（sh）：解析符号链接；查找顺序是 `NODU_CLI_RUNTIME` → 向上 7 级的 `Contents/MacOS/Nodu` → PATH 中的 node；以 `ELECTRON_RUN_AS_NODE=1` 运行。
  - 启动脚本 `nodu.cmd`（CRLF）：查找顺序是 `NODU_CLI_RUNTIME` → 向上 7 级的 `Nodu.exe` → PATH 中的 `node.exe`。
  - 开发态入口：`node scope-extension/lib/node/cli/main.js`。
- **`nodu-embedded-server.ts` 的最小改动（共两处）**
  - `extensionDir()` 中 `require.resolve('@scope/studio-extension/package.json')` 改为 try/catch 后追加。原来在 Theia 之外解析失败时会直接抛出。候选顺序和界面行为不变。
  - 新增字段 `detachTransport = false`，启动 transport 时传 `detached: this.detachTransport`。CLI 设为 true，否则终端 Ctrl-C 会同时杀掉 transport 子进程，取消请求就发不出去。界面后端保持 false。

## 新增与修改的文件
新增：
- `desktop/scope-extension/src/node/cli/`：
  - 根目录：`main.ts`、`bin.ts`、`args.ts`、`errors.ts`、`output.ts`、`backend.ts`、`command.ts`、`project.ts`、`operations.ts`、`human.ts`、`paths.ts`、`install.ts`
  - `commands/`：`index.ts`、`project.ts`、`build.ts`、`device.ts`、`monitor.ts`、`mcp.ts`
  - `mcp/`：`server.ts`、`tools.ts`、`schema.ts`
- `desktop/scope-extension/resources/cli/nodu`（权限 755）、`desktop/scope-extension/resources/cli/nodu.cmd`。
  - 生成物 `nodu-cli.cjs` 已加入 gitignore。
- `desktop/scripts/build-cli.cjs`
- `desktop/scope-extension/test/`：`cli-harness.cjs`（共享辅助，不含用例）、`cli-contract.cjs`、`cli-install.cjs`、`cli-mcp.cjs`、`cli-mcp-tools.cjs`、`cli-e2e.cjs`

修改：
- `desktop/package.json`：新增 `build:cli`，并在 `build:electron` / `build:browser` 中接在 `compile` 之后。
- `desktop/.gitignore`：加入 `scope-extension/resources/cli/nodu-cli.cjs`。
- `desktop/scripts/package-electron.cjs`：新增 `CLI_INPUTS`（两个启动脚本和打包产物），由 `requireInputs` 列为必需文件，并导出。
- `desktop/scripts/package-electron.test.cjs`：新增 1 条用例。
- `desktop/scope-extension/src/node/nodu-embedded-server.ts`：上述两处。与快照引用相比只多这 3 行改动。

## 运行过的验证（全部使用临时 `NODU_DACIR_HOME` / `NODU_EMBEDDED_HOME`）
- lane Verification：`cd desktop && npm run compile --workspace @scope/studio-extension && node scripts/build-cli.cjs && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scope-extension/test/cli-*.cjs`
  - 结果：tsc 通过，打包通过，**35/35 通过**，约 18 s。
  - 真实链路用例使用已暂存的 `resources/bin/darwin-arm64/nodu-embedded` 和 `.tools/stm32/darwin`：新建 F103 工程（`chip-f103c8@1`/`empty`）→ 在 `Core/` 子目录运行 `build --json` → 最后一行 `result.ok === true`，包含 `keil.validation` 和 `build.started` 事件；随后 `status` 显示已信任、产物为当前；人读模式摘要也已核对。
  - 端到端用例从“冻结的扩展根副本”运行打包产物，原因见“范围外问题”第 1 条。这样也同时验证了打包产物在其他目录下的布局里可用。
- 打包产物在 Electron 42.8.1 的 Node 模式下运行：`NODU_CLI_RUNTIME=…/Electron nodu version --json` 通过。启动脚本经符号链接、在模拟的 `Nodu.app` 布局中运行通过（有测试覆盖）。
- 手动实测（临时目录）：
  - 编译错误：显示诊断和提示，退出码 1。
  - Keil 门禁拒绝（`#include <memory.h>`）：显示诊断和修复提示，退出码 1。
  - Ctrl-C 取消：见上文。
  - `doctor`：全部检查通过；PATH 项为“未安装”提示，只读，没有实际安装。
- 相邻现有测试：
  - `embedded-server-lifecycle.cjs`、`workbench-integration-*.cjs`、`workbench-debug-shared.cjs`、`keil-build.cjs`、`system-diagnostics.cjs`、`scripts/package-electron.test.cjs`、`shared-client-handshake.test.cjs`、`desktop-lifecycle.test.cjs`、`monitor-send.test.cjs`：**84/84 通过**。
  - `scripts/stm32-keil-shared.test.cjs`：**1 条失败**，与本 lane 无关，原因见“范围外问题”第 2 条。
- `npm run check:brand`、`npm run check:licenses`：均通过。
- 没有运行任何会访问下载器或实板的命令（包括 `probes`）。

## 未完成或未验证
- Windows 未实机验证：`nodu.cmd`、`detached` transport 在 Windows 下的 Ctrl-C 行为、`reg query` 解析、Electron 可执行文件的相对路径。已写入 manual-todo 的 Windows 项范围。
- 实板相关命令（`flash`、`run`、`identify`、`reset`、`monitor` 与真实串口）只用假后端测过，没有连接硬件。
- `size-debug` 档位和 `--size` 依赖 core-build 与 keil-libs 落地，见“集成请求”第 1、2 条。当前侧车对 `--preset size-debug` 返回 `badRequest`（退出码 2）。
- 打包产物不会随 `src` 自动更新：`package-electron` 只检查文件存在，需要先运行 `npm run build:electron`（其中包含 `build:cli`）。

## 集成请求
1. **keil-libs（`nodu-keil-build.ts`）**：`checkedBuild` 调原生 `build` 时只传了 `{path, clean, expectedInputDigest}`。结果是 F103/F407 等经过 Keil 门禁的工程会丢掉 `size: true`，`nodu build --size` 和 MCP `nodu_build{size}` 在这类工程上无效。请转发 `size` 参数（以后新增的 build 参数也一样）。
2. **core-build**：`setProjectOptions` 需要接受 `preset: "size-debug"`（contracts §3.1），CLI 的 `--preset size-debug` 依赖它。
3. **gui（第三波）**：
   - 从 `src/node/cli/install.ts` 调用 `cliShimStatus()` / `installCliShim()`。
   - 在 macOS 桌面后端调用时传 `{ loginShell: true }`：从 Finder 启动的应用 PATH 很少，否则判断不出 `~/.local/bin` 是否在 PATH 中。
   - Windows 的返回值是 `action:'manual'`，界面需要展示其中的 `directory` 和 `manual` 步骤。
   - 结果字段：`installed`、`conflict`、`message`、`link`、`action`（`created` / `replaced` / `unchanged` / `conflict` / `manual`）。
4. **integration（第二波，会改 `nodu-embedded-server.ts`）**：请保留 `detachTransport` 字段和 `extensionDir()` 中的 try/catch，CLI 依赖这两处。
5. **cli-ext（第二波）的扩展点**：
   - 新命令：在新模块中导出 `CommandSpec[]`，追加到 `commands/index.ts` 的 `COMMANDS`。位置参数用 `positionals` 声明，短参数用 `short`。
   - 新 MCP 工具：追加 `ToolSpec` 到 `mcp/tools.ts` 的 `TOOLS`。`project:'required'` 会自动做允许列表和信任检查；设备写工具设 `deviceWrite: true`，会自动受开关控制；工具结果放进对象，便于生成 `structuredContent`。
   - 共用操作放在 `operations.ts`。设备类调用用 `deviceCall` 的模式，Ctrl-C 时发送 device cancel。
   - `monitor --rtt` 可以复用 `MonitorSession`：它接收订阅期间的全部 `monitor.*` 事件。
6. **提交时**：`resources/cli/nodu` 需要以 100755 模式入库（磁盘上已是 755）。`.gitattributes` 中对 resources 的 `-text` 会保持 `nodu.cmd` 的 CRLF。
7. **docs**：记录用法与退出码，以及 `NODU_CLI_RUNTIME`、`NODU_EMBEDDED_BIN`、`NODU_STM32_TOOLKIT` 等环境变量的覆盖方式。

## 发现的范围外问题与评审提示
1. **其他 lane 正在修改 `resources/stm32`（firmware-kits 的 components/boards）**：共同服务会校验资源树摘要。服务启动后资源一变，新连接就会 `versionMismatch`。而 `NoduEmbeddedServer.call('openProject')` 对含“工具包”字样的错误会回落为冷态状态（`trusted:false`），表面上看像“未信任”。
   - CLI 的 `status` 会显示工具包不可用的原因。
   - MCP 已改为报告 `toolkit.code`，不误报为 untrusted。
   - 端到端测试改用冻结副本，以避开这个问题。开发期间界面也可能遇到同样的现象。
2. **`scripts/stm32-keil-shared.test.cjs`（HAL72）失败，报 `unsupportedRecipe`**：模板 `templates/common/cmake/nodu.cmake` 已被 core-build 改为新版本，当前 sha256 为 `ea595628…`，但还没有追加到 `embedded-core/profiles.json` 的 `hal72` 列表。基线中这条用例是通过的。按 assignments，这个摘要由 core-build 追加。
3. **给评审的提示**：
   - `NODU_CLI_RUNTIME` 允许用环境变量指定运行时，信任级别与 PATH 相同。
   - `nodu mcp` 未给 `--project` 时，会把当前目录所在的工程作为唯一允许的工程，与 CLI 的缺省行为一致。
   - 启动脚本把 `ELECTRON_RUN_AS_NODE=1` 传给子进程，与界面行为一致。
