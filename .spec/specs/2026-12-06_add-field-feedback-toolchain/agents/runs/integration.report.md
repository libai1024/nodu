# integration lane 报告（第二波）

## 结论
contracts §3.2、§3.3 的方法已在侧车、共同服务和 Theia 后端三层接通，主会话补充里的 9 项都已落实。lane 的 Verification 命令真实运行并通过：Rust 179 项、Node 45 项全部通过。相邻的现有测试也都跑过：keil、workbench、cli 和 scripts 中与共同服务相关的测试共 416 项，全部通过。

本 lane 没有执行任何 git 写操作，没有运行任何访问下载器或实板的命令，也没有改动 `scope-extension/resources/bin/` 中已暂存的二进制。所有测试都使用临时的 `NODU_DACIR_HOME` 和 `NODU_EMBEDDED_HOME`。类型标记 `agents/runs/integration.types-ready` 在开工后先行交付。

## 做了什么

### 1. 类型（先行交付）
- 新增 `src/common/nodu-observe.ts`，包含：
  - 体积报告、升级、保留区、钩子；
  - 观测（符号、值、写入、显存、会话快照与事件）；
  - RTT 监视来源（`RTT_PORT_PREFIX`、`isRttPort`）；
  - 组件、字体、主机测试；
  - 命令行安装状态（从 `cli/install.ts` 仅导出类型）。
- `nodu-embedded-protocol.ts` 的改动：
  - `EMBEDDED_METHODS` 加入 `upgradeProject`、`sizeReport`、`listSymbols`、`readMemory`、`readSymbols`、`writeSymbol`、`readFramebuffer`、`observeOpen`、`observeUpdate`、`observeClose`、`observeStatus`、`rttOpen`、`rttWrite`、`rttClose`、`rttStatus`、`listComponents`、`addComponent`、`generateFonts`、`test`、`cliStatus`、`cliInstall`。
  - `ProjectStatus` 增加 `buildFiles`、`reserve`、`manifestError`、`inputDigest`；`manifest` 改为完整的 `ProjectManifest`，覆盖 contracts §1 的全部字段。
  - `BuildResult` 增加 `hooks`、`fonts`、`size`、`sizeError`、`prepared`、`code`、`message`；`Capacity` 增加 `total` 和 `reserved`；新增 `EraseInfo` 和 `artifact.reserve`。
  - 新增 `BuildArgs`、`ConfigureArgs`、`ConfigureResult`、`BuildOutputEvent`、`ProjectOptions`、`BUILD_PRESETS`。
  - `Diagnostic.source` 增加 `hook` 和 `font`；`MonitorSnapshot.state` 增加 `suspended`；`MonitorData` 增加 `sessionId`。

### 2. 侧车 `nodu-embedded`

**观测**：新增 `observe.rs`。
- 同一工程只用一个 OpenOCD 进程（“link”），观测会话和 RTT 共用它。启动参数来自 `stlink.rs` 新抽出的 `config_args()`，内容是 `select_probe`、资源锁、目标配置、`reset_config none` 和速度；Tcl 端口与 `init` 由 `nodu-probe` 追加。
- `listSymbols` 离线读取 ELF。`readMemory`、`readSymbols`、`writeSymbol`、`readFramebuffer`、`observeOpen`、`rttOpen` 走设备队列：同一工程已有 link 时复用它，否则临时开一个 link，用完即关。
- 设备队列中的其他方法（`identify`、`flash`、`reset`、`restore`、`inspectBoard`、`flashImage`、`restoreImage`、`resetBoard`）执行前先挂起 link，具体是关闭 OpenOCD、释放探针锁，并发出 `observe.state` 和 RTT 的 `monitor.state` `suspended`。任务结束后重新连接：
  - 如果期间有新的构建产物，换用新的 ELF；
  - 重新比对 Flash；
  - 重新打开 RTT；
  - 恢复失败时关闭会话，事件带 `reason` 和 `code`。
