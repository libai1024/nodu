# 接口契约

各 lane 的共同约定。实现细节由所属 lane 决定；这里的名称、字段、错误码和安全约束是跨 lane 的接口，改动前先在本文件登记并通知主会话。

## 1. `nodu.json` 新字段

全部可选。缺省时行为与现有工程一致。路径均为工程内正斜线相对路径，不含 `..`、盘符、`$<`、换行和分号；Rust 侧车与 CMake 两处都校验，侧车以 `badManifest` 拒绝。

```jsonc
{
  "schema": 2,                                  // 升级构建文件后写入；字段本身不依赖此值
  "build": {
    "preset": "debug",                          // "debug" | "size-debug" | "release"
    "printfFloat": false,
    "includeDirs": ["Config"],                  // firmware 目标的附加头文件目录
    "libraries": {
      "scan": ["ThirdParty", "Lib"],            // 约定目录；每个一级子目录是一个库。[] 关闭扫描
      "items": [                                // 覆盖扫描到的库，或声明任意位置的库
        { "path": "ThirdParty/MQTTPacket",
          "sources": ["src/*.c"],               // 相对 path 的 glob；缺省 ["**/*.c"]
          "exclude": ["samples/**"],
          "includeDirs": ["src"],               // 相对 path；缺省 = path 本身 + 含 .h 的子目录
          "defines": ["MQTT_CLIENT"],
          "warnings": "off",                    // "off"(缺省，-w) | "on"(-Wall -Wextra)
          "optimize": "default" }               // "default" | "s" | "2" | "g"
      ]
    },
    "hooks": {
      "preBuild": [
        { "name": "font",
          "run": ["python3", "tools/generate_font12.py"],   // argv 数组，不经过 shell
          "inputs": ["App/*.c"], "outputs": ["App/oled_font.c"],
          "timeoutSec": 60 }                    // 缺省 60，上限 600
      ]
    }
  },
  "flash": { "method": "stlink", "reserveTailKiB": 1 },     // 片内 Flash 末尾保留区
  "debug": {
    "watch": ["g_cs", "g_scale.raw"],           // 默认观测表达式
    "framebuffers": [ { "name": "oled", "symbol": "g_fb", "width": 128, "height": 64, "format": "ssd1306" } ]
  },
  "fonts": [
    { "name": "font12", "font": "builtin:12", "scan": ["App/*.c"], "extra": "℃",
      "output": "App/oled_font12.c", "symbol": "g_font12" }
  ]
}
```

- 新建工程写入 `"schema": 2` 与 `"libraries": {"scan": ["ThirdParty", "Lib"]}`。老工程没有 `libraries` 时不扫描；`libraries` 存在但缺少 `scan` 时等同 `scan: []`。
- `reserveTailKiB` 必须落在擦除单元边界：F103 为 1 KiB 页的整数倍；F407 必须等于末尾若干完整扇区之和，否则 `badManifest` 并在消息中列出可选值。
- `framebuffers[].format`：`ssd1306`（页优先 `buf[x + page*width]`，每字节纵向 8 像素、LSB 在上）、`ssd1306-col`（列优先 `GRAM[x][page]`，常见于 `OLED_GRAM[128][8]` 驱动）、`mono-hmsb`（行优先、MSB 在左）、`rgb565`、`rgb565-be`。`symbol` 可以是数组，也可以是指向 RAM 的指针。
- `fonts[]` 的其他可选字段：`exclude`（glob 数组）、`layout`（`rows-msb` 缺省，`rows-lsb`、`columns-lsb`（别名 `ssd1306`）、`columns-msb`）、`ascii`（缺省 false）、`header`（缺省 true，生成同名 `.h`）。`font` 取 `builtin:12`、`builtin:16` 或工程内的 `.bdf` / Unifont `.hex` 路径。未知字段拒绝。
- `debug.watch` 表达式语法：`symbol`、`file.c::symbol`（文件静态变量）、`func::symbol` 与 `file.c::func::symbol`（函数内静态变量）、`.member`、`[index]`、`->member`（指针解引用最多一层，`p[i]` 也算一次，目标须在 RAM 内）。单个表达式最多读取 4096 字节。不支持函数调用与算术。

