# 你的 lane：core-build

实现 contracts.md §1、§2、§3.1：清单新字段与校验、构建文件版本 2、工具包回退、库扫描与声明、preBuild 钩子、Flash 末尾保留区、`size-debug` 档位、体积报告、升级构建文件。

## 代码入口
- 侧车 crate：`desktop/native/crates/nodu-embedded/src/`
  - `project.rs`：`Project`（清单读取、`preset()`、`build_dir()`、`input_digest`）、`create()`（模板实例化并把每个写出文件的 SHA-256 记入 `nodu.lock.json` 的 `template.files`）。
  - `build.rs`：`ensure_configured`（`configure_stamp` 写入 `.nodu/configure.json`，其中已有 `toolkit` 路径）、`build`、`store_artifact`、`validate_flash_loads`、`check_flash_layout`。
  - `diag.rs`：`capacity()` 解析 `--print-memory-usage`。
  - `catalog.rs`：`Chip::erase_plan`、Flash 页与扇区信息。
  - `flash.rs`、`stlink.rs`、`uart.rs`：烧写与擦除；`service.rs`：方法分发、`setProjectOption(s)`、`flashImage` 等。
  - `exchange.rs`：外部（CubeMX）工程，`is_external()` 的工程不使用 Nodu 的 `nodu.cmake`。
- 模板：`desktop/scope-extension/resources/stm32/templates/common/`（`cmake/nodu.cmake`、`cmake/arm-gcc.cmake`、`CMakePresets.json`、`CMakeLists.txt`、`Linker/FLASH.ld`）。
- `desktop/scope-extension/resources/embedded-core/profiles.json` 的 `hal72["cmake/nodu.cmake"]` 是共同服务用来识别 72 MHz 适配工程的 `nodu.cmake` 摘要列表；模板内容变化后把新摘要追加进去（只读地看一下 `service.cjs` 如何使用它）。
- 现有的多构建配置（`scope-extension/src/node/nodu-build-profiles.ts`，只读参考）会在工程 `CMakeLists.txt` 末尾追加 `include("${CMAKE_SOURCE_DIR}/cmake/nodu-profile.cmake" OPTIONAL)`，其中对 `firmware` 与 `nodu_hal` 目标追加 `-O<级别>`、宏、头文件目录和源文件。新版 `nodu.cmake` 必须与它兼容。

