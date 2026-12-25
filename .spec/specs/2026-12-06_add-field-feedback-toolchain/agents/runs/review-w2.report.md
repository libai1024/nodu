# review-w2 报告（第二轮只读独立评审）

## 做了什么

对快照 `refs/nodu/snapshots/2026-12-06-pre-field-feedback` 至当前工作区的全部改动（49 个已存在文件的修改与 163 个新增文件）完成了第二轮独立只读代码评审，重点逐行审查了第二波及全部续作（`integration`、`cli-ext`、`gui`、`docs`、`core-build-followup2`、`keil-libs-followup`、`cli-ext-followup`、`probe-followup2`），逐条复核了 [`review-wave1.md`](file:///Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/review-wave1.md) 中的未勾选项，并在隔离临时目录（无硬件、无真 OpenOCD）中构造反例复现了关键并发与安全边界问题：

1. **侧车观测会话、挂起恢复与写入门禁审查**（[`observe.rs`](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/observe.rs)、[`service.rs`](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/service.rs)、[`openocd.rs`](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-probe/src/openocd.rs)）：
   - 核实侧车内部设备队列在烧写/识别前先 `shutdown` 并 `wait` 观测 OpenOCD 退出，退出时 `Drop for Observer` 清理进程。
   - 发现 **1 项高风险**（`writeSymbol` 在 `verify()` 因读保护或读取失败返回 `Ok(None)` 时静默放行写入，且 `verified` 缓存跨会话保留无法感知外部 Keil/编程器改写）与 **1 项中风险**（`observeOpen` 释放锁后 `.expect("installed above")` 并发清空可 panic 致 `device_busy` 永久死锁；后台 `poll` 线程持 `self.live` 锁执行最长 15 秒重连会阻塞整个侧车 `serve_lines` 标准输入循环），以及 **1 项低风险**（`probe` 续作 2 新增的 `Session::open_strict` 与 `Session::rtt_open_at` 尚未接入 `observe.rs`）。
2. **共同服务互斥、多端订阅与联动快照审查**（[`service.cjs`](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/resources/embedded-core/service.cjs)）：
   - 发现并在临时目录实测复现 **1 项高风险**（`PROBE_METHODS` 未计入 `activeDevices` / `activeDeviceOwner`，`observeOpen` 与 `debugAcquire` 并发时侧车在 `identify` 后自动恢复观测 OpenOCD #1，而 `acquireDebug` 继续拉起带 `gdb-attach { halt }` 的停核 OpenOCD #2，造成两个 OpenOCD 同时争抢同一 ST-LINK；且非所有者可取消观测队列操作）。
   - 发现并在临时目录实测复现 **1 项中风险**（`rttStatus` 未按订阅客户端过滤，另一窗口或 CLI 打开 RTT 时当前窗口误显示“已连接”，发送报 `notSubscribed` 且点击“关闭”无法复位状态；跨客户端 `rttOpen` 切换通道会强拆他人会话）。
   - 核实联动快照对 `libraries`、`includeDirs`、`reserveTailKiB` 的处理与 `hooks`/`fonts` 的拒绝提示，以及 `coreDigest` 版本握手行为符合契约。
3. **OpenOCD 替身隔离审查**（[`Cargo.toml`](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/Cargo.toml)、[`fake_openocd.rs`](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/fake_openocd.rs)、[`probes.rs`](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/probes.rs)、[`build-native.cjs`](file:///Users/wangwei/Model/k210-studio/desktop/scripts/build-native.cjs)）：
   - 核实 `test-doubles` 默认关闭、`nodu-fake-openocd` 绑定 `required-features = ["test-doubles"]`、`NODU_TEST_PROBES` 受 `#[cfg(feature = "test-doubles")]` 保护，发行构建不留任何替身入口。
4. **固件组件、主机单测与字模生成审查**（[`components.rs`](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/components.rs)、[`host_test.rs`](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/host_test.rs)、[`paths.rs`](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-font/src/paths.rs)）：
   - 发现并在临时目录实测复现 **1 项高风险**（`addComponent` 在 `apply: true` 下未检查工程信任状态，且写 `.nodu/components/**` 提案与 `.nodu/build.lock` 时跟随 `.nodu` 符号链接越界写入工程目录之外；`keepModified` 分支还会覆盖 `nodu.lock.json` 中已有文件的摘要）。
   - 核实 `test` 与 `generateFonts` 的信任检查、参数过滤、超时回收与输出路径符号链接防护到位。
5. **CLI/MCP、Keil 构建门禁、界面与文档审查**：
   - 核实第一波未勾选项（R-H1、R-M1～R-M5、R-M7、R-M8 及各项低风险续作）已修复（其中 R-M6 暂存二进制刷新遗留归入低风险项）。
   - 发现 **3 项低风险细节**：单独调用 `generateKeil` 未传 `prepare: true`；PATH 安装对话框在 `conflict`（同名非 Nodu 程序冲突）分支给出了强制覆盖命令 `ln -sf`；`nodu component --help` 示例将 `upSize` 误写为 `upBuffer`。

完整问题清单、文件行号、复现命令与修复建议已写入 [`review.md`](file:///Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/review.md)（共 **0 严重 / 3 高 / 2 中 / 5 低**）。

---

## 新增与修改的文件清单

严格遵守只读评审范围，**未修改仓库内任何源码、配置、测试或已有文档**，仅创建/更新以下两个任务包文件：

- [`review.md`](file:///Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/review.md)（新建）
- [`review-w2.report.md`](file:///Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/agents/runs/review-w2.report.md)（新建）

---

## 运行过的验证命令与结果摘要

以下命令均在显式设置临时 `NODU_DACIR_HOME` 与 `NODU_EMBEDDED_HOME` 的隔离目录中真实运行，结束后已自动清理临时目录，未执行任何 git 写操作，未连接任何下载器或实板：

1. **快照与工作区全量比对（只读）**：
   - 使用 `git ls-tree -r refs/nodu/snapshots/2026-12-06-pre-field-feedback` 与工作区文件 SHA-1 比对：确认自快照以来共 **49 个修改文件、163 个新增文件、0 个删除文件**。
2. **反例复现 1：`addComponent` 未信任工程写入与 `.nodu` 符号链接越界**：
   - 在 `mktemp -d` 中构造未信任工程并令 `.nodu -> $OUTSIDE`、预置修改过的 `App/nodu_rtt.c`，通过管道向 `desktop/native/target/debug/nodu-embedded` 发送单条 `addComponent {id:"rtt", apply:true}`：**复现成功**（返回 `ok: true, applied: true`，并在工程外的 `$OUTSIDE` 下创建了 `build.lock` 与 `components/rtt/App/nodu_rtt.c`）。
3. **反例复现 2：`service.cjs` 并发启动双 OpenOCD（`observeOpen` + `debugAcquire`）与跨端 `rttStatus` 订阅错位**：
   - 在 `mktemp -d` 中以假侧车脚本与假 OpenOCD 脚本（重写临时 `toolkit.json` 摘要，不触碰真 OpenOCD 或 USB）启动两个真实 `embedded-core/client.cjs` 桌面客户端连接真实 `service.cjs`：
     - 并发发起 `observeOpen` 与 `debugAcquire`：**复现成功**（侧车在 `identify` 后恢复观测会话 `o-1`，同时 `service.cjs` 成功拉起停核调试 OpenOCD 并返回 `sessionId`）。
     - 客户端 1 打开 `rttOpen` 后由客户端 2 调用 `rttStatus`、`rttWrite`、`rttClose`：**复现成功**（`c2StatusOpen: true`、`c2WriteErr: "notSubscribed"`、`c2CloseStillOpen: true`）。
4. **现有组件主机测试与 MCP 安全门禁测试复验**：
   - `node --test desktop/scripts/stm32-components.test.cjs`：**13/13 通过**（同时确认未设 `NODU_EMBEDDED_BIN` 时仍命中 11 月 5 日暂存的 `scope-extension/resources/bin/darwin-arm64/nodu-embedded`）。
   - `node --test desktop/scope-extension/test/cli-mcp.cjs`：**7/7 通过**（验证默认 12 工具、`--allow-device-write` 16 工具、启动期 `--confirm-compatible`、省略 `--project` 兜底与未信任工程拦截）。

---

## 未完成或未验证的部分及原因

1. **真实 ST-LINK 与 STM32F103/F407 实板联调未运行**：实板已拔除且任务规则禁止运行访问下载器的命令，真实 OpenOCD 在低功耗睡眠、SWD 断线重连、读保护芯片、F407 扇区擦写与高频 RTT 流量下的表现留待人工实板验收。
2. **Windows 实机与真实 Keil µVision（ARMCC v5 / ArmClang v6）未运行**：当前运行环境为 macOS arm64，Windows Job Object 进程树回收、`nodu.cmd` / `Nodu.exe` 启动及 Keil µVision 实编 `.uvprojx` 留待 Windows 实机验收。

---

## 给主会话的集成请求

建议在合入收尾阶段按优先级处理以下事项（详见 [`review.md`](file:///Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/review.md)）：

1. **优先修复 3 项高风险问题**：
   - 在 `service.cjs` 中将 `PROBE_METHODS` 纳入 `activeDevices` / `activeDeviceOwner` 互斥，并在 `acquireDebug` 的 `identify` 返回后再次检查 `observers`，杜绝双 OpenOCD 并发抢占 ST-LINK。
   - 在 `service.rs` 的 `addComponent`（`apply: true`）补齐 `self.trusted(&project)?` 门禁，并在 `components.rs` 与 `build::lock_build` 中复用父目录 `canonicalize` + 符号链接拒绝校验（同时修正 `keepModified` 覆盖 `nodu.lock.json` 摘要的问题）。
   - 在 `observe.rs` 的 `write_symbol` 中要求 `verify(...)? == Some(true)`（拒绝 `None` fail-open），并将 `verified` 缓存收敛到单次 `Live` 连接生命周期以防外部 Keil 重刷后沿用过期符号地址。
2. **处理 2 项中风险与 5 项低风险收尾项**：
   - 修复 `service.cjs` 的 `rttStatus` 客户端订阅过滤与跨端 `rttOpen` 冲突拦截；消除 `observe.rs:774` 的锁外 `.expect()`、为 `service.rs` 忙标志增加 Drop 守卫、避免 `poll()` 持锁重连阻塞主循环；将 `nodu-probe` 的 `open_strict` 与 `rtt_open_at` 接入 `observe.rs`；补齐 `generateKeil` 的 `prepare: true`；移除 PATH 安装对话框 `conflict` 分支的 `ln -sf`；修正 `project-tools.ts:99` 的 `upSize` 示例。
3. **刷新暂存产物与合规清单**：
   - 代码修复后执行 `npm run build:native` 与 `npm run build:cli`（并建议在 `package-electron.cjs` 中由隔离工作区现编 `nodu-cli.cjs`），同步更新 `native-dependencies/manifest.json` 摘要与内置字体许可登记。

---

## 发现的范围外问题

- [`desktop/scripts/package-electron.cjs:691-698, 867-899`](file:///Users/wangwei/Model/k210-studio/desktop/scripts/package-electron.cjs#L691-L698) 在隔离打包工作区重编 `@scope/studio-extension` 后不会重新执行 `scripts/build-cli.cjs`，而是直接从主工作树复制已有的 `scope-extension/resources/cli/nodu-cli.cjs`（已一并记入 `review.md` 低风险项供收尾参考）。
