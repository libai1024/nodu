# probe lane 报告

## 做了什么

新建了 Rust crate `desktop/native/crates/nodu-probe`，实现 contracts §3.2 需要的库层能力。用法、JSON 形态、错误码和白名单写在 `crates/nodu-probe/README.md`。

1. **ELF 与 DWARF**（`elf.rs`、`dwarf.rs`、`types.rs`、`program.rs`）
   - 用 `object` 读 32 位小端 ARM ELF：分配段、`PT_LOAD`（按装载地址，`.data` 的初值落在 Flash 位置）、符号表、文件 SHA-256。用 `gimli` 读 DWARF，得到静态存储变量（全局、文件 `static`、函数内 `static`）和类型布局。
   - 支持的类型：基本类型、typedef、const/volatile/restrict/_Atomic、枚举（有符号/无符号）、指针、函数指针、多维数组、结构体、联合体、位域（DWARF5 的 `data_bit_offset` 和旧式 `bit_offset` 都支持）、匿名成员，以及跨编译单元补全只有声明的结构体。
   - 不是 ARM、是 64 位、调试信息被压缩（`-gz`）时报 `badElf`。
   - `Firmware::symbols()` / `search_symbols()` 生成 listSymbols 的行。`Firmware::rtt_control_block()` 返回 `_SEGGER_RTT` 的位置，与 firmware-kits 的 `nodu_rtt` 一致。
2. **表达式**（`expr.rs`）
   - 支持 `symbol`、`file.c::symbol`、`.member`、`[index]`、`->member`。另外扩展了 `func::symbol`、`file.c::func::symbol`，用于访问函数内静态变量。
   - 解析结果是访问计划：`Direct`，或 `Indirect`（先读指针）。`->` 与 `p[i]` 都算一次解引用，最多一层，目标必须在调用方给定的 RAM 内，否则报 `notInRam`。
   - 单个表达式最多 4096 字节，超过时报 `observeUnsupported`。
3. **解码与编码**（`value.rs`）
   - 解码按 contracts §3.2 的 JSON 形态输出：64 位整数超出安全范围时输出十进制字符串，float 用最短表示，NaN/Infinity 输出字符串。
   - `char`/`signed char`/`unsigned char` 数组附带 `text`；`uint8_t` 这类 typedef 数组不附带。
   - `encode_scalar` 支持整数、浮点、布尔、枚举名和位域（读-改-写），按类型宽度或位宽检查范围。
