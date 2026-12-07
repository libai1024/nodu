# integration-followup 报告（第二轮评审修复）

## 结论
第二轮独立评审（`review.md`）指出的本任务线全部 7 项高、中、低风险问题已全部修复，并补齐对应的 Rust 单元测试与 Node 集成回归测试；`review.md` 给出的两条隔离复现脚本实跑确认均被拦截。所有要求的验证命令及相邻模块回归测试均在临时 `NODU_DACIR_HOME` / `NODU_EMBEDDED_HOME` 目录下真实运行并通过（Rust 177 项、Clippy 0 新增警告、`tsc` 编译 0 错误、主验证套件 93 项、相邻回归套件 101 项全部通过）。全程未执行任何 git 写操作，未触碰任何范围外文件，未访问下载器或实板硬件。

## 做了什么

1. **[高 1] 共同服务 `service.cjs` 观测设备互斥、取消所有权与已关闭会话清理**（[service.cjs](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/resources/embedded-core/service.cjs)）
   - 将 `PROBE_METHODS`（`observeOpen`、`rttOpen`、`readMemory`、`readSymbols`、`writeSymbol`、`readFramebuffer`）在飞行侧车 RPC 期间纳入 `activeDevices` / `activeDeviceOwner` 设备占用计数（返回并完成 `observers` 注册后立即释放，持久观测运行期不长期持有 `activeDevices`），并拒绝非当前所有者的并发设备操作（`deviceBusy`）。
   - 收紧 `cancel {queue: 'device'}` 所有权检查（按 `activeDeviceOwner || debugLease?.owner` 核对发起会话，非所有者返回 `notOwner`，无活跃设备任务直接返回 `{cancelled: true}`）。
   - 在 `acquireDebug` 的 `identify` 返回后及 `freeDebugPort()` 之后、`spawn` 停核 OpenOCD 之前再次核查 `observers.size` 与 `activeDevices`，若期间出现观测/RTT 会话或并发设备占用，立即走异常回收路径释放 `debugLease` 并返回 `observeBusy` / `deviceBusy`，杜绝两个 OpenOCD 同时抢占同一 ST-LINK。
   - 在 `observeClose` / `rttClose` 及客户端断开清理 `leaveObservers` 中，若侧车返回状态为 `closed`（即使未再次发出 `.state` 事件）且当前条目已无订阅者，立即从 `observers` 删除空条目，避免后续 `debugAcquire` 永久报 `observeBusy`。

2. **[高 2] `addComponent` 写入信任门禁、`.nodu` 符号链接防越界与锁文件摘要保护**（[service.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/service.rs)、[util.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/util.rs)、[upgrade.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/upgrade.rs)、[build.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/build.rs)、[components.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/components.rs)）
   - `service.rs`：`addComponent` 在 `apply: true` 时先调用 `self.trusted(&project)?` 校验工程信任状态（`apply: false` 预览仍允许未信任工程）。
   - 将规范化父目录校验、拒绝符号链接及安全原子写入逻辑提取到 `util.rs`（`check_path_in_project`、`ensure_parent_in_project`、`write_in_project`、`write_json_in_project`），由 `upgrade.rs`、`build::lock_build` 与 `components.rs` 统一复用，确保创建或写入 `.nodu`、`.nodu/build.lock`、`nodu.json`、`nodu.lock.json`、组件源码目标与 `.nodu/components/<id>/**` 提案文件时绝不跟随符号链接越界到工程目录之外（`upgradeProject` 保持返回 `upgradeConflict`，其余返回 `badPath`）。
   - `components.rs`：`keepModified` 分支保留用户已修改文件时，不再将未写入的新模板摘要覆盖进 `nodu.lock.json`，而是保留该文件此前已安装的锁文件摘要记录；同步收紧 `listComponents` 的 `modified` 判定以覆盖首次安装即遇到 `keepModified` 的场景。