## 2. 构建文件版本

- `cmake/nodu.cmake` 首行之后写 `set(NODU_BUILD_FILES 2)`。没有这一行视为版本 1。
- 版本 2 提供：工具包回退、`libraries`、`includeDirs`、`hooks`、`reserveTailKiB`、`size-debug`。
- 清单用了版本 2 的字段而构建文件是版本 1 时，`build`/`configure` 以 `buildFilesOutdated` 失败，消息指向“升级构建文件”。
- 工具包解析顺序（`nodu.cmake` 与 `arm-gcc.cmake` 相同）：环境变量 `NODU_STM32_TOOLKIT` → 缓存变量 `-DNODU_STM32_TOOLKIT` → `.nodu/configure.json` 的 `toolkit` 字段 →（仅工具链）`PATH` 中的 `arm-none-eabi-gcc` → 报错并说明三种设置方法。导出的独立工程（自带 `Drivers/`）不受影响。
- 库目标命名 `nodu_lib_<名称净化>`（OBJECT 库）。关闭警告的库编译命令里必须出现 `-w`，Keil 生成器据此识别。
- 钩子：侧车在 configure 之前执行并设置环境变量 `NODU_HOOKS_DONE=1`；`nodu.cmake` 另定义始终执行的 `nodu_prebuild` 目标，检测到该环境变量时跳过。两条路径合计每次构建只执行一次。
- 钩子程序解析：`run[0]` 含 `/` 时相对工程根解析（禁止反斜线，提示改用正斜线）；裸程序名只按请求带来的 `hostPath`（发起请求的客户端的 PATH）解析，没有 `hostPath` 时按侧车继承的 PATH 解析，不预置工具包或系统目录。`build`/`configure` 接受可选 `hostPath`。结果 `hooks[]` 与 `build.hook` 事件带 `program`（解析出的绝对路径）。后端传 `process.env.PATH`；macOS 桌面应用另合并登录 shell 的 PATH（`loginShellPath()`）。钩子参数不得为空串、不得含 `[`、`]`（CMake 列表语义限制），两处校验一致。
- 准备阶段（钩子，其后是字体生成）与 Keil 门禁的先后：`configure` 接受 `prepare: true`，先执行准备阶段再配置，结果带 `hooks`；`build` 接受 `prepared: true`，跳过准备阶段（仅在同时带 `expectedInputDigest` 时生效）；`prepared` 生效时忽略 `clean`，清理改由 `configure{prepare:true, clean:true}` 在准备阶段之前完成。后端的 Keil 门禁按“`configure{prepare:true}` → 生成与检查 Keil → `build{prepared:true, expectedInputDigest}`”调用，保证钩子产物进入 Keil 检查且输入摘要一致。直接调用 `build`（不带 `prepared`）时仍由 `build` 自己执行准备阶段。
- 保留区：链接期断言加载内容末尾不进入保留区，不改写用户的链接脚本。给用户代码的可移植接口是编译宏 `NODU_FLASH_RESERVE_START`（如 `0x0800FC00u`）与 `NODU_FLASH_RESERVE_SIZE`（字节数，如 `1024u`），对 `firmware` 与各库目标都定义，GCC 与 Keil 共用工程都可用；未设置保留区时不定义这两个宏。GCC 下另有链接符号 `__nodu_reserve_start`、`__nodu_reserve_size`，Keil 工程不提供。
- `size-debug`：`CMAKE_BUILD_TYPE=Debug` 加 `NODU_OPTIMIZE=s`，构建目录 `build/size-debug`。

## 3. 侧车方法（`nodu-embedded`）

沿用现有 `{id, method, args}` / `{id, result}` / `{id, error, code, detail}` / `{event, data}`。消息为中文，`code` 稳定。

