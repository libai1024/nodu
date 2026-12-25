# firmware-kits 报告

## 做了什么

- **组件 `rtt`**（`App/nodu_rtt.c/.h`，F1/F4）：自行实现、与 SEGGER RTT 布局兼容的控制块，符号 `_SEGGER_RTT`（32 位上 72 字节：16 字节标识、上/下行通道数各 1、每通道 24 字节描述：名称、缓冲区、大小、写位置、读位置、标志）。上行缺省 1024 字节、下行 16 字节，可配。`nodu_rtt_init/write/write_str/read/available/printf`。写入不等待，满时按 `flags` 丢弃整条（skip）/截断（trim）/覆盖最旧（overwrite，SEGGER 的 block 按 trim 处理）；关中断只覆盖指针计算和至多 64 字节的复制。初始化先写全部字段，再从后往前写标识、第一个字节最后写，程序中不含完整标识字符串。`printf` 重定向：提供 newlib 的 `_write_r`（C 库自带的那份因此不链接），`syscalls.c` 的 `_write` 不改，可选“只 RTT”或“RTT + 串口”；只对 GCC 生效，Keil 仍走 `fputc`，Keil 生成器要求 `syscalls.c` 未改动这一点不受影响。编译期用负数组技巧检查控制块布局。
- **组件 `printf-lite`**（`App/nodu_printf.c/.h`）：`nodu_snprintf/vsnprintf/printf/vprintf` 与 `nodu_printf_set_output`。`%d %i %u %x %X %c %s %p %% %f %F`，`- 0 + 空格 #`、宽度/精度（含 `*`）、`hh h l ll z`。不用堆、不调 64 位除法库函数、不做浮点运算；`%f` 按 double 精确值逐位计算并五成双舍入（前 40 位小数精确，整数部分任意大，`DBL_MAX` 全 309 位）。缺省输出可选 `Board_DebugWrite` / `nodu_rtt_write` / 无。大数路径单独 `noinline`，栈按路径分开。
- **组件 `host-test`**（`tests/`）：独立的主机 CMake 工程（GCC/Clang；MSVC 配置时报错），依次尝试 `address,undefined` → `undefined` → `address`，降级或关闭时输出 `NODU_TEST_NOTICE` 并在结果行标明；`nodu_test.h`（构造函数注册、EXPECT/ASSERT、INT/UINT/STR/MEM/NEAR、失败定位，`-fmacro-prefix-map` 使路径相对工程根）；运行器输出 `NODU_TEST_BEGIN/START/FAIL/NODU_TEST <名> ok|fail <ms>/END`，支持名称片段过滤与 `--list`；`tests/sources.cmake` 列出要加入的 `App/` 文件，主机构建定义 `NODU_HOST_TEST`；示例用例。
- **组件 `clock-hse72`**（F1，`Board/board_clock.c/.h`）：HSE 8 MHz × 9 = 72 MHz；上电 HSE 超时回退 HSI/2×16 = 64 MHz（HSI 经 PLL 最高频率）；成功后开 CSS，运行中失效由硬件切 HSI 8 MHz，`HAL_RCC_CSSCallback`（NMI 中）只更新 `SystemCoreClock` 与 SysTick，不等待振荡器；`Board_ClockSource()/Board_ClockSourceName()/Board_ClockChanged()`。清单 `edits` 把模板原样的 `NMI_Handler` 死循环改为调用 `HAL_RCC_NMI_IRQHandler()`，已改过时提示手动修改。
- **板卡包** `bluepill-f103c8`、`lckfb-dkx-f103c8`（各 `board.json` + `Board/board.h、board_clock.c/.h、board_uart.c`），时钟用与 clock-hse72 相同的文件（测试检查不漂移）。
- **`components/manifest.json`** 与 **`docs/stm32-components.md`**（格式说明、安装规则建议、各组件用法、主机测试输出协议、实测体积表、未验证项）。
- **测试** `desktop/scripts/stm32-components.test.cjs`。

## 新增文件（全部为新建，未修改任何已有文件）

- `desktop/scope-extension/resources/stm32/components/manifest.json`
- `.../components/rtt/1/App/nodu_rtt.c`、`nodu_rtt.h`
- `.../components/printf-lite/1/App/nodu_printf.c`、`nodu_printf.h`
- `.../components/host-test/1/tests/CMakeLists.txt`、`sources.cmake`、`nodu_test.h`、`nodu_test_main.c`、`test_example.c`
- `.../components/clock-hse72/1/Board/board_clock.c`、`board_clock.h`
- `.../boards/bluepill-f103c8/1/board.json`、`Board/board.h`、`Board/board_clock.c`、`Board/board_clock.h`、`Board/board_uart.c`
- `.../boards/lckfb-dkx-f103c8/1/`（同上五个文件）
- `desktop/scripts/stm32-components.test.cjs`
- `docs/stm32-components.md`

