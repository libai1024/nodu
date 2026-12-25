# Spec Delta

## ADDED Requirements

### Requirement: Coordinator Update Readiness Probe and Idle Drain
协调服务 MUST 提供无副作用的更新就绪度自省查询（报告当前是否存在活动烧写、停核调试、串口发送或幂等设备写操作）以及仅在空闲状态下生效的优雅排空退出请求，防止重启式增量更新在硬件写操作中途终止守护进程，并确保原生二进制或核心摘要更新后新版本客户端能拉起摘要匹配的新协调进程。

#### Scenario: Idle drain request is refused while device programming or halting debug is active
- **WHEN** 任一客户端正在执行固件擦写烧录或持有活动 `debugAcquire` 停核调试租约期间更新器请求协调服务排空退出
- **THEN** 协调服务拒绝退出并返回忙碌状态及阻塞原因摘要，底层 OpenOCD 与串口会话不受影响

#### Scenario: Idle coordinator drains cleanly before out-of-process binary swap
- **WHEN** 当前无任何活动设备写操作或停核调试租约且更新器在主窗口关闭后请求空闲排空退出
- **THEN** 协调服务有序释放本地监听端点与锁文件并正常退出，使后续新版本二进制能够无摘要冲突地启动握手
