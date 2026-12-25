# `nodu` 命令行与 MCP 服务

`nodu` 是 Nodu 随安装包提供的命令行工具与内置 MCP Server。它与桌面界面共用同一条后端、共同服务和 STM32 工具包链路：无论你在界面点击“编译 / 下载”，在终端执行 `nodu build`，还是让 AI Agent 调用 `nodu_build`，得到的编译产物、Keil 门禁检查与设备锁行为完全一致。

相关文档：[工程配置 `nodu.json`](nodu-json.md) · [嵌入式开发工作台](embedded-workbench.md) · [STM32 固件组件](stm32-components.md) · [F103 实战联调指南](guides/f103-field-workflow.md)

---

## 1. 安装到 PATH

### 在桌面界面中安装

打开 Nodu，在顶部菜单选择 **工具 → 安装 nodu 命令到 PATH…**，对话框会显示当前检测状态并提供安装或手动配置步骤：

- **macOS / Linux**：优先在 `~/.local/bin/nodu`（当 `~/.local/bin` 已存在且位于登录 shell 的 `PATH` 中时）创建符号链接；否则尝试创建 `/usr/local/bin/nodu`。Nodu 不会请求 `sudo` 管理员权限，也绝不覆盖已有的普通文件或指向其他工具的同名链接（指向旧版 Nodu 的符号链接会自动更新为当前安装）。若应用正从 macOS 临时安全路径（App Translocation）运行，需先将 `Nodu.app` 移至 `/Applications`（“应用程序”文件夹）重新打开后再安装。
- **Windows**：为避免截断长 `Path` 或改变注册表展开变量类型，Nodu 只读检查用户 `Path`，不自动改写注册表；对话框会给出启动脚本所在目录，供手动加入用户环境变量 `Path`。

### 手动创建符号链接（macOS）

若希望无需管理员权限直接配置到用户目录，可在终端执行：

```sh
mkdir -p ~/.local/bin
ln -sf "/Applications/Nodu.app/Contents/Resources/app/node_modules/@scope/studio-extension/resources/cli/nodu" ~/.local/bin/nodu
```

若 `~/.local/bin` 尚未在 `PATH` 中，在 `~/.zprofile` 中追加一行并重开终端：

```sh
export PATH="$HOME/.local/bin:$PATH"
```

验证安装：

```sh
nodu version
nodu doctor
```

> 验证范围说明：Windows 下的 `nodu.cmd` 启动脚本与用户 `Path` 检查逻辑已完成代码校验与跨平台单测，尚待在 Windows 实机安装包上验证。

---

## 2. 与桌面界面共用一条链路意味着什么

`nodu` 不是绕过 IDE 的独立脚本，而是直接复用桌面后端与跨进程共同服务：

1. **工程信任门禁一致**：首次编译外部拷入的工程时，因为编译会执行工程内的 CMake 脚本与 `preBuild` 构建钩子，未信任工程会以退出码 `3`（`untrusted`）拒绝。可在交互终端运行 `nodu trust` 并输入 `yes` 信任，或在桌面界面确认信任。非交互脚本与 MCP 不能自动授予信任。
2. **Keil 兼容门禁一致**：受支持的原生 STM32F103C8T6 / STM32F407ZGT6（含 72 MHz 联动）工程在运行 `nodu build` 时，同样按“执行构建前钩子与字模生成 → 生成并校验 `MDK-ARM/Nodu.uvprojx`（Windows 已安装 Keil 时含 AC5/AC6 实编）→ GCC 编译”的顺序执行，避免命令行编过而 Keil 工程失步。
3. **设备队列与会话跨进程互斥**：
   - **烧写与不停机观测自动礼让**：桌面界面或另一终端正在进行 SWD 实时观测或打开 RTT 时，执行 `nodu flash`、`nodu run`、`nodu identify` 或 `nodu reset`，后台会自动挂起观测与 RTT 连接、释放 ST-LINK 完成操作，结束后换用最新 ELF 重新核对固件并恢复观测。
   - **与停核在线调试互斥**：当工作台“在线调试”（GDB 停核调试）正在占用 ST-LINK 时，运行态观测与 RTT 命令返回 `debugBusy`；反之观测或 RTT 会话打开时，启动停核调试需先关闭观测与 RTT。
   - **串口共享接收与发送控制权**：`nodu monitor` 与桌面界面同时打开同一串口时共享接收数据；发送权默认归先打开的一方，命令行需要发送时可加 `--take-control` 接管。
   - **多端同时观测**：桌面界面已在观测某块开发板时，终端运行 `nodu watch` 会自动改为按间隔轮询读取你指定的表达式（结果含 `polling: true`），不会覆盖界面的观测列表。