### 3.1 构建与工程（core-build）
| 方法 | 参数 | 结果 |
| --- | --- | --- |
| `upgradeProject` | `{path, apply}` | `{from, to, applied, files: [{path, action, proposal?}]}`，`action` ∈ `replace` `create` `current` `keepModified`。用户改过的文件不覆盖，新版本写到 `.nodu/upgrade/<path>` 并在 `proposal` 给出 |
| `sizeReport` | `{path, top?}` | `{flash:{used,size,total,reserved,percent}, ram:{used,size,percent}, sections:[{name,bytes,region}], topSymbols:[{name,bytes,section,file}], topFiles:[{file,flash,ram}], libraries:[{name,flash,ram}]}` |
| `build`（扩展） | 不变，另接受 `size: true` | 结果新增 `hooks:[{name,ok,ms}]`；Flash 占用 ≥ 80% 或 `size:true` 时新增 `size`（同 `sizeReport`，top 5）。失败阶段新增 `phase: "hook"` |
| `openProject`（扩展） | 不变 | 新增 `buildFiles: {version, latest, upgradable, modified:[path]}`、`reserve: {bytes, start} \| null` |
| `setProjectOptions`（扩展） | `preset` 接受 `size-debug`；新增 `reserveTailKiB`、`libraries`、`includeDirs`、`hooks`、`watch`、`framebuffers`、`fonts`（整体替换，同样校验） | 工程状态 |

- `capacity.FLASH` = `{used, size, percent, total, reserved}`，`size` 为可用字节（芯片容量减保留区），`percent` 以 `size` 为分母。
- 事件：`build.hook {buildId, name, state: "started"|"done"|"failed", ms?, output?}`。
- 错误码：`badManifest`、`buildFilesOutdated`、`hookFailed`、`hookTimeout`、`flashReserved`（产物或烧写范围进入保留区）、`upgradeConflict`。

### 3.2 运行态观测（probe 提供库，integration 接入）
全部不停机。设备队列互斥：烧写、识别、复位进行时返回 `deviceBusy`；停核调试会话存在时返回 `debugBusy`。持续会话遇到烧写类请求自动挂起，结束后恢复。

| 方法 | 参数 | 结果 |
| --- | --- | --- |
| `listSymbols` | `{path, query?, limit?}` | `{bundle, symbols:[{name,address,size,type,file,section}]}`（离线，仅读 ELF） |
| `readMemory` | `{path, address, length≤4096, probe?}` | `{address, data(base64), halted:false}` |
| `readSymbols` | `{path, expressions[≤32], probe?, verify?}` | `{bundle, verified, values:[{expression,address,size,type,value,error?}]}` |
| `writeSymbol` | `{path, expression, value, probe?}` | `{expression, address, previous, written}`。仅 RAM 内的标量与枚举，工程须已信任 |
| `readFramebuffer` | `{path, name}` 或 `{path, symbol,width,height,format}` | `{name,width,height,format,png(base64),sha256}` |
| `observeOpen` | `{path, probe?, expressions?, framebuffers?, intervalMs≥100, frameIntervalMs?, rtt?, attach?}` | `{session}` |
| `observeUpdate` / `observeClose` / `observeStatus` | `{session, ...}` / `{path?}` | `{session, state}` / 快照 |
| `rttOpen` / `rttWrite` / `rttClose` / `rttStatus` | `{path, probe?, channel?}` / `{data(base64)\|text, encoding?}` / `{}` / `{path?}` | 监视器快照；`rttWrite` 返回 `{session, sent, data}` |

