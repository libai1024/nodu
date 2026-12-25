# nodu-probe

不停机观测运行中的 Cortex-M 目标（contracts §3.2 的库层）。侧车 `nodu-embedded` 用它实现
`listSymbols`、`readMemory`、`readSymbols`、`writeSymbol`、`readFramebuffer`、`observe*` 与 `rtt*`。

本 crate 不做设备互斥、不选择下载器、不决定 OpenOCD 参数：这些由调用方负责。它保证的是——
发给 OpenOCD 的命令只有不停机的内存访问、RTT 控制和 `shutdown`，写入只落在调用方给定的 RAM 范围内。

## 模块一览

| 模块 | 内容 |
| --- | --- |
| `elf::Firmware` | 读取 32 位小端 ARM ELF：段、`PT_LOAD`（按装载地址）、符号表、DWARF 程序模型、文件 SHA-256 |
| `program::Program` / `types::TypeTable` | 静态存储变量（全局、文件 `static`、函数内 `static`）与类型布局 |
| `expr` | 表达式解析与访问计划 `Plan`（直接 / 经一层指针） |
| `value` | 字节 → JSON（`decode*`、`char_text`），JSON → 字节（`encode_scalar`） |
| `tcl::TclClient` | OpenOCD Tcl 端口客户端（`0x1a` 分帧），命令白名单 `check_command` |
| `openocd` | `Launch`（启动参数与校验 `check_config`）、`OpenOcd` 进程（独立进程组）、`classify_exit` |
| `session::Session` | 打开 → 读内存 / 读表达式 / 写标量 / 校验 Flash / 显存 / RTT → 关闭 |
| `rtt` | `RttOptions`、`RttChannel`（原始字节双向透传）、控制块检查 `check_control_block` / `RttControlBlock` |
| `framebuffer` / `png` | `ssd1306`、`ssd1306-col`、`mono-hmsb`、`rgb565`、`rgb565-be` → 位图 → 确定性 PNG |
| `mock`（`feature = "mock"`） | 进程内假 OpenOCD（Tcl + 假内存 + RTT 服务端 + 故障注入）与 `fake_openocd_main` |

## 用法

```rust
use nodu_probe::{Firmware, Launch, MemoryMap, Region, RttOptions, Session, SessionOptions};

let firmware = Firmware::load(elf_path)?;                       // 离线：listSymbols
let rows: Vec<_> = firmware.search_symbols(query, limit).iter().map(|s| s.to_json()).collect();

// 参数沿用 stlink.rs 的 Session::args，但去掉 gdb/telnet/tcl 端口、init 与 shutdown：
let args = vec![
    "-s".into(), scripts_dir, "-f".into(), "interface/stlink.cfg".into(),
    "-c".into(), format!("adapter usb location {location}"),   // 或 adapter serial <id>
    "-c".into(), "set CPUTAPID 0".into(),
    "-f".into(), chip.openocd_target().into(),
    "-c".into(), "reset_config none".into(),
    "-c".into(), format!("adapter speed {khz}"),
];
let mut launch = Launch::new(toolkit.openocd(), args);
launch.cwd = Some(toolkit.root.clone());
launch.env = Some(toolkit.child_env());
let memory = MemoryMap::stm32(chip_flash_bytes, chip_ram_bytes); // 写入只允许 memory.ram
// 严格模式：-s 只能是工具包脚本目录，-f 只能是 interface/、target/、board/ 下的 .cfg
let mut session = Session::open_strict(SessionOptions::new(launch, memory), &toolkit.openocd_scripts())?;

let verified = session.verify_firmware(&firmware)?.map(|v| v.matched); // readSymbols.verified
let values = session.read_expressions(firmware.program(), &expressions); // 每项各自带 error
let json: Vec<_> = values.iter().map(|v| v.to_json()).collect();

let outcome = session.write_scalar(firmware.program(), "g_scale.offset", &serde_json::json!(12))?;
let frame = session.read_framebuffer(firmware.program(), "g_fb", &spec)?;   // frame.to_json()

let options = RttOptions::new(Region::new(0x2000_0000, chip_ram_bytes));
let mut rtt = match firmware.rtt_control_block() {
    // 先不停机读出并核对控制块，再让 OpenOCD 只在这一块里查找
    Some(block) => session.rtt_open_at(&options, block.start)?,
    None => session.rtt_open(&options)?,                     // 扫描 RAM，事先无法核对
};
let mut reader = rtt.try_clone()?;          // 读线程：reader.read(&mut buf, timeout)
rtt.write_all("设定 1\n".as_bytes())?;      // 发送：原样写入下行缓冲

session.close();                            // rtt server stop、rtt stop、shutdown，结束进程组
```