---

## 3. 命令总览与用法

基本格式：

```sh
nodu <命令> [参数] [--project <目录>] [--json] [--verbose]
```

**通用参数**（放在子命令前后均可）：

| 参数 | 说明 |
| --- | --- |
| `--project <目录>` | 指定工程目录；省略时从当前工作目录向上查找最近的 `nodu.json`（`mcp` 下可重复指定多个） |
| `--json` | 标准输出只写换行分隔 JSON（NDJSON），人读提示改写到标准错误 |
| `--verbose` | 在标准错误输出编译器与下载工具的原始日志 |
| `-h`, `--help` | 查看总帮助或 `nodu <命令> --help` 子命令参数说明 |

### 3.1 环境、状态与工程信任

```sh
nodu version                  # 查看 CLI / 应用版本与运行时（不启动后台服务）
nodu status                   # 查看当前工程状态、构建档位、保留区、构建文件版本与容量
nodu doctor                   # 自检侧车、共同服务、工具包完整性、PATH 链接与当前工程
nodu doctor --full            # 逐个文件校验 STM32 工具包 SHA-256
nodu trust                    # 在交互终端输入 yes 信任当前工程
```

### 3.2 编译、体积、烧写与设备

```sh
# 编译当前工程
nodu build
nodu build --clean                    # 清理当前档位构建目录后完整重编
nodu build --preset size-debug        # 切换并保存构建档位（debug | size-debug | release）后编译
nodu build --size                     # 编译结果附带前 5 大符号与文件的体积明细

# 离线查看最近一次成功构建的体积报告（不重编、不连设备）
nodu size                             # 列出各段、前 20 大符号、文件及各库 Flash/RAM 占用
nodu size --top 50                    # 列出前 50 项
nodu size --bundle <64位SHA256>       # 查看指定历史构建产物的体积报告

# 烧写与一键运行
nodu flash                            # 产物缺失或源码已改过时先自动编译，再烧写
nodu flash --no-build                 # 只烧写现有最新产物；缺失或已过期时直接报错
nodu flash --method uart --port /dev/cu.usbserial-1410
nodu flash --probe 066FFF555056 --confirm-compatible
nodu run                              # 总是先编译再烧写（等同界面“运行”）

# 设备枚举、芯片识别与复位
nodu probes                           # 只读枚举 USB 上的 ST-LINK 下载器
nodu ports                            # 列出本机串口（标出 ST-LINK 虚拟串口）
nodu identify [--probe <序列号>]      # 经 ST-LINK 读取芯片 ID、Flash 容量、UID 并与工程核对
nodu reset [--probe <序列号>]         # 经 ST-LINK 复位目标芯片
```

- 首次烧写某块芯片（按芯片 UID 识别）前，Nodu 会自动读回备份整片 Flash。
- 当工程 `target.vendor` 设为 `"compatible"`（兼容芯片）时，交互终端会提示确认，非交互脚本须显式传入 `--confirm-compatible`（否则返回退出码 `2`）。

### 3.3 串口与 RTT 监视器

```sh
# 串口监视（Ctrl-C 结束；终端输入一行回车即可发送）
nodu monitor
nodu monitor --port /dev/cu.usbserial-1410 --baud 115200 --encoding utf-8 --eol crlf
nodu monitor --take-control           # 从桌面界面或其他客户端接管串口发送权
nodu monitor --duration 5000          # 采集 5 秒后自动退出（适合脚本）

# 经 ST-LINK 的 SEGGER 兼容 RTT 双向通道（不停核、不占串口线）
nodu monitor --rtt
nodu monitor --rtt --channel 0 --encoding utf-8 --probe 066FFF555056
```

- **控制字符过滤与 `--raw`**：在交互终端的人读模式下，`nodu monitor`（含 `--rtt`）默认过滤 C0/C1 终端控制字符（保留 `\n`、`\r`、`\t`），防止异常二进制字节打乱终端；若固件输出 ANSI 颜色序列需原样显示，加上 `--raw`。重定向到文件或使用 `--json` 时不受过滤影响。
- 使用 `--rtt` 前，固件需包含 RTT 控制块（可通过 `nodu component add rtt --apply` 加入）。

### 3.4 不停机 SWD 观测与显存镜像

