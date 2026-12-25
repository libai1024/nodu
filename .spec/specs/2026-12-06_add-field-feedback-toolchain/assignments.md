# 模块所有权与共同规则

仓库根：`/Users/wangwei/Model/k210-studio`。应用源码在 `desktop/`。先读 `spec.md`、`contracts.md` 和本文件，再读自己 lane 涉及的现有代码。

## 所有 lane 的共同规则

1. **工作区带有未提交的基线，没有其他备份。** 禁止 `git checkout`、`git restore`、`git stash`、`git reset`、`git clean`、`git commit`、`git add`、分支与远端操作。只读的 `git status`、`git diff`、`git log`、`git show` 可以用。想看某文件的开工前版本：`git show refs/nodu/snapshots/2026-12-06-pre-field-feedback:<路径>`。
2. **只写自己 Scope 内的文件。** 需要别人范围内的改动时，写进最终报告的“集成请求”，不要自己改。发现别的 lane 的中间状态让编译失败，等待后重试，仍失败就在报告里说明，不要去修。
3. **不接触用户环境。** 开发与测试一律使用临时目录：`export NODU_DACIR_HOME=$(mktemp -d) NODU_EMBEDDED_HOME=$(mktemp -d)`。不读写 `~/.nodu`、`~/.nodu-dacir`，不启动 `/Applications/Nodu.app`，不修改 `/Users/wangwei/Project` 下的任何文件。
4. **不访问实板。** 本机接着用户的 ST-LINK 与毕设板。除 USB 枚举外，未获主会话明确放行，不运行任何会连接探针的命令（包括 OpenOCD、`identify`、`flash`、`reset`）。
5. **环境。** `export PATH=/opt/homebrew/opt/node@24/bin:$HOME/.cargo/bin:$PATH`。开发工具包：`desktop/.tools/stm32/darwin`（Arm GNU 14.2、CMake、Ninja、OpenOCD 0.12、cube-f1 / cube-f4）。TypeScript 编译：`cd desktop && npm run compile --workspace @scope/studio-extension`。Rust：`cd desktop/native && cargo test -p <crate>`。Node 测试用 `node --test`，文件为 `.cjs`，读取编译后的 `scope-extension/lib`。
6. **代码约定。** 跟随所在文件的风格。Rust 工作区禁用 `unsafe`，开启 clippy pedantic，新代码不得引入新的警告。面向用户的消息用中文，错误带稳定 `code`。新文件带 `// SPDX-License-Identifier: MIT`。不加解释改动过程的注释。
7. **依赖。** 尽量不加。确需新增时选择发布超过 7 天的固定版本，用包管理器命令添加，并运行 `cd desktop && npm run check:licenses`。Rust 新 crate 的依赖写在自己的 `Cargo.toml`，不改根 `Cargo.toml` 的 `[workspace.dependencies]`。
8. **测试。** 行为改动配回归测试，覆盖失败、取消、越界和老工程兼容。能用真实 GCC 的地方用真实 GCC（工具包路径通过环境变量传入，缺失时跳过并说明）。
9. **最终报告**（中文，简洁）：做了什么；改动与新增的文件清单；运行过的验证命令与结果摘要；未完成或未验证的部分；集成请求；发现的范围外问题。只报告真实运行过的结果。

---

## 第一波

### core-build
- **Goal**：清单新字段、构建文件版本 2、钩子、保留区、体积报告、`size-debug`、升级构建文件、工具包回退（contracts §1、§2、§3.1）。
- **Scope**：`desktop/native/crates/nodu-embedded/**`；`desktop/scope-extension/resources/stm32/templates/common/**`、`templates/templates.json`、`diagnostics.zh-CN.json`；`desktop/scope-extension/resources/embedded-core/profiles.json`（仅追加新 `nodu.cmake` 摘要）；新增 `desktop/scripts/stm32-build-model.test.cjs`。
- **Excluded**：`scope-extension/src/**`、其他 crate、`resources/stm32/boards/**`、`resources/stm32/components/**`、Keil 资源。不实现观测、组件、字体、主机测试方法（第二波）。
- **Output**：侧车实现与单元测试；真实 GCC 集成测试覆盖：外部 `cmake --preset debug`、库扫描与 `-w`、钩子一次性、保留区三处拦截、`size-debug`、体积报告、老工程升级（未改文件替换、改过文件保留并给出提案）。
- **Verification**：`cd desktop/native && cargo test -p nodu-embedded --lib`；`cd desktop && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scripts/stm32-build-model.test.cjs`。