`Session::open` 追加的参数固定为：`-c "bindto 127.0.0.1" -c "gdb_port disabled" -c "telnet_port disabled" -c "tcl_port <随机空闲端口>" -c init`。
端口被占用时自动换端口重试一次。

**建议侧车使用 `Session::open_strict`**（`Launch::validate_strict(scripts)`）。在普通校验之外它还要求：
- 每个 `-s` 都等于给定的工具包脚本目录（按路径或规范化后比较），而且至少有一个 `-s`；
- `-f` 只能是 `interface/<名>.cfg`、`target/<名>.cfg`、`board/<名>.cfg` 这样的单级相对名，不含 `..` 和隐藏文件；
- 不接受 `-l`。

原因是 OpenOCD 配置脚本可以执行 `halt`、`reset` 或注册事件处理器，Tcl 白名单管不到进程启动阶段。

**关闭与进程组**：`close()` 先发 `shutdown`。OpenOCD 自行退出并被回收后，不再对它的进程组发任何信号（回收后进程组号可能被复用）。
没有退出时，先对仍未回收的进程组发 SIGTERM，500 ms 后再发 SIGKILL，然后回收。`Drop` 不会重复发信号。

### 调用方需要负责的事

- **设备互斥**：会话期间 OpenOCD 独占 ST-LINK。烧写、识别、复位前先 `close()`，结束后重新 `open()`（“挂起 / 恢复”就是关闭再打开）。
- **会话失效**：错误码为 `disconnected`、`timeout`、`processExited`（或 `broken()` 返回 `Some`）时，这个会话不能再用，关闭后重开。`readFailed` 只影响那一次读取。
- **读取范围**：`read_memory` 只读 `MemoryMap` 中 `ram`、`flash`、`readable` 覆盖的地址。外设寄存器默认不可读（例如读 USART 数据寄存器会清掉接收标志）；确需读取时用 `with_readable(Region)` 显式加入。
- **Flash 校验**：`verify_firmware` 比对 ELF 中落在 `memory.flash` 的各 `PT_LOAD` 段（`.data` 按装载地址比对），只读不停机；没有可比对的段时返回 `None`。
- **RTT**：固件定义了 `_SEGGER_RTT`（firmware-kits 的 `nodu_rtt` 组件即是）时，用 `Session::rtt_open_at(options, block.start)`，其中 `block` 来自 `Firmware::rtt_control_block()`。
  - 它在 `rtt start` 之前不停机读出控制块并核对：标识 `"SEGGER RTT"`；上行、下行通道各不超过 32 个且至少有 1 个；每个启用通道的缓冲区都在 RAM 内、不与控制块重叠，读写位置小于缓冲区大小。
  - 不满足时返回 `rttNotFound`（标识、通道数、读写位置不对，或所选通道没有启用）或 `notInRam`（控制块或缓冲区不在 RAM 内），不发任何 `rtt` 命令。
  - 核对通过后，OpenOCD 只在这一个控制块的范围内查找。
  - 没有该符号时只能用 `rtt_open` 扫描 RAM，事先无法核对控制块。

## 表达式

`symbol`、`file.c::symbol`、`func::symbol`、`file.c::func::symbol`，后接 `.member`、`[index]`、`->member`。
`p[i]` 与 `->` 都算一次解引用，最多一层；解引用的目标必须在 `memory.ram` 内（否则 `notInRam`）。
匿名结构体/联合体的成员可以直接用 `.name` 访问。下标只能是十进制或 `0x` 常量。单个表达式最多 4096 字节。
地址运算全部做溢出检查：
- 下标乘以元素大小、各级偏移相加的结果都必须小于 2^32，否则报 `badExpression`；
- 经指针访问时，指针值加偏移后不能超出 32 位，并且目标必须落在 `memory.ram` 内，否则报 `notInRam`；
- 读写不会因为回绕落到别的变量上，`write_scalar` 走的是同一套检查。

