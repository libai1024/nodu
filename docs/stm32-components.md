# STM32 固件组件与板卡包

Nodu 随应用提供几个可以加到 STM32 HAL 工程里的固件组件，以及常见 F103C8T6 核心板的板卡包。组件是普通的 C 源文件，加入工程后归你所有，可以直接修改。

| 组件 | 加入的文件 | 系列 | 用途 |
| --- | --- | --- | --- |
| `rtt` | `App/nodu_rtt.c`、`App/nodu_rtt.h` | F1、F4 | 经 SWD 不停机收发日志与指令，不占串口；可把 `printf` 改发到 RTT |
| `printf-lite` | `App/nodu_printf.c`、`App/nodu_printf.h` | F1、F4 | 不用堆的 `nodu_printf` / `nodu_snprintf`，`%f` 精确舍入，比 newlib 的 `printf` + `%f` 小约 11 KB |
| `host-test` | `tests/` 目录 | F1、F4 | 用电脑上的编译器跑单元测试，默认带 AddressSanitizer 与 UndefinedBehaviorSanitizer |
| `clock-hse72` | `Board/board_clock.c`、`Board/board_clock.h` | F1 | 8 MHz 晶振 × 9 = 72 MHz，晶振失效时回退内部时钟 |

资源位置：`desktop/scope-extension/resources/stm32/components/`，清单为其中的 `manifest.json`（格式见[清单格式](#清单格式)）。

> 状态：组件文件、清单与板卡包已就绪并经真实编译验证；添加入口（侧车 `addComponent`、界面、`nodu component add`）与 `nodu test` 由后续集成接入，在此之前可以按清单手动复制文件并替换占位符。

## rtt：RTT 日志通道

RTT 是一块放在 RAM 里的环形缓冲区，调试器经 SWD 直接读写这块内存，CPU 不停机，也不需要串口线。Nodu 的实现自行编写，控制块布局与 SEGGER RTT 相同，按这一布局工作的工具（Nodu、OpenOCD 的 `rtt` 命令、probe-rs、J-Link RTT Viewer）都可以使用。经调试器的实际收发尚未在实板上验证。

```c
#include "nodu_rtt.h"

int main(void)
{
    HAL_Init();
    SystemClock_Config();
    nodu_rtt_init();                     /* 可省略：第一次读写时自动初始化 */
    nodu_rtt_write_str("启动\r\n");
    nodu_rtt_printf("温度 %d\r\n", 25);

    char command[16];
    while (1)
    {
        unsigned n = nodu_rtt_read(command, sizeof command);   /* 电脑发来的数据，没有时返回 0 */
        /* ... */
    }
}
```

| 接口 | 说明 |
| --- | --- |
| `nodu_rtt_init()` | 初始化控制块；重复调用无效果 |
| `nodu_rtt_write(data, len)` / `nodu_rtt_write_str(text)` | 写上行通道，不等待，返回实际写入的字节数；可在中断中调用 |
| `nodu_rtt_read(data, len)` / `nodu_rtt_available()` | 读下行通道，不等待 |
| `nodu_rtt_printf(format, ...)` | 格式化后写入，一次最多 127 字节（`NODU_RTT_PRINTF_BUFFER`） |

可选项（加组件时选择，写进 `nodu_rtt.h` 的宏，之后也可以直接改宏）：

| 选项 | 宏 | 缺省 | 说明 |
| --- | --- | --- | --- |
| `upSize` | `NODU_RTT_UP_SIZE` | 1024 | 上行缓冲字节数（16–16384），占同样大小的 RAM |
| `downSize` | `NODU_RTT_DOWN_SIZE` | 16 | 下行缓冲字节数（4–4096） |
| `mode` | `NODU_RTT_MODE` | `skip` | 缓冲区满时：`skip` 丢弃放不下的整条；`trim` 写入放得下的部分；`overwrite` 覆盖最旧的数据 |
| `stdout` | `NODU_RTT_STDOUT` | `off` | `printf`/`puts`：`off` 不改动；`rtt` 只发到 RTT；`both` 同时发到 RTT 与串口 |
| `printf` | `NODU_RTT_PRINTF` | `libc` | `nodu_rtt_printf` 用 C 库 `vsnprintf`，或 `lite`（需要 printf-lite 组件） |

要点：

- 控制块的符号是 `_SEGGER_RTT`（32 位芯片上 72 字节）：16 字节标识 `"SEGGER RTT"`、上行/下行通道数（各 1），然后每个通道 24 字节：名称指针、缓冲区指针、大小、写位置、读位置、标志。通道名为 `Terminal`。
- 初始化时先写好全部字段，最后从后往前写标识、第一个字节最后写入；电脑扫描 RAM 时，看到完整标识就意味着控制块已经可用。程序里没有完整的标识字符串，Flash 里的常量不会被误认成控制块。
- 关中断只覆盖指针计算和一段复制，每段最多 64 字节（`NODU_RTT_LOCKED_CHUNK`）。超过 64 字节的数据分段写入，段之间可能插进中断里写的内容。
- 模式写在通道的 `flags` 里，调试工具可以运行时修改。SEGGER 的“等待电脑读取”（2）按 `trim` 处理，写入从不等待。`overwrite` 会由板子移动读位置，电脑正在读取时可能读到错位的内容，适合“断开调试器时保留最近的日志”。
- `stdout` 选项的做法：组件提供 newlib 的 `_write_r`，于是 C 库自带的那份不再链接；`Core/Src/syscalls.c` 中的 `_write` 原样保留，`both` 模式和其他文件号仍交给它。因此不需要修改 `syscalls.c`，Keil 工程检查（要求 `syscalls.c` 未改动）也不受影响。这个选项只对 GCC 构建生效；Keil 使用 Arm C 库，`printf` 仍经 `fputc` 走串口。

## printf-lite：轻量 printf

```c
#include "nodu_printf.h"

char line[32];
nodu_snprintf(line, sizeof line, "%.1f℃", temperature);   /* 与 snprintf 相同的截断与返回值规则 */
nodu_printf("t=%lu v=%.3f\r\n", (unsigned long)HAL_GetTick(), voltage);
```

- 支持 `%d %i %u %x %X %c %s %p %% %f %F`，标志 `- 0 + 空格 #`，宽度与精度（数字或 `*`），长度 `hh h l ll z`。其他写法（`%e`、`%g`、`%o`、`%n`、`%L` 等）原样输出，并且**不读取对应参数**，其后的参数会错位，不要混用。
- 不使用堆，不调用 64 位除法库函数，也不做浮点运算：`%f` 按 double 的精确值逐位计算，按“四舍六入五成双”舍入，结果与 C 库一致。前 40 位小数精确计算，更多位补 0（`NODU_PRINTF_FLOAT_DIGITS`）。整数部分不受大小限制（`%f` 打印 `DBL_MAX` 得到全部 309 位）。
- `NaN` 输出 `nan`，不带符号；无穷大输出 `inf` / `-inf`。`%p` 输出 `0x` 加十六进制，空指针为 `0x0`。
- 栈占用（Cortex-M3、`-Os`，按 `-fstack-usage` 沿调用链累加）：`nodu_snprintf` 输出整数约 240 字节，含 `%f` 约 320 字节，整数部分 ≥ 2^64 的 `%f` 约 510 字节；`nodu_printf` 先在栈上攒 64 字节（`NODU_PRINTF_CHUNK`）再交给输出函数，各多约 64 字节。
- 输出函数：`output` 选项决定缺省输出——`board` 调用 `Board_DebugWrite`（Nodu 工程的调试串口），`rtt` 调用 `nodu_rtt_write`（需要 rtt 组件），`none` 不输出。随时可以用 `nodu_printf_set_output(fn)` 替换，`fn` 的原型为 `void fn(const char *data, size_t len)`。从 CubeMX 导入、没有 `Board_DebugWrite` 的工程请选 `none` 再设置自己的输出函数。
- `float` 选项关掉 `%f` 后约小 1.5 KB，`%f` 原样输出，参数照常跳过。它与 `nodu.json` 的 `build.printfFloat` 无关：后者控制 newlib `printf` 的 `%f`。
- 不替换标准库的 `printf`。想让已有代码改用它，在自己的头文件里 `#define printf nodu_printf`。

### 与 newlib printf 的体积对比

2026-12-07 实测（模板的 `NMI_Handler` 改为调用 `HAL_RCC_NMI_IRQHandler()` 之后，各行比 12-06 多约 30 字节，增量不变）：Arm GNU Toolchain 14.2.rel1、newlib-nano、STM32F103C8（`chip-f103c8` 板卡包、空工程模板），已暂存的侧车与新编译的侧车结果相同。主循环每秒输出一行 `"t=%d v=%f\r\n"`，所有输出都经 `Board_DebugWrite`。数值为 Flash 占用（text + data，字节），括号内为相对基线的增量。测试 `desktop/scripts/stm32-components.test.cjs` 每次运行都会重新测量并打印这张表。

| 程序 | Debug（`-Og`） | Release（`-Os`） | 静态 RAM（Release） |
| --- | --- | --- | --- |
| 基线：只调用 `Board_DebugWrite` | 3200 | 2732 | 2656 |
| newlib `printf`，`printfFloat: false`（`%f` 不输出） | 7088（+3888） | 6608（+3876） | 3088 |
| newlib `printf`，`printfFloat: true` | 17616（+14416） | 17136（+14404） | 3456 |
| `nodu_printf`，含 `%f` | 6800（+3600） | 5852（+3120） | 2672 |
| `nodu_printf`，关闭 `%f` | 5192（+1992） | 4376（+1644） | 2672 |

需要 `%f` 时，`nodu_printf` 的增量约为 newlib 的四分之一（F103C8 的 64 KB Flash 中省下约 11 KB），并且比不带 `%f` 的 newlib `printf` 还小。

## host-test：主机单元测试

加入 `tests/` 目录后，与硬件无关的代码（滤波、协议解析、状态机、换算）可以在电脑上编译运行，几秒内得到结果。集成后可在 Nodu 中运行“主机测试”（`nodu test`）；现在可在工程根目录执行：

```sh
cmake -S tests -B build/host-test
cmake --build build/host-test
build/host-test/nodu_tests            # 可加名称片段，只运行名称包含它的用例
```

需要电脑上装有 clang 或 gcc（macOS：`xcode-select --install`）。MSVC 不支持，配置时报错。

写用例：在 `tests/` 下新建 `test_xxx.c`（`tests/` 下的所有 `.c` 都参与编译）：

```c
#include "nodu_test.h"
#include "filter.h"

NODU_TEST(filter_average)
{
    NODU_EXPECT_EQ_INT(filter_average(2, 4), 3);
    NODU_ASSERT_EQ_STR(filter_name(), "avg");
}
```

| 断言 | 说明 |
| --- | --- |
| `NODU_EXPECT(cond)` / `NODU_ASSERT(cond)` | 条件成立 |
| `..._EQ_INT(a, b)` / `..._EQ_UINT(a, b)` | 按 `long long` / `unsigned long long` 比较 |
| `..._EQ_STR(a, b)` | 字符串相等（`NULL` 只等于 `NULL`） |
| `..._EQ_MEM(a, b, n)` | 前 `n` 字节相等，失败时给出第一个不同的字节 |
| `..._NEAR(a, b, tol)` | 浮点数相差不超过 `tol` |
| `NODU_FAIL(message)` | 直接失败 |

`EXPECT` 失败后继续执行本用例，`ASSERT` 失败后立即结束本用例；其他用例不受影响。

把 `App/` 中的源文件加入主机构建：在 `tests/sources.cmake` 的 `NODU_TEST_SOURCES` 中逐行列出路径（相对工程根目录，例如 `App/filter.c`）。只列与硬件无关的文件：不包含 `main.h` 与 HAL 头文件、不直接访问寄存器。被测代码需要的硬件函数可以在 `tests/` 里写一个假的实现。主机构建定义了宏 `NODU_HOST_TEST`，源文件可以用 `#ifdef NODU_HOST_TEST` 区分；`App/` 与 `tests/` 已在头文件路径中，另需的目录和宏写在 `NODU_TEST_INCLUDE_DIRS`、`NODU_TEST_DEFINES`。rtt 与 printf-lite 组件的源文件可以直接加入主机构建。

固件构建只编译 `Core/Src`、`Board`、`App` 等目录，不会编译 `tests/`。

### 检查器

配置时依次尝试 `-fsanitize=address,undefined`、`undefined`、`address`，使用第一个能编译并链接的组合；UndefinedBehaviorSanitizer 发现问题即终止（`-fno-sanitize-recover=undefined`）。没有使用完整组合时，CMake 输出一行 `NODU_TEST_NOTICE ...` 说明实际使用的检查器，运行结果的 `NODU_TEST_BEGIN` 行也会标明。`-DNODU_TEST_SANITIZE=OFF` 关闭检查器。

### 输出格式

`nodu_tests` 的标准输出每行一条记录，供 Nodu、命令行与 AI 工具解析：

```
NODU_TEST_BEGIN <用例数> sanitizers=<address,undefined | undefined | address | none>
NODU_TEST_START <名称>
NODU_TEST_FAIL <名称> <文件>:<行>: <消息>
NODU_TEST <名称> ok|fail <毫秒>
NODU_TEST_END total=<总数> passed=<通过> failed=<失败>
```

- 名称是 C 标识符；用例按源文件路径、行号排序运行。
- `NODU_TEST_START` 与结果行之间的其他输出是用例自己打印的内容。一个用例可以有多条 `NODU_TEST_FAIL`；文件路径相对工程根目录（编译器支持 `-fmacro-prefix-map` 时）。消息中的换行等控制字符写成 `\n`、`\xHH`，保证一条记录一行。
- 毫秒数保留三位小数。
- 用例崩溃（例如 AddressSanitizer 发现越界）时，进程立即结束：最后一个 `NODU_TEST_START` 没有对应的结果行，也没有 `NODU_TEST_END`，检查器的报告在标准错误中。解析方应把这个用例记为失败。
- 退出码：0 全部通过；1 有用例失败；2 参数错误；崩溃时为检查器或系统给出的非零值。
- `nodu_tests --list` 每行输出 `NODU_TEST_CASE <名称> <文件>:<行>`，不运行用例。

## clock-hse72：HSE 72 MHz 时钟（STM32F103）

替换工程的 `Board/board_clock.c`，新增 `Board/board_clock.h`：

| 情况 | 系统时钟 | `Board_ClockSource()` |
| --- | --- | --- |
| 正常 | HSE 8 MHz × 9 = 72 MHz（APB1 36 MHz，APB2 72 MHz） | `BOARD_CLOCK_HSE_72MHZ` |
| 上电时晶振在 `HSE_STARTUP_TIMEOUT`（默认 100 ms）内没有起振 | HSI 8 MHz ÷ 2 × 16 = 64 MHz | `BOARD_CLOCK_HSI_64MHZ` |
| 运行中晶振失效（时钟安全系统 CSS） | HSI 8 MHz | `BOARD_CLOCK_HSI_8MHZ` |

- 上电回退选 64 MHz：这是 HSI 经 PLL 能达到的最高频率，程序只慢约 11%；USB 需要 48 MHz，回退后不可用。
- 运行中回退停在 8 MHz：硬件已经关掉 HSE 和 PLL，并在 NMI 中通知软件。重新锁定 PLL 要等待，而 NMI 中 SysTick 不走、HAL 的超时判断失效，所以这里不等待任何振荡器，只更新 `SystemCoreClock` 并重设 SysTick，`HAL_Delay`、`HAL_GetTick` 仍按毫秒计时。
- 串口等外设的分频按原来的总线频率算好，回退后波特率不对。主循环里检查 `Board_ClockChanged()`，返回 1 时重新初始化，例如 `Board_DebugUartInit(BOARD_DEBUG_BAUD);`。
- `Board_ClockSourceName()` 返回可打印的说明，例如 `"HSE 72 MHz"`。

**NMI 的衔接**：CSS 检测到失效时产生 NMI，`Core/Src/stm32f1xx_it.c` 的 `NMI_Handler` 必须调用 `HAL_RCC_NMI_IRQHandler()`，由它清除 CSS 标志并调用 `Board/board_clock.c` 的 `HAL_RCC_CSSCallback`：

```c
void NMI_Handler(void)
{
    HAL_RCC_NMI_IRQHandler();
}
```

- 现在新建的工程，模板已经是这种写法（没有开启 CSS 时只检查标志后返回），加入组件时结果为“已是所需写法”。
- 较早建的工程，`NMI_Handler` 是死循环 `while (1) { }`。加入组件时，若它还是模板原样，会被改成上面的写法（与新模板逐字相同，保留文件原来的换行风格）；已经改过的，不动它，安装结果提示手动修改。
- 没有改时，晶振在运行中失效会停在 `NMI_Handler`（不开 CSS 时 CPU 失去时钟，同样停止运行），开启独立看门狗时会复位并在上电时回退到 64 MHz。

使用前提：板上是 8 MHz 晶振，`Core/Inc/stm32f1xx_hal_conf.h` 中 `HSE_VALUE` 为 `8000000U`。组件不修改 `nodu.json`，界面上显示的板卡时钟仍来自板卡包。

## F103C8T6 核心板的板卡包

两个板卡包都使用与 clock-hse72 相同的 `Board/board_clock.c`（72 MHz，回退 HSI），调试串口为 USART1（TX = PA9，RX = PA10，115200）。

| 板卡包 | 晶振 | 用户 LED | BOOT | 调试串口 | 下载 |
| --- | --- | --- | --- | --- | --- |
| `bluepill-f103c8` Blue Pill（蓝色小板） | 8 MHz（已核对） | PC13，低电平点亮（已核对） | BOOT0、BOOT1 跳线（已核对） | 外接 USB 转 TTL；板上 USB 口接 PA11/PA12，不是串口 | 4 针 SWD 排针 |
| `lckfb-dkx-f103c8` 立创·地阔星 | 按 8 MHz 配置（**未核对**） | PC13（丝印 C13），高电平点亮（已核对） | BT0、BT1 跳线（已核对） | 外接 USB 转 TTL 模块；Type-C 口用于供电与 USB | 4 针 SWD 口（3V3 DIO CLK GND） |

来源（2026-12-06 核对，记录在各自 `board.json` 的 `sources` 与 `verified` 字段）：

- Blue Pill：VCC-GND 源地工作室的原始原理图（2016/1/26，stm32-base.org 收录）：Y2 8MHz、D1 经 510 Ω 接在 3.3 V 与 PC13 之间、BOOT0/BOOT1 各经 100 kΩ 接跳线；stm32-base.org 的 Blue Pill 页面。不同厂家的蓝色小板大同小异，USB D+ 上拉电阻常装错（10 kΩ 或 4.7 kΩ）。
- 立创·地阔星：立创开发板技术文档中心《地阔星入门手册》——LED 灯原理介绍中的原理图片段（PC13 → 1 kΩ → LED → GND）、串口通信原理与程序下载（USART1、外接 USB 转 TTL、BOOT0 接 1 / BOOT1 接 0 进入串口下载）、资源标注图。官方资料只标“高速晶振”而没有写频率，开源工程页上的原理图本次没能读到；官方教程以标准库默认配置运行在 72 MHz（HSE × 9），按 8 MHz 配置。`clock.verified` 为 `null`，需要按实物或原理图确认。

两个板卡包都提供空工程、串口输出与 LED 闪烁三个模板；闪烁模板按各自核对过的 LED 引脚与有效电平生成 `Board/board.h` 中的 `LED0_*` 定义。

## 清单格式

`components/manifest.json`：

```jsonc
{
  "schema": 1,
  "components": [
    {
      "id": "rtt",                      // 小写字母、数字、-；全局唯一
      "version": 1,                     // 正整数；文件位于 <id>/<version>/
      "name": "RTT 日志通道",
      "description": "...",
      "families": ["f1", "f4"],         // 与芯片定义的 family 比较，不在其中时不可加入
      "requires": [],                   // 必须同时或已经加入的其他组件
      "files": [
        { "source": "rtt/1/App/nodu_rtt.c",   // 相对 components/
          "target": "App/nodu_rtt.c",          // 相对工程根目录，正斜线，无 ..
          "replaces": true }                   // 可选：目标通常已由模板或板卡包生成，组件取代它
      ],
      "options": [ /* 见下 */ ],
      "edits": [ /* 见下 */ ],
      "manifest": {},                   // 需要合并进 nodu.json 的内容（JSON Merge Patch，RFC 7386）；现有组件都为空
      "notes": ["加入后用户要做的事，一条一句"]
    }
  ]
}
```

### 可选项与占位符

每个可选项：

| 字段 | 说明 |
| --- | --- |
| `id` | 调用方传参用的名字（`addComponent` 的 `options` 对象的键） |
| `placeholder` | 文件中的占位符名，文件里写作 `{{NODU_RTT_UP_SIZE}}` |
| `label`、`description` | 界面文字 |
| `type` | `integer`（另有 `min`、`max`，闭区间）、`boolean`、`enum`（另有 `values`） |
| `default` | 缺省值，类型同 `type`；`enum` 为某个 `values[].value` |
| `values[]` | `enum` 的取值：`value`（传参用）、`text`（写进文件的文本）、`label`，可选 `requires`（选这个值时还需要的组件） |

写入文件的文本：`integer` 为十进制数字，`boolean` 为 `1` / `0`，`enum` 为所选值的 `text`。

替换规则与新建工程的模板相同（`project.rs` 的 `substitute`）：对每个文件的全文，把每个 `{{占位符}}` 换成对应文本。文件里只出现本组件声明的占位符，每个声明的占位符至少出现一次（测试检查）；替换后若仍有 `{{[A-Z][A-Z0-9_]*}}` 形式的文本，视为清单错误。组件文件不使用新建工程时的变量（`{{NAME}}`、`{{BOARD_NAME}}` 等）。所有文件为 UTF-8、LF 换行。

### 文本修改（edits）

`edits` 用于必须改动工程已有文件、但又不能整体替换的情况（目前只有 clock-hse72 修改较早工程的 `NMI_Handler`）：

| 字段 | 说明 |
| --- | --- |
| `target` | 相对工程根目录的文件 |
| `present` | 可选。文件已包含这段文本时视为已是所需写法；缺省用 `replace` 本身判断 |
| `find` / `replace` | 精确文本（LF 换行）：`find` 是旧写法，`replace` 是替换后的文本 |
| `note` | 不能自动修改时显示给用户的说明 |

处理方法：读取 `target`，把 CRLF 视为 LF 比较；已经包含 `present`（缺省为 `replace`）时为 `current`；`find` 恰好出现一次时替换并写回（原文件是 CRLF 时写回 CRLF），记为 `edit`；文件不存在或 `find` 出现零次、多次时不修改，记为 `manual` 并显示 `note`。`edits` 修改的文件仍属于用户，不记为组件文件。clock-hse72 的 `replace` 与当前模板生成的 `NMI_Handler` 逐字相同（测试检查），所以改写后的老工程与新工程一致。

### 安装规则（供 `addComponent` 实现参考）

1. 组件的 `families` 必须包含工程芯片的 family；`requires` 以及所选 `enum` 值的 `requires` 必须已经加入或在同一次请求中加入，否则拒绝并列出缺少的组件。
2. 未传的可选项取 `default`，越界或未知的取值、未知的可选项名都拒绝。
3. 对每个文件：目标不存在则新建（`create`）；内容与将写入的相同为 `current`；目标存在且未被用户修改——摘要等于 `nodu.lock.json` 中记录的摘要（新建工程时的 `template.files[target]`，或此前加入组件时记录的摘要）——则覆盖（`replace`）；否则不覆盖（`keepModified`），把新内容写到 `.nodu/components/<id>/<target>` 供对照。
4. 写入后在 `nodu.lock.json` 记录，建议格式：

```jsonc
"components": {
  "rtt": { "version": 1, "options": { "upSize": 1024, "mode": "skip", ... },
           "files": { "App/nodu_rtt.c": "<写入内容的 sha256>", "App/nodu_rtt.h": "..." } }
}
```

`listComponents` 的 `installed` 取自这里，`modified` 为任一记录文件的当前摘要与记录不同。

版本升级时新建 `<id>/<新版本>/` 目录并更新清单中的 `version` 与 `source`，旧版本目录保留，便于比较用户工程中的旧文件。

## 测试与尚未验证的部分

`desktop/scripts/stm32-components.test.cjs`（`cd desktop && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scripts/stm32-components.test.cjs`）：

- 清单与板卡包的格式检查，组件目录中没有清单之外的文件。
- 主机测试：用 host-test 脚手架、AddressSanitizer 与 UndefinedBehaviorSanitizer 编译 rtt 与 printf-lite，核对 RTT 控制块各字段偏移与标识、上下行环形缓冲的读写与回绕、三种满缓冲处理、损坏偏移的防护；printf-lite 与主机 C 库逐例对照（负数、0、各整数类型的极值、空串、宽度精度与标志、`%f` 的舍入与大数、截断与返回值）；脚手架报告故意失败的用例、内存越界与关闭检查器的情形。
- clock-hse72 的 `NMI_Handler` 修改：新模板为 `current`；较早工程的原文被改写且结果与新模板逐字相同；CRLF 文件保持 CRLF；自定义过的、锚点不唯一的、文件缺失的为 `manual` 且不改动。
- 真实 Arm GCC 编译（缺省用已暂存的 `nodu-embedded` 侧车，可用 `NODU_EMBEDDED_BIN` 指定）：F103 与 F407 工程加入全部适用组件，三组可选项各编译一次，零警告；检查 `_SEGGER_RTT` 为 72 字节、固件中没有标识字符串、`_write_r` 的来源随 `stdout` 选项变化；目标编译器下的字段偏移；模拟较早的 F103 工程（死循环 `NMI_Handler`）加入 clock-hse72 前后各编译一次；两个新板卡包的串口与 LED 闪烁工程（LED 引脚、有效电平、零警告）；上面的体积对比。

没有在实板上验证：RTT 经调试器的实际收发、晶振不起振与运行中失效时的回退、两块核心板的实物（地阔星的晶振频率尚未核对）。Keil AC5/AC6 编译这些组件也未验证（本机没有 Keil）；源码按 C99 编写，Keil 下 `stdout` 选项不生效。
