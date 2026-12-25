# core-build-followup2 报告（续作 2）

## 结论
第一波独立评审提出的 6 项修复与收紧全部完成并通过真实工具链验证。`cargo test -p nodu-embedded --lib`（100/100）、`stm32-build-model.test.cjs` + `stm32-keil-libs.test.cjs`（13/13）、integration Node 套件（45/45）以及相邻模块回归套件（194/194）、`check:licenses`、`check:brand` 全部通过，0 失败，clippy 无新增警告。全程使用临时 `NODU_DACIR_HOME` / `NODU_EMBEDDED_HOME`，未执行任何 git 写操作，未访问任何下载器或实板硬件。

## 做了什么
1. **`flashImage` 保留区 fail-closed 检查**（[service.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/service.rs)）
   - 新增 `bridge_reserve_kib`：当 `flashImage` 携带 `projectPath` 时，先尝试 `Project::open` 并核对 `chip.id() == "STM32F103C8Tx"`；若 `Project::open` 失败（例如旧版侧车不认识新增板卡包），退而直接读取 `<projectPath>/nodu.json`，校验目录与文件存在、JSON 对象合法、`kind == "stm32-hal"` 且 `target.mcu == "STM32F103C8Tx"`，否则以 `notProject` / `badFile` / `badManifest` / `wrongChip` 直接拒绝。
   - 对打开成功与回退分支统一严格校验 `flash` 与 `flash.reserveTailKiB`（非对象、字符串、小数、负数、布尔值或超出擦除边界的值一律返回 `badManifest`，不再按 0 静默放行）。
   - 未携带 `projectPath` 时维持原行为，并在返回的持久化操作记录（及成功时的内嵌 `result`）中写入 `"reserveChecked": false`；已检查时写入 `"reserveChecked": true`。
   - 新增 `dacir_bridge_tests` 单元测试，并在集成测试中补测无法打开工程、芯片不匹配、回退读取未知板卡工程、非法保留区值及缺省 `reserveChecked: false`。