同名静态变量要写文件名；只有一个是外部变量时取外部变量。`SymbolInfo::expression` 给出每个符号无歧义的写法。

## 值的 JSON 形态（contracts §3.2）

| 类型 | 形态 |
| --- | --- |
| 整数 | 数字；超出 ±(2^53−1) 时为十进制字符串 |
| `float` / `double` | 数字（`float` 按最短十进制表示，如 `-0.1`）；`NaN`、`Infinity`、`-Infinity` 为字符串 |
| `_Bool` | `true` / `false` |
| 枚举 | `{"enum": "NAME", "value": 1}`，未定义的值 `enum` 为 `null` |
| 指针 | `"0x20000010"` |
| 数组 | JSON 数组（多维为嵌套数组）。元素直接写成 `char` / `signed char` / `unsigned char` 时，`ExpressionValue::text` 另给出首个 NUL 前的 UTF-8 文本；`uint8_t` 等 typedef 数组不给 `text` |
| 结构体 / 联合体 | 对象，按声明顺序；匿名成员展开到外层；位域按字段解码 |

`ExpressionValue::to_json()` = `{expression, address, size, type, value, text?, error?: {code, message}}`。

### 写入（`write_scalar`）

只接受 RAM 内的整数、浮点、布尔、枚举与位域；指针、数组、结构体返回 `badValue`。输入可以是 JSON 数字、布尔、
字符串（`"-12"`、`"0x1F"`、`"0b101"`、`"1_000"`、`"2.5"`、`"true"`、枚举名）或 `{"enum": "NAME"}` / `{"value": n}`，
按类型宽度（位域按位宽）检查范围。1/2/4 字节且对齐的写入是单次总线访问；位域为读-改-写（见下文“未验证”）。
结果 `{expression, address, previous, written}` 中 `written` 是写后读回的值。

## 命令白名单（contracts §6.1）

运行期（Tcl 端口，`tcl::check_command`）只允许：

```
read_memory <addr> <8|16|32> <1..65536>        整个范围不超出 32 位地址
write_memory <addr> <8|16|32> {<v> ...}          范围必须在 RAM 内，否则 notInRam
rtt setup <addr> <size> "SEGGER RTT"             搜索范围必须在 RAM 内，否则 notInRam
rtt start | rtt stop | rtt channels | rtt polling_interval <ms>
rtt server start <port> <channel> | rtt server stop <port>
shutdown
```

