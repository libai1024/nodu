# cli-ext lane 报告

## 结论
contracts §4、§5 的其余命令和 MCP 工具都已在 cli-mcp 的框架上补齐。lane 的 Verification 命令已真实运行并通过，69 项全部通过，没有跳过。其中包括真实链路用例：真实侧车、临时共同服务、开发工具包，再加 integration 的 OpenOCD 替身，覆盖了 read、watch、write、mem、fb、monitor --rtt、MCP 显存图像、size、upgrade 和 test。

单文件产物已重新打包，`nodu --help` 列出全部新命令。全程没有访问下载器或实板，也没有执行 git 写操作。

## 做了什么

### 命令
命令定义在 `commands/observe.ts`、`commands/project-tools.ts`，并追加到 `COMMANDS`。

**不停机观测**
- `read <表达式...> [--probe] [--no-verify]`
  - 结构体按字段缩进列出，嵌套结构再缩进一层。
  - 枚举显示为 `NAME (值)`，`char[]` 显示文本，长数组每行 8 个元素并带下标。
  - 不给表达式时读取 `debug.watch`。
  - 任一表达式失败时退出码为 1。
- `watch <表达式...> [--interval] [--count] [--duration]`
  - 终端里原地刷新整块输出；非终端时每次采样一行。
  - `--json` 时每次采样输出一行 `observe.data`，状态变化输出 `observe.state`。
  - 暂停和恢复会提示；会话被关闭时退出码为 1。
  - 只处理本会话的事件；`observeOpen` 返回之前到达的事件会暂存。
  - 另一窗口已在观测时（`observeBusy`），改为按间隔轮询 `readSymbols`，不改动那边的观测表（对应 integration 集成请求 5）。遇到 deviceBusy 这类短暂错误时显示暂停并继续轮询。
- `write <表达式> <值>`
  - 值按原文交给侧车，所以 `0x1F`、枚举名、`2.5` 都可以直接写。
  - 解析器把 `-12` 这类负数当作值，不当作短参数。
  - 结果显示“旧值 → 读回值”。
- `mem <地址> <长度>`
  - 先校验参数，非法时不启动后台，退出码为 2。
  - 输出十六进制转储，每行 16 字节，带 ASCII 列。
- `symbols [查询] [--limit]`：表格列出，其中“表达式”一列可直接用于 read、watch、write。
- `fb [名称] [-o 文件.png] [--scale] [--style braille|blocks|color] [--symbol --width --height --format]`
  - 不给 `-o` 时在终端预览：单色屏用盲文点阵字符画，彩色屏在终端用 24 位色半块；`NO_COLOR` 时退回盲文。
  - `--json` 结果里带 base64 PNG。
  - `-o` 会自动建立缺少的目录；图片存进工程的输入目录时给出提示，见“范围外问题”1。
  - 五种显存格式都可以选；只配置了一块显存时可以省略名称。
- `monitor --rtt [--channel] [--probe]`
  - `MonitorSession` 扩展为可接 RTT，经 `rttOpen`、`rttWrite`、`rttClose` 收发，事件按 `port` 和 `session` 过滤。
  - 串口会话不再接收 `rtt:` 事件，因此串口和 RTT 可以同时打开。

**工程工具**
- `size [--top] [--bundle]`：列出 Flash/RAM 占用（含末尾保留区）、各段、最大符号、文件与按库汇总；Flash ≥ 80% 或产物过期时醒目提示。
- `build --size`：输出最大符号和最大文件；另外显示钩子、字模、`sizeError` 和钩子失败的 `code`。
- `test [--filter] [--timeout]`
  - 每个用例一行，用 ✓/✗ 标记；失败的用例给出 `文件:行` 和输出末尾；汇总行写明启用的检查器。
  - 退出码：全部通过为 0；有失败、无用例或配置失败为 1；`noHostCompiler` 为 3。
  - Ctrl-C 只发一次 `cancel{queue:'build', path}`。
- `fonts`：列出字形数、字节数和输出文件，逐条列出警告；有警告时不失败。
- `upgrade [--apply]`
  - 预览按“将替换 / 将新建 / 保留（已修改）/ 已是最新”分组列出，并给出 proposal 路径和 `notes`。
  - 应用后显示相同的分组和说明。
- `component list | add <id> [--set 选项=值...] [--apply]`
  - `--set` 按组件声明的选项类型转换值（整数、布尔、枚举）；未知选项、越界和取值错误都在本地拦截，退出码为 2。
  - 预览之后给出可直接复制的 `--apply` 命令。
