# 你的 lane：probe

新建 Rust crate `desktop/native/crates/nodu-probe`，提供 contracts.md §3.2 所需的库层能力。第二波的 integration lane 会把它接进侧车 `nodu-embedded`，所以 API 要清楚、可测试，并在 `README.md` 里写明用法。

## 能力
1. **ELF 与 DWARF**：读取 `firmware.elf`（32 位 ARM 小端），列出数据符号（名称、地址、大小、类型名、所在编译单元、所在段），解析类型布局：基本类型、`typedef`、`const/volatile`、枚举、指针、数组（含多维）、结构体、联合体、位域、匿名成员。建议用 `gimli` 与 `object`（选发布超过 7 天的版本，在 crate 目录里 `cargo add`）。
2. **表达式**：contracts §1 的语法（`symbol`、`file.c::symbol`、`.member`、`[index]`、`->member`）。解析成“地址 + 类型”的访问计划；`->` 需要先读指针值再读目标，目标地址必须落在调用方给定的 RAM 范围内。
3. **解码与编码**：原始字节按类型解码成 contracts §3.2 规定的 JSON 形态；标量与枚举值编码成待写入的字节。
4. **OpenOCD TCL 客户端**：由调用方给出启动 OpenOCD 的程序路径与参数（下载器选择、速度、目标配置都由调用方决定，参考 `desktop/native/crates/nodu-embedded/src/stlink.rs` 的 `Session::args` 了解现有参数形态，只读）。本 crate 追加 TCL 端口设置并关闭 gdb 与 telnet 端口，启动进程，连接 TCL 端口（命令以 0x1a 结尾），执行 `read_memory` / `write_memory`。全程不停机：API 层用白名单限制可发出的命令（contracts §6.1），非白名单命令在本 crate 内被拒绝。进程退出、连接断开、超时、目标无响应要有明确错误。
5. **会话**：`open` → `read_memory` / `read_expressions` / `write_scalar` / `read_framebuffer` / RTT → `close`（结束 OpenOCD 进程组）。支持批量读取时合并相邻地址以减少往返。提供 `verify_image(base, bytes)`：不停机分块读回 Flash 并比对。
6. **RTT**：用 OpenOCD 的 `rtt setup <ram起点> <大小> "SEGGER RTT"`、`rtt start`、`rtt server start <端口> <通道>`，本 crate 连接该 TCP 端口收发原始字节；没有找到控制块时返回 `rttNotFound`。
7. **显存**：`ssd1306`、`mono-hmsb`、`rgb565`、`rgb565-be` 解码成位图并编码 PNG（可用工作区已有的 `flate2` 自己写最小 PNG 编码，或选用 `png` crate）。

## 测试
- 夹具 ELF：测试时用 `NODU_STM32_TOOLKIT_DEV`（`.../arm-gnu/bin/arm-none-eabi-gcc`）现编一个覆盖上述全部类型的小 C 文件（`-g3 -mcpu=cortex-m3 -mthumb -nostdlib`，给数据段固定的 RAM 地址）。没有工具包时相关用例跳过并打印原因。
- 模拟 OpenOCD：测试内起一个实现 TCL 协议的 TCP 服务端，背后是一块假内存；断言客户端发出的每一条命令都在白名单内，并覆盖超时、断连、读错误。再提供一个可执行的“假 OpenOCD”程序或脚本，验证“启动进程 → 连接 → 读写 → 结束进程”的完整路径。
- RTT：模拟端按 RTT 流收发，验证中文 UTF-8 不被截断破坏（按字节透传）。
- 显存：已知字节到已知像素与 PNG 摘要。

## 注意
- 依赖写在本 crate 的 `Cargo.toml`，沿用工作区 lint（`[lints] workspace = true`），不改根 `Cargo.toml`。`Cargo.lock` 由 cargo 更新；另一个 lane（font）也会更新它，遇到冲突重跑即可。
- OpenOCD 0.12 的 `read_memory <地址> <位宽> <数量>` 返回以空格分隔的十六进制数列表；`write_memory <地址> <位宽> {值...}`。按你对 0.12 文档的理解实现，并把所有与真实 OpenOCD 行为相关、无法在没有硬件的情况下证实的假设列在报告的“未验证”里，主会话稍后会在实板上只读核对。
- 不运行真实 OpenOCD 连接硬件。可以运行 `desktop/.tools/stm32/darwin/openocd/bin/openocd --version` 或 `-h` 这类不访问设备的命令查看帮助。