含 `[ ] $ ; \` 或控制字符的命令一律拒绝（`commandRejected`），在发出之前就被拦下。

启动参数（`Launch::validate` / `openocd::check_config`；严格模式见上文 `validate_strict`）只允许 `-s`、`-f`、`-l`、`-d0..3` 与以下 `-c`：
`adapter speed|serial|driver|usb location`、`transport select`、`hla_serial`、`set <大写变量> <值>`、`reset_config none`、`debug_level`。
`init`、各端口、`bindto` 由本 crate 追加，调用方不能传。

## 错误码

`error::code` 中的常量：`noSymbol` `badExpression` `notInRam` `observeUnsupported` `rttNotFound` `badElf` `badValue`
`badFramebuffer` `commandRejected` `toolStart` `processExited` `noProbe` `probeBusy` `noTarget` `noPower`
`disconnected` `timeout` `readFailed` `writeFailed` `badReply` `io`。`noProbe`、`probeBusy`、`noTarget`、`noPower`
与侧车 `stlink::classify` 一致；`detail.output` 带 OpenOCD 输出末尾。`elfMismatch` 由侧车根据 `Verification` 决定是否使用。

## 显存

`FramebufferSpec::new(width, height, format)`，`pages = height / 8`：

| 格式 | 像素 `(x, y)` 所在字节 | 位 | 常见写法 |
| --- | --- | --- | --- |
| `ssd1306` | `(y / 8) * width + x`（页优先） | `y % 8`，最低位在上 | `uint8_t buf[1024]`、`uint8_t GRAM[8][128]` |
| `ssd1306-col` | `x * pages + y / 8`（列优先） | `y % 8`，最低位在上 | `uint8_t OLED_GRAM[128][8]` |
| `mono-hmsb` | `y * ceil(width / 8) + x / 8`（行优先） | `7 - x % 8`，最高位在左 | |
| `rgb565` / `rgb565-be` | `(y * width + x) * 2`，小端 / 大端 | | `uint16_t fb[240][240]` |

`ssd1306` 与 `ssd1306-col` 的高度须为 8 的倍数。同一画面用两种方式存放，解码出的位图和 `sha256` 相同。

`read_framebuffer` 的表达式可以是：
- 一维数组：帧就是它的存储，至少要有 `byte_len()` 字节。
- 二维数组：总字节数必须正好等于 `byte_len()`。元素为 1 字节时还要核对维度：`ssd1306-col` 要求 `[width][pages]`，`ssd1306` 要求 `[pages][width]`。
  维度对调时报 `badFramebuffer` 并提示改用另一种格式；维度与宽高不符时提示应填的宽高。
- 指向 RAM 的指针，例如外设组件的 `uint8_t *frame`。

PNG 为单色 1 位灰度或 8 位 RGB，压缩是自带的确定性 DEFLATE，同一帧在任何平台上的 `sha256` 相同，可直接用来判断画面是否变化。

## 测试

```sh
cd desktop/native
NODU_STM32_TOOLKIT_DEV="$PWD/../.tools/stm32/darwin" cargo test -p nodu-probe
```

- 夹具 ELF：`tests/fixtures/probe_main.c`、`probe_aux.c`、`probe.ld`，测试时用工具包 GCC（`-g3 -O0 -mcpu=cortex-m3 -mthumb -nostdlib`）现编；
  布局与编译器 `offsetof` 对照。没有设置 `NODU_STM32_TOOLKIT_DEV` 时这些用例打印原因并跳过。
- 假 OpenOCD：`mock::MockOpenOcd`（进程内），以及 `mock::fake_openocd_main`。进程用例用一个 shell 包装脚本把测试二进制
  当作 OpenOCD 启动，走完“启动 → 连接 → 读写 → shutdown → 进程组结束”（仅 Unix）。所有用例断言 OpenOCD 收到的每条命令都在白名单内。
- 其他 crate 的测试可在 `[dev-dependencies]` 中启用 `nodu-probe = { path = "../nodu-probe", features = ["mock"] }`，
  再用 `Session::attach(mock.address(), memory, timeout)` 连接假 OpenOCD。

## 残余风险

- **本机端口**：Tcl 端口与 RTT 端口只绑定 `127.0.0.1`，但本机其他进程都能连上。
  - 连上 Tcl 端口的进程可以发出任意 OpenOCD 命令（包括 `halt`、`reset`），白名单只约束本 crate 自己发出的命令。
  - 连上 RTT 端口的进程可以向下行通道注入数据。
  - 端口先探测空闲再交给 OpenOCD，中间也有被抢占的窗口。
- **RTT 下行写入的地址**：OpenOCD 把下行数据写到固件控制块里 `pBuffer + WrOff` 指向的位置，这些写入不经过 `check_command`。
  - `rtt_open_at` 只在启动前核对一次。固件之后改写控制块，或控制块被越界写坏，OpenOCD 仍会按新内容写内存。
  - `rtt_open`（扫描 RAM）事先完全不核对。
- **启动脚本**：非严格模式下，`-f`/`-s`/`-l` 可指向任意文件。即便在严格模式下，工具包自带的目标配置在 examine-end 时也会写 DBGMCU_CR。

## 依据 OpenOCD 0.12 文档、尚未在实板核对的假设

- `read_memory` 返回以空格分隔的 `0x…` 列表；失败时返回 `read_memory: failed to read memory` 之类的文本（不是数值列表即视为失败）。
- `write_memory` 成功时回应为空，失败时回应非空。
- Tcl 回应以 `0x1a` 结尾；`shutdown` 可能不回应直接断开。
- `rtt start` 找不到控制块时也返回空，之后的 `rtt channels` 回应 `rtt: Control block not available`；找到时回应
  `Channels: up=N, down=M` 与各通道 `序号: 名称 大小 标志`。
- `rtt server start <port> <channel>` 把上行通道字节原样送到 TCP，TCP 收到的字节写入同号下行通道；下行缓冲放不下的部分被丢弃。
- 以 `reset_config none` 和 `init` 连接 ST-LINK（hla）不会停核或复位；目标配置文件在 examine-end 时会写 DBGMCU_CR（与现有识别流程相同）。