4. **OpenOCD**（`openocd.rs`、`tcl.rs`）
   - 校验调用方给的启动参数：只接受 `-s/-f/-l/-d0..3`，以及白名单内的 `-c` 配置命令。
   - 自动追加 `bindto 127.0.0.1`、`gdb_port disabled`、`telnet_port disabled`、`tcl_port <随机空闲端口>` 和 `init`。端口冲突时换端口重试一次。
   - OpenOCD 在独立进程组中运行。关闭会话时先发 `shutdown`，再 SIGTERM，最后 SIGKILL 整个进程组；Windows 上用 `taskkill /T /F`。
   - Tcl 客户端用 0x1a 分帧，每条命令有超时。超时或断开后连接作废。每条发出的命令都先过 `check_command`：`write_memory` 必须落在 RAM 内，含 `[ ] $ ; \` 或控制字符的命令一律拒绝。
   - 退出输出分类为 `noProbe`、`probeBusy`、`noPower`、`noTarget`、`processExited`，与侧车 `stlink::classify` 的码一致。
5. **会话**（`session.rs`）
   - API：`open` / `attach`、`read_memory`、`read_ranges`、`read_expressions`、`write_scalar`、`verify_image` / `verify_firmware`、`read_framebuffer(_at)`、`rtt_open` / `rtt_close`、`broken`、`close`，`Drop` 时自动关闭。
   - 批量读取会合并相邻范围（间隙 ≤ 32 字节、每批 ≤ 4 KiB）。表达式最多两轮往返：先读指针，再读值。
   - 写入后会读回。Flash 校验按 4 KiB 分块读回，遇到第一处不同即停止。
6. **RTT**（`rtt.rs`）
   - 依次发出 `rtt setup <起点> <大小> "SEGGER RTT"` → `rtt polling_interval 20` → `rtt start` → `rtt channels`。没有控制块或指定通道时报 `rttNotFound`。
   - 之后 `rtt server start <端口> <通道>`，连接该 TCP 端口按字节原样收发。`try_clone` 可以给读线程用。
7. **显存**（`framebuffer.rs`、`png.rs`）
   - 支持 `ssd1306`、`mono-hmsb`、`rgb565`、`rgb565-be`，可以从数组读，也可以从指向 RAM 的指针读。
   - 自带确定性的 PNG 编码（固定 Huffman 加游程匹配），不依赖系统 zlib，所以同一帧在各平台的 `sha256` 相同。
8. **假 OpenOCD**（`mock.rs`，测试中与 `feature = "mock"` 时可用）
   - 进程内的 Tcl 服务端，背后是假内存和假 RTT 服务端，可注入延迟、断开、读错误、忽略 shutdown 等故障。
   - `fake_openocd_main` 让进程充当 OpenOCD 可执行文件。进程用例用 shell 包装脚本把测试二进制当作 OpenOCD 启动。

自行做出的决定（需要的话请在 contracts 登记）：
- 新增函数内静态变量语法 `func::x` / `file.c::func::x`。
- listSymbols 行多一个 `expression` 字段，给出无歧义的写法；`address` 输出为数字。
- `read_memory` 只能读 MemoryMap 中的 RAM、Flash 和显式加入的 `readable` 区域，因为读外设寄存器可能有副作用。越界时用现有的 `notInRam`，契约里没有专门的码。
- 嵌套在结构体里的 `char[]` 仍输出为数字数组，`text` 只附在顶层表达式上。
- `elfMismatch` 交给侧车根据 `Verification` 决定是否使用。
- `attach` 得到的会话关闭时同样发 `shutdown`。

## 新增与修改的文件

新增（全部在 Scope 内）：
- `desktop/native/crates/nodu-probe/Cargo.toml`
- `desktop/native/crates/nodu-probe/README.md`
- `desktop/native/crates/nodu-probe/src/{lib,error,memory,types,program,dwarf,elf,expr,value,tcl,openocd,session,rtt,framebuffer,png,mock}.rs`
- `desktop/native/crates/nodu-probe/src/tests/{mod,support,model,tcl,session,rtt,framebuffer,fixture,process}.rs`
- `desktop/native/crates/nodu-probe/tests/fixtures/{probe_main.c,probe_aux.c,probe.ld}`

修改：
- `desktop/native/Cargo.lock`：由 cargo 更新，新增 gimli 0.34.0、object 0.41.0、stable_deref_trait 1.2.1 和 nodu-probe 条目。同一文件里的 nodu-font 条目来自 font lane。

依赖：
- 新增 registry 依赖：gimli 0.34.0（2026-06-25，MIT OR Apache-2.0）、object 0.41.0（2026-11-10，Apache-2.0 OR MIT），都发布超过 7 天，用 `cargo add` 固定版本。stable_deref_trait 1.2.1（2025-10-09）是 gimli 的可选依赖，只进入锁文件，按当前特性不会编译。
- 复用的工作区依赖：serde_json、sha2、base64；unix 下另有 nix 0.26.4（signal）。
- 开发依赖：flate2、tempfile。
- 根 `Cargo.toml` 未改动。

## 运行过的验证命令与结果

- `cd desktop/native && NODU_STM32_TOOLKIT_DEV="$PWD/../.tools/stm32/darwin" cargo test -p nodu-probe`：35 passed，0 failed。连续跑 5 次全部通过，结束后没有残留的假 OpenOCD 或 sleep 子进程。
- 不设 `NODU_STM32_TOOLKIT_DEV` 时跑 `cargo test -p nodu-probe`：35 passed。其中 5 个夹具用例打印“跳过夹具 ELF 用例：NODU_STM32_TOOLKIT_DEV 未设置”后直接返回。
- `cargo clippy -p nodu-probe --all-targets` 与 `--features mock`：无警告（沿用工作区 pedantic lint）。
- `cargo clippy -p nodu-probe --target x86_64-pc-windows-msvc --features mock`：库代码无警告。测试目标没有检查，因为 dev 依赖 libz-sys 不能在 macOS 上交叉编译。
- `cargo fmt -p nodu-probe --check`：通过（只格式化了本 crate）。
- 相邻检查：`cargo test -p nodu-embedded --lib` 76 passed；`cargo check --workspace` 通过；`cd desktop && npm run check:licenses` 通过。
- 测试覆盖的内容：
  - 夹具用工具包 arm-none-eabi-gcc 14.2 现编（`-g3 -O0 -mcpu=cortex-m3 -mthumb -nostdlib`，RAM 0x20000000，Flash 0x08000000）。结构体成员偏移、各类型大小与编译器 `offsetof`/`sizeof` 逐一对照；全部类型的解码值与 C 初始化值一致。
  - 写入（含位域、枚举、浮点、64 位）与范围拒绝；Flash 校验能报出第一处不一致的地址。
  - 白名单：每个用例都断言 OpenOCD 收到的每条命令在白名单内，且不含 halt/reset/program/flash/mww 等。
  - 故障：超时、断开、读错误。
  - 进程：启动 → 连接 → 读写 → shutdown → 进程组（含孙进程）结束；忽略 shutdown 时被强制结束；会话中途进程被杀时报 `processExited`；启动失败的分类；程序不存在时报 `toolStart`；非法参数时报 `commandRejected`。
  - RTT：中文 UTF-8 在多字节字符中间被切开分包，收发仍逐字节一致；无控制块、通道不存在、搜索范围越界都有对应错误。
  - 显存：已知字节对应已知像素；PNG 摘要固定。PNG 另用 Python zlib 和 macOS `sips` 独立解码核对过。
- 额外只读试用：用 `artifacts/keil-build-contract-20261102/.../firmware.elf`（F103 HAL 调试构建）解析 10 个变量，HAL 类型名、所在段、文件都正确，耗时约 47 ms。

## 未完成或未验证

以下内容按 OpenOCD 0.12 文档和二进制字符串推断，没有实板证实，请主会话只读核对：
1. `read_memory` 在 ST-LINK（hla）上的输出是以空格分隔的 `0x…` 列表；失败时输出 `read_memory: failed to read memory`。本 crate 把不是恰好 N 个数值的回应都当作失败。
2. `write_memory` 成功时回应为空，失败时回应非空。
3. Tcl 回应以 0x1a 结尾；`bindto 127.0.0.1` 与 `tcl_port N` 放在 `init` 之前可以生效；`shutdown` 可能不回应就断开（客户端已容忍）；OpenOCD 退出后目标继续运行。
4. `reset_config none` 加 `init` 连接时不会停核或复位。目标配置的 examine-end 会写 DBGMCU_CR：F1 写 `0x307`，F4 写 `0x7` 并写 APB1_FZ。这与现有识别流程相同，代价是低功耗模式下调试时钟保持开启。
5. RTT：
   - `rtt start` 找不到控制块时也回应为空；`rtt channels` 的输出格式为 `Channels: up=N, down=M` 加 `序号: 名称 大小 标志`，没有控制块时为 `rtt: Control block not available`。
   - `rtt polling_interval 20` 可用。
   - RTT 服务端按字节透传；下行缓冲放不下的部分被丢弃。
   - 固件必须先完成 RTT 初始化，`rtt start` 才能找到控制块。
6. 运行中通过 ST-LINK 访问内存：8/16/32 位读取都能正常工作；64 KiB Flash 校验（4 KiB 一条命令）的耗时未测。默认超时：每条命令 3 s，连接 15 s。
7. Tcl 单行长度：命令长度限制在 3000 字符以内，每条 `write_memory` 最多 128 个值，但 OpenOCD 实际的行长上限未核对。
8. Windows：进程组（`CREATE_NEW_PROCESS_GROUP`）和 `taskkill /T /F` 只编译过、未运行；进程用例只在 Unix 上运行。
9. 内在限制：
   - 位域写入是读-改-写，固件在两次访问之间修改同一窗口会被覆盖。
   - 8 字节写入是两次 32 位访问。
   - 读结构体时固件可能正在修改，会读到新旧混合的值。
   - 空闲端口是先探测再交给 OpenOCD，中间有极小的竞争窗口。

## 给主会话的集成请求

1. **integration lane**：
   - 在 `nodu-embedded/Cargo.toml` 加 `nodu-probe = { path = "../nodu-probe" }`（或在根 `[workspace.dependencies]` 登记），`[dev-dependencies]` 用 `features = ["mock"]`，测试里用 `MockOpenOcd` 加 `Session::attach`。
   - 启动参数沿用 `stlink.rs` 的 `Session::args`，但去掉末尾的 gdb/telnet/tcl 端口、`init` 和 `shutdown`。建议在 stlink.rs 抽出一个只含配置部分的函数，`Launch::validate` 会拒绝这些命令。
   - 会话期间持有探针锁。烧写、识别、复位前先 `close()`，结束后重新 `open()`，这就是“挂起 / 恢复”。
   - 遇到 `disconnected`、`timeout`、`processExited`（或 `broken()` 返回 `Some`）时重建会话。
2. **contracts.md 登记**：
   - 函数内静态变量语法。
   - listSymbols 的 `expression` 字段。
   - 本 crate 新增的错误码：`badElf` `badValue` `badFramebuffer` `commandRejected` `toolStart` `processExited` `noProbe` `probeBusy` `noTarget` `noPower` `disconnected` `timeout` `readFailed` `writeFailed` `badReply` `io`。
   - `readMemory` 的可读范围限制：RAM、Flash 和显式加入的外设区域。
   - §6.1 白名单的实际形态：增加了 `bindto 127.0.0.1` 和 `rtt polling_interval`。
3. **打包**：`scope-extension/resources/licenses/native-dependencies/manifest.json` 中的 `cargoLockSha256` 原本与快照里的 Cargo.lock 一致，现在因本 lane 和 font lane 的新 crate 不再一致，打包时 `readNativeLicenseBundle` 会报 “regenerate materials”。Cargo.lock 定稿后需要重新生成这份材料（新增 gimli、object、stable_deref_trait）。这不在本 lane 的范围内。

## 发现的范围外问题

- Nodu 自带的 SSD1306 外设驱动（`resources/peripherals/1.0.0/nodu_peripherals.c`）用页优先布局（`x + (y/8)*128`），帧存放在 `uint8_t *frame` 指针里，与 `ssd1306` 格式和“经指针读显存”兼容。但常见的中景园 OLED 驱动用 `OLED_GRAM[128][8]`（列优先，`[x][page]`），四种格式都对不上，图像会错乱。以后可以考虑在契约里增加 `ssd1306-col` 格式。
- 工作区里 `nodu-embedded` 没有按 rustfmt 格式化（`cargo fmt --check` 报 487 处差异）。没有 fmt 门禁，仅供参考，我没有动它。

## 续作：显存格式 `ssd1306-col`

### 做了什么
- 新增显存格式 `ssd1306-col`（`Format::Ssd1306Col`），按 contracts §1 定义：
  - 列优先 `GRAM[x][page]`，像素 `(x, y)` 在字节 `x * pages + y / 8` 的第 `y % 8` 位，最低位在上。
  - 高度须为 8 的倍数，字节数为 `width * height / 8`。
  - 解析、错误提示里的可用格式列表、`Frame::to_json` 的 `format` 字段都已同步。
- `Session::read_framebuffer` 现在可以直接读二维数组符号（如 `uint8_t OLED_GRAM[128][8]`），校验规则如下：
  - 总字节数必须正好等于 `width * height / 8`，例如 `[128][8]` 按 128×32 读会被拒绝，避免步长不符时静默解出乱码。
  - 元素为 1 字节时还核对维度：`ssd1306-col` 要求 `[width][pages]`，`ssd1306` 要求 `[pages][width]`。维度对调时报 `badFramebuffer` 并提示改用另一种格式；维度与宽高不符时提示应填的宽高。
  - 其他格式（`mono-hmsb`、`rgb565`）的二维数组只核对总字节数。
  - 一维数组仍按“至少 `byte_len()` 字节”校验；指针仍要求目标在 RAM 内。
  - 错误消息都带上符号的类型名，例如 `uint8_t[128][8]`。
- 我额外收紧了规则：二维数组必须正好一帧，并核对维度；指令原本只要求核对总字节数。这样做是因为如果字节数相同而维度不同，会解出错乱画面却不报错。需要放宽时，改 `session.rs` 里的 `check_array_shape` 即可。
- `README.md` 增加了各格式的字节与位布局表、两种 SSD1306 布局的等价说明和二维数组的校验规则；`lib.rs` 的模块说明已同步。

### 文件
- 修改：
  - `crates/nodu-probe/src/framebuffer.rs`
  - `crates/nodu-probe/src/session.rs`（新增 `check_array_shape`）
  - `crates/nodu-probe/src/lib.rs`
  - `crates/nodu-probe/README.md`
  - `crates/nodu-probe/tests/fixtures/probe_main.c`（增加 `uint8_t OLED_GRAM[128][8];`）
  - `crates/nodu-probe/src/tests/{support,framebuffer,session,fixture}.rs`
- 没有新增依赖，`Cargo.lock` 未因续作变化。

### 新增测试（4 个，共 39 个）
- `framebuffer::ssd1306_col_columns_map_to_pixels`：已知字节对应已知像素，包括 1×64 单列。与 `ssd1306` 用例是同一画面，PNG 的 `sha256` 也与之相同（`001af0ad…`）。
- `framebuffer::ssd1306_layouts_agree_on_the_same_picture`：在 128×64、128×32、96×16、72×40、1×8 上生成确定性随机画面，分别按页优先和列优先存放。两种格式解码出的位图和 `sha256` 一致，并验证把页优先数据按列优先解码会得到不同结果。
- `session::column_major_gram_array_matches_page_major_buffer`：手工构造的程序里含 `[128][8]`、`[128][4]`、`[8][128]` 三个数组，经假 OpenOCD 读取：
  - 列优先 `g_gram` 与页优先缓冲、`[8][128]` 数组得到同一 `sha256`。
  - 尺寸不符、维度对调、宽高不符各给出对应提示。
  - `[128][4]` 按 128×32 读取成功。
- `fixture::column_major_oled_gram_from_real_image`：用工具包 GCC 现编的 ELF 中 `OLED_GRAM` 的类型名为 `uint8_t[128][8]`，与 `g_fb` 存放同一画面时 `sha256` 一致；按 `ssd1306` 读取时提示改用 `ssd1306-col`。

### 运行过的验证
- `cd desktop/native && NODU_STM32_TOOLKIT_DEV=… cargo test -p nodu-probe`：39 passed，连续多次运行均通过，结束后没有残留进程。
- 不设 `NODU_STM32_TOOLKIT_DEV` 时：39 passed，6 个夹具用例打印跳过原因。
- `cargo clippy -p nodu-probe --all-targets`、`--features mock`、`--features mock --target x86_64-pc-windows-msvc`：0 警告。
- `cargo fmt -p nodu-probe --check`：通过。
- `cargo check --workspace`：通过（期间另一实现者在改 `nodu-embedded`，没有遇到报错）。

### 未验证与集成请求
- 未验证：没有在实板上读过列优先 GRAM。依据的是常见驱动的 `OLED_GRAM[x][page]` 写法和 contracts §1 的定义。
- integration 与 gui：`framebuffers[].format` 的校验与界面选项需要加入 `ssd1306-col`。`badFramebuffer` 的消息可以原样展示给用户，里面已经包含改用哪种格式或应填哪组宽高的提示。

## 续作 2：第一波评审 R-M3 与 R-L

公开 API 只有新增，现有签名没有改动。每一步改完都保证 crate 可编译；`cargo check --workspace --all-targets` 通过，integration 正在写的 `nodu-embedded` 照常编译，其 `--lib` 测试 93 个全部通过。

### 1. 表达式地址运算溢出（中）
- `expr.rs` 的地址运算全部改为带检查的运算，并以 32 位地址空间为上限（新增 `expr::ADDRESS_SPACE = 2^32`）：
  - 下标乘以元素大小（`index_offset`）、成员偏移和下标偏移的累加（`Cursor::advance`），只要结果达到 2^32 就报 `badExpression`，提示“超出 32 位地址范围”。长度未知的数组也走同一条检查。
  - `Plan::resolve` 中“指针值 + 偏移”改用 `checked_add`。超出 32 位或目标不在 `memory.ram` 内时报 `notInRam`，不会再回绕。例如 `0x20000010 + 0xfffffff0` 以前可能回绕成 `0x20000000`，现在被拒绝。
  - 宽度为 0、宽度超过 64 或位偏移超过 7 的位域，规划时报 `badExpression`。
- `write_scalar` 和 `read_expressions` 都经过 `plan_text` 加 `Plan::resolve`，所以写入受同样保护。测试断言这类表达式不会发出任何 `write_memory`，假内存也不变。
- 顺带排查了 crate 内其他由外部输入驱动的地址与长度运算，修正以下几处：
  - **`memory::covers` 的真实漏洞**：原来用 `saturating_add` 计算区间终点，地址接近 `u64::MAX` 时终点等于起点，于是被判为“已覆盖”。实测 `write_memory 0xffffffffffffffff 8 {0x1}` 能通过白名单。现在终点溢出一律判为不覆盖；`in_ram`、`can_read` 和 `write_memory` 白名单都随之修正。
  - **`tcl::check_command`**：`read_memory` 的整个范围必须不超出 2^32；`rtt setup` 的搜索范围必须在 RAM 内，否则报 `notInRam`；越界写入的报错消息里不再做可能溢出的加法。
  - **`value::encode_scalar`**：拒绝 0 字节或超过 16 字节的目标，拒绝与窗口大小不符的位域，原来这些情况会因切片越界而 panic。`decode_bits` 先检查位域宽度再计算窗口；`BitField::window` 改为饱和运算。
  - **`dwarf.rs`**：数组上下界相减、旧式位域偏移、`byte_size` 与 `bit_size` 的转换都改为饱和或带检查的运算，异常的调试信息不再导致 debug 构建 panic。
  - **`mock.rs`**：`read_memory` 数量超过 65536 或地址溢出时返回 OpenOCD 风格的错误文本；`write_memory` 的地址计算改为带检查的运算。
  - 其余地址运算（`session.rs`、`elf.rs`、`framebuffer.rs` 等）都在 u64 中进行且有上界，或已在前一轮用 `checked_add` 保护过。
- 新增用例：
  - **超大下标被拒绝**：`g_ptr[0x7fffffffffffffff]`、`g_wptr[0x3fffffffffffffff]`、`g_wptr[0x40000000]`、`g_tail[0xffffffff]`、`g_tail[0xdfffe600]`；夹具 ELF 上的 `g_table_ptr[0x7fffffffffffffff]`、`g_scale_ptr[0x7fffffffffffffff].raw`。
  - **回绕下标被拒绝**：`g_wptr[0x3ffffffc]` 和夹具 ELF 上的 `g_counter_ptr[0x3fffffff]` 返回 `notInRam`；手工构造 `offset = u64::MAX` 的 `Plan::Indirect` 也返回 `notInRam`。
  - 读与 `write_scalar` 都走过上述用例；另覆盖异常位域与异常成员偏移、`covers` 与白名单的溢出边界、`encode_scalar` 的尺寸守卫。

### 2. 子进程回收后仍 `killpg`（低）
- `OpenOcd::kill` 先检查子进程是否已被回收。已回收（自行退出）就直接返回，不发任何信号。
- 没有回收时，先对进程组发 SIGTERM，最多等 500 ms；仍未退出再发 SIGKILL，最后回收。在回收之前，进程号与进程组号不会被系统复用，因此信号只会发给自己的进程组。
- 再次调用 `kill` 或 `Drop` 时什么也不做。
- 代价：OpenOCD 正常退出后，如果还有它启动的子进程残留（真实 OpenOCD 不会这样），不再替它清理。README 已写明。
- 新增 `signals_only_before_reaping` 用例，在 `OpenOcd` 层计数发出的信号：
  - 正常 `shutdown` 后为 0 次，重复 `kill` 仍为 0；
  - 忽略 `shutdown` 时为 1 到 2 次，再次 `kill` 次数不变；
  - 启动即失败的进程为 0 次。
- 原“正常关闭后进程组（含孙进程）结束”的断言移到了忽略 `shutdown` 的路径：`stubborn_process_group_is_ended_on_close` 断言 OpenOCD 与孙进程都已结束。
- 修正了假 OpenOCD 的两个启动竞争：先启动孙进程、写入 pid 文件并设置故障，再开始监听端口（新增 `MockOpenOcd::bind_with_faults`）。连续运行时偶发的一次读 pid 文件失败因此消除。

### 3. `Launch` 的脚本来源（低）
- 新增 `Launch::validate_strict(scripts)` 和 `Session::open_strict(options, scripts)`，现有的 `validate` 和 `open` 不变。严格模式在普通校验之外要求：
  - 每个 `-s` 都等于给定的脚本目录（路径相同或规范化后相同），而且至少要有一个 `-s`；
  - `-f` 只能是 `interface/`、`target/`、`board/` 下单级的 `*.cfg` 相对名，不允许 `..`、绝对路径、子目录、`.tcl` 文件或以点开头的文件名；
  - 不接受 `-l`。
- 违反时报 `commandRejected`，在启动进程之前就拒绝。
- README 建议侧车使用 `open_strict`。新增 `strict_launch_accepts_only_toolkit_scripts` 用例；进程用例 `spawn_read_write_and_shut_down` 改为走 `open_strict` 的完整路径。

### 4. RTT 启动前校验（低）
- 新增 `Session::rtt_control_block(address)`：不停机地先读控制块头（24 字节），再读完整控制块，然后用 `rtt::check_control_block` 核对：
  - 标识为 `"SEGGER RTT"`；
  - 上行、下行通道各不超过 32 个，合计至少 1 个；
  - 控制块本身在 RAM 内；
  - 每个启用通道（大小大于 0）的缓冲区都在 RAM 内、不与控制块重叠，读写位置都小于缓冲区大小。
- 新增 `Session::rtt_open_at(options, control_block)`：先核对，再确认所选通道已启用，然后 `rtt setup <控制块地址> <控制块大小> "SEGGER RTT"`，让 OpenOCD 只在这一块里查找。不满足时报 `rttNotFound` 或 `notInRam`，而且不发出任何 `rtt` 命令。
- 原有的 `rtt_open`（扫描 RAM）保留，事先无法核对。另外它在 `rtt server start` 失败时会补发 `rtt stop`。
- 新增类型 `RttBuffer`、`RttControlBlock`，常量 `RTT_HEADER`、`RTT_DESCRIPTOR`、`MAX_RTT_CHANNELS`，函数 `control_block_channels`，并在 lib 中导出。
- 用例：
  - **合法控制块**：先读控制块，后发 `rtt setup 0x20000800 72 …`。
  - **8 种坏控制块**：无标识、缓冲区在 Flash、超出 RAM 末尾、地址回绕、写位置越界、读位置越界、缓冲区与控制块重叠、通道未启用。每种都返回对应错误，并且只发出过 `read_memory`。
  - **其他拒绝**：通道数异常（1000）时只读了控制块头；控制块地址在 Flash 或越过 RAM 末尾时拒绝。
  - **夹具 ELF**：`probe_aux.c` 新增 SEGGER 布局的 `_SEGGER_RTT`（2 个上行、1 个下行，其中第 2 个上行未启用）。按编译器布局（96 字节）核对缓冲区地址，`rtt_open_at` 成功；选未启用通道时报 `rttNotFound`；把缓冲区指针改到 Flash 后报 `notInRam`。
- README 新增“残余风险”一节：
  - Tcl 与 RTT 端口只绑定回环地址，但对本机其他进程开放：可以连上 Tcl 端口发 `halt`/`reset`，可以连上 RTT 端口注入下行数据；端口从探测到交给 OpenOCD 之间有被抢占的窗口。
  - RTT 下行写入的地址由固件里的控制块决定，这些写入不经过白名单；`rtt_open_at` 只在启动前核对一次，`rtt_open` 完全不核对。
  - 非严格模式下脚本路径不受约束，工具包自带的目标配置也会写 DBGMCU_CR。

### 文件
- 修改：
  - `crates/nodu-probe/src/{expr,memory,tcl,value,types,dwarf,openocd,session,rtt,mock,lib}.rs`
  - `src/tests/{model,tcl,session,rtt,process,fixture,support}.rs`
  - `tests/fixtures/probe_aux.c`
  - `README.md`
- 没有新增依赖，nodu-probe 的 `Cargo.toml` 未变。

### 运行过的验证
- 设置 `NODU_STM32_TOOLKIT_DEV` 后跑 `cargo test -p nodu-probe`：47 passed（原 39 个加新增 8 个），连续 6 次通过。
- 不设 `NODU_STM32_TOOLKIT_DEV`：47 passed，8 个夹具用例打印跳过原因。
- 测试结束后没有残留的假 OpenOCD 或 sleep 进程。
- `cargo clippy -p nodu-probe --all-targets`、`--features mock`、`--features mock --target x86_64-pc-windows-msvc`：0 警告。
- `cargo fmt -p nodu-probe --check`：通过。
- `cargo check --workspace --all-targets`：通过。
- `cargo test -p nodu-embedded --lib`：93 passed。

### 给 integration 的集成请求
- `observe.rs:100` 的 `Session::open` 改为 `Session::open_strict(options, &toolkit.openocd_scripts())`。
- `observe.rs:426-429` 在 `firmware.rtt_control_block()` 返回 `Some(block)` 时改用 `session.rtt_open_at(&options, block.start)`，返回 `None` 时再用 `rtt_open` 扫描。
- 侧车的 RTT 假内存用例（`observe.rs:1277` 一带）改用 `rtt_open_at` 后，假内存里要放一份完整、合法的控制块（缓冲区在 RAM 内、读写位置合法），否则会按预期返回 `rttNotFound`。

### 未验证
- RTT 控制块的校验规则按 SEGGER 布局（32 位目标，描述项 24 字节）编写，只用夹具编译出的布局核对过大小。firmware-kits 的 `nodu_rtt.c` 在源码注释和编译期检查里声明了同样的布局，但我没有编译它来核对。没有在实板上读过真实固件运行中的控制块。
- Windows 上进程组的处理仍只做了编译检查。