3. **[高 3] `writeSymbol` Flash 校验 fail-closed 与 `verified` 缓存收敛至单次连接生命周期**（[observe.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/observe.rs)）
   - 新增 `VerifyCheck` 细化校验结果：`write_symbol` 仅在 `VerifyCheck::Matched`（`Some(true)`）时允许写入 RAM；不一致（`Some(false)`）返回 `elfMismatch`；Flash 读取失败/读保护返回 `readFailed`（含“无法核对板内固件与当前构建是否一致，已拒绝写入内存”）；产物无可比对段返回 `elfMismatch`（同提示语），彻底消除 `None` 静默放行写入。
   - 芯片 UID 为空串时既不读取也不写入缓存。
   - 移除跨会话全局 `Observer.verified` 缓存，改为挂载在单个 `Live` 实例上的 `verified_cache`：同一驻留 `Live` 连接存活期间复用校验结果；一旦会话挂起（`suspend`）、断线重连或全部关闭（`observeClose` / `rttClose`），缓存即随之销毁，无驻留会话的单次 `writeSymbol` / `readSymbols` 与重开观测均重新读回 Flash 比对，可感知外部 Keil µVision 或编程器重刷。

4. **[中 1] `service.cjs` 的 `rttStatus` 客户端订阅隔离与跨通道 `rttOpen` 保护**（[service.cjs](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/resources/embedded-core/service.cjs)）
   - 新增 `clientRttStatus(c)`：当侧车 RTT 打开但当前客户端 `c` 未在对应 `observers` 条目的 `subscribers` 中时，对 `c` 返回未连接视图（`{open: false, state: 'closed', port, channel, session: null, sessionId: null, path?, busyElsewhere: true}`）；`rttClose` 在未订阅或多人退订时同样返回当前客户端的关闭视图。
   - `rttOpen`（以及携带 `rtt` 选项的 `observeOpen`）在发现已有其他客户端订阅某 RTT 通道且新请求指定了**不同**合法通道号（`0..15`）时，直接返回 `observeBusy` 拒绝，防止强拆其他客户端正在使用的 RTT 会话；请求相同通道则正常共享订阅。

5. **[中 2] 消除 `observe.rs` 锁外 `.expect()`、`service.rs` 忙标志 RAII 守卫与非持锁重连**（[observe.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/observe.rs)、[service.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/service.rs)）
   - 移除 `observe.rs` 在附加打开 RTT 后重新加锁的 `.expect("installed above")`，若窗口期内会话已关闭或断开则返回明确的 `disconnected` 错误。
   - 在 `service.rs` 为 `build_busy` / `device_busy` 与观测挂起恢复增加 `BusyGuard` / `ResumeGuard` RAII Drop 守卫并包裹 `catch_unwind`，即使工作线程内部 panic 也会自动复位忙标志并向请求方回写 `internal` 错误响应，防止侧车队列永久死锁。
   - 重构 `observe.rs` 后台 `poll` 重连与 `resume` 恢复为非持锁连接（`establish_link` + `ReconnectSync` 条件变量与取消信号）：耗时的 OpenOCD 启动、ELF 重载与整片 Flash 读回比对均在释放 `self.live` 锁后执行，连接完成后再加锁复查会话是否已被关闭或挂起（若已关闭/挂起则立即关闭新建连接并退出），确保重连期间 `observeClose`、`rttClose`、`observeStatus`、`rttStatus`、`ping`、`cancel` 等快速请求零阻塞。