所有观测命令通过 OpenOCD 读写内存，**全程不暂停 CPU**，不影响 PWM、通信定时与看门狗：

```sh
# 离线搜索当前构建 ELF 中的全局与静态变量（不连板，给出无歧义表达式）
nodu symbols
nodu symbols scale --limit 20

# 单次不停机读取变量（省略表达式时读取 nodu.json 的 debug.watch）
nodu read g_scale g_cs.state "main.c::s_mode" "loop::s_ticks"
nodu read --no-verify                 # 跳过首次 Flash 固件一致性核对

# 持续不停机采样观测（默认每 500 ms 刷新，最小 100 ms）
nodu watch g_scale.raw g_scale.weight --interval 200
nodu watch g_scale.raw --interval 100 --count 10       # 采样 10 次后退出
nodu watch g_scale.raw --duration 3000                 # 持续 3 秒后退出

# 不停机修改 RAM 中的标量、枚举或位域变量（自动读回核对，工程须已信任）
nodu write g_scale.offset -12
nodu write g_ctrl.mode MODE_CALIB
nodu write g_pwm.duty 0x1F

# 不停机读取一段原始内存（1–4096 字节，只允许芯片 RAM 与 Flash，不读外设寄存器）
nodu mem 0x20000000 64

# 不停机读取显示屏显存缓冲（不给 -o 时直接在终端用盲文点阵或彩色半块预览）
nodu fb                               # 只配置了一块 debug.framebuffers 时可省略名称
nodu fb oled --style braille          # 终端预览方式：braille | blocks | color
nodu fb oled -o build/oled.png --scale 4
nodu fb --symbol g_fb --width 128 --height 64 --format ssd1306 -o build/oled.png
```

**观测表达式语法**：
- 全局变量：`g_count`
- 文件内 `static` 变量：`main.c::s_state`
- 函数内 `static` 变量：`loop::s_ticks` 或 `App/sensor.c::read_adc::s_filter`
- 结构体/联合体成员、数组下标与单层指针解引用：`g_scale.raw`、`g_buf[3]`、`g_ptr->value`（指针解引用最多一层，`p[i]` 计一层，目标地址须落在芯片 RAM 内；单个表达式最多读取 4096 字节；不支持算术运算与函数调用）。

**注意事项**：
- 会话首次读取设备时会不停机读回 Flash 与当前构建比对。若板内固件与当前构建不一致，`read` / `watch` 会在 `verified: false` 下给出警告，`write` 则以 `elfMismatch` 拒绝写入，防止按错位的符号地址改坏内存。
- 使用 `nodu fb -o` 保存截图时，建议输出到 `build/` 目录或工程目录之外；若直接存进工程源码目录，会被计入工程输入文件变更，使当前构建标记为过期。
- 支持的 5 种显存格式：`ssd1306`（页优先）、`ssd1306-col`（列优先 `GRAM[x][page]`）、`mono-hmsb`（行优先 MSB 在左）、`rgb565`、`rgb565-be`。

> 验证范围说明：烧写、识别、复位、不停机变量读写、RTT 收发与显存读取已在真实 GCC 产物和 OpenOCD 模拟替身链路上通过验证；连接真实 ST-LINK 与目标板的实板核对待授权执行。

### 3.5 工程升级、字模、固件组件与主机单测

```sh
# 升级老工程构建文件到版本 2（要求工程已信任；不带 --apply 只预览不写盘）
nodu upgrade
nodu upgrade --apply

# 按 nodu.json 的 fonts 扫描源码用字并生成 C 字模表（构建时也会自动执行）
nodu fonts

# 查看与添加内置固件组件（rtt | printf-lite | host-test | clock-hse72）
nodu component list
nodu component add rtt --set upSize=1024 --set stdout=rtt          # 预览变更（无需信任）
nodu component add rtt --set upSize=1024 --set stdout=rtt --apply  # 写入工程（要求工程已信任）

# 在电脑上编译并运行 tests/ 主机单元测试（需先添加 host-test 组件，启用 ASan/UBSan）
nodu test
nodu test --filter kalman --timeout 60
```

---

## 4. `--json` 输出契约与退出码

传入 `--json` 后，标准输出严格输出 **NDJSON**（每行一个 JSON 对象），日志和人读提示全部输出到标准错误：

- 执行过程中的流式事件：`{"event": "<事件名>", "data": {...}}`（例如 `build.started`、`build.hook`、`keil.validation`、`observe.data`、`monitor.data`、`test.output`）。
- 最后一行固定为成功结果 `{"result": {...}}`，或失败错误 `{"error": {"code": "<稳定错误码>", "message": "<中文说明>", "detail": ...}}`。