已核对：现有板卡包与快照 `refs/nodu/snapshots/2026-12-06-pre-field-feedback` 逐字节一致。

## 验证（真实运行）

- `cd desktop && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scripts/stm32-components.test.cjs`（临时 `NODU_DACIR_HOME`/`NODU_EMBEDDED_HOME`）：**12/12 通过**，约 30–50 s。覆盖：
  - 清单格式（字段、占位符声明与使用一一对应、目标路径安全且不重叠、组件目录无清单外文件、SPDX、LF）；新板卡包事实字段与来源日期。
  - 主机测试（Apple clang 21，ASan+UBSan）：21 个用例全部通过——RTT 字段偏移（按指针宽度公式）与标识、首次写入自动初始化、上行回绕 200 轮、skip/trim/block/overwrite 满缓冲、下行读取与回绕、损坏偏移防护、`nodu_rtt_printf` 经 printf-lite；printf-lite 与主机 libc 逐例对照（各整数类型极值、负数、0、宽度/精度/标志、空串、`%p`、`%f` 舍入与大数/极小数、inf、截断与返回值、不支持的写法原样保留、可替换输出与分段）。脚手架：故意失败用例报告两条带 `tests/test_zz_deliberate.c:8/9` 的失败、fatal 断言终止本用例、后续用例继续、退出码 1、名称过滤；ASan 抓到堆越界（无结果行、无 END、stderr 有报告）；`-DNODU_TEST_SANITIZE=OFF` 输出 NOTICE 且 `sanitizers=none`。
  - 真实 Arm GCC 14.2 经暂存侧车 `resources/bin/darwin-arm64/nodu-embedded`：F103（generic-f103c8）与 F407（chip-f407zg）加入全部适用组件，三组可选项各编译一次，**零警告**；`_SEGGER_RTT` 72 字节在 .bss、`firmware.bin` 不含标识字符串、`_write_r` 来源随 `stdout` 选项切换（map 中 `libc_a-writer.o` 有/无）、未链入 `_printf_float`、`compile_commands` 含组件且不含 `tests/`；目标编译器下的精确偏移（24/48/72 等）。两块新板卡的 uart-hello 与 blink 工程零警告编译，LED 有效电平、`HSE_VALUE 8000000U`、clock 文件一致；NMI 修改后 `HAL_RCC_CSSCallback` 才被链接。
  - 体积（F103，Flash text+data，Debug/Release）：基线 3160/2704；newlib printf 7044/6576；newlib + printfFloat 17576/17104；nodu_printf（含 %f）6760/5824；nodu_printf 关 %f 5152/4348。
- 另做的核对：一次性脚本确认暂存侧车会报告 `App/` 中的 `-Wall -Wextra` 警告（零警告断言有效）；用暂存侧车 `catalog` 确认所有板卡都不提供 blink、`generic-f103c8` 的 blink 仍被 `needLed` 拒绝；`-fstack-usage` 测得栈占用（写入文档）；printf-lite 对 macOS libc 做了 40 万例随机对照，精度 ≤ 40 时 0 差异（临时程序，已删除）。
- 相邻现有测试：`cd desktop/native && cargo test -p nodu-embedded --lib` **76/76 通过**（含 `catalog::tests::shipped_packs_load_and_list`）；`node --test scope-extension/test/stm32-catalog.cjs` 通过。`scripts/stm32-host.test.cjs` 没有整体运行（其中含 `flash` RPC 调用，按规则不在本 lane 运行），用 `--test-name-pattern` 只跑 LED 子用例时被过滤为空，改用上述 catalog 脚本核对了同一不变量。

## 未完成或未验证

- 实板：RTT 经 OpenOCD/probe-rs/J-Link 的实际收发、HSE 不起振与运行中 CSS 回退、两块核心板实物，均未验证（按规则不访问实板；已在 manual-todo 范围内）。
- 立创·地阔星的**晶振频率未核对**：官方文档只标“高速晶振”，开源工程页的原理图读取被拦截；官方教程以标准库默认 72 MHz（HSE×9）运行，第三方复刻文章称 8 MHz。`clock.verified` 为 `null`，按 8 MHz 配置并在 note 中说明。其余事实（LED PC13 高电平点亮、USART1 PA9/PA10 外接 USB-TTL、BOOT 跳线、SWD 口）来自官方文档/原理图片段。BluePill 全部事实来自 VCC-GND 原始原理图与 stm32-base.org（板子本身无品牌，各家仿制品可能有差异）。
- 两块新板的 LED 已核对，但 **`templates` 未列出 `blink`**：现有 Rust 测试 `shipped_packs_load_and_list` 与 `stm32-host.test.cjs` 断言任何板卡都不提供 blink，加入会使 core-build 的验证失败。
- Keil AC5/AC6 编译组件未验证（本机无 Keil）；源码按 C99 写，Keil 下 stdout 重定向不生效。
- Windows/Linux 上的主机测试、MSVC 拒绝路径、`nodu_test_main.c` 的 Windows 计时分支未运行。
- `addComponent` 的“未修改才覆盖”“CRLF 保留”等规则只在文档中定义，测试里的安装函数是最小实现。