6. **[低 1] 侧车 `observe.rs` 接入 `Session::open_strict` 与 `Session::rtt_open_at`**（[observe.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/observe.rs)、[fake_openocd.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/fake_openocd.rs)）
   - `OpenOcdConnector::connect` 切换为 `Session::open_strict(SessionOptions::new(launch, memory_map(&target.chip)), &self.toolkit.openocd_scripts())`，严格限制脚本搜索目录与配置脚本路径。
   - `start_rtt` 在 `firmware.rtt_control_block()` 解析到 `_SEGGER_RTT` 符号地址时优先调用 `Session::rtt_open_at(&options, block.start)`（启动前不停机核对控制块及各启用通道缓冲区位于芯片 RAM 内且不与控制块重叠），无该符号时保留全 RAM `rtt_open` 回退。
   - 同步补齐 `observe.rs` 测试桩 `FakeConnector` 与 `fake_openocd.rs` 中假 RAM `_SEGGER_RTT` 72 字节控制块描述符（上下行缓冲区指向合法且不重叠的假 RAM 地址区间），并为 `fake_openocd.rs` 增加可选 `init-delay-ms` 测试钩子以便稳定复现飞行中 `observeOpen` 的并发用例。

7. **[低 3] 单独调用 `generateKeil` 时传入 `prepare: true`**（[nodu-embedded-server.ts](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/src/node/nodu-embedded-server.ts)）
   - 在 `NoduEmbeddedServer.call` 处理单独的 `generateKeil` 请求（已通过 `project.trusted` 检查）时，向 `configure` 传入 `{path: project.path, force: true, prepare: true}`（`this.request` 自动注入宿主机 `hostPath`，若调用方显式传入 `hostPath` 亦原样透传）。
   - 当准备阶段（`phase === 'hook'` 或 `phase === 'font'`）失败时，保留原始错误码（如 `hookFailed`、`fontNotFound`）、消息与诊断详情抛出错误，阻止在不完整输入上生成 `.uvprojx`。