2. **钩子程序解析（`hostPath`、`program`、反斜线拒绝）**（[hooks.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/hooks.rs)、[manifest.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/manifest.rs)、[nodu.cmake](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/resources/stm32/templates/common/cmake/nodu.cmake)、[nodu-embedded-server.ts](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/src/node/nodu-embedded-server.ts)）
   - 侧车 `Env` 与 `build`/`configure` 接受可选 `hostPath`。裸程序名仅按 `hostPath`（未传时按侧车继承的 `PATH`）查找可执行文件，不再预置工具包目录或 `/usr/bin`，并过滤空路径段防止误查当前工作目录；同时将 `search` 目录置于钩子子进程 `PATH` 前列，使 `#!/usr/bin/env python3` 类脚本与裸程序名解析到同一解释器。
   - `hooks[]` 结果与 `build.hook` 事件（`started` / `done` / `failed`）均附带解析出的绝对路径 `program`（未找到程序时省略该可选字段，契合 TS `program?: string`）。
   - `manifest.rs` 与 `nodu.cmake`（配置期与 `cmake -P` 脚本模式）统一拒绝 `run[0]` 含反斜线 `\`，提示改用正斜线 `/`。
   - `NoduEmbeddedServer` 在发往侧车的 `build` 与 `configure` 请求自动注入 `hostPath`：取 `process.env.PATH`，macOS 下只读调用并进程内缓存一次 `loginShellPath()`，合并时保留自定义前置 PATH 且使登录 shell 的目录（如 `/opt/homebrew/bin`）排在默认系统目录 `/usr/bin` 之前。

3. **`configure{prepare, clean}` 与 `build{clean, prepared}` 清理顺序及字体输出验证**（[build.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/build.rs)、[service.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/service.rs)）
   - 新增 `ConfigureRequest` 支持 `clean`：`configure` 在执行 `prepare()`（钩子 → `fonts::generate`）之前清理 `build_dir` 与 `configure.json`。
   - `build` 在 `prepared && expected_input.is_some()` 生效时忽略 `clean`，避免把准备阶段刚写入构建目录的产物删掉；未带 `expectedInputDigest` 时照常先清理再执行准备阶段。
   - 集成测试同时启用钩子（写入 `$NODU_BUILD_DIR/gen.marker` 与 `App/prepared_gen.c`）与内置中文字模生成（`fonts`），验证 `configure{prepare:true, clean:true}` 先清掉旧文件、再生成钩子与字模产物，且经 `build{clean:true, prepared:true, expectedInputDigest}` 编译后构建目录内外的产物均完整保留。

4. **显存格式与 `nodu_probe::Format` 单一来源对齐**（[manifest.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/manifest.rs)）
   - `validate_framebuffers` 直接调用 `s.parse::<nodu_probe::Format>()` 校验显存格式（含 `ssd1306-col`），并在单元测试中以穷尽 `match` 加双向解析断言保证 `manifest.rs` 与 `nodu_probe::Format` 始终一致。

5. **安全与工程升级收紧**
   - **钩子参数与路径校验**（[manifest.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/manifest.rs)、[nodu.cmake](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/resources/stm32/templates/common/cmake/nodu.cmake)）：侧车与 CMake（配置期及 `cmake -P` 脚本模式，且在 `list(APPEND)` 之前）统一拒绝钩子参数中的空串、`[`、`]`；`nodu_check_path` 改用 `string(REGEX MATCH "(^|/)\\.\\.(/|$)")` 判断 `..` 段并拒绝 `[`、`]`，反例 `"[a/../../outside]"` 与 `"x[/../../y"` 在 `cmake -P` 和 `cmake --preset` 下均被拦截，且通过交付绝对路径检查 `absoluteBuildReferences`。
   - **钩子超时孙进程回收断言**（[hooks.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/hooks.rs)、[process.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/process.rs)、[stm32-build-model.test.cjs](file:///Users/wangwei/Model/k210-studio/desktop/scripts/stm32-build-model.test.cjs)）：后台孙进程写入 `grandchild.pid`，超时后断言 `kill(pid, 0)` 返回 `ESRCH`。
   - **`upgradeProject` 收紧**（[service.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/service.rs)、[upgrade.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/upgrade.rs)）：
     - `upgradeProject` 与 `build` 一致要求工程已信任（`untrusted` 拒绝）；
     - 写入前逐级校验并 `canonicalize` 目标父目录位于工程真实路径之内，同时拒绝覆盖符号链接目标（防止通过 `cmake/` 或 `.nodu/` 符号链接向工程外创建目录或写文件）；
     - 升级版本 ≥ 2 更新 `nodu.json` 时，在持有构建锁下重新从磁盘读取 `nodu.json` 并仅修改 `schema` 字段，保留并发或磁盘上的其他字段；
     - 返回结果中的 `to` 改为实际版本（例如用户改过 v1 `cmake/nodu.cmake` 未被替换时，`to` 为 `1` 且不改写 `schema`）；
     - 构建文件已是版本 2 但用户改过的 `CMakePresets.json` 缺少 `size-debug` 时，`require` 返回明确消息：“构建文件已是版本 2，需要手动合并 .nodu/upgrade/CMakePresets.json（如尚未生成提案文件，请先运行 nodu upgrade --apply）。”
   - **模板摘要追加与只增不减测试**（[templates.json](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/resources/stm32/templates/templates.json)、[profiles.json](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/resources/embedded-core/profiles.json)、[upgrade.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/upgrade.rs)）：保留已有全部摘要（含 `3bab72e3…`），将新版 `cmake/nodu.cmake` 摘要 `4f946e35dfbe1bbaa80310f78a6a22cf9788ca26467980d735e5773b3d52a255` 追加到 `templates.json` 的 `buildFiles.files["cmake/nodu.cmake"]["2"]` 与 `profiles.json` 的 `hal72["cmake/nodu.cmake"]`；新增相对 `refs/nodu/snapshots/2026-12-06-pre-field-feedback` 的“只增不减”及两表 v2 同步断言（无 `git` 或无快照引用时自动跳过）。
   - **`sizeReport` 缺省 `bundle` 校验**（[size.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/size.rs)）：从 `.nodu/current-build.json` 读取的 `bundle` 与显式参数共用 64 位十六进制校验，非法值统一返回 `badRequest`。

## 新增与修改的文件清单
- 修改：
  - [service.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/service.rs)
  - [build.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/build.rs)
  - [hooks.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/hooks.rs)
  - [process.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/process.rs)
  - [manifest.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/manifest.rs)
  - [upgrade.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/upgrade.rs)
  - [size.rs](file:///Users/wangwei/Model/k210-studio/desktop/native/crates/nodu-embedded/src/size.rs)
  - [nodu.cmake](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/resources/stm32/templates/common/cmake/nodu.cmake)
  - [templates.json](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/resources/stm32/templates/templates.json)
  - [profiles.json](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/resources/embedded-core/profiles.json)
  - [nodu-embedded-server.ts](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/src/node/nodu-embedded-server.ts)
  - [stm32-build-model.test.cjs](file:///Users/wangwei/Model/k210-studio/desktop/scripts/stm32-build-model.test.cjs)
- 新增：无（本报告同时追加至 [core-build.report.md](file:///Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/agents/runs/core-build.report.md) 末尾 `## 续作 2` 一节）。

