# SWD Non-Halting Observation Specification

## Purpose

定义经 ST-LINK / OpenOCD 对运行中目标芯片执行不停机 DWARF 变量读写、内存读取、SEGGER RTT 双向通信与显存快照抓取的安全白名单与会话契约，确保观测过程绝不意外停核或触发外设读清零副作用。

## Requirements

### Requirement: Non-Halting OpenOCD Command and Memory Whitelist
观测子系统 MUST 强制执行启动参数白名单（含 `reset_config none`、禁止 `halt`/`reset`）与 Tcl 命令白名单，内存读取仅允许芯片 RAM、Flash 与显式声明的可读只读区，内存写入仅允许芯片 RAM。

#### Scenario: Peripheral register read is rejected
- **WHEN** 调用方请求读取落在外设寄存器地址空间的内存区间
- **THEN** 系统在发送调试器命令前拒绝请求且不访问目标总线

### Requirement: DWARF Expression Evaluation and Firmware Verification
系统 MUST 依据当前构建 ELF 的 DWARF 调试信息解析全局、文件内 `static`、函数内 `static`、结构体成员、数组下标与单层指针解引用表达式，并校验板内固件摘要是否与当前构建一致。

#### Scenario: Disambiguated static symbol is evaluated without halting CPU
- **WHEN** 调用方以 `file.c::symbol` 或 `func::symbol` 请求读取运行中变量
- **THEN** 系统合并相邻内存读取并在不停核的前提下返回类型化解码值与 `verified` 标记

### Requirement: Validated SEGGER RTT Control Block Attachment
系统在开启 RTT 会话前 MUST 不停机读取并校验 RAM 内控制块签名、通道索引与环形缓冲区边界不越界且不与控制块自身重叠。

#### Scenario: Missing or invalid RTT control block fails cleanly
- **WHEN** 目标固件未包含有效 `_SEGGER_RTT` 控制块或缓冲区越出芯片 RAM
- **THEN** 系统返回 `rttNotFound` 或校验错误且不启动后台轮询

### Requirement: Deterministic Display Framebuffer Snapshot
系统 MUST 支持按配置名称或显式符号参数读取单色与 RGB565 显存格式并编码为确定性 PNG 图像与 SHA-256 摘要。

#### Scenario: OLED framebuffer variable produces PNG and stable digest
- **WHEN** 调用方请求读取位于 RAM 的 `ssd1306` 或 `rgb565` 帧缓冲变量
- **THEN** 系统返回确定性 PNG 字节流、像素尺寸与内容 SHA-256
