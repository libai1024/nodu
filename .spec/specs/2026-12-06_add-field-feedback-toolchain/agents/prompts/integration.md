# 你的 lane：integration（第二波）

第一波已经完成并通过主会话验收。先读第一波各 lane 的报告，了解已有的 API、文件和它们提出的集成请求：
`agents/runs/core-build.report.md`、`probe.report.md`、`firmware-kits.report.md`、`font.report.md`、`keil-libs.report.md`、`cli-mcp.report.md`（都在任务包目录下），以及 `desktop/native/crates/nodu-probe/README.md`、`desktop/native/crates/nodu-font` 的文档、`docs/stm32-components.md`。主会话在本提示末尾追加了“主会话补充”，其中的事项优先。

你的任务是把这些能力接成用户可用的方法（contracts.md §3.2、§3.3），贯通“侧车 → 共同服务 → Theia 后端”。

## 侧车 `nodu-embedded`
1. **观测**：`listSymbols`、`readMemory`、`readSymbols`、`writeSymbol`、`readFramebuffer`、`observeOpen/Update/Close`、`rttOpen/Write/Close`。
   - 下载器选择、速度、目标配置沿用 `stlink.rs` 的现有做法（`select_probe` 与资源锁），把启动参数交给 `nodu-probe`。
   - ELF 取当前有效构建产物（`build::current_artifact`），没有有效构建时给出明确错误；`bundle` 写入结果。
   - 互斥：一次性读写走设备队列。持续会话（观测与 RTT 共用一个 OpenOCD 进程）由会话管理器持有；`identify/flash/reset/restore/flashImage/...` 到来时先挂起会话（发 `observe.state: suspended`），完成后自动恢复（参考监视器在串口 ISP 时的 `lend/resume` 做法）；恢复失败时会话关闭并给出原因。服务退出时结束 OpenOCD。
   - `writeSymbol` 要求工程已信任，地址在芯片 RAM 范围内，类型为标量或枚举。
   - `verified`：按 contracts §3.2，每个“芯片 UID + 构建产物”组合在会话内只比对一次。
   - RTT 作为监视来源：事件与快照按 contracts §3.2（`port: "rtt:<通道>"`）。串口监视器与 RTT 可以同时存在（它们占用不同资源），梳理 `monitor.rs` 现有“单一监视器”假设，决定是并存还是互斥，并让事件里的 `port`/`session` 足以让前端区分。
2. **组件**：`listComponents`、`addComponent`，按 `resources/stm32/components/manifest.json` 通用实现：占位符替换、不覆盖用户改过的文件（与 core-build 的升级机制一致，复用其实现）、写锁文件、`apply:false` 预览。
3. **字体**：`generateFonts`，以及在 `build` 中钩子之后、configure 之前自动执行（清单没有 `fonts` 时零开销）；生成警告进入构建诊断；失败使构建失败（`phase: "font"`）。
4. **主机测试**：`test`（构建队列），按 firmware-kits 的 `host-test` 约定配置、编译、运行并解析结果；没有 `tests/` 或没有主机编译器时返回 `unavailable` 与原因；支持取消与超时。
5. `ping.capabilities` 补齐；根 `Cargo.toml` 登记 `nodu-probe`、`nodu-font` 为工作区依赖。

## 共同服务与后端
6. `resources/embedded-core/service.cjs`：新方法里会访问下载器的那些，要纳入与停核调试会话的互斥（存在调试会话时返回 `debugBusy`；`debugAcquire` 之前要求先关闭观测会话或自动挂起，二选一并写明），并遵守它现有的设备互斥、取消与多客户端事件分发规则。这个文件被 Nodu 与 DACIR 共用且有核心摘要握手，改动要小而集中；`protocol.json`/`protocol.d.ts` 按需同步。
7. `src/common/nodu-embedded-protocol.ts`：`EMBEDDED_METHODS` 加入新方法；新增 `src/common/nodu-observe.ts` 放观测、组件、字体、测试、体积、升级相关的 TypeScript 类型（供 CLI 与界面共用）；`ProjectStatus`、`BuildResult`、`Capacity` 按 contracts §3.1 扩展。
8. `src/node/nodu-embedded-server.ts`：超时表、参数校验（路径必须绝对等）、`build` 经 Keil 门禁时把 `size`、`hooks` 等新结果字段透传；`toolkitProject` 等处的预设映射支持 `size-debug`。

## 测试
- Rust：会话管理器用可注入的假探针后端测试挂起与恢复、互斥、取消、服务退出清理。
- Node：`scope-extension/test/observe-*.cjs`、`components-*.cjs`：通过真实共同服务与真实侧车（临时 `NODU_DACIR_HOME`/`NODU_EMBEDDED_HOME`，侧车用你新编译的二进制，经 `NODU_EMBEDDED_BIN` 传入），OpenOCD 用假程序替身（`nodu-probe` 提供的假 OpenOCD，或通过一个只在测试中生效的环境变量指定替身，替身机制不得在发行路径上留下可被滥用的入口，写明你的做法）。覆盖：按符号读结构体、帧缓冲、RTT 收发、与烧写互斥后的自动恢复、调试会话存在时的拒绝、组件安装后真实编译、字体生成进入构建、`test` 返回结构化结果。
- 现有 `workbench-integration-*.cjs`、`workbench-debug*.cjs`、`scripts/*.test.cjs` 中与共同服务相关的测试保持通过。
- 完成后运行 `node scripts/build-native.cjs` 是否必要由你判断：测试应能直接使用 `native/target` 下的二进制；不要覆盖 `scope-extension/resources/bin/` 里已暂存的二进制，除非主会话补充里另有说明。