## 新增与修改的文件清单
- 新增：无（除本报告 [integration-followup.report.md](file:///Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/agents/runs/integration-followup.report.md)）。
- 修改（全部位于本任务线 Scope 内）：
  - [util.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/util.rs)
  - [upgrade.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/upgrade.rs)
  - [build.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/build.rs)
  - [components.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/components.rs)
  - [service.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/service.rs)
  - [observe.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/observe.rs)
  - [fake_openocd.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/fake_openocd.rs)
  - [service.cjs](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/resources/embedded-core/service.cjs)
  - [nodu-embedded-server.ts](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/src/node/nodu-embedded-server.ts)
  - [observe-shared.cjs](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/test/observe-shared.cjs)
  - [components-install.cjs](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/test/components-install.cjs)
  - [components-fonts-tests.cjs](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/test/components-fonts-tests.cjs)
  - [embedded-server-lifecycle.cjs](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/test/embedded-server-lifecycle.cjs)

## 运行过的验证命令与结果摘要
以下命令均在设置临时 `NODU_DACIR_HOME` 与 `NODU_EMBEDDED_HOME` 下真实运行：

1. **Rust 单测、集成测试与 Clippy 静态检查**
   - `cd desktop/native && NODU_STM32_TOOLKIT_DEV="$PWD/../.tools/stm32/darwin" cargo test -p nodu-embedded -p nodu-probe -p nodu-font && cargo clippy -p nodu-embedded --all-targets --features test-doubles && cargo build -p nodu-embedded`
   - 结果：**177 passed, 0 failed**（`nodu-embedded` 106 项、`nodu-probe` 47 项、`nodu-font` 24 项）；Clippy **0 新增警告**（仅保留基线原有的 `flash.rs:97`、`monitor.rs:108/174` 共 3 条警告）。

2. **TypeScript 编译**
   - `cd desktop && npm run compile --workspace @scope/studio-extension`
   - 结果：**通过（0 错误）**。

3. **本任务线要求的 Node 集成与生命周期验证套件**
   - `cd desktop && NODU_EMBEDDED_BIN="$PWD/native/target/debug/nodu-embedded" NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" NODU_WORKBENCH_TOOLKIT="$PWD/.tools/stm32/darwin" NODU_PERIPHERAL_TOOLKIT="$PWD/.tools/stm32/darwin" node --test scope-extension/test/observe-*.cjs scope-extension/test/components-*.cjs scope-extension/test/workbench-integration-*.cjs scope-extension/test/keil-*.cjs scope-extension/test/embedded-server-lifecycle.cjs`
   - 结果：**93 passed, 0 failed, 0 skipped**（耗时约 27.9 s）。

4. **`review.md` 隔离复现脚本拦截验证与相邻模块回归测试**
   - 隔离脚本验证：
     - [高 1] 并发 `observeOpen` + `debugAcquire` 复现用例（已固化入 `observe-shared.cjs`）：`debugAcquire` 被 `deviceBusy`/`observeBusy` 拦截，不再出现双 OpenOCD 并存；静默关闭的观测会话经 `observeClose` 清理后，后续 `debugAcquire` 正常通过。
     - [高 2] 未信任工程及 `.nodu -> 外部目录` 符号链接 `addComponent {apply: true}` 复现命令：未信任时返回 `{"code":"untrusted"}`，信任后仍被 `{"code":"badPath"}` 拦截，外部目录始终为空。
   - 相邻回归命令：`cd desktop && NODU_EMBEDDED_BIN="$PWD/native/target/debug/nodu-embedded" NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" NODU_WORKBENCH_TOOLKIT="$PWD/.tools/stm32/darwin" NODU_PERIPHERAL_TOOLKIT="$PWD/.tools/stm32/darwin" node --test --test-concurrency=4 scripts/stm32-build-model.test.cjs scripts/stm32-keil.test.cjs scripts/stm32-keil-libs.test.cjs scripts/stm32-keil-shared.test.cjs scripts/stm32-components.test.cjs scripts/shared-client-handshake.test.cjs scope-extension/test/workbench-debug.cjs scope-extension/test/workbench-debug-shared.cjs scope-extension/test/backend-validation.cjs scope-extension/test/system-diagnostics.cjs scope-extension/test/cli-ext-e2e.cjs`
   - 结果：**101 passed, 0 failed, 0 skipped**（耗时约 67.7 s）。

## 未完成或未验证的部分及原因
- **实板硬件验证**：遵守安全约束，未连接或访问任何真实 ST-LINK 与目标开发板；真实芯片读保护（RDP Level 1）下的 OpenOCD 报错报文与耗时仅在模拟桩上覆盖。
- **Windows 实机验证**：当前环境为 macOS arm64，符号链接越界测试与进程组回收仅在 Unix 环境实跑；Rust 规范化路径与原子写逻辑已保持跨平台兼容。

## 给主会话的集成请求
1. **重编暂存原生侧车与单文件 CLI 包**：本轮更新了 `nodu-embedded`（Rust 侧车）、`resources/embedded-core/service.cjs`（改变了 `coreDigest`）以及 `src/node/nodu-embedded-server.ts`。请在最终验收与打包前执行 `node scripts/build-native.cjs` 更新 `resources/bin/` 中的 `nodu-embedded`，并执行 `node scripts/build-cli.cjs` 重新打包 `resources/cli/nodu-cli.cjs`。
2. **契约/文档小项同步（可选）**：`addComponent {apply: true}` 现与 `upgradeProject` 一致要求工程已信任（`untrusted`）；`rttStatus` 对未订阅客户端返回 `open: false, state: 'closed', busyElsewhere: true`。如需对外说明可同步至文档。

## 发现的范围外问题
- `nodu-probe` 的 `free_port()`（`crates/nodu-probe/src/session.rs:121-128`，不在本任务线修改范围内）通过先绑定 `127.0.0.1:0` 再关闭套接字将端口号传给 `rtt server start <port>`，在高并发并行单测下存在极低概率（约千分之一）端口在关闭与绑定之间被其他并行测试进程抢占，触发 `Address already in use`（`Session::open` 已有端口冲突重试一次，`start_rtt` 暂未重试）。不影响常规单会话使用，后续可在 `nodu-probe` 的 `start_rtt` 中增加一次换端口重试。