## 集成请求

1. **integration（`listComponents`/`addComponent`）**：按 `docs/stm32-components.md`「清单格式」「安装规则」实现：`families` 对芯片 family；组件级与 enum 值级 `requires`；`integer`→十进制、`boolean`→`1/0`、`enum`→`values[].text`，未知键/越界拒绝；替换后残留 `{{[A-Z][A-Z0-9_]*}}` 视为清单错误；目标已存在时以 `nodu.lock.json` 的 `template.files[target]` 或组件记录的摘要判断是否未改，未改才覆盖，否则 `keepModified` 并写 `.nodu/components/<id>/<target>`；`edits` 按 find 恰好一次才替换（CRLF 视为 LF）、已含 replace 为 `current`、否则 `manual` + `note`；锁文件建议 `components.<id> = {version, options, files:{path: sha256}}`。`manifest` 字段为 JSON Merge Patch（现有组件均为空）。可直接复用 `stm32-components.test.cjs` 中的 `install()` 作为对照。
2. **integration（`test` 方法）**：`cmake -S tests -B build/host-test`（工具包 cmake + ninja，主机编译器），运行 `build/host-test/nodu_tests [filter]`，按文档协议解析；有 `START` 无结果行的用例记失败（崩溃）；`sanitizers` 取 `NODU_TEST_BEGIN` 行；没有 `tests/CMakeLists.txt` 或配置失败（无主机编译器、`NODU_TEST_NOTICE` FATAL）时返回 `unavailable`。`build/` 已在输入摘要的排除目录中。
3. **integration / probe（RTT）**：优先从 ELF 取 `_SEGGER_RTT` 地址，找不到再扫描 RAM 的 `"SEGGER RTT"`；通道 0 名为 `Terminal`；向下行写入时先写数据再更新 `write`。
4. **主会话 / core-build（`templates/common/Core/Src/{{SERIES_LOWER}}_it.c`）**：建议 `NMI_Handler` 改为调用 `HAL_RCC_NMI_IRQHandler()`（CSS 未开启时只检查标志，无副作用），新板卡包的运行中回退才完整。改动后需同步 `clock-hse72` 的 `edits.find`，以及测试中对 `action: 'edit'` 的断言。
5. **主会话**：放宽 `catalog.rs` 的 `shipped_packs_load_and_list` 与 `stm32-host.test.cjs` 的 “unknown LED is hidden” 断言（只要求无已核对 LED 的板卡不提供 blink），然后在两块新板的 `board.json` `templates` 中加入 `"blink"`。
6. **gui**：板卡包的 `clock.note`、`boot.verified`、`sources[].url/checked` 为新增的可展示字段（读取方忽略未知字段，不影响现有逻辑）。

## 范围外发现

- `generic-f103c8` 与 `chip-f103c8` 的 `Board_DebugWrite` 忽略 `HAL_UART_Transmit` 失败并返回全部长度，而 `dacir-f103-72mhz` 返回实际发送数，行为不一致（新板卡包沿用 generic 的版本）。
- core-build 已在工作区改动 `templates/common`（nodu.cmake v2 等）；最后一次全量运行时组件在新的构建文件下同样零警告通过。

## 续作（2026-12-07）

### 做了什么

1. **clock-hse72 的 `edits` 与新模板同步**：
   - `manifest.json` 的 edit 新增可选字段 `present: "HAL_RCC_NMI_IRQHandler();"`，文件已含这段文本即为 `current`。缺省时仍用 `replace` 判断。
   - `replace` 改成与新模板 `NMI_Handler` 一段逐字相同（含注释行）。`find` 仍是旧的死循环原文，所以老工程改写后与新工程一致。
   - `note` 补充说明新模板已是所需写法。
   - 文档“文本修改”一节写明 `present` 的语义，并规定写回时 CRLF 文件保持 CRLF。