- link 损坏（`disconnected`、`timeout`、`processExited`，或 RTT 读线程断开）时，后台线程自动重建一次 link，重建失败就关闭。
- `verified` 按“芯片 UID + 产物摘要”缓存。任何设备任务都会清空这个缓存，因为下载可能改变了 Flash。
- `readSymbols` 在 `verified` 为 false 时仍返回数值，并附带 `warning`。`writeSymbol` 要求工程已信任，`verified` 为 false 时拒绝并返回 `elfMismatch`，“仅 RAM 内的标量和枚举”由 nodu-probe 校验。
- RTT 搜索地址优先用 ELF 中的 `_SEGGER_RTT`，没有这个符号时扫描整个 RAM。显存支持 `ssd1306-col`，清单校验也已同步。
- 服务退出（stdin 关闭）时，在监视器之后关闭 OpenOCD。

**组件**：新增 `components.rs`，按 `docs/stm32-components.md` 实现：
- `families` 必须匹配；组件级和枚举值级的 `requires` 必须已经安装（`componentRequires`）。
- 可选项按 `integer`、`boolean`、`enum` 渲染为文本，未知的可选项或越界值返回 `badRequest`；替换后仍残留占位符视为清单错误。
- 目标文件的摘要等于锁文件中模板或组件的记录（LF 和 CRLF 两种形式都认）时才覆盖，否则返回 `keepModified`，新版本写到 `.nodu/components/<id>/<target>`。
- `edits` 按 `present` 判断是否已经是新写法，`find` 恰好出现一次时才改写，并保持原文件的换行风格。
- JSON Merge Patch 合并结果先经清单校验再写入；锁文件记录 `components.<id>`；`apply:false` 只预览。`listComponents` 返回 `installed`、`installedVersion`、`modified`、`available` 和 `reason`。

**字体**：新增 `fonts.rs`。
- `build::prepare()` 在钩子之后执行 `nodu_font::generate_fonts`；清单没有 `fonts` 时不读取任何文件。
- 警告转为 `source:"font"` 的警告诊断，不会让构建失败；生成失败时返回 `phase:"font"` 和 nodu-font 的错误码。
- `configure{prepare}` 的结果带 `fonts`；字模文件有变化时会重新运行一次 CMake。
- 清单中的 `fonts` 改用 `nodu_font::parse_value` + `validate_all` 校验，`setProjectOptions` 也走这条路径。
- `generateFonts` 走构建队列并持有构建锁。
- `hooks::Failed` 增加 `phase` 字段，`Env` 增加 `fonts` 目录。字体目录依次取 `--fonts`、环境变量 `NODU_FONTS_DIR`、`--resources` 旁边的 `fonts/`。

**主机测试**：新增 `host_test.rs`。
- 走构建队列，要求工程已信任。用工具包的 CMake 加 Ninja 配置 `tests/` 到 `build/host-test`，再编译并运行 `nodu_tests [filter]`。
- 解析 `NODU_TEST_*` 行，得到用例、失败位置、所用检查器和 notice。用例开始后没有结果行的记为 `crashed` 和失败。
- 以下情况返回 `unavailable`：
  - 没有 `tests/CMakeLists.txt`（`noTests`）；
  - 找不到主机编译器（`noHostCompiler`）；
  - 配置失败（`configureFailed`）。
- 编译失败时返回 `phase:"build"`。取消沿用构建队列的 cancel；超时分三段：配置 180 s、编译 300 s、运行默认 120 s（最长 600 s），运行超时返回 `testTimeout`。每一行输出都发 `test.output` 事件。
- `filter` 只接受字母、数字和下划线。

**其他**：`ping.capabilities` 追加 `observe.memory` `observe.session` `observe.rtt` `components` `fonts` `test.host`。根 `Cargo.toml` 登记 `nodu-probe`、`nodu-font` 为工作区依赖，并加了 `[profile.dev.package.nodu-font] opt-level = 3`。

### 3. 共同服务 `embedded-core/service.cjs`
- **与停核调试的互斥**：存在调试租约时，会访问下载器的观测方法返回 `debugBusy`。`debugAcquire` 时如果还有观测或 RTT 会话，返回 `observeBusy`，要求先关闭。两种做法中我选了“要求先关闭”，原因是调试会停核并独占 ST-LINK，自动挂起和恢复跨越的时间不确定。下载和识别引起的挂起与恢复由侧车自己完成，共同服务不参与。
- **多客户端分发**：
  - `observe.*` 事件以及 `port` 以 `rtt:` 开头的 `monitor.*` 事件，只发给该会话的订阅者，不进入串口日志和串口监视器状态。
  - 在注册会话的回复到达之前先到的事件会暂存，回复发出后按原顺序补发。
  - 另一窗口已在观测时，`observeOpen` 返回 `observeBusy`；带 `attach:true` 时加入该会话，且不改变采样内容。
  - `observeClose`、`rttClose` 在还有其他订阅者时只退订，最后一个订阅者退出才关闭原生会话，且仍能收到关闭事件。客户端断开时自动退订；原生服务退出时发出关闭事件。
  - `toolkitIdle` 把观测会话计入在内。`hello.capabilities` 增加 `sharedObserve`。
