# Shared Coordinator Specification

## Purpose

定义 Nodu、DACIR、CLI 与 MCP 共用的本地跨进程协调守护进程契约，统一管理单实例 IPC 端点、版本握手、工具包完整性缓存与切换、多窗口编辑器租约、停核调试与不停机观测互斥、共享串口及幂等硬件操作日志。

## Requirements

### Requirement: Single-Instance Endpoint and Version Handshake
协调服务 MUST 通过目录锁与探活连接确保单实例监听本地私有端点（Unix `0600` socket 或 Windows named pipe），并在首个请求强制执行 `hello` 协议版本、核心摘要、原生二进制摘要、资源树摘要与工具包摘要比对。

#### Scenario: Client with mismatched core or binary digest is rejected
- **WHEN** 客户端携带与当前运行协调服务不一致的 `coreDigest` 或资源摘要发起 `hello`
- **THEN** 服务端返回 `versionMismatch` 错误并拒绝后续业务调用

### Requirement: Mutual Exclusion Between Halting Debug, Device Writes, and Observation
协调服务 MUST 保证停核调试租约（`debugAcquire`）与设备烧写操作、实时观测会话（`observe*`）及 RTT 会话严格互斥，并在调试客户端断开或心跳超时时先恢复目标运行（`resume`）再关闭调试器。

#### Scenario: Halting debug request while live observation is active is refused
- **WHEN** 任一客户端持有活动 `watch` 或 `rtt` 会话期间另一桌面客户端请求 `debugAcquire`
- **THEN** 协调服务返回 `observeBusy` 或 `deviceBusy` 且不启动停核 OpenOCD

### Requirement: Multi-Subscriber Observation, RTT, and Shared Serial Fan-Out
协调服务 MUST 支持多客户端共享订阅同一观测、RTT 或串口监视会话，对早于注册响应到达的会话事件执行有界孤儿重放，并仅在最后一个订阅者退出时关闭底层原生会话。

#### Scenario: Closing one of two shared watch subscribers keeps native session alive
- **WHEN** 两个窗口共享同一 `observeOpen` 会话且其中一个窗口调用 `observeClose` 或断开连接
- **THEN** 协调服务仅移除该订阅者并返回 `shared: true`，其余窗口继续接收 `observe.*` 事件

### Requirement: Idempotent Device Operation Journal and Unknown Outcome Safety
协调服务与客户端在连接中断或超时后 MUST 返回 `outcomeUnknown` 而绝不自动重试，对携带 `operationId` 的设备操作先原子落盘派遣意图，相同签名重复请求仅返回既有状态，不同签名拒绝为 `operationConflict`。

#### Scenario: Re-sending an existing operationId with different parameters fails closed
- **WHEN** 调用方复用已登记的 `operationId` 但提交不同的方法或参数签名
- **THEN** 协调服务返回 `operationConflict` 且不触发底层硬件动作