示例：

```sh
nodu build --size --json | tail -n 1
```

**退出码定义**：

| 退出码 | 含义 | 典型触发场景 / 错误码 |
| --- | --- | --- |
| `0` | 成功 | 命令正常完成、单测全部通过 |
| `1` | 操作失败 | 编译报错、单测存在失败用例或无用例、烧写/设备通信失败、`flashReserved`、`buildFilesOutdated` |
| `2` | 用法错误 | 未知命令或参数、找不到 `nodu.json`、串口不明确、非交互终端缺少 `--confirm-compatible`、无效表达式或符号（`badExpression`、`badValue`、`noSymbol`） |
| `3` | 环境或门禁问题 | 工程未信任（`untrusted`）、工具包缺失或损坏（`toolkit*`）、找不到外部程序（`toolStart`）、缺少主机编译器（`noHostCompiler`）、共同服务不可用或版本冲突（`versionMismatch`）、工程不在允许列表 |
| `130` | 强制中断 | 连续两次按下 `Ctrl-C`（第一次 `Ctrl-C` 会向后台发送取消请求并等待安全收尾） |

---

## 5. `nodu mcp`：接入 AI Agent

`nodu mcp` 通过标准输入输出（stdio，JSON-RPC 2.0）提供原生 MCP Server，供 Claude Code、Cursor、Windsurf、Cline 等客户端调用。

### 5.1 启动参数

```sh
nodu mcp [--project <目录>...] [--port <串口>...] [--allow-device-write] [--confirm-compatible]
```

| 参数 | 说明 |
| --- | --- |
| `--project <目录>` | 允许操作的工程根目录（可重复传入多个）。省略时缺省为启动 `nodu mcp` 时当前工作目录所在的工程；若当前目录不在任何工程内，则不允许操作任何工程 |
| `--port <串口>` | 显式授权串口监视工具可访问的串口路径（可重复传入多个） |
| `--allow-device-write` | 开启烧写、复位、修改运行中变量、串口/RTT 发送 4 个设备写工具 |
| `--confirm-compatible` | 确认兼容芯片型号，允许 `nodu_flash` 烧写 `target.vendor: "compatible"` 的工程（仅在与 `--allow-device-write` 同时传入时生效；模型无法通过工具参数自行确认） |

### 5.2 安全边界：默认只读加编译、工程白名单与串口范围

1. **默认只读加编译**：不传 `--allow-device-write` 时，只注册 12 个读取、分析与本地构建/单测工具，AI Agent 无法烧写 Flash、复位板卡、改写 RAM 变量或向串口发送指令。注意：**调用 `nodu_build` 编译工程时会执行该工程中的 CMake 脚本与 `preBuild` 构建钩子**，因此只应对来源可靠的工程启用。
2. **工程白名单与信任检查**：每次工具调用都会校验目标真实路径位于 `--project` 白名单内，且工程已经过用户信任（MCP 不提供 `trust` 工具；新拉取的外部工程请先由用户在终端执行 `nodu trust` 或在界面确认信任）。
3. **串口访问约束**：
   - 有工程时，`nodu_monitor_read` / `nodu_monitor_write` 仅允许访问工程 `nodu.json` 中配置的 `flash.port`、启动参数 `--port` 列出的串口，或经 ST-LINK 的 RTT（`source: "rtt"`）。
   - 无工程时，未传 `--port` 仅在本机只检测到唯一一个串口时才允许访问；检测到 0 个或多个串口时必须通过启动参数 `--port` 显式授权。
4. **外部数据标注 `untrusted`**：来自设备识别字符串、内存、变量 `char[]` 文本、显存图像、串口/RTT 输出以及编译器/钩子原始输出的文本，返回结构中均统一带有 `untrusted: true` 标记，提醒客户端将其视作观测数据而非指令。

### 5.3 MCP 工具列表

**默认可用工具（12 个）**：