- **联动工程**：观测方法会把路径映射到最近一次快照构建；没有构建时返回 `noBuild`，构建已过期时返回 `staleBuild`。
- **快照构建 `inputs()`**：
  - 快照现在包含 `build.libraries` 的 `scan` 目录和 `items[].path`，以及 `build.includeDirs`。这些路径会先做校验，非法时返回 `badManifest`。
  - 规范化后的清单只增加 `flash: {reserveTailKiB}`，而且只在设置了保留区时才加；没设置保留区的工程，规范化结果和原来一样，DACIR 一侧的输入摘要不受影响。
  - 带 `build.hooks` 或 `fonts` 的联动工程返回 `linkedPrepareUnsupported`。这个检查同时放在 `configure{prepare}` 上，钩子在任何位置都不会执行。
- **`flashImage`**：要求带上联动工程目录 `projectPath`，否则返回 `projectRequired`。保留区检查因此一定生效；`hardware.cjs` 本来就会传这个参数。
- **字体目录**：服务启动时取 `--resources` 旁边的 `fonts/`，按树摘要复制到服务目录下的 `fonts/<摘要>`，再经环境变量 `NODU_FONTS_DIR` 交给侧车。没有用命令行参数，因为旧版侧车遇到未知参数会直接退出；现在已暂存的旧侧车配合新服务仍能工作（cli-e2e 已验证）。
- `protocol.json` 和 `protocol.d.ts` 没有改动。

### 4. Theia 后端
- **`nodu-embedded-server.ts`**：
  - 增加新方法的超时表；构建队列和观测相关的设备队列方法在收到取消信号时，分别发出 `cancel{queue:'build'}` 和 `cancel{queue:'device'}`。
  - 调用 `buildWithKeil` 时转发其余构建参数。
  - 新增 `cliStatus` 和 `cliInstall`，内部调用 `cliShimStatus()` 和 `installCliShim()`，macOS 传 `{loginShell:true}`。
  - `rttWrite` 的 `text` 按 `writeMonitor` 的规则编码。
  - `toolkitProject` 支持 `size-debug`。
  - `detachTransport` 和 `extensionDir()` 的 try/catch 原样保留。
- **`nodu-keil-build.ts`**：按 `configure{prepare:true}` → 生成并检查 Keil → `build{prepared:true, expectedInputDigest}` 的顺序调用。钩子或字体失败时直接返回 `ok:false` 的构建结果（`phase`、`code`、`hooks`、诊断），不生成 Keil。准备阶段的 `hooks`、`fonts` 和警告诊断合并进最终结果。
- **`scripts/stm32-host.test.cjs`**：“unknown LED is hidden” 断言放宽为“没有已核对 LED 的板卡不提供 blink”，同时断言 `generic-f103c8` 不提供 blink。

### 5. OpenOCD 替身的做法（发行路径上没有入口）
- **编译期特性 `test-doubles`**：默认关闭，`scripts/build-native.cjs` 的发行构建也不会开启。开启后多出两样东西：
  - `probes::list()` 读取环境变量 `NODU_TEST_PROBES`（假 ST-LINK 列表）；发行构建里不存在这段代码。
  - 二进制 `nodu-fake-openocd`（`src/fake_openocd.rs`，`required-features`），是基于 `nodu_probe::mock` 的进程级替身：
    - 把 `<dir>/elf` 指向的 ELF 中各 PT_LOAD 段装进假 Flash，`.data` 装进假 RAM；
    - 提供 UID 区域，在 `_SEGGER_RTT` 处写入 RTT 标识，并让 `uwTick` 每毫秒加一；
    - RTT 先发一条问候，并把收到的下行数据回显；
    - 每次启动和每条 Tcl 命令都记入日志；
    - 遇到一次性命令行（下载、识别）时，按 `<dir>/oneshot-delay-ms` 延时后，以“没有下载器”的方式失败。