## 运行过的验证命令与结果摘要
以下命令均在临时 `NODU_DACIR_HOME` 与 `NODU_EMBEDDED_HOME` 下真实运行：
1. `cd desktop/native && cargo test -p nodu-embedded --lib && cargo build -p nodu-embedded && cargo clippy -p nodu-embedded --all-targets --features test-doubles`
   - 单元测试：**100 passed, 0 failed**。
   - Clippy：**无新增警告**（仅快照基线原有的 `flash.rs:97`、`monitor.rs:108/174` 共 3 条警告）。
2. `cd desktop && npm run compile --workspace @scope/studio-extension`
   - **通过**（0 错误）。
3. `cd desktop && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scripts/stm32-build-model.test.cjs scripts/stm32-keil-libs.test.cjs`
   - **13/13 通过**（其中 `stm32-build-model.test.cjs` 含 11 个子用例，耗时约 26.9 s）。
4. `cd desktop && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" NODU_WORKBENCH_TOOLKIT="$PWD/.tools/stm32/darwin" NODU_PERIPHERAL_TOOLKIT="$PWD/.tools/stm32/darwin" node --test scope-extension/test/observe-*.cjs scope-extension/test/components-*.cjs scope-extension/test/workbench-integration-*.cjs`
   - **45/45 通过**（耗时约 21.9 s）。
5. 相邻回归与合规检查：`NODU_EMBEDDED_BIN="$PWD/native/target/debug/nodu-embedded" NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" NODU_WORKBENCH_TOOLKIT="$PWD/.tools/stm32/darwin" NODU_PERIPHERAL_TOOLKIT="$PWD/.tools/stm32/darwin" node --test --test-concurrency=4 scope-extension/test/keil-*.cjs scope-extension/test/workbench-{delivery,flash-layout,peripheral-build,profiles}.cjs scope-extension/test/{embedded-server-lifecycle,backend-validation,system-diagnostics}.cjs scripts/stm32-{host,keil,keil-shared,components,device-context,flash-command}.test.cjs && npm run check:licenses && npm run check:brand`
   - 相邻回归：**194/194 通过，0 失败**（含 keil-libs 新增的 `clean moves to configure {prepare}` 用例）。
   - `check:licenses`：**通过**（1843 个文件 clean）。
   - `check:brand`：**通过**。

## 未完成或未验证的部分及原因
- **Windows 实机验证**：未在 Windows 实机上运行（当前环境为 macOS）；Windows 路径分隔符、`PATHEXT` 可执行后缀及 `taskkill /T` 进程树终止逻辑已保持兼容。
- **第一波临时摘要 `ea595628…`**：按任务补充说明第 3 条，第一波日志未保存完整 64 位十六进制值，未追找该值；已保留上一轮正式 v2 摘要 `3bab72e3…` 并追加本轮新摘要 `4f946e35…`，且加上了自动化只增不减测试防止后续丢失。
- **实板硬件验证**：遵守安全规则，未连接或操作本机 ST-LINK 与实板。

## 给主会话的集成请求
1. **重新暂存侧车与 CLI 打包**：本轮修改了 `nodu-embedded` Rust 源码、`profiles.json`（改变了 `embedded-core` 核心摘要）以及 `nodu-embedded-server.ts`，集成收尾与打包前请运行 `node scripts/build-native.cjs` 重新暂存 `resources/bin/` 下的 `nodu-embedded`，并运行 `node scripts/build-cli.cjs` 更新单文件 CLI 包（以便 CLI 侧也包含 `nodu-embedded-server.ts` 的 `hostPath` 透传）。
2. **文档同步（docs lane）**：可在 `docs/nodu-json.md` / `docs/cli.md` 中补充说明钩子参数不可为空串、不可含 `[` `]`、`run[0]` 相对路径须使用正斜线 `/`，以及 `nodu upgrade` 需要工程已信任。

## 发现的范围外问题
- 无新增范围外阻塞问题（此前记录的快照基线 3 条 clippy 警告及 `nodu-delivery.ts` 独立副本将 `size-debug` 归一为 `debug` 配置的现象保持原状，未触碰范围外文件）。
