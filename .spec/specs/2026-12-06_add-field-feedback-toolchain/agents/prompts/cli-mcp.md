# 你的 lane：cli-mcp

实现 contracts.md §4、§5 中基于“现有侧车能力”的部分：`status`、`doctor`、`version`、`trust`、`build`、`flash`、`run`、`probes`、`ports`、`identify`、`reset`、`monitor`，以及 `nodu mcp`。其余命令（`size/read/watch/write/mem/symbols/fb/test/fonts/upgrade/component`）由第二波的 cli-ext 在你的框架上补齐，所以命令注册、参数解析、JSON 输出、MCP 工具注册要做成容易扩展的表驱动结构。

## 背景（已核实）
- 后端门面是 `desktop/scope-extension/src/node/nodu-embedded-server.ts` 的 `NoduEmbeddedServer`：`call(method, args, signal)` 返回 `{ok, result} | {ok:false, error}`，`addClient({onEvent})` 接收事件，`onStop()` 收尾。`build` 经过它会自动走 Keil 兼容门禁（`nodu-keil-build.ts`），这正是 CLI 要与界面保持一致的原因。它通过 `resources/embedded-core/transport.cjs` 连接共同服务（`client.cjs` / `service.cjs`，跨进程设备互斥；数据目录由 `NODU_DACIR_HOME` 决定），共同服务再启动 Rust 侧车 `nodu-embedded`。
- 打包后的应用里没有 `scope-extension/lib`（后端被打进应用主包），只有 `node_modules/@scope/studio-extension/resources/`。所以 CLI 必须用 esbuild 打成单文件放到 `scope-extension/resources/cli/`，由启动脚本以 Electron 的 Node 模式运行：macOS 为 `ELECTRON_RUN_AS_NODE=1 "<Nodu.app>/Contents/MacOS/<可执行文件>" "<resources/cli/nodu-cli.cjs>" "$@"`，Windows 为 `nodu.cmd`。开发态直接 `node scope-extension/lib/node/cli/main.js`。esbuild 已是本仓库依赖（见 `desktop/esbuild.mjs`、`desktop/gen-esbuild.node.mjs`）。
- `NoduEmbeddedServer.extensionDir()` 用 `__dirname` 的若干候选定位 `resources/stm32` 与 `resources/bin`；单文件位于 `<扩展根>/resources/cli/` 时 `join(__dirname, '../..')` 就是扩展根。确认打包后与开发态都能解析；需要时对该文件做最小改动（这是你在该文件上唯一允许的改动类型）。
- 可参考的现有测试写法：`desktop/scope-extension/test/workbench-integration-*.cjs`、`desktop/scripts/shared-client-handshake.test.cjs`（如何用临时 `NODU_DACIR_HOME` 起共同服务与真实侧车）。
- 打包必需文件清单在 `desktop/scripts/package-electron.cjs`（约 142 行起）及其测试 `package-electron.test.cjs`。

## 要点
1. 输出契约严格按 contracts §4：`--json` 时标准输出只有 NDJSON，最后一行是 `{"result":...}` 或 `{"error":...}`；人读模式输出中文摘要（编译：错误与警告数、耗时、Flash/RAM 占用、诊断列表；烧写：识别结果、擦除范围、读回校验）。退出码 0/1/2/3。
2. `build` 支持 `--clean`、`--preset`（经 `setProjectOptions`）；Ctrl-C 时向后端发取消并等待收尾，不留下占用的锁。`monitor` 持续输出直到 Ctrl-C，标准输入逐行发送。
3. `flash`/`run`：沿用后端的兼容芯片确认、首次备份等行为；需要确认的地方在非交互模式下给出明确错误与对应参数，不默认替用户确认。
4. `doctor`：检查侧车、工具包完整性（`checkToolkit`）、共同服务可连通、PATH 中的 `nodu` 是否指向当前安装。
5. PATH 安装：在 `src/node/cli/install.ts` 导出 `cliShimStatus()` 与 `installCliShim()`。macOS/Linux 在 `~/.local/bin`（存在且在 PATH 中时）或 `/usr/local/bin` 建符号链接，不使用 sudo，目标已存在且不是本应用的链接时不覆盖并说明；Windows 把 `resources/cli` 目录加入用户级 PATH（通过 `setx` 或注册表的做法要处理长度与重复，拿不准就只返回需要用户手动添加的目录并说明）。界面入口由第三波接入。
6. MCP：contracts §5。不新增 npm 依赖，自己实现 stdio JSON-RPC。协议版本协商支持 `2025-06-18`、`2025-03-26`、`2024-11-05`。每个工具有 `inputSchema`。工程白名单与信任检查在工具调用入口统一做。`nodu_monitor_read` 返回最近一段有界输出。设备写工具默认不注册。
7. 测试：参数解析与输出契约用可注入的假后端；MCP 用子进程跑握手、`tools/list`（默认与 `--allow-device-write` 两种）、白名单拒绝、未信任拒绝；一条真实链路：临时 `NODU_DACIR_HOME`、真实侧车、工具包，`nodu build --json` 构建一个新建的 F103 工程并断言最后一行 `result.ok`（缺工具包时跳过）。注意另一个 lane 正在改侧车源码：真实链路测试默认使用已暂存的 `desktop/scope-extension/resources/bin/darwin-arm64/nodu-embedded`，可用 `NODU_EMBEDDED_BIN` 覆盖。
8. `desktop/package.json` 增加 `build:cli` 并接入 `build:electron` / `build:browser` 链；生成的单文件加入 `desktop/.gitignore`；`package-electron.cjs` 把 CLI 单文件与启动脚本列为必需文件，并更新其测试。