### probe
- **Goal**：新 crate `nodu-probe`：ELF/DWARF 符号与类型布局、表达式解析、原始字节到 JSON 的解码与标量编码、OpenOCD TCL 客户端（不停机 `read_memory` / `write_memory`）、RTT 通道、显存解码与 PNG 编码（contracts §3.2 的库层）。
- **Scope**：`desktop/native/crates/nodu-probe/**`（新建）；`desktop/native/Cargo.lock` 由 cargo 更新。
- **Excluded**：`nodu-embedded` 与其他 crate、根 `Cargo.toml`、任何实板访问。
- **Output**：库 API（会话对象：打开、读内存、读表达式、写标量、帧缓冲、RTT 读写、关闭）与说明文档 `crates/nodu-probe/README.md`，供第二波接入；模拟 OpenOCD TCL 服务端的集成测试；用工具包 GCC 现编的夹具 ELF（结构体、位域、枚举、数组、指针、静态变量、联合体、`float/double`）；断言发出的命令集合符合 contracts §6.1。
- **Verification**：`cd desktop/native && cargo test -p nodu-probe`（夹具需要 `NODU_STM32_TOOLKIT_DEV`，缺失时相关用例跳过并打印原因）。

### cli-mcp
- **Goal**：`nodu` CLI 与 MCP Server，覆盖当前已有的侧车能力（`status/doctor/version/build/flash/run/probes/ports/identify/reset/monitor/trust`）；单文件打包；PATH 安装函数（contracts §4、§5）。
- **Scope**：`desktop/scope-extension/src/node/cli/**`（新建）；`desktop/scope-extension/resources/cli/**`（新建，含 `nodu`、`nodu.cmd` 启动脚本）；`desktop/scripts/build-cli.cjs`（新建）；`desktop/scope-extension/test/cli-*.cjs`（新建）；`desktop/package.json` 的 scripts；`desktop/scripts/package-electron.cjs` 与其测试中的必需文件清单；`desktop/.gitignore`；`desktop/scope-extension/src/node/nodu-embedded-server.ts` 仅限让它可在 Theia 之外实例化所必需的最小改动。
- **Excluded**：浏览器端、侧车 Rust、共同服务、`nodu-embedded-protocol.ts`。界面菜单入口归第三波 gui，本 lane 只导出 `cliShimStatus()` / `installCliShim()`。
- **Output**：命令实现与 `--json` 契约测试（用假侧车或 `NODU_EMBEDDED_BIN` 指向测试桩）；MCP 握手、工具列表、只读默认、路径白名单测试；真实侧车加临时共同服务的 `nodu build` 端到端测试（需工具包）；打包产物在 `resources/cli/` 可用 `node` 直接运行。
- **Verification**：`cd desktop && npm run compile --workspace @scope/studio-extension && node scripts/build-cli.cjs && node --test scope-extension/test/cli-*.cjs`。

### keil-libs
- **Goal**：Keil 工程按库分组，头文件路径、宏、单文件警告与优化选项与真实编译列表一致；`ThirdParty/`、`Lib/` 与 `nodu.json` 变化触发同步判断（contracts §1、§2 中库目标与 `-w` 约定）。
- **Scope**：`desktop/scope-extension/src/node/nodu-keil-project.ts`、`nodu-keil-layout.ts`、`nodu-keil-compatibility.ts`、`nodu-keil-build.ts`；`src/common/nodu-keil.ts`；`resources/stm32/keil/**`；`test/keil-*.cjs`；`desktop/scripts/stm32-keil*.test.cjs`；`docs/keil-projects.md`。
- **Excluded**：`nodu-embedded-server.ts`、CMake 模板、Rust。
- **Output**：分组规则（库名取库根目录名，组名 `Lib <名称>`）；AC5 / AC6 两个 Target 的单文件选项；用手写 `compile_commands.json` 夹具验证，另附一条在 core-build 落地后可运行的真实配置用例（暂不可运行时标记跳过条件）。
- **Verification**：`cd desktop && npm run compile --workspace @scope/studio-extension && node --test scope-extension/test/keil-*.cjs scripts/stm32-keil*.test.cjs`。

### firmware-kits
- **Goal**：版本化固件组件与板卡包：RTT 兼容通道 `nodu_rtt`（自行实现控制块布局，可重定向 `printf`）、轻量 `printf`（含 `%f`）、主机单测脚手架（`tests/`、ASan/UBSan、最小断言头文件）、HSE 8 MHz → 72 MHz 且 CSS 失效回退 HSI 的时钟实现、BluePill 与立创地阔星等核心板包。
- **Scope**：`desktop/scope-extension/resources/stm32/components/**`（新建，含 `manifest.json`）；`desktop/scope-extension/resources/stm32/boards/<新板卡>/**`；`desktop/scripts/stm32-components.test.cjs`（新建）；`docs/stm32-components.md`（新建）。
- **Excluded**：Rust、TypeScript 源码、`templates/common/**`、现有板卡包。
- **Output**：`components/manifest.json`（每个组件的 id、版本、文件到工程路径的映射、可选项、所需清单改动），格式写清楚，供第二波 `addComponent` 通用实现；每个组件在临时工程里用真实 GCC 编过（F103 与 F407）；RTT 控制块布局用主机测试核对字段偏移与 `"SEGGER RTT"` 标识；轻量 printf 的主机对照测试；板卡事实带来源与核对日期，未核对的 LED 等不写入已核对字段。
- **Verification**：`cd desktop && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scripts/stm32-components.test.cjs`。

