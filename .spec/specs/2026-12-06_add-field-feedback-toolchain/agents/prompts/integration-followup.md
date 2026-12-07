# 你的 lane：integration-followup（修复第二轮独立评审 review.md 的侧车、共同服务与后端问题）

先阅读 `/Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/review.md` 以及 `agents/runs/integration.report.md`、`agents/runs/core-build-followup2.report.md`、`agents/runs/probe.report.md`。

你的范围（严禁触碰范围外文件）：
- `desktop/native/crates/nodu-embedded/**`
- `desktop/scope-extension/resources/embedded-core/service.cjs`
- `desktop/scope-extension/src/node/nodu-embedded-server.ts`
- `desktop/scope-extension/test/{observe-*,components-*,keil-*,embedded-server-lifecycle}.cjs`

注意：此刻并行运行的 `polish-followup` 正在修改 `src/browser/nodu-project-tools.tsx`、`test/gui-tools-rtt.cjs`、`src/node/cli/commands/project-tools.ts`、`scripts/package-electron.cjs`、`scripts/package-licenses*.cjs`。**不要修改这些文件，也不要修改 `crates/nodu-probe/**`、`crates/nodu-font/**` 或 `review.md`。**

请逐项修复以下全部 7 项评审问题，并为每项高/中风险补齐回归测试（确认 `review.md` 给出的隔离复现脚本均被拦截）：

1. **[高 1] `service.cjs` 观测与设备/停核调试并发互斥及取消所有权**（`review.md` 高第 1 条）：
   - 将 `PROBE_METHODS`（`observeOpen`、`rttOpen`、`readMemory`、`readSymbols`、`writeSymbol`、`readFramebuffer`）纳入 `activeDevices` / `activeDeviceOwner` 设备占用计数（注意：同一客户端/多客户端共享观测时只对正在飞行的侧车 RPC 请求持 `activeDevices` / `activeDeviceOwner`，使：(a) `observeOpen` 正在启动和读 Flash 比对期间，`debugAcquire` 看到 `activeDevices > 0` 返回忙碌而不会抢占 `debugLease`；(b) `cancel {queue: 'device'}` 只允许当前发起设备操作的客户端取消，非发起端不能取消别人的观测/写变量请求）。
   - 在 `acquireDebug` 的 `await rpc('identify', ...)` 返回之后、`spawn` 停核 OpenOCD 之前，**再次检查 `observers.size === 0`（及无其他并发设备占用）**，若期间已有活跃观测/RTT 会话则拒绝（释放预占状态并返回 `observeBusy`），彻底杜绝两个 OpenOCD 同时占用 ST-LINK。
   - 在 `observeClose` / `rttClose` 返回后，若侧车结果状态为 `closed`（即使侧车未发出新的状态事件）且 `entry.subscribers.size === 0`，立即从 `observers` 中删除该空条目，防止后续 `debugAcquire` 永久报 `observeBusy`。
   - 在 `observe-shared.cjs` 新增并发 `observeOpen` + `debugAcquire`、非发起者 `cancel {queue:'device'}` 被拒、以及异常已关闭会话 `observeClose` 清理条目的回归测试。

2. **[高 2] `addComponent` 写入模式信任门禁、`.nodu` 符号链接防越界与锁文件保护**（`review.md` 高第 2 条）：
   - `service.rs`：`addComponent` 在 `apply: true` 时必须先检查 `self.trusted(&project)?`（`apply: false` 预览仍允许未信任工程，与前端一致；注意检查 `components-install.cjs` 等测试里调用 `addComponent {apply: true}` 的工程是否已 `trustProject`——例如 `f407` 用例若未信任，先 `trustProject` 再测 `componentUnsupported`/`badRequest`，并专门新增一条未信任工程 `apply: true` 返回 `untrusted` 的断言）。
   - `components.rs` 与 `build.rs`（`lock_build`）：提取/复用与 `upgrade.rs` `ensure_parent_in_project` 一致的规范化父目录与拒绝符号链接校验，确保写入 `.nodu`、`.nodu/build.lock`、`nodu.json`、`nodu.lock.json`、工程目标文件及 `.nodu/components/<id>/**` 提案文件时，绝不跟随指向工程真实根目录之外的符号链接（包括 `.nodu` 本身是指向外部目录的符号链接）。
   - `components.rs`：`keepModified` 分支保留了用户修改过的原文件，**不得**将未写入的新模板摘要覆盖进 `nodu.lock.json` 中该文件的原有摘要记录。
   - 补齐单元测试与集成测试（覆盖未信任 `apply:true` 拒绝、`.nodu -> 外部目录` 符号链接拒绝、`keepModified` 不篡改已有锁文件摘要）。