- `value` 的 JSON 形态：整数与浮点为数字（64 位整数超出安全范围时为十进制字符串）；布尔为 `true/false`；枚举为 `{"enum": "NAME", "value": 1}`；指针为 `"0x20000010"`；数组为 JSON 数组（`char[]` 另附 `text`）；结构体与联合体为对象；位域按字段展开。
- `verified`：会话首次访问时不停机读回 Flash 并与当前构建产物比对。`true` 一致，`false` 不一致（仍返回数值并带警告），`null` 未比对。`verify:false` 可跳过。
- 事件：`observe.data {session, seq, t, values}`、`observe.frame {session, name, png, sha256, address?, error?}`（出错时 `png`、`sha256` 为空串且 `error` 有值）、`observe.state {session, state: "running"|"suspended"|"closed", reason?, code?}`。
- RTT 复用监视器事件：`monitor.data {port: "rtt:0", session, data}`，快照 `port` 为 `rtt:<channel>`，可与 `writeMonitor` 的编码规则一致（UTF-8 / GBK）。
- 与停核调试互斥：存在停核调试会话时观测返回 `debugBusy`；存在观测或 RTT 会话时 `debugAcquire` 返回 `observeBusy`（调试前需先关闭观测与 RTT）。共同服务 `hello.capabilities` 含 `sharedObserve`；另一窗口已在观测时 `observeOpen` 返回 `observeBusy`，传 `attach:true` 可共享订阅。
- 错误码：`noSymbol`、`badExpression`、`notInRam`、`observeUnsupported`、`rttNotFound`（RAM 中没有 RTT 控制块）、`elfMismatch`、`debugBusy`、`observeBusy`、`noSession`、`notSubscribed`、`linkedPrepareUnsupported`、`projectRequired`；`nodu-probe` 透传：`badElf` `badValue` `badFramebuffer` `commandRejected` `toolStart` `processExited` `noProbe` `probeBusy` `noTarget` `noPower` `disconnected` `timeout` `readFailed` `writeFailed` `badReply` `io`。
- `listSymbols` 每行另带 `expression`（无歧义写法）；`address` 为数字。
- `readMemory` 只读芯片 RAM、Flash 以及工程显式声明的可读区域；外设寄存器默认不可读（读取可能有副作用），越界返回 `notInRam`。

### 3.3 组件、字体、主机测试（firmware-kits / font 提供，integration 接入）
| 方法 | 参数 | 结果 |
| --- | --- | --- |
| `listComponents` | `{path}` | `{components:[{id,version,name,description,installed,modified}]}` |
| `addComponent` | `{path, id, options?, apply}` | `{id, version, files:[{path,action}], applied}`，`apply:true` 要求工程已信任，写入并记入 `nodu.lock.json`，不覆盖用户改过的文件；错误码含 `untrusted` `badPath` `componentRequires` `componentUnsupported` `componentUnknown` `componentManifest` |
| `generateFonts` | `{path}` | `{fonts:[{name,glyphs,bytes,output,changed,warnings}]}`；`build` 在钩子之后、configure 之前自动执行。字体目录可经 `NODU_FONTS_DIR` 传入。`bytes` 为生成的常量数组总字节数，`glyphs` 含占位字形。错误码 `fontNotFound` `fontInvalid` `fontUnsupported` `fontCorrupt` `outputConflict`；警告码 `missingGlyphs` `glyphClipped` `nonUtf8Source` `sourceSkipped` `noSourceFiles`，警告不使构建失败 |
| `test` | `{path, filter?, timeoutSec?}` | `{ok,total,passed,failed,cases:[{name,ok,ms,output}],sanitizers:[..],notices?,phase?,message?,exitCode?,unavailable?}`；超时返回 `testTimeout`；事件 `test.output` |

- `ping.capabilities` 追加：`build.libraries` `build.hooks` `flash.reserve` `size.report` `project.upgrade` `observe.memory` `observe.session` `observe.rtt` `components` `fonts` `test.host`。

## 4. CLI

`nodu <命令> [参数] [--project <目录>] [--json]`。工程缺省为当前目录向上查找到的 `nodu.json`。

| 命令 | 说明 |
| --- | --- |
| `status` `doctor` `version` | 工程与工具包状态、环境自检 |
| `build [--clean] [--preset <名>] [--size]` | 与界面同一入口（含 Keil 门禁、钩子、字体） |
| `flash [--no-build] [--probe <id>] [--method stlink\|uart] [--port]` `run` | 烧写；`run` 为编译并烧写 |
| `probes` `ports` `identify` `reset` | 设备 |
| `monitor [--port <串口> \| --rtt] [--channel] [--probe] [--baud] [--encoding] [--raw]` | 持续输出，标准输入作为发送 |
| `size [--top N] [--bundle <id>]` | 体积报告 |
| `read <表达式...>` `watch <表达式...> [--interval ms] [--count N] [--duration ms]` `write <表达式> <值>` `mem <地址> <长度>` `symbols [查询]` | 不停机观测（另一窗口已在观测时 `watch` 自动退回轮询 `readSymbols`，结果带 `polling:true`） |
| `fb [名称] [-o 文件.png] [--scale N] [--style braille\|blocks\|color] [--symbol --width --height --format]` | 显存镜像 |
| `test [--filter] [--timeout sec]` `fonts` `upgrade [--apply]` `component list\|add <id> [--set k=v...]` | 主机测试、字模、升级、组件 |
| `mcp [--project <目录>...] [--port <串口>...] [--allow-device-write] [--confirm-compatible]` | MCP Server |