### font
- **Goal**：新 crate `nodu-font`：扫描源码字符串中的非 ASCII 字符，按点阵字体生成 C 数组与查找表；支持 BDF 与 Unifont HEX 输入；内置 12 px 与 16 px 开源点阵字体（许可与来源核对通过才内置）。
- **Scope**：`desktop/native/crates/nodu-font/**`（新建）；`desktop/scope-extension/resources/fonts/**`（新建）；字体许可材料与 `desktop/THIRD-PARTY-NOTICES.md` 的对应小节；许可证检查脚本中登记字体所必需的改动。
- **Excluded**：`nodu-embedded`、其他 crate、根 `Cargo.toml`。
- **Output**：库 API 与命令行入口；输出格式文档（字节序、扫描方向、索引表、查找函数原型）；同一输入在不同平台字节一致的测试（固定换行与排序）；来源 URL、版本、SHA-256、许可文本记录；若内置不成立，报告原因并保留外部字体输入路径。
- **Verification**：`cd desktop/native && cargo test -p nodu-font`；`cd desktop && npm run check:licenses`。

---

## 第二波（第一波验收后放行）

### integration
- **Goal**：把 `nodu-probe`、组件、字体、主机测试接入侧车与后端：contracts §3.2、§3.3 的方法与事件、设备队列互斥与挂起恢复、RTT 作为监视来源、共同服务与停核调试互斥、TypeScript 协议类型与允许列表。
- **Scope**：`desktop/native/crates/nodu-embedded/**`；根 `Cargo.toml`（仅登记工作区依赖）；`desktop/scope-extension/resources/embedded-core/**`；`src/common/nodu-embedded-protocol.ts`、新增 `src/common/nodu-observe.ts`；`src/node/nodu-embedded-server.ts`、`src/node/nodu-workbench.ts`；`test/observe-*.cjs`、`test/components-*.cjs`（新建）；`desktop/scripts/build-native.cjs` 如需登记新二进制。
- **Excluded**：`src/node/cli/**`、浏览器端、Keil 生成器、`nodu-probe` 与 `nodu-font` 内部（缺陷写进报告）。
- **Verification**：`cd desktop/native && cargo test -p nodu-embedded -p nodu-probe -p nodu-font`；`cd desktop && npm run compile --workspace @scope/studio-extension && node --test scope-extension/test/observe-*.cjs scope-extension/test/components-*.cjs scope-extension/test/workbench-integration-*.cjs`。

### cli-ext
- **Goal**：CLI 与 MCP 补齐 `size/read/watch/write/mem/symbols/fb/test/fonts/upgrade/component` 与对应 MCP 工具，`monitor --rtt`。
- **Scope**：`desktop/scope-extension/src/node/cli/**`、`test/cli-*.cjs`、`resources/cli/**`。
- **Excluded**：其余全部。
- **Verification**：`cd desktop && npm run compile --workspace @scope/studio-extension && node scripts/build-cli.cjs && node --test scope-extension/test/cli-*.cjs`。

---

## 第三波

### gui
- **Goal**：界面入口：容量条保留区与体积列表、`size-debug`、工程设置中的保留区与库、升级构建文件提示、实时观测面板（变量表、显存镜像）、串口监视器的 RTT 来源、组件添加、“安装 nodu 命令到 PATH”。遵循 `DESIGN.md`、`docs/design/stm32-ide-redesign-20261113/`，界面不放过程说明。
- **Scope**：`desktop/scope-extension/src/browser/**`、`src/electron-browser/**`、`style/**`、`src/common/nodu-zh-cn.ts` 等界面文案、界面相关测试。
- **Excluded**：后端、侧车、协议文件（需要的字段写进集成请求）。
- **Verification**：`cd desktop && npm run compile --workspace @scope/studio-extension && npm run check:brand && npm run test:workbench --workspace @scope/studio-extension`，另加新面板的测试文件。

### review
- **Goal**：独立评审自快照以来的全部改动：设备安全（contracts §6）、保留区、钩子执行、路径与命令注入、信任门禁、并发与取消、Windows 路径与进程行为、老工程兼容。
- **Scope**：只读。产出 `review.md`（问题、位置、严重程度、复现或依据、建议）。
- **Verification**：主会话逐条核对，高风险项转为修复任务。

### docs
- **Goal**：用户文档：`docs/cli.md`、`docs/nodu-json.md`、`docs/embedded-workbench.md` 增补、`docs/README.md` 导航、`desktop/README.md` 开发说明。只写已实现并验证的行为。
- **Scope**：`docs/**`（不含历史版本目录与 `docs/keil-projects.md`、`docs/stm32-components.md`）、`desktop/README.md`。
- **Verification**：文档中的每条命令由主会话抽查执行。