- `status`：增加保留区、构建文件版本与可升级状态、清单问题三项。

### MCP 工具（`mcp/tools.ts`）
- **默认可用**：`nodu_size`、`nodu_list_symbols`、`nodu_read_symbols`、`nodu_read_memory`、`nodu_framebuffer`、`nodu_test`。
- **需要 `--allow-device-write`**：`nodu_write_symbol`。
- **扩展**：`nodu_monitor_read` 和 `nodu_monitor_write` 增加 `source: serial|rtt`、`channel`、`probe`。服务端分别保持一个串口订阅和一个 RTT 订阅，可以同时存在。
- **description**：每个工具都写明何时使用、是否停核（写明“CPU 不暂停”、忙碌时返回的错误码）和返回形态。
- **untrusted 标注**：设备内存、显示画面和串口内容都标 `untrusted: true`。
- **`nodu_framebuffer`**
  - 返回文本 JSON 元数据和一个 `image/png` 内容块。小屏会自动放大到约 512 像素宽，单色屏另附字符画 `preview`。
  - 文本块里不重复放 PNG。
  - `server.ts` 新增 `ToolOutput`，用来携带额外的内容块。
- **`nodu_read_memory`**：`address` 可以是整数，也可以是 `"0x…"` 字符串。为此 `schema.ts` 支持多类型的 `type: [...]`。
- **`nodu_test`**：输出有上限（每个用例 4000 字符、总输出 16000 字符），支持 `timeoutSec`；进度通知只报告每个用例的通过或失败。
- **INSTRUCTIONS**：补充了观测相关的说明。

### 退出码与提示
- `badExpression`、`badValue`、`noSymbol` 计为用法错误，退出码 2。
- `toolStart`、`noHostCompiler` 计为环境问题，退出码 3。
- `debugBusy`、`deviceBusy`、`rttNotFound`、`elfMismatch` 附带操作提示，其中 `rttNotFound` 提示添加 rtt 组件。

## 新增与修改的文件
均在 `desktop/scope-extension/` 下。

新增：
- `src/node/cli/png.ts`：PNG 解码（各种行过滤、1–8 位深度、调色板），以及编码、最近邻放大、盲文/半块/彩色预览。
- `src/node/cli/observe.ts`：`ObserveWatch`，负责会话订阅、暂存早到事件和轮询回退。
- `src/node/cli/render.ts`：值、转储、符号表、体积、升级、组件、字模和测试的人读渲染。
- `src/node/cli/commands/observe.ts`
- `src/node/cli/commands/project-tools.ts`
- 测试：
  - `test/cli-observe.cjs`（13 项）
  - `test/cli-project-tools.cjs`（10 项）
  - `test/cli-mcp-observe.cjs`（7 项）
  - `test/cli-ext-e2e.cjs`（4 项，真实链路）

修改：
- `src/node/cli/`：
  - `args.ts`：负数作为位置参数。
  - `errors.ts`
  - `command.ts`：`columns` 和 `color`。
  - `main.ts`
  - `operations.ts`：新增各项操作；`MonitorSession` 支持 RTT；导出 `deviceCall` 和 `parseUnsigned`。
  - `human.ts`
  - `commands/index.ts`
  - `commands/monitor.ts`
  - `mcp/tools.ts`、`mcp/server.ts`、`mcp/schema.ts`
- 测试：
  - `test/cli-harness.cjs`：新增 `monoPng`、`sidecarBinary`、`frozenBinary`。
  - `test/cli-e2e.cjs`：改用较新的侧车，并使用侧车副本。
  - `test/cli-mcp.cjs`、`test/cli-mcp-tools.cjs`、`test/cli-contract.cjs`：同步工具与命令清单。
- `resources/cli/nodu-cli.cjs`：已重新生成（2.6 MiB，已在 gitignore 中）。

## 运行过的验证
全部使用临时的 `NODU_DACIR_HOME` 和 `NODU_EMBEDDED_HOME`。

- **lane Verification**：
  ```
  cd desktop && npm run compile --workspace @scope/studio-extension && node scripts/build-cli.cjs && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scope-extension/test/cli-*.cjs
  ```
  - 结果：tsc 通过，打包通过，**69/69 通过，0 跳过**，约 45 s。
  - 最后一次运行在 integration 结束（01:08）之后。