## 要点
1. **老工程不变**：没有新字段的工程，以及 `cmake/nodu.cmake` 仍是旧版的工程，构建结果与现在一致。清单用了版本 2 才有的字段而构建文件是旧版时，以 `buildFilesOutdated` 失败。
2. **CMake 直接读 `nodu.json`**（`file(READ)` + `string(JSON ...)`），不生成中间文件，保证界面、命令行和外部 `cmake --preset` 结果一致。把 `nodu.json` 加入 `CMAKE_CONFIGURE_DEPENDS`。
3. **工具包回退**：顺序见 contracts §2。`arm-gcc.cmake` 是工具链文件，在 `project()` 之前执行，用 `${CMAKE_CURRENT_LIST_DIR}/../.nodu/configure.json`。验收用例：先经侧车构建一次，再在清空 Nodu 环境变量的子进程里用工具包自带的 cmake 执行 `cmake --preset debug` 与 `cmake --build --preset debug`（PATH 里只需有 ninja 与 cmake），应成功。
4. **库**：`scan` 目录下每个一级子目录是一个库；`items` 覆盖或追加。每个库一个 OBJECT 库，默认 `-w`。库的头文件目录对 `firmware` 可见（用户代码要 include 它们），对库自身也可见，同时能看到工程的 `Core/Inc`、`Board`、`App` 与 SDK 头文件。源文件为空的库（纯头文件）只贡献头文件目录。
5. **钩子**：侧车在 configure 之前按顺序执行，环境用工具包的 `child_env()` 加 `NODU_PROJECT_DIR`、`NODU_BUILD_DIR`、`NODU_PRESET`，再给后续 cmake 构建进程设置 `NODU_HOOKS_DONE=1`；外部 `cmake --build` 时由 `nodu_prebuild` 目标执行。只对已信任工程执行（侧车的 `build` 本来就要求信任，确认钩子不会在未信任路径上运行）。超时结束整个进程组（见 `process.rs` 现有做法）。`run[0]` 若是工程内相对路径则相对工程根解析。钩子的 `inputs`/`outputs` 用于提示与诊断，不做增量跳过也可以，但要在报告里写明。
6. **保留区**：不改写用户链接脚本。链接期用附加的链接脚本片段或 `--defsym` 加 `ASSERT` 实现越界失败，报错文本要让 `diag.rs` 能给出中文解释（在 `diagnostics.zh-CN.json` 增加规则）。`store_artifact`、`flash::run`（ST-LINK 与串口 ISP）、`flashImage` 路径都要拒绝进入保留区的映像，错误码 `flashReserved`。`restore` 整片恢复不受限。`capacity` 与 `erase_plan` 的展示字段按 contracts §3.1。F407 的扇区边界校验按 `chips/STM32F407ZGTx.json` 的 `flash.sectors`。
7. **size-debug**：`CMakePresets.json` 新增预设；`Project::preset()`、`setProjectOption(s)`、`configure_stamp` 支持；老工程的 `CMakePresets.json` 没有该预设时给出 `buildFilesOutdated`。
8. **体积报告**：从 `firmware.map`、`nm -S --size-sort`、`size -A` 得出各段、最大符号（带所在目标文件）、按目标文件与按库汇总的 Flash 与 RAM 占用。`.data` 同时计入 Flash 与 RAM。先用小的映射文件夹具做单元测试，再用真实构建核对总和与 `capacity` 一致（允许对齐填充的差异并说明）。
9. **升级构建文件**：受管文件为 `cmake/nodu.cmake`、`cmake/arm-gcc.cmake`、`CMakePresets.json`。文件当前摘要等于锁文件记录的摘要，或等于历史模板版本的摘要（用只读的 `git log --format=%H -- <模板路径>` 与 `git show <提交>:<路径>` 算出历史摘要，写成资源文件随模板一起分发）时视为未修改，可替换；否则保留并给出提案。应用后更新锁文件并把清单 `schema` 写为 2。`apply:false` 只预览。带 `build.adapter`（如 `nodu-hal-f103-72mhz-v1`、`dacir-directory-v1`）的工程先确认升级不会破坏它们各自的识别规则；没把握的类别就拒绝升级并说明原因。
10. `ping` 的 `capabilities` 追加你实现的项。第二波会在这个 crate 上接入观测、组件、字体、主机测试，请把 `service.rs` 的分发保持清晰，新增功能尽量放在独立模块（如 `manifest.rs`、`hooks.rs`、`size.rs`、`upgrade.rs`、`reserve.rs`）。

## 集成测试
`desktop/scripts/stm32-build-model.test.cjs`：用 `NODU_STM32_TOOLKIT_DEV` 指向的工具包和你新编译的侧车（`desktop/native/target/debug/nodu-embedded` 或 release；测试里通过 `NODU_EMBEDDED_BIN` 可覆盖）直接走 stdio JSON 行协议（不经共同服务），在临时目录创建 F103 与 F407 工程，覆盖 assignments.md 里列出的全部场景。缺工具包时跳过并说明。

## 还要保持通过的现有测试
`cd desktop && node --test scripts/stm32-*.test.cjs scripts/daxin-templates.test.cjs scope-extension/test/keil-project.cjs scope-extension/test/workbench-profiles.cjs scope-extension/test/workbench-flash-layout.cjs scope-extension/test/workbench-peripheral-build.cjs`（其中部分需要 `NODU_WORKBENCH_TOOLKIT`、`NODU_PERIPHERAL_TOOLKIT` 指向工具包；这些测试读取编译后的 `scope-extension/lib`，如果 lib 过期先 `npm run compile --workspace @scope/studio-extension`）。它们若因模板摘要变化而失败，判断是测试夹具需要更新（属于别的 lane 的文件就写进集成请求）还是你的改动破坏了兼容。