2. **两块新板提供 `blink`**：`bluepill-f103c8`、`lckfb-dkx-f103c8` 的 `templates` 加入 `"blink"`；`clock.note` 改为“NMI_Handler 已调用 HAL_RCC_NMI_IRQHandler()”的表述。
3. **测试 `desktop/scripts/stm32-components.test.cjs`**（11 → 13 项）：
   - 新增不依赖工具包的用例“clock-hse72 NMI edit”，直接读取当前模板，检查五种情况：
     - 新模板：`current`，文件不变。
     - 由新模板反推的旧原文：`edit`，改写后与新模板逐字相同；再执行一次为 `current`。
     - CRLF 旧文件：`edit`，结果保持 CRLF。
     - 自定义过的 `NMI_Handler`、锚点重复：`manual`，文件不动。
     - 文件缺失：`manual`。
   - kit-f103：新建工程加入组件为 `current`。随后把 `NMI_Handler` 改回旧死循环模拟老工程，编译零警告，且 `HAL_RCC_CSSCallback` 未被链接；加入组件为 `edit`，文件与新模板一致，再编译零警告，`HAL_RCC_CSSCallback` 为强定义 `T`。
   - 板卡包：目录中两块板都提供 `blink/empty/uart-hello`。uart-hello 与 blink 工程均为 `current`，零警告编译，`NMI_Handler` 与板卡的 `HAL_RCC_CSSCallback` 都被链接。blink 工程额外检查 `LED0_GPIO_PORT GPIOC`、`LED0_PIN GPIO_PIN_13`，以及 ON/OFF 电平：BluePill 低电平点亮，地阔星高电平点亮。
   - 格式检查：`present` 必须包含在 `replace` 中，且不能出现在 `find` 中；有已核对 LED 的新板必须提供 blink。
   - 每次运行打印所用侧车、`nodu.json` 的 schema 和构建文件版本。
4. **文档**：
   - NMI 一节分别说明新工程、老工程、未改时的后果。
   - 删除“暂时没有列出闪烁模板”。
   - 测试说明补上老工程与 blink 的覆盖。
   - 体积表换成 12-07 的实测值：各行比 12-06 多约 30 字节，原因是模板的 NMI 调用；相对基线的增量不变。

### 修改的文件（均在原范围内）

- `desktop/scope-extension/resources/stm32/components/manifest.json`
- `desktop/scope-extension/resources/stm32/boards/bluepill-f103c8/1/board.json`
- `desktop/scope-extension/resources/stm32/boards/lckfb-dkx-f103c8/1/board.json`
- `desktop/scripts/stm32-components.test.cjs`
- `docs/stm32-components.md`

### 验证（真实运行）

- **已暂存侧车（缺省）**：`cd desktop && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scripts/stm32-components.test.cjs`，使用临时 `NODU_DACIR_HOME`/`NODU_EMBEDDED_HOME`，**13/13 通过**。诊断行：`sidecar scope-extension/resources/bin/darwin-arm64/nodu-embedded, nodu.json schema 1, build files 2`。
- **新编译的侧车**：
  - 先 `cd desktop/native && cargo build -p nodu-embedded` 成功。
  - 再用 `NODU_EMBEDDED_BIN="$PWD/native/target/debug/nodu-embedded"` 跑同一命令：**13/13 通过**。诊断行：`sidecar native/target/debug/nodu-embedded, nodu.json schema 2, build files 2`。
- **两次运行的体积结果完全相同**（F103 Flash，字节）：

  | 程序 | Debug | Release |
  | --- | --- | --- |
  | 基线 | 3200 | 2732 |
  | newlib printf | 7088 | 6608 |
  | newlib printf + printfFloat | 17616 | 17136 |
  | nodu_printf（含 %f） | 6800 | 5852 |
  | nodu_printf（关 %f） | 5192 | 4376 |

- **相邻测试**：`cargo test -p nodu-embedded --lib catalog` 4/4 通过，含 core-build 新增的 `blink_is_offered_only_with_a_verified_led`；`node --test scope-extension/test/stm32-catalog.cjs` 通过。
- **目录核对**：用两种侧车各查询一次 `catalog`，提供 blink 的只有这两块新板，没有已核对 LED 的板卡里提供 blink 的为 0 块；`generic-f103c8` 用 blink 创建仍被 `needLed` 拒绝。

### 集成请求（新增）

- **`desktop/scripts/stm32-host.test.cjs` 第 34 行**（不在本 lane 范围）仍断言“所有板卡都不提供 blink”：`c.boards.every(b => !b.templates.some(t => t.id === 'blink'))`。两块新板加入 blink 后，这一子用例会失败，两种侧车都一样。建议放宽为只检查没有已核对 LED 的板卡，与 `catalog.rs` 的新断言一致：`c.boards.filter(b => !b.led).every(...)`。同一子用例的第二个断言（`generic-f103c8` 的 blink 被 `needLed` 拒绝）仍成立。按规则本 lane 未运行该文件（其中含 `flash` RPC），上面的结论来自对两种侧车的 `catalog` 直接查询。

### 仍未验证

与前文相同：实板 RTT、时钟回退、核心板实物（地阔星晶振频率）、Keil AC5/AC6、Windows/Linux 上的主机测试。