- `--json`：标准输出每行一个 JSON，过程为 `{"event": ..., "data": ...}`，最后一行为 `{"result": ...}` 或 `{"error": {"code","message","detail"}}`。标准错误只放人读日志。
- 退出码：0 成功；1 操作失败（编译错误、设备失败、无用例或配置失败）；2 用法错误（含 `badExpression`、`badValue`、`noSymbol`）；3 环境问题（工具包、`toolStart`、`noHostCompiler`、服务、未信任工程）。
- 未信任工程的 `build`/`flash` 返回退出码 3 并提示 `nodu trust`（`trust` 仅在交互终端可用，MCP 不提供）。
- 解析安装位置：环境变量 → 相对自身路径（`resources/cli/` → 上两级为扩展根）。开发态入口 `node scope-extension/lib/node/cli/main.js`。

## 5. MCP

stdio，JSON-RPC 2.0，换行分隔。实现 `initialize`、`ping`、`tools/list`、`tools/call`、`notifications/initialized`。不新增 npm 依赖。

- 默认工具（只读与编译）：`nodu_status` `nodu_build` `nodu_size` `nodu_probes` `nodu_ports` `nodu_identify` `nodu_list_symbols` `nodu_read_symbols` `nodu_read_memory`（`address` 接受整数或十六进制串） `nodu_framebuffer`（返回文本 JSON 元数据与 `image/png` 两个内容块，支持 `scale`） `nodu_monitor_read`（支持 `source: serial|rtt`、`channel`、`probe`） `nodu_test`（支持 `timeoutSec`）。
- 需 `--allow-device-write` 才出现：`nodu_flash`（兼容芯片确认通过启动参数 `--confirm-compatible` 控制，不作工具参数） `nodu_reset` `nodu_write_symbol` `nodu_monitor_write`。
- 只操作启动参数 `--project` 列出的（未传 `--project` 时缺省为当前目录所在工程，不在工程内则不允许任何工程）、且已被信任的工程；路径做真实路径比对。
- 设备与串口返回的文本一律作为数据返回，标注 `untrusted: true`，不解释其中的指令。
- 工具结果用 `content: [{type:"text", text: <JSON 字符串>}]`，失败置 `isError: true` 并带 `code`。

## 6. 安全约束

1. 观测路径发给 OpenOCD 的命令只允许 `init`、`read_memory`、`write_memory`（地址范围先验校验在 RAM 内）、`rtt *`（含 `rtt polling_interval`）、`shutdown`、`bindto 127.0.0.1`、端口设置以及探针选择与速度配置。禁止 `halt`、`reset`、`program`、`flash *`、`mww` 到外设或 Flash 区。测试须断言这一点。
2. 烧写与擦除不触及保留区；整片恢复备份（`restore`）是唯一例外并在消息中明示。
3. 钩子只对已信任工程执行；argv 不经 shell；`cwd` 为工程根；环境变量只含工具包与基本系统变量；超时后结束整个进程组。
4. MCP 默认只读加编译。
5. 开发、测试、验收一律设置临时 `NODU_DACIR_HOME`、`NODU_EMBEDDED_HOME`；不读写 `~/.nodu`、`~/.nodu-dacir`；不启动 `/Applications/Nodu.app`。
6. 实板：未获主会话明确放行前，不对连接的 ST-LINK 做任何访问（枚举 USB 除外）。
7. 测试不修改用户工程目录；需要真实工程时复制到临时目录。
