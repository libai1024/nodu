# 你的 lane：firmware-kits

提供版本化的固件组件与板卡包（只做资源与测试，不改 Rust 与 TypeScript 源码）。第二波的 integration lane 会实现通用的 `listComponents` / `addComponent`，把你的 `components/manifest.json` 描述的文件写入用户工程并记入 `nodu.lock.json`，所以清单格式要自描述、无歧义。

## 组件（放在 `desktop/scope-extension/resources/stm32/components/`）
1. **`rtt`**：`nodu_rtt.c/.h`，自行实现与 SEGGER RTT 控制块布局兼容的通道（不要复制 SEGGER 源码）：16 字节标识 `"SEGGER RTT"`、上行与下行缓冲描述符数组、每个描述符的名称指针、缓冲区指针、大小、写偏移、读偏移、标志。默认 1 个上行通道（缺省 1024 字节，可配置）和 1 个下行通道（缺省 16 字节）。接口：`nodu_rtt_init()`、`nodu_rtt_write(buf, len)`（非阻塞，缓冲满时按配置丢弃或覆盖最旧数据，不关中断太久）、`nodu_rtt_read(buf, len)`、`nodu_rtt_printf`（可选）。提供把 `printf` 输出重定向到 RTT 的可选开关（与工程现有 `syscalls.c` / `_write` 的关系要处理清楚：看 `templates/family-f1/`、`templates/uart-hello/` 里现有的重定向实现）。控制块初始化顺序要保证主机扫描 RAM 时不会读到半初始化的结构（标识最后写入）。
2. **`printf-lite`**：`nodu_printf.c/.h`，轻量格式化（`%d %i %u %x %X %c %s %p %%`、宽度、精度、`0` 与 `-` 标志、`l`/`ll`，以及 `%f`），不依赖 newlib 的浮点格式化，不使用堆。提供 `nodu_snprintf`、`nodu_vsnprintf`、`nodu_printf`（经可替换的输出函数）。给出与 newlib `printf` 的体积对比数据（真实编译，开关 `printfFloat` 两种情况对比）。
3. **`host-test`**：`tests/` 脚手架：主机 CMake 工程（独立于固件工程，使用系统 `cc`/`clang`/`gcc`），默认 `-fsanitize=address,undefined`（编译器不支持时降级并在输出里标明），最小断言头文件 `nodu_test.h`（用例注册、断言、失败定位、每个用例输出一行机器可读结果，格式自定并写进文档，例如 `NODU_TEST <名称> ok|fail <毫秒>`），一个示例用例，以及如何把 `App/` 中与硬件无关的源文件加入主机构建的约定（列出文件的方式要简单，例如 `tests/sources.cmake`）。
4. **`clock-hse72`**（F103）：`board_clock.c` 的 HSE 8 MHz → PLL 72 MHz 实现，HSE 启动超时或 CSS 报告失效时回退到 HSI（64 MHz 或 8 MHz，说明选择），提供查询当前时钟源的函数，CSS 的 NMI 处理与现有 `stm32f1xx_it.c` 的衔接方式写清楚。参考现有 `resources/stm32/boards/dacir-f103-72mhz/1/` 的 72 MHz 实现（只读）与 `generic-f103c8` 的 HSI 实现。

## 板卡包（`desktop/scope-extension/resources/stm32/boards/<id>/1/`）
- 新增常见 F103C8T6 核心板：BluePill，以及立创·地阔星 STM32F103C8T6。格式严格对照现有板卡包（`board.json` 的字段、`verified` 约定、`sources` 列表、`Board/` 下的文件；另看 `desktop/native/crates/nodu-embedded/src/catalog.rs` 如何读取它们，只读）。
- 板上事实（晶振频率、LED 引脚与有效电平、BOOT、调试串口）必须有公开来源（原理图或官方文档）。可以联网查证；查不到一手来源的项不要写进已核对字段（`leds` 留空并在 `ledHint` 里说明），并在报告里列出。时钟使用 HSE 72 MHz 加回退。
- 不修改现有板卡包。

## `components/manifest.json`
每个组件：`id`、`version`、`name`、`description`、适用系列（`f1`/`f4`）、`files`（源路径 → 工程内目标路径）、`options`（可选项及其对文件内容的影响方式，建议用简单的 `{{NAME}}` 占位符，与现有模板的替换方式一致，见 `project.rs` 的 `substitute`）、`manifest`（需要写入 `nodu.json` 的字段，如有）、`notes`（安装后用户需要做的一步，如在 `main.c` 调用初始化）。写一份格式说明到 `docs/stm32-components.md`，同时面向用户说明每个组件怎么用。

## 测试 `desktop/scripts/stm32-components.test.cjs`
- 用已暂存的侧车 `desktop/scope-extension/resources/bin/darwin-arm64/nodu-embedded`（可被 `NODU_EMBEDDED_BIN` 覆盖；另一个 lane 正在改侧车源码，所以不要依赖 `native/target`）和 `NODU_STM32_TOOLKIT_DEV` 在临时目录创建 F103、F407 工程（stdio JSON 行协议：`createProject`、`build`，`--data-dir` 用临时目录），按 `manifest.json` 把组件文件复制进去（测试里自己实现一个最小的安装函数即可），真实编译通过且零警告（工程代码开着 `-Wall -Wextra`）。新板卡包各建一个工程并编译。
- 主机测试：RTT 控制块字段偏移与标识、环形缓冲读写与回绕；`printf-lite` 与主机 libc 的输出逐例对照（含边界：负数、0、最大最小整数、空串、`%f` 的舍入与大数）；`host-test` 脚手架自身跑通并能报告一个故意失败的用例。
- 不访问实板。时钟回退、RTT 实机通道属于无法在此验证的项，列入报告。
