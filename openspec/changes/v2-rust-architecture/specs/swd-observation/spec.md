# Spec Delta

## MODIFIED Requirements

### Requirement: Non-Halting OpenOCD Command and Memory Whitelist
观测子系统 MUST 在高层 `Session` 与低层 `TclClient` 边界同时强制执行启动参数白名单与内存权限校验，内存读取仅允许芯片 RAM（含多域 CCM/DTCM/AXI-SRAM）、Flash 与显式声明的可读只读区，内存写入仅允许芯片 RAM。

#### Scenario: Peripheral register read is rejected
- **WHEN** 调用方请求读取落在外设寄存器地址空间的内存区间
- **THEN** 系统在发送调试器命令前拒绝请求且不访问目标总线

#### Scenario: Low-level TclClient cannot bypass readable memory map
- **WHEN** 库内部或外部调用路径尝试经 Tcl 通道发送越出 `MemoryMap` 可读范围的 `read_memory`
- **THEN** 命令在白名单与内存映射层即被拦截，不会发送到 OpenOCD

### Requirement: Validated SEGGER RTT Control Block Attachment
系统在开启 RTT 会话前 MUST 不停机读取并校验 RAM 内控制块签名、请求的上下行通道方向存在性与环形缓冲区边界不越界且不与控制块自身重叠，并对本地临时端口绑定冲突执行有界重试。

#### Scenario: Missing or invalid RTT control block fails cleanly
- **WHEN** 目标固件未包含有效 `_SEGGER_RTT` 控制块或缓冲区越出芯片 RAM
- **THEN** 系统返回 `rttNotFound` 或校验错误且不启动后台轮询

#### Scenario: Half-missing RTT channel direction is distinguished accurately
- **WHEN** 目标控制块中请求通道的上行缓冲区未激活（`size == 0`）
- **THEN** 系统拒绝将其作为可读双向 RTT 会话打开并返回通道不可用错误

### Requirement: Deterministic Display Framebuffer Snapshot
系统 MUST 支持按配置名称或显式符号参数读取位于芯片 RAM 的单色与 RGB565 显存格式并编码为确定性 PNG 图像与 SHA-256 摘要，直接数组型显存符号若不在 RAM 域必须拒绝。

#### Scenario: OLED framebuffer variable produces PNG and stable digest
- **WHEN** 调用方请求读取位于 RAM 的 `ssd1306` 或 `rgb565` 帧缓冲变量
- **THEN** 系统返回确定性 PNG 字节流、像素尺寸与内容 SHA-256

#### Scenario: Const array in Flash is rejected as live framebuffer
- **WHEN** 调用方把位于 Flash 只读段的常量数组作为实时显存符号传入 `read_framebuffer`
- **THEN** 系统返回地址不在 RAM 的类型化错误

## ADDED Requirements

### Requirement: Non-Blocking Probe Session Destructor
`nodu-probe` 的 `Session` 与 `OpenOcd` 析构函数（`Drop`）MUST 非阻塞地发出终止信号并释放句柄，将需等待握手的优雅停机保留在显式 `close()` 方法中。

#### Scenario: Dropping an active probe session never blocks caller thread on I/O waits
- **WHEN** 调用方未显式调用 `close()` 而直接丢弃 `Session`
- **THEN** `Drop` 立即非阻塞通知进程组退出并返回，不在析构路径做多秒级同步等待