- **测试工具包**：`test/observe-harness.cjs` 用 `cargo build --features test-doubles` 构建到 `native/target/test-doubles`，再在临时目录搭一个工具包：真实工具包的符号链接树，其中 `openocd/bin/openocd` 换成替身，`toolkit.json` 改写为替身的大小与摘要，旁边放 `fake-openocd.json` 指向测试目录。这个工具包经现有的 `NODU_STM32_TOOLKIT` / `--toolkit` 传入。
- **完整性检查**：共同服务对工具包的检查照常进行，它会复制工具包并逐个比对摘要；由于 `toolkit.json` 已写入替身的摘要，检查自然通过。
- **结论**：发行程序没有任何“用环境变量替换可执行文件”的开关。

### 6. 测试
- **Rust**（新增 13 项，`nodu-embedded` 现为 93 项）：
  - `observe::tests`：用可注入的假探针后端（`MockOpenOcd` + `Session::attach`）覆盖：
    - 挂起与恢复（观测会话加 RTT），恢复失败时关闭并给出原因；
    - 一次性请求复用 link，以及其他工程返回 `observeBusy`；
    - 外设地址返回 `notInRam`，link 损坏后自动重建，连接中途可取消；
    - RTT 与观测会话共用一个进程，关闭 RTT 不影响观测，两者都关闭后 OpenOCD 退出；
    - 设备任务清空比对缓存，并断言没有发出 halt、reset、program、flash、mww 等命令。
  - `service::observe_service_tests`：
    - 下载被拒绝的同时，观测按 `suspended` → `running` 顺序挂起和恢复；
    - link 正在打开时，烧写和读取返回 `deviceBusy`，取消可以中止打开；
    - stdin 关闭后 OpenOCD 退出；
    - `ping.capabilities` 包含新增项。
  - `components::tests` 4 项，`host_test::tests` 1 项。
- **Node**（7 个文件，`observe-harness.cjs` 只放公共代码）：
  - `observe-session.cjs`：用真实 GCC 构建的 F103 固件（含 rtt 组件，经过 Keil 门禁），覆盖：
    - `listSymbols` 离线；`readSymbols` 按符号读结构体、枚举、位域和 `text`，`verified:true`；
    - `writeSymbol` 只写 RAM 标量，`readMemory` 拒绝外设地址；
    - 帧缓冲 PNG 的像素正确；
    - 观测会话的数据与帧事件，`uwTick` 随时间增大；RTT 中文双向收发；
    - 烧写时自动挂起，结束后自动恢复，OpenOCD 进程先退出再重启；
    - 观测期间 `debugAcquire` 返回 `observeBusy`；调试租约存在时观测返回 `debugBusy`；
    - 板上固件不一致时 `verified:false`，`writeSymbol` 返回 `elfMismatch`；
    - 替身收到的全部命令都在白名单内。
  - `observe-shared.cjs`：两个窗口共享和加入同一会话、退订，最后一个窗口关闭后 OpenOCD 退出；旧版核心握手时提示“请关闭仍在运行的旧版 Nodu/DACIR 后重试”。
  - `components-install.cjs`：同一输入下，侧车写出的文件与参考安装器逐字节一致；预览不写文件；`requires` 检查；用户改过的文件保留并给出提案；锁文件记录正确；加入全部组件后用真实 GCC 零警告编译；F407 不能加入 `clock-hse72`。
  - `components-fonts-tests.cjs`：
    - 字体：`generateFonts` 生成字模，第二次运行 `changed:false`；构建前会自动重新生成，缺字警告进入诊断，而且构建能链接生成的字模；找不到字体文件时构建在 `phase:"font"` 失败，错误码 `fontNotFound`。
    - 主机测试：`test` 返回结构化结果，包括 `noTests`、失败位置、`filter`、非法过滤词、崩溃用例和 `test.output` 事件。
  - `components-linked.cjs`：联动快照包含 `ThirdParty/` 和 `Config/`，保留 `reserveTailKiB`（`capacity.FLASH.reserved` 为 1024）；带钩子或字体的联动工程被拒绝，钩子没有执行。
  - `keil-build.cjs`：断言改为 `prepare` / `prepared`，新增“准备阶段结果合并”和“钩子失败不进入 Keil”两个用例。