- **真实链路**（`cli-ext-e2e.cjs`）：打包后的 CLI 从冻结的扩展根副本运行，侧车使用副本。
  - **体积**：新建 F103 工程，`build --size` → `size` 的 Flash 用量与构建容量一致，产物编号一致；`symbols uwTick` 找到位于 RAM 的变量。
  - **升级**：把 `cmake/nodu.cmake` 换成 v1 夹具，并改动 `CMakePresets.json`。
    - `status` 显示版本 1、可以升级。
    - `upgrade` 预览不写文件，结果为 replace、keepModified，并给出 notes。
    - `--apply` 之后，被改动的文件保留，提案文件存在，notes 与预览一致。
  - **主机测试**：`component add host-test` 预览不写文件；`--apply` 之后运行 `test`，全部通过，有 `test.output` 事件；过滤后为 0 个用例。用的是本机 Apple clang。
  - **观测**：OpenOCD 替身，使用 integration 的做法：`target/test-doubles` 下带 `test-doubles` 特性构建的侧车、链接到真实工具包的临时工具包树（`openocd` 换成替身并改写摘要）、`NODU_TEST_PROBES`。依次运行：
    - `component add rtt` 后构建；`read` 结构体（verified=true，嵌套字段的人读格式正确）；
    - `mem` 读回初值 07；`write` 得到 7 → 42，枚举写入；
    - `watch` 中 `uwTick` 递增；`fb -o build/frame.png --scale 2` 像素正确，盲文预览 16 行；
    - `monitor --rtt` 发送中文后收到 `echo:设定 1`；
    - `nodu mcp` 子进程：`nodu_framebuffer` 返回 512 像素宽的图像块，`nodu_read_symbols` 标注 untrusted；
    - 第二个后端客户端持有观测会话时，`watch` 改为轮询，取到 2 次采样，没有关闭对方的会话。
    - 断言：替身日志中的全部 Tcl 命令只有不停机的 `read_memory` / `write_memory` / `rtt *` / `shutdown`。
- **相邻测试**：
  - `embedded-server-lifecycle`、`workbench-integration-*`、`workbench-debug-shared`、`keil-build`、`system-diagnostics`、`scripts/{package-electron,shared-client-handshake,desktop-lifecycle,monitor-send}.test.cjs`：**85/85 通过**。
  - `npm run check:brand`、`npm run check:licenses`：均通过。
- **打包产物检查**：`node resources/cli/nodu-cli.cjs --help` 列出全部 24 个命令。

## 未完成或未验证
- **实板**：所有设备相关逻辑只用假后端和 OpenOCD 替身测过。替身的 RAM 每个 OpenOCD 进程都从 ELF 映像重新开始，所以“写入后在另一次调用中读回”没有在实板上验证（同一会话内的读回已验证）。
- **Windows**：没有实机验证。
  - 终端字符画在旧版 conhost 里可能缺少盲文字形，可用 `--style blocks`。
  - 替身用例使用 POSIX 符号链接，在 Windows 上会跳过。
- **`watch` 在真实终端中的原地刷新**：只用模拟的 TTY 测了 ANSI 序列。换行很长的值在窄终端里可能刷新错位，属于显示问题，不影响 JSON 输出。

## 给主会话的集成请求
1. **contracts.md 登记 CLI/MCP 新增的形态**（docs 同步）：
   - 命令参数：
     - `watch --count/--duration`
     - `fb --scale/--style/--symbol/--width/--height/--format`，结果多出 `file`、`scale`
     - `size --bundle`、`test --timeout`
     - `component add --set 选项=值`
     - `monitor --channel/--probe`
   - `watch` 的轮询回退：结果带 `polling: true`，事件中 `session` 为 `"poll"`。
   - MCP：
     - `nodu_monitor_read/write` 的 `source`、`channel`、`probe`；
     - `nodu_test.timeoutSec`；
     - `nodu_framebuffer` 的 `scale`，返回“文本 + image”两个内容块，元数据里没有 `png`；
     - `nodu_read_memory` 的 `address` 可以是字符串或整数。
   - 退出码映射：`badExpression`、`badValue`、`noSymbol` 为 2；`toolStart`、`noHostCompiler` 为 3；`nodu test` 的 `unavailable.noHostCompiler` 为 3，其余无法运行的情况为 1。