3. **[高 3] `writeSymbol` Flash 校验 fail-closed 与 `verified` 缓存生命周期收敛**（`review.md` 高第 3 条）：
   - `observe.rs`：`write_symbol` 仅在 `verify(...)? == Some(true)` 时允许写入 RAM！当 `verify` 返回 `Some(false)` 返回 `elfMismatch`；当 `verify` 返回 `None`（例如 Flash 读取失败、读保护或无可比对段）时同样拒绝写入（返回明确的错误码如 `elfMismatch` 或 `readFailed` 并给出中文说明“无法核对板内固件与当前构建是否一致，已拒绝写入内存”），绝不静默放行。
   - UID 为空串时不写入缓存；将 `verified` 缓存收敛到**单次 `Live` 连接生命周期内**（驻留 `Live` 连接存活期间复用该次核对结果；一旦观测/RTT 会话全部关闭使 `Live` 结束，或无驻留会话执行一次性操作新建临时连接时，首次访问重新读回 Flash 比对，从而能感知用户在关闭观测期间用外部 Keil µVision 或烧录器重刷的固件）。
   - 在 `observe.rs` 新增单元测试覆盖 `verify` 失败返回 `None` 时 `writeSymbol` 拒绝写入，以及会话关闭重开后重新触发 Flash 比对。

4. **[中 1] `service.cjs` 的 `rttStatus` 客户端订阅过滤与跨端 `rttOpen` 通道保护**（`review.md` 中第 1 条）：
   - `rttStatus` 按请求客户端 `c` 是否在对应 RTT 条目的 `subscribers` 中过滤：若其他客户端打开了 RTT 而当前客户端 `c` 未订阅，对 `c` 返回未连接视图（如 `open: false, state: 'closed', port: ..., busyElsewhere: true`），避免未订阅桌面窗口误显示“已连接”、发送报 `notSubscribed` 且点“关闭”失效。
   - `rttOpen`：当已有其他客户端订阅某通道的 RTT，而新客户端请求**不同** `channel` 时，直接返回 `observeBusy` 拒绝，防止强拆已有客户端的 RTT 会话（请求相同通道则正常共享订阅）。
   - 在 `observe-shared.cjs` 补齐双客户端 `rttStatus` 隔离与跨通道 `rttOpen` 拦截测试。

5. **[中 2] 消除 `observe.rs` 锁外 `.expect()` panic、`service.rs` 忙标志 RAII 守卫与非持锁重连**（`review.md` 中第 2 条）：
   - 去掉 `observe.rs` 中释放锁再加锁后的 `.expect("installed above")`，若并发窗口内 `self.live` 已变为 `None`，优雅返回已关闭快照或错误。
   - 为 `service.rs` 的 `build_busy` / `device_busy` 队列任务增加 RAII Drop 守卫（即使内部发生 panic 也能自动复位忙标志，避免侧车队列永久死锁）。
   - `observe.rs` 的后台 `poll` 重连时不要在持有 `self.live` 互斥锁的情况下执行耗时的 `connect_live()`（OpenOCD 启动与 Flash 读回）；改为释放锁连接，连接完成后再加锁检查会话是否在此期间已被关闭或挂起（若已关闭/挂起则立即关掉刚建好的新连接并退出）。

6. **[低 1] 侧车 `observe.rs` 接入 `Session::open_strict` 与 `Session::rtt_open_at`**（`review.md` 低第 1 条）：
   - 在 `observe.rs` 打开探针会话时改用 `nodu-probe` 已提供的 `Session::open_strict(..., &self.toolkit.openocd_scripts())`（核对 `nodu-probe` 公开签名），并在 ELF 解析到 `_SEGGER_RTT` 符号地址时优先调用 `Session::rtt_open_at`（校验控制块通道缓冲区在 RAM 内且不重叠）；无符号时维持全 RAM 扫描回退。
   - 同步更新 `observe.rs` 测试桩与 `fake_openocd.rs` 中假 RAM `_SEGGER_RTT` 控制块的上下行通道缓冲区指针（指向合法假 RAM 地址区间且不重叠），确保所有 `observe-*.cjs` 与 `cli-ext-e2e.cjs` 测试通过。

7. **[低 3] 单独调用 `generateKeil` 时传入 `prepare: true`**（`review.md` 低第 3 条）：
   - `nodu-embedded-server.ts` 第 337 行单独执行 `generateKeil`（此处第 336 行已确保 `project.trusted`）调用 `configure` 时传入 `{ path: project.path, force: true, prepare: true }`（`NoduEmbeddedServer.request` 会自动注入 `hostPath`）；若准备阶段（钩子或字模）失败，像配置失败一样抛出明确的错误消息。检查并同步可能断言该 `configure` 参数的单测。

验证要求（必须真实运行并全部通过）：
- `cd desktop/native && NODU_STM32_TOOLKIT_DEV="$PWD/../.tools/stm32/darwin" cargo test -p nodu-embedded -p nodu-probe -p nodu-font && cargo clippy -p nodu-embedded --all-targets --features test-doubles`
- `cd desktop && npm run compile --workspace @scope/studio-extension`
- `cd desktop && NODU_EMBEDDED_BIN="$PWD/native/target/debug/nodu-embedded" NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" NODU_WORKBENCH_TOOLKIT="$PWD/.tools/stm32/darwin" NODU_PERIPHERAL_TOOLKIT="$PWD/.tools/stm32/darwin" node --test scope-extension/test/observe-*.cjs scope-extension/test/components-*.cjs scope-extension/test/workbench-integration-*.cjs scope-extension/test/keil-*.cjs scope-extension/test/embedded-server-lifecycle.cjs`

结束时将报告写入 `agents/runs/integration-followup.report.md`，并作为最后一条回复输出。