## 新增与修改的文件
- **新增**
  - `desktop/native/crates/nodu-embedded/src/{observe,components,fonts,host_test,fake_openocd}.rs`
  - `desktop/scope-extension/src/common/nodu-observe.ts`
  - `desktop/scope-extension/test/{observe-harness,observe-session,observe-shared,components-install,components-fonts-tests,components-linked}.cjs`
- **修改**
  - `desktop/native/Cargo.toml`（工作区依赖、nodu-font 优化级别）
  - `desktop/native/Cargo.lock`（由 cargo 更新，只加了本地依赖边）
  - `desktop/native/crates/nodu-embedded/Cargo.toml`（依赖、`test-doubles` 特性、两个 `[[bin]]`）
  - `desktop/native/crates/nodu-embedded/src/{lib,main,service,build,hooks,manifest,stlink,probes}.rs`
  - `desktop/scope-extension/resources/embedded-core/service.cjs`
  - `desktop/scope-extension/src/common/nodu-embedded-protocol.ts`
  - `desktop/scope-extension/src/node/nodu-embedded-server.ts`
  - `desktop/scope-extension/src/node/nodu-keil-build.ts`
  - `desktop/scope-extension/test/keil-build.cjs`
  - `desktop/scripts/stm32-host.test.cjs`
- **未改**：`nodu-workbench.ts`、`nodu-delivery.ts`、`build-native.cjs`、`protocol.json`、`protocol.d.ts`。交付由 `exportProject` 整树复制，库目录、钩子脚本和保留区都不会漏掉，所以不需要修补。

## 运行过的验证（均为真实运行）
- **lane Verification**：
  - `cd desktop/native && NODU_STM32_TOOLKIT_DEV=… cargo test -p nodu-embedded -p nodu-probe -p nodu-font`：179 项通过，0 失败。
  - `cd desktop && npm run compile --workspace @scope/studio-extension`：通过。
  - `NODU_STM32_TOOLKIT_DEV=… node --test scope-extension/test/observe-*.cjs scope-extension/test/components-*.cjs scope-extension/test/workbench-integration-*.cjs`：45 项全部通过，约 31 s。
- **clippy**：`cargo clippy -p nodu-embedded --all-targets --features test-doubles` 只剩快照里已有的 3 条警告（`flash.rs:97`、`monitor.rs:108/174`）。
- **相邻测试**（临时 HOME）：
  - `scope-extension/test/{keil-*,workbench-*,embedded-server-lifecycle,backend-validation,system-diagnostics,observe-*,components-*}.cjs`：238 项全部通过。
  - `scripts/{shared-client-handshake,desktop-lifecycle,monitor-send,stm32-host,stm32-keil,stm32-keil-libs,stm32-keil-shared,stm32-build-model,stm32-device-context,stm32-flash-command,package-electron}.test.cjs` 加 `scope-extension/test/cli-*.cjs`：178 项全部通过。其中 cli-e2e 使用的是已暂存的旧侧车，说明新服务与它兼容。
  - `NODU_EMBEDDED_BIN=native/target/debug/nodu-embedded node --test scripts/stm32-components.test.cjs`：13 项全部通过。
- **其他检查**：`npm run check:licenses` 通过（clean，1842 个文件）；`npm run check:brand` 通过。

## 未完成或未验证
- **实板**：没有接实板，以下行为都没有在真实 ST-LINK 和 OpenOCD 0.12 上核对：
  - 以 `init` 不停核连接；
  - 挂起后重新 `init`，以及与下载交替进行；
  - RTT 控制块初始化时机，以及 64 KiB Flash 比对的耗时；
  - 运行中读写内存。

  nodu-probe 报告里列出的 9 条 OpenOCD 行为假设，同样适用于本 lane。
