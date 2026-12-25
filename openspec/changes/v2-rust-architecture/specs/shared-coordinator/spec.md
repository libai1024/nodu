# Spec Delta

## MODIFIED Requirements

### Requirement: Single-Instance Endpoint and Version Handshake
协调服务 MUST 由原生 Rust 守护进程（`nodu-coordinator` / `nodu-embedded --coordinator`）实现单实例本地私有端点监听、启动锁与空闲自动退出，保持与 `client.cjs` 及既有测试完全一致的 `hello` 协议版本、核心摘要、二进制摘要、资源树摘要与工具包摘要握手契约，并维护 `PORTING.md` 映射记录。

#### Scenario: Client with mismatched core or binary digest is rejected
- **WHEN** 客户端携带与当前运行协调服务不一致的 `coreDigest` 或资源摘要发起 `hello`
- **THEN** 服务端返回 `versionMismatch` 错误并拒绝后续业务调用

#### Scenario: Existing Node clients and fake-sidecar integration harnesses connect seamlessly
- **WHEN** 桌面端、CLI 或使用 `fake-native` 替身脚本的集成测试通过 `client.cjs` 或 `service.cjs` 连接协调服务
- **THEN** 原生 Rust 协调器透明托管子侧车进程并通过全部共享工具包、调试、编辑器与观测回归用例

### Requirement: Mutual Exclusion Between Halting Debug, Device Writes, and Observation
协调服务 MUST 保证停核调试租约（`debugAcquire`）与设备烧写操作、实时观测会话（`observe*`）及 RTT 会话严格互斥，按 `nodu-target` 目标目录解析芯片对应的 OpenOCD 目标脚本（不再硬编码仅限两款芯片），并在调试客户端断开或心跳超时时先恢复目标运行（`resume`）再关闭调试器。

#### Scenario: Halting debug request while live observation is active is refused
- **WHEN** 任一客户端持有活动 `watch` 或 `rtt` 会话期间另一桌面客户端请求 `debugAcquire`
- **THEN** 协调服务返回 `observeBusy` 或 `deviceBusy` 且不启动停核 OpenOCD

#### Scenario: Debug target script resolves from chip specification
- **WHEN** 桌面客户端对具备有效 `openocdTarget` 定义的受信任已编译工程请求 `debugAcquire`
- **THEN** 原生协调器使用芯片配置声明的目标脚本与有界重试分配的本地端口启动 OpenOCD