2. **打包前**运行 `node scripts/build-native.cjs`，与 integration 的请求 1 相同。
   - 现在暂存的 `resources/bin/darwin-arm64/nodu-embedded` 是 11 月 5 日的版本。在当前资源下，cli-e2e 用它新建工程时失败：“原生服务退出”。
   - 我已让 cli-*.cjs 优先使用 `native/target/debug` 中较新的侧车，并复制一份使用，所以 Verification 不受影响。但发行包里的 CLI 新命令要等重新暂存侧车后才能使用。
3. **gui（可选）**：`watch` 在界面正在观测时轮询 `readSymbols`，频率由 `--interval` 决定（≥100 ms），会和界面一起占用设备队列。如果界面希望限制外部读取频率，需要在服务层加节流。

## 发现的范围外问题
1. **把文件存进工程目录会让产物“过期”**（core-build / integration）：输入摘要覆盖工程内除 `build/`、`.nodu/` 等目录以外的全部文件。用户在工程根目录执行 `nodu fb -o oled.png` 之后，后续的观测会以“编译之后源码有修改”被拒绝，`flash --no-build` 也会拒绝。真实链路测试实际碰到了这个情况。
   - CLI 已做的缓解：保存到这类位置时给出提示，并建议存到 `build/` 下。
   - 建议：输入摘要只统计源码类文件，或在 `.nodu/` 外另设截图目录。
2. **被链接器丢弃的变量**（probe / integration）：没有被引用的全局变量会被 `--gc-sections` 去掉，但 DWARF 里仍有它的记录，地址为 0。`readSymbols` 对它报 `notInRam`（“0x00000000..0x00000018 不在可读取范围”），用户不容易看懂。建议识别地址 0 且不在任何段内的情况，并提示“该变量未被程序使用，已被链接器移除”。
3. **共同服务的扩展根识别**依赖 `resources/bin` 目录存在，见 `NoduEmbeddedServer.extensionDir()`。冻结副本中缺少它时，CLI 会把根目录错判为上一层，报告的是“STM32 服务已退出（1）”，不直接指出原因。发行包总有这个目录，不受影响；排查时容易误判。


## 续作（cli-ext-followup）

### 结论
按第一波独立评审（`review-wave1.md`）与 `contracts.md` §4、§5 完成了 CLI / MCP 的全部 7 项改进及 PATH 状态说明补充，严格限定在 `src/node/cli/**`、`test/cli-*.cjs`、`resources/cli/**` 范围内（未修改 `nodu-embedded-server.ts` 及任何范围外文件）。已重新生成单文件产物 `resources/cli/nodu-cli.cjs`，lane Verification 全量 **75/75 通过（0 跳过）**，相邻回归 **79/79 通过**，品牌与许可证检查通过。全程使用临时 `NODU_DACIR_HOME` / `NODU_EMBEDDED_HOME`，未执行任何 git 写操作，未访问下载器或实板。

### 做了什么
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

### 新增与修改的文件清单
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

### 运行过的验证命令与结果摘要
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

### 未完成或未验证的部分及原因
- **实板与真实串口**：按规则未连接 ST-LINK 或真实串口设备；兼容芯片门禁、串口约束、TTY 控制字符过滤均通过子进程假侧车、注入后端与 OpenOCD 替身验证。
- **macOS 真实 Gatekeeper App Translocation 挂载点与 Windows 实机**：App Translocation 通过模拟 `/private/var/folders/.../AppTranslocation/...` 路径及符号链接解析覆盖单测，未触发系统隔离属性挂载实测；Windows 未实机运行。

### 给主会话的集成请求
1. **`contracts.md` / `docs` 同步**：
   - `nodu mcp` 启动参数补充 `[--port <串口>...]`（用于在工程未配置串口或无工程存在多个串口时显式授权串口）。
   - MCP `untrusted` 形态说明补充：`nodu_identify.probe`、`nodu_flash.flash.identity.probe`、`nodu_build.output`、钩子诊断 `output`、`nodu_read_symbols` 的 `values[].text` 及错误 `detail.output` 均为 `{untrusted: true, text}`。
2. **打包前重新暂存原生侧车**：维持 `cli-ext` 请求，发行打包前执行 `npm run build:native` 更新 `resources/bin` 下的侧车二进制。

### 发现的范围外问题
- 初次运行全量测试时，`core-build-followup2` 正在修改 `crates/nodu-embedded/src/{build.rs,service.rs}`（`host_path` 字段），导致 `cli-ext-e2e.cjs` 编译 `test-doubles` 侧车瞬时报错跳过；几秒后待其落盘重跑，75 项测试全部一次通过，未遗留阻塞。