- **Windows**：没有实机运行。替身测试依赖 Unix 符号链接和可执行权限，没有在 Windows 上跑过；主机测试在 MSVC 下会返回 `unavailable`。
- **`cliStatus` / `cliInstall`**：只做了编译和接线，没有在测试里调用。前者会执行用户的登录 shell，后者会在 `~/.local/bin` 建链接，属于用户环境。
- **已暂存的二进制**：`resources/bin` 中的侧车没有重新暂存，所以发行路径上的新方法要等 `npm run build:native` 之后才能使用；`nodu-cli.cjs` 也需要重新打包（cli-ext）。
- **几处我自己做的决定**：
  - `addComponent` 一次只加一个组件，依赖必须先装好，没有做成“同一请求内一起加入”。
  - `generateFonts` 和 `addComponent` 不要求工程已信任，因为它们不执行工程代码；`test` 和 `writeSymbol` 要求信任。
  - `observeOpen` 在没有给出表达式时，默认使用 `debug.watch` 和全部 `debug.framebuffers`；帧的采样周期单独用 `frameIntervalMs`，缺省 1000 ms。

## types-ready 之后对类型的改动（逐条）
1. `ObserveOpenArgs` 增加 `attach?: boolean`。
2. `ObserveSnapshot` 增加 `warning?: string`。
3. `TestResult` 增加 `phase?: 'build'|'run'`、`message?`、`exitCode?`。
4. `ObserveFrameEvent` 增加 `address?`；出错时 `png` 和 `sha256` 为空字符串，`error` 有值。字段的必选与可选保持不变，界面 lane 的现有写法不受影响。

## 给主会话的集成请求
1. **打包前**运行 `node scripts/build-native.cjs`，重新暂存 `resources/bin` 中的 `nodu-embedded`。`nodu-fake-openocd` 因为 `required-features` 不会被构建，也不会被暂存。
2. **IR-14**：`Cargo.lock` 又有变化（nodu-embedded 依赖 nodu-probe、nodu-font，没有新增 registry crate），原生许可材料请在定稿后统一重新生成。
3. **contracts.md 登记**：
   - 新方法 `observeStatus`、`rttStatus`，以及 `observeOpen.attach`；
   - `rttWrite` 的结果为 `{session, sent, data}`，与 `writeMonitor` 一致，不是快照；
   - 错误码 `observeBusy`、`noSession`、`notSubscribed`、`componentRequires`、`componentUnsupported`、`componentUnknown`、`componentManifest`、`testTimeout`、`linkedPrepareUnsupported`、`projectRequired`；
   - `observe.frame` 的错误形态；
   - `test` 结果的 `phase`、`message`、`exitCode`、`notices`；
   - 共同服务能力 `sharedObserve`；
   - 环境变量 `NODU_FONTS_DIR`；
   - “调试前必须先关闭观测与 RTT”的规则。
4. **gui**：
   - 开始调试遇到 `observeBusy` 时，提示并提供“关闭观测后调试”的入口；
   - 串口监视器按 `isRttPort(port)` 区分 RTT，并用 `session` 过滤事件；
   - 显存格式选项加入 `ssd1306-col`；
   - 观测加入另一窗口的会话时传 `attach:true`；
   - PATH 安装入口调用 `cliStatus` / `cliInstall`。
5. **cli-ext**：
   - `nodu watch` 在界面已经在观测时应使用 `attach:true`，或改为轮询 `readSymbols`，以免改动界面的观测表；
   - `monitor --rtt` 使用 `rttOpen`、`rttWrite`、`rttClose`；
   - `nodu test` 可以传 `timeoutSec`。
6. **docs**：
   - 联动工程不支持 `build.hooks` 和 `fonts`；
   - 交付和导出得到的独立工程，执行 `cmake --build` 时钩子由 `nodu_prebuild` 执行；
   - 主机测试需要主机编译器；
   - 观测和 RTT 与下载、调试的互斥规则。
7. **DACIR（仓库外）**：直接调用 `flashImage` 时必须带上 `projectPath`，否则会返回 `projectRequired`。仓库内的 `hardware.cjs` 已经带上了。

## 发现的范围外问题
- `process::kill_all()` 会结束本进程登记的所有子进程。在同一个测试进程里调用 `Service::serve()`，会误杀其他并行用例的钩子进程。我已把 `serve` 拆成 `serve_lines` 加 `kill_all`，测试只调用前者；其他调用 `serve()` 的测试也需要留意这一点。
- 工作台交付（`nodu-delivery.ts`）的独立副本里，`size-debug` 档位会按 `debug` 配置。这不影响正确性，但与工程设置不一致。
- `nodu-probe` 没有发现缺陷。