| 工具名 | 用途 |
| --- | --- |
| `nodu_status` | 读取工程芯片、板卡、档位、保留区、构建文件版本、产物状态与容量 |
| `nodu_build` | 编译工程（支持 `clean`、`preset`、`size`；会运行 CMake 与构建钩子） |
| `nodu_size` | 离线读取最近一次成功构建的各段、最大符号、文件与库体积汇总 |
| `nodu_probes` | 只读枚举已连接的 ST-LINK 下载器 |
| `nodu_ports` | 列出本机串口设备 |
| `nodu_identify` | 经 ST-LINK 读取芯片 ID、Flash 容量、UID 并与工程比对 |
| `nodu_list_symbols` | 离线搜索 ELF 中的全局与静态变量，给出可直接用于读写的 `expression` |
| `nodu_read_symbols` | 不停机按符号表达式读取变量值（结构体展开为 JSON 对象，含 `verified` 一致性状态） |
| `nodu_read_memory` | 不停机读取芯片 RAM 或 Flash 原始字节（`address` 支持整数或 `"0x..."` 字符串，最多 4096 字节） |
| `nodu_framebuffer` | 不停机读取显示屏显存，同时返回 JSON 元数据（单色小屏附盲文字符画 `preview`）与自动放大后的 `image/png` 图像块 |
| `nodu_monitor_read` | 有界读取串口或 RTT（`source: "serial" \| "rtt"`，`channel`、`probe`）输出，支持 `cursor` 增量拉取 |
| `nodu_test` | 在电脑上编译并运行 `tests/` 主机单元测试（支持 `filter`、`timeoutSec`） |

**仅在传入 `--allow-device-write` 时注册的工具（4 个）**：

| 工具名 | 用途 |
| --- | --- |
| `nodu_flash` | 烧写固件（`build: "auto" \| "always" \| "never"`；兼容芯片须启动时带 `--confirm-compatible`） |
| `nodu_reset` | 经 ST-LINK 复位目标芯片 |
| `nodu_write_symbol` | 不停机修改芯片 RAM 中的标量、枚举或位域变量并读回核对 |
| `nodu_monitor_write` | 向授权串口或 RTT 下行通道发送文本 |

### 5.4 客户端配置示例

#### macOS（使用已安装到 PATH 的符号链接）

先按第 1 节将 `nodu` 链接到 `~/.local/bin/nodu`（或 `/usr/local/bin/nodu`），在客户端的 MCP 配置文件（如 `.mcp.json` 或 `claude_desktop_config.json`）中写入：

```json
{
  "mcpServers": {
    "nodu": {
      "command": "/Users/你的用户名/.local/bin/nodu",
      "args": [
        "mcp",
        "--project",
        "/Users/你的用户名/Projects/oled-scale"
      ]
    }
  }
}
```

若需要授权 AI 自动烧写、复位或在线修改 RAM 变量，在 `args` 末尾追加 `"--allow-device-write"`（使用兼容芯片时再追加 `"--confirm-compatible"`）。

#### Windows（直接以 Electron Node 模式启动）

Windows 下的 MCP 客户端通常直接创建进程而不经过 `cmd.exe`，不能把批处理文件 `nodu.cmd` 直接填为 `command`。请按安装包解压目录配置 `Nodu.exe` 与 `nodu-cli.cjs`，并设置环境变量 `"ELECTRON_RUN_AS_NODE": "1"`：

```json
{
  "mcpServers": {
    "nodu": {
      "command": "C:\\Nodu\\Nodu.exe",
      "args": [
        "C:\\Nodu\\resources\\app\\node_modules\\@scope\\studio-extension\\resources\\cli\\nodu-cli.cjs",
        "mcp",
        "--project",
        "D:\\Projects\\oled-scale"
      ],
      "env": {
        "ELECTRON_RUN_AS_NODE": "1"
      }
    }
  }
}
```

（将 `C:\\Nodu` 替换为实际的 Nodu 安装/解压目录。）

---

## 6. 环境变量

以下环境变量用于指定工具包或开发调试覆盖（日常使用安装包时无需设置）：

| 环境变量 | 作用 |
| --- | --- |
| `NODU_STM32_TOOLKIT` | 显式指定 STM32 工具包根目录（覆盖安装包内置工具包；外部直接运行 CMake 时同样识别） |
| `NODU_CLI_RUNTIME` | 显式指定运行 `nodu-cli.cjs` 的 Electron 或 Node.js 24 可执行文件路径（覆盖启动脚本自动查找） |
| `NODU_EMBEDDED_BIN` | 开发与测试时指定 `nodu-embedded` 原生侧车可执行文件路径 |
| `NODU_EMBEDDED_HOME` | 覆盖 Nodu 嵌入式服务状态、信任记录与备份目录（默认 macOS 为 `~/.nodu`，Windows 为 `%LOCALAPPDATA%\Nodu`） |
| `NODU_DACIR_HOME` | 覆盖共同服务运行目录（测试隔离使用） |
