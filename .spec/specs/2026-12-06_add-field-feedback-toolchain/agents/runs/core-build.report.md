# core-build 报告

## 结论
contracts §1、§2、§3.1 已经实现。lane 的两条 Verification 命令真实运行，全部通过。另外跑了一遍相邻的现有测试，163 项通过、0 项失败、2 项跳过；跳过的是 daxin release sync 的两个用例，和本 lane 无关。没有执行任何 git 写操作，也没有访问实板。

## 做了什么
- **构建文件版本 2**（`templates/common`）
  - `cmake/nodu.cmake`：第 2 行写 `set(NODU_BUILD_FILES 2)`。CMake 用 `file(READ)` 加 `string(JSON)` 直接读取 `nodu.json`，并把它加入 `CMAKE_CONFIGURE_DEPENDS`。
    - 路径、glob、宏、钩子参数在 CMake 里再校验一遍。
    - 工具包按这个顺序找：环境变量 → `-DNODU_STM32_TOOLKIT` → `.nodu/configure.json` → 报错，报错里写明三种设置方法。导出的独立工程自带 `Drivers/`，不受影响。
    - `printfFloat` 改为从 `nodu.json` 读，外部 cmake 和界面的结果因此一致。
    - 新增 `NODU_OPTIMIZE`，`size-debug` 档位用 `-Os`。
  - **库**：`scan` 下每个一级子目录是一个库，`items` 覆盖或追加。
    - 每个库是 OBJECT 库 `nodu_lib_<MAKE_C_IDENTIFIER(目录名)>`，默认 `-w`，`warnings:"on"` 改为 `-Wall -Wextra`。
    - 库自身能看到自己的头文件、`Core/Inc`、`Board`、`App`、`build.includeDirs` 和 SDK。
    - 库目录下的文件从 firmware 的 glob 中剔除，避免重复编译。
    - 纯头文件库只提供头文件目录。
  - **钩子**：仅在配置了钩子时定义 `nodu_prebuild` 目标（`cmake -P nodu.cmake` 的脚本模式），`NODU_HOOKS_DONE=1` 时跳过。
  - **保留区**：在构建目录生成 `nodu-reserve.ld` 片段，用 `-T` 附加。片段提供 `__nodu_reserve_start` / `__nodu_reserve_size`，并断言 `LOADADDR(.data)+SIZEOF(.data)` 不超过保留区起点。用户的链接脚本不改动。
  - 与 `nodu-profile.cmake` 兼容：`firmware`、`nodu_hal` 两个目标保留；库通过 `target_sources($<TARGET_OBJECTS>)` 接入，没有用 `target_link_libraries`，避免和用户写法冲突。
  - `cmake/arm-gcc.cmake`：先认 `-DARM_TOOLCHAIN_ROOT`（保持兼容），再依次是环境变量 → `-DNODU_STM32_TOOLKIT` → `${CMAKE_CURRENT_LIST_DIR}/../.nodu/configure.json` → PATH → 报中文错误。
  - `CMakePresets.json`：新增 `size-debug` 的 configure 与 build 预设（Debug、`NODU_OPTIMIZE=s`、`build/size-debug`），`debug` 仍是第 0 项（Keil 导入代码依赖这一点）。
- **侧车 crate `nodu-embedded`**（新功能放在独立模块）
  - `manifest.rs`：新字段校验（`badManifest`），列出用到的 v2 功能，按 CMake 的同一规则解析库列表，glob 匹配。
  - `reserve.rs`：页与扇区的边界检查（F407 按 `flash.sectors`，可选值为 128…896、960、976、992、1008 KiB），容量换算，映像越界检查（`flashReserved`），ELF 符号与芯片容量核对，擦除计划附带保留区说明。
  - `hooks.rs`：钩子按顺序执行。
    - 环境为 `child_env()` 加 `NODU_PROJECT_DIR`、`NODU_BUILD_DIR`、`NODU_PRESET`；cwd 为工程根；argv 不经过 shell。
    - 复用 `process::run`，超时结束整个进程组。
    - 结果码为 `hookFailed` / `hookTimeout`；发出 `build.hook` 事件；`outputs` 里声明的文件不存在时给警告。
  - `size.rs`：解析 `objdump -h`、`firmware.map`、`nm -S --size-sort`，给出各段、最大符号（含所在目标文件，别名合并）、按目标文件和按库的 Flash/RAM 汇总。
    - `.data` 同时计入 Flash 和 RAM。
    - 输出段里没有归属的空间（填充、堆栈）记到“链接脚本”名下；段与段之间的对齐记为 `padding`。
    - 合并字符串段（`.str1.1`）在 map 里报的是合并前的大小，按地址裁剪，不会重复计数。
  - `upgrade.rs`：判断构建文件版本，在 `build`/`configure`/保存设置时检查 `buildFilesOutdated`，提供 `upgradeProject`。
    - 文件摘要等于锁文件记录或任一历史模板版本（LF 与 CRLF 都算）时视为未修改，直接替换；否则保留原文件，新版本写到 `.nodu/upgrade/<path>`。
    - 应用后更新锁文件，`schema` 写为 2，并删除 `.nodu/configure.json`，下次编译完整重新配置。
    - 外部工程、`sourceOnly` 工程、`dacir-directory-v1` 等适配类别拒绝升级（`upgradeConflict`）；`nodu-hal-f103-72mhz-v1` 允许升级。
  - `build.rs`：
    - 新增 `check_manifest`。
    - 钩子在 configure 之前执行，输入摘要在钩子执行之后取；`clean` 删除构建目录也挪到钩子之前。
    - cmake 子进程带 `NODU_HOOKS_DONE=1`。
    - 容量附带 `total`/`reserved`，`size` 为可用字节，`percent` 以 `size` 为分母。
    - `store_artifact` 与 `current_artifact` 拦截进入保留区的映像，并核对 `__nodu_reserve_start`；产物记录增加 `reserve`。
    - Flash 占用 ≥80% 或请求带 `size:true` 时，结果附带 `size`（前 5 项）。
    - 钩子失败时返回 `phase:"hook"`、`code`、`message`、`hooks`。
    - 容量缓存改为按档位分开存放，见“发现的范围外问题”第 1 条。
  - `flash.rs`：`flash::run` 对 ST-LINK 和串口 ISP 都先做保留区检查，检查在访问任何设备之前；整片恢复不受限，其擦除计划也不显示“保留区不擦除”。
  - `service.rs`：
    - 新增方法 `upgradeProject`、`sizeReport`。
    - `openProject` 新增 `buildFiles`、`reserve`、`manifestError`。
    - `setProjectOption(s)` 接受 `size-debug`，新增 `reserveTailKiB`、`libraries`、`includeDirs`、`hooks`、`watch`、`framebuffers`、`fonts`：整体替换，`null` 删除，保存前做同样的校验。
    - `build` 接受 `size`。
    - `flashImage` 从 `projectPath` 读取保留区；`restore` 发出提示并在结果中标明 `reserveRestored`。
    - `ping.capabilities` 追加 5 项。
  - `project.rs`：`preset()` 支持 `size-debug`；新建工程写 `schema: 2` 和 `libraries.scan`；锁文件记录 `template.buildFiles`。
  - `diag.rs`：能识别链接器的 `NODU_FLASH_RESERVED` 行；新增 `Parser::add`，钩子诊断复用同一套规则。
- **资源**
  - `diagnostics.zh-CN.json` 新增 5 条规则：`flash-reserved`、`hook-failed`、`hook-timeout`、`hook-start`、`hook-missing-output`。
  - `templates.json` 新增 `buildFiles`：版本 1 的历史摘要来自 `git log --all` / `git show`，共 4 个 nodu.cmake 版本，arm-gcc 与 presets 各 1 个；版本 2 为当前模板。有单元测试检查它和模板一致。
  - `profiles.json` 的 `hal72` 只做了追加，原有摘要都保留，见“集成请求”第 1 条。

## 新增与修改的文件
- 新增
  - `desktop/native/crates/nodu-embedded/src/{manifest,reserve,hooks,size,upgrade}.rs`
  - `desktop/native/crates/nodu-embedded/fixtures/{nodu.v1.cmake,arm-gcc.v1.cmake,CMakePresets.v1.json}`（v1 模板原文，供单元测试和集成测试使用）
  - `desktop/scripts/stm32-build-model.test.cjs`
- 修改
  - `desktop/native/crates/nodu-embedded/src/{lib,build,diag,flash,project,service}.rs`
  - `desktop/scope-extension/resources/stm32/templates/common/{cmake/nodu.cmake,cmake/arm-gcc.cmake,CMakePresets.json}`
  - `templates/templates.json`、`diagnostics.zh-CN.json`
  - `desktop/scope-extension/resources/embedded-core/profiles.json`（只改 `hal72`）

## 运行过的验证
以下命令都设置了临时的 `NODU_DACIR_HOME` / `NODU_EMBEDDED_HOME`。

- **Rust 单元测试**：`cd desktop/native && cargo test -p nodu-embedded --lib`，76/76 通过（基线 54，新增 22）。
  - 覆盖：路径与 glob 校验、清单校验、库解析、钩子（顺序、环境、失败、超时、找不到程序、取消）、保留区（选项、容量、拦截、符号）、映射文件夹具的体积汇总、升级（替换、保留、预览、CRLF、历史版本、类别）、诊断规则、`size-debug` 构建目录、`flash::run` 在设备访问前拒绝。
- **clippy**：`cargo clippy -p nodu-embedded --all-targets` 只剩 3 条警告（`flash.rs:97`、`monitor.rs:108/174`），都是快照里已有的，不是我引入的。
- **集成测试**：`cd desktop && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scripts/stm32-build-model.test.cjs`，10/10 通过，约 20 秒。F103 与 F407 两种芯片，用真实 GCC 覆盖：
  - **工具包回退**：在没有任何 Nodu 环境变量、PATH 只有 cmake 和 ninja 的子进程里，`cmake --preset debug` 与 `cmake --build --preset debug` 成功，包括删掉构建目录后从头配置；BIN 与侧车产物逐字节一致；缺少工具包时的报错会提到 `NODU_STM32_TOOLKIT` 和 `configure.json`。
  - **库**：编译命令里有 `-w`、`nodu_lib_MQTTPacket` 和库的宏；`exclude` 的文件没有编译；纯头文件库以 `-isystem` 提供；打开警告后能看到库的警告；`sizeReport` 里出现该库。
  - **钩子**：侧车构建执行 1 次，之后外部 `cmake --build` 再执行 1 次；失败与超时都终止构建并给出解释；未信任工程的 build/configure 不执行钩子。
  - **`size-debug`**：所有编译单元（含 HAL 与库）都用 `-Os -g3`。
  - **体积报告**：`sizeReport` 的 Flash/RAM 已用量与 `capacity` 一致，按库汇总之和等于各段之和，各段之和加 `padding` 等于已用量，`padding` 小于 64 字节；Flash 占用 ≥80% 时构建结果自动带上最大符号。
  - **保留区**：三处拦截都验证过——链接期断言；`.data` 之后还有内容的布局由产物检查拦下（`flashReserved`）；`flashImage` 传入 65536 字节映像时在访问下载器之前返回 `flashReserved`。F103 保留 1 KiB 时起点为 `0x0800fc00`，F407 只接受整扇区，128 KiB 时起点为 `0x080e0000`。
  - **老工程升级**：v1 工程照常构建，用 v2 字段时报 `buildFilesOutdated`；预览不写任何文件；应用后未修改的文件被替换，用户改过的 `arm-gcc.cmake` 保留并生成提案；升级前后 BIN 一致。
  - **其他**：观测和字体设置的保存与校验在 v1 工程上也可用；新模板摘要已在 `profiles.json` 的 hal72 列表里；外部工程拒绝升级。
- **相邻现有测试**：`scripts/stm32-*.test.cjs`、`daxin-templates(-host)`、`keil-project`、`workbench-profiles`、`workbench-flash-layout`、`workbench-peripheral-build`、`backend-validation`、`workbench-delivery`，带工具包环境变量运行，165 项中 163 项通过、0 项失败、2 项跳过。
  - keil-libs lane 的真实配置用例 `stm32-keil-libs.test.cjs`，和 linked hal72 的 `stm32-keil-shared.test.cjs`，都用新模板跑通。
  - `workbench-delivery` 一开始失败过：新 `nodu.cmake` 里的正则字面量 `"/\\.\\./"` 被交付检查当成了绝对路径。已改写，集成测试里也加了这项检查。
- **许可证与品牌**：`npm run check:licenses`、`npm run check:brand` 均通过。

## 未完成或未验证的部分
- **Windows 没有实机验证**：钩子在 Windows 上靠 `taskkill /T` 结束进程树，裸程序名会补 `.exe/.cmd/.bat` 查找，`configure.json` 里的反斜杠路径用 `TO_CMAKE_PATH` 转换。集成测试中的钩子用例需要 `/bin/sh`，在 Windows 上会跳过。
- **钩子的取舍**
  - 不按 `inputs` 做增量跳过，每次构建都执行；`inputs`/`outputs` 只用于提示和诊断。
  - 外部 `cmake --build` 时，如果钩子改写了源文件，Ninja 在钩子运行前已经算好了计划，改动要到下一次构建才会编译。侧车路径先执行钩子再启动 Ninja，没有这个问题。
  - 没有把 `outputs` 声明为 BYPRODUCTS，因为 `ninja clean` 会删掉 BYPRODUCTS，等于删掉工程里的源文件。
  - 钩子参数不能含 `;`（CMake 列表分隔符）、`$<` 和换行，所以不能写 `sh -c "a; b"`，要改用脚本文件。
  - `nodu_prebuild` 只在配置了钩子时才定义。
- **链接期断言只检查 `.data` 的末尾**。如果链接脚本在 `.data` 之后还往 Flash 放内容，由产物检查和烧写检查兜底（已有测试）。`__nodu_reserve_start` 取 `ORIGIN(FLASH)+LENGTH(FLASH)`；链接脚本里 FLASH 长度和芯片容量不一致时，产物检查会以 `flashReserved` 拒绝。
- **几处我自己做的决定**
  - 库的 `defines` 同时加给 firmware，让包含该库头文件的代码看到相同配置。
  - `build.includeDirs` 对库也可见。
  - 关闭警告的库，其头文件以 `-isystem` 提供给 firmware。
  - `nodu-profile.cmake` 的 `-O` 只作用于 firmware 和 nodu_hal，库保持自己的 `optimize`。
  - 外部工程用 `libraries`、`includeDirs` 或 `size-debug` 时报 `badManifest`；钩子和保留区仍然生效，保留区只有产物和烧写两道检查。
- **升级可能改变编译行为**：最早版本（c31b0c27、f54cdbc5）的 `nodu.cmake` 用 C11，当前模板是 C99 且关闭扩展。升级后这些工程按当前模板编译，个别依赖 C11 或 GNU 扩展的代码可能需要改。
- `flashImage` 只有在请求里带了 `projectPath` 时才知道保留区；没带就不做保留区检查。
- 体积报告的对齐差异：真实构建里段与段之间的对齐记在 `padding`，本次实测为 0；测试允许不超过 64 字节。

## 给主会话的集成请求
1. **`profiles.json` 超出了字面范围**：Scope 写的是“只追加 nodu.cmake 摘要”，但 `hal72` 同时要校验 `arm-gcc.cmake` 和 `CMakePresets.json`，而 `linked-hal72` 新建工程会拿到新模板。所以这两项也由字符串改成了数组并追加了新摘要（`service.cjs` 本来就支持数组），原有摘要都保留。不这样做，新建的联动工程会以 `unsupportedRecipe` 失败。请 integration lane 知悉：这会改变 embedded-core 的核心摘要。
2. **协议与允许列表**（integration）：`src/common/nodu-embedded-protocol.ts` 的方法允许列表与 TIMEOUTS 需要加入 `upgradeProject`、`sizeReport`；`build` 增加 `size` 参数。类型需要补：
   - `ProjectStatus`：`buildFiles`、`reserve`、`manifestError`。
   - `BuildResult`：`hooks`、`size`、`sizeError`、钩子失败时的 `code`/`message`、`phase:'hook'`。
   - `capacity.FLASH`：`total`、`reserved`。
   - `artifact`：`reserve`；`erase`：`reserved`、`reservedStart`、`reservedLabel`。
   - 事件：`build.hook`，以及 `build.output` 里的 `hook` 字段。
3. **共同服务的联动快照构建**（`service.cjs` `inputs()`，integration）：
   - 快照只复制固定的几个目录，`ThirdParty/`、`Lib/`、钩子脚本目录（如 `tools/`）、`Config/` 都不在其中。
   - 规范化后的 `nodu.json` 丢掉了 `flash`，所以联动工程在快照里编译时，保留区的链接期断言和产物检查都不生效（烧写时如果原生端传了 `projectPath`，`flashImage` 仍会拦截）。
   - 钩子会在快照目录里执行。
   - 建议把库目录、`build.includeDirs` 和钩子用到的文件纳入快照并保留 `flash.reserveTailKiB`，或者明确禁止联动工程使用这些字段。
4. **Keil 门禁**（keil-libs / integration）：`expectedInputDigest` 在钩子执行之前比对。钩子新生成的源文件要等 Keil 工程下次同步时才会进入 Keil 工程。
5. **CLI**（cli-ext）：`nodu upgrade [--apply]` 对应 `upgradeProject`，`nodu size --top` 对应 `sizeReport`，`build --size` 对应 `size:true`；`sizeReport` 还接受可选的 `bundle` 参数。
6. **文档**（docs）：需要说明钩子参数的限制、库的默认值（`**/*.c`、`-w`、自动推断头文件目录）、F407 保留区的可选值，以及“升级构建文件”的规则。

## 发现的范围外问题
1. 原来的 `.nodu/capacity.json` 不分档位。Ninja 没有重新链接时，切换档位后的构建会拿到另一个档位的容量，加了 `size-debug` 后测试里实际出现了这个问题。已在本 lane 内改为：debug 仍用 `capacity.json`，其他档位用 `capacity-<preset>.json`。
2. 快照里已有的 clippy 警告：`flash.rs:97`（`.ok().is_some_and`）、`monitor.rs:108/174`（参数过多）。
3. `git diff refs/nodu/snapshots/... --` 会把 `resources/stm32/keil/LICENSE-f4.md` 和 `keil/startup_stm32f407xx.s` 显示为删除。这两个文件只是未跟踪，实际仍在，与本 lane 无关。

## 续作

### 结论
六项都已完成。两条 Verification 重跑后均通过（Rust 78/78，集成测试 11/11）。相邻测试 131 项中 127 项通过；失败的 4 项都在 firmware-kits 的 `stm32-components.test.cjs`，原因正是这次改了 NMI 模板，属于预期内、需要 firmware-kits 同步的部分，见“需要其他 lane 同步”第 1 条。

### 做了什么
1. **准备阶段与 Keil 门禁**（contracts §2）
   - `build.rs` 新增 `build::prepare()`：先执行钩子，返回 `Prepared {hooks, diagnostics}`。字体生成接在钩子之后，位置在这个函数里，第二波在这里接入。
   - `configure` 接受 `prepare: true`：先执行准备阶段再配置，结果带 `hooks`。只要钩子执行过，即使配置没有变化也会重新运行一次 CMake（不删缓存），保证钩子新生成的源文件出现在这次产生的 `compile_commands.json` 里。钩子失败时返回 `{ok:false, phase:"hook", code, message, hooks, diagnostics}`，不再运行 CMake。
   - `build` 接受 `prepared: true`，只有同时带 `expectedInputDigest` 时才跳过准备阶段，否则照常执行。结果新增 `prepared` 字段，表示这次是否跳过了准备阶段。
   - 为此把 `build()` 的参数收进 `BuildRequest {clean, expected_input, size, prepared}`。
2. **保留区宏**
   - 设置了 `reserveTailKiB` 时，`nodu.cmake` 给 `firmware` 和每个 `nodu_lib_*` 定义 `NODU_FLASH_RESERVE_START=0x0800FC00u`（8 位大写十六进制）与 `NODU_FLASH_RESERVE_SIZE=1024u`；没设置时不定义。两个宏都会出现在 `compile_commands.json` 里。链接符号保持不变。
   - 宏的值从链接脚本 MEMORY 中 FLASH 那一行读取，要求只有一行 FLASH，且 ORIGIN 与 LENGTH 是单个数值（LENGTH 可带 K/M），否则 configure 报中文错误。这样宏与链接器按 `ORIGIN(FLASH)+LENGTH(FLASH)` 算出的符号一定一致；侧车原有的“符号与芯片容量核对”继续兜底。
   - 设置保留区时，链接脚本被加入 configure 依赖，修改 FLASH 那一行会触发重新配置。
3. **宏值不能含逗号**：侧车（`manifest.rs`）与 CMake（`nodu.cmake`）两处都对 `libraries.items[].defines` 的值禁止逗号，报 `badManifest`，消息列出不允许的字符。
4. **NMI 模板**：`templates/common/Core/Src/{{SERIES_LOWER}}_it.c` 的 `NMI_Handler` 改为调用 `HAL_RCC_NMI_IRQHandler()`。F103 与 F407 新建工程零警告编译，集成测试里有断言。
   - `templates.json` 里没有任何记录引用 `*_it.c` 的摘要，`hal72` 也不校验它；模板 `version` 没有消费者，这次没有改。
   - `buildFiles` 中 v2 的摘要和 `profiles.json` 中 `hal72` 追加的那一项，已同步为 `nodu.cmake` 的最终版本。
5. **blink 断言**：`catalog.rs` 的 `shipped_packs_load_and_list` 放宽为“没有已核对 LED 的板卡不提供 blink”。另加了一个用例：在临时目录里复制一份目录资源，确认已核对 LED 的板卡在列出 `blink` 时会提供它，未核对的不提供。firmware-kits 把 `blink` 加进新板卡前后，这两个用例都能通过。
6. **升级说明**：`upgradeProject` 的预览与应用都返回 `notes`。说明文字登记在 `templates.json` 的 `buildFiles.notes` 里，只在对应文件会被替换、且原文件是登记的旧版本时给出：
   - c31b0c27、f54cdbc5 两版：gnu11 改为 C99 并关闭 GNU 扩展。
   - d4d1d83b：gnu99 改为 c99。
   - 9507ebe8 已经是 C99 且关闭扩展，不给说明。
   - 为测试新增夹具 `fixtures/nodu.c11.cmake`（c31b0c27 原文）。

### 文件
- 修改
  - `nodu-embedded/src/{build,service,manifest,upgrade,catalog,diag}.rs`
  - `templates/common/cmake/nodu.cmake`
  - `templates/common/Core/Src/{{SERIES_LOWER}}_it.c`
  - `templates/templates.json`
  - `embedded-core/profiles.json`（只替换了本 lane 追加的 nodu.cmake 摘要）
  - `scripts/stm32-build-model.test.cjs`
- 新增：`nodu-embedded/fixtures/nodu.c11.cmake`

### 运行过的验证
- **Rust**：`cd desktop/native && cargo test -p nodu-embedded --lib`，78/78 通过。`cargo clippy -p nodu-embedded --all-targets` 仍只有快照里已有的 3 条警告。
- **集成测试**：`cd desktop && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scripts/stm32-build-model.test.cjs`，11/11 通过。新增覆盖：
  - `configure{prepare:true}` 执行钩子，钩子新生成的 `App/prepared_gen.c` 出现在这次的 `compile_commands.json` 中；随后 `build{prepared:true, expectedInputDigest}` 不再执行钩子，全程只执行一次，`currentBuild.inputDigest` 与 configure 返回的一致。
  - 不带摘要的 `prepared:true` 被忽略，钩子照常执行。
  - `configure{prepare:true}` 遇到失败的钩子时停在 `phase:"hook"`；未信任工程的 `configure{prepare:true}` 返回 `untrusted`，钩子没有执行。
  - 保留区宏：F103 与 F407 用真实 GCC 编译含 `#if NODU_FLASH_RESERVE_START != 0x0800FC00u …` 检查的工程代码和库代码（值不对就 `#error`）；`compile_commands.json` 中工程单元和库单元都带这两个宏；没设置保留区时没有这两个宏。
  - 链接脚本 FLASH 长度写成 `63K + 1K` 时，构建以 CMake 诊断失败。
  - 宏值含逗号：侧车 `setProjectOptions` 返回 `badManifest`，外部 `cmake --preset` 也失败。
  - F103 与 F407 新建工程零警告编译，且 `*_it.c` 调用 `HAL_RCC_NMI_IRQHandler()`。
  - 最早模板版本升级时，预览与应用都返回同一条 C99 说明，升级后能编译通过；9507ebe8 版本 `notes` 为空。
- **相邻测试**：`scripts/stm32-*.test.cjs`、`scope-extension/test/keil-*.cjs`、`workbench-delivery.cjs`、`workbench-peripheral-build.cjs`，带工具包环境变量运行，131 项中 127 项通过、4 项失败。
  - 失败全部在 `stm32-components.test.cjs`，由 NMI 模板变化引起，见“需要其他 lane 同步”第 1 条。
  - Keil 系列（keil-build、keil-layout、keil-libraries、keil-maintenance、keil-project，以及 `stm32-keil*.test.cjs`）全部通过。

### 过程中的问题与处理
最初我在保留区片段里加了第三条 `ASSERT`，用来核对宏值和链接器算出的地址是否一致。但 keil-libs 的 `parseReserveFragment` 只接受原来那三条语句，于是 Keil 相关测试报 `keilLayout`。已撤掉这条断言，片段恢复成原格式，改为在 configure 时严格解析 FLASH 那一行，并把链接脚本加入 configure 依赖，宏与符号同样保证一致。Keil 测试已恢复通过。

### 需要其他 lane 同步
1. **firmware-kits**（`stm32-components.test.cjs` 与 `components/manifest.json`）：新模板的 `NMI_Handler` 原文如下：
   ```c
   /* 时钟安全系统（CSS）发现外部晶振失效时进入这里；没有开启 CSS 时只检查标志后返回。 */
   void NMI_Handler(void)
   {
       HAL_RCC_NMI_IRQHandler();
   }
   ```
   - `clock-hse72` 的 `edits.find` 仍匹配旧写法，新工程上返回 `action: 'manual'`，需要改为识别新模板、视为 `current`。对应的是测试第 850 行一带的断言，以及 913 行对 `action:'edit'` 的断言。
   - 第 919 行断言 `HAL_RCC_CSSCallback` 只在 blink 下被链接。现在每个工程都会链接这个回调，需要改为始终存在。
2. **第二波 integration / keil-libs**：`nodu-keil-build.ts` 改为按 `configure{prepare:true}` → Keil 生成与检查 → `build{prepared:true, expectedInputDigest}` 调用。字体生成接入 `build::prepare()` 中钩子之后的位置。
3. **TS 协议类型**：`configure` 的参数增加 `prepare`，结果增加 `hooks`，以及失败时的 `phase`、`code`、`message`；`build` 的参数增加 `prepared`，结果增加 `prepared`；`upgradeProject` 的结果增加 `notes`。
4. **`stm32-host.test.cjs`**（不在本 lane 范围）：第一个用例断言任何板卡都不提供 blink。firmware-kits 给新板卡加上 `blink` 之后，这条断言需要像 `catalog.rs` 一样放宽为“没有已核对 LED 的板卡不提供 blink”。本次运行时新板卡还没有列出 `blink`，所以它仍然通过。

### 未完成或未验证
- Windows 仍没有实机验证：链接脚本 CRLF 结尾的处理已写进解析正则，但没有在 Windows 上跑过。
- 外部 `cmake --build` 不存在准备阶段的概念，钩子仍由 `nodu_prebuild` 执行，行为与上一节说明的一致。

## 续作 2

### 结论
第一波独立评审提出的 6 项修复与收紧全部完成并通过真实工具链验证。`cargo test -p nodu-embedded --lib`（100/100）、`stm32-build-model.test.cjs` + `stm32-keil-libs.test.cjs`（13/13）、integration Node 套件（45/45）以及相邻模块回归套件（194/194）、`check:licenses`、`check:brand` 全部通过，0 失败，clippy 无新增警告。全程使用临时 `NODU_DACIR_HOME` / `NODU_EMBEDDED_HOME`，未执行任何 git 写操作，未访问任何下载器或实板硬件。

### 做了什么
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

### 新增与修改的文件清单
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
- 新增：无（报告另写一份到 [core-build-followup2.report.md](file:///Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/agents/runs/core-build-followup2.report.md)）。

### 运行过的验证命令与结果摘要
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

### 未完成或未验证的部分及原因
- **Windows 实机验证**：未在 Windows 实机上运行（当前环境为 macOS）；Windows 路径分隔符、`PATHEXT` 可执行后缀及 `taskkill /T` 进程树终止逻辑已保持兼容。
- **第一波临时摘要 `ea595628…`**：按任务补充说明第 3 条，第一波日志未保存完整 64 位十六进制值，未追找该值；已保留上一轮正式 v2 摘要 `3bab72e3…` 并追加本轮新摘要 `4f946e35…`，且加上了自动化只增不减测试防止后续丢失。
- **实板硬件验证**：遵守安全规则，未连接或操作本机 ST-LINK 与实板。

### 给主会话的集成请求
1. **重新暂存侧车与 CLI 打包**：本轮修改了 `nodu-embedded` Rust 源码、`profiles.json`（改变了 `embedded-core` 核心摘要）以及 `nodu-embedded-server.ts`，集成收尾与打包前请运行 `node scripts/build-native.cjs` 重新暂存 `resources/bin/` 下的 `nodu-embedded`，并运行 `node scripts/build-cli.cjs` 更新单文件 CLI 包（以便 CLI 侧也包含 `nodu-embedded-server.ts` 的 `hostPath` 透传）。
2. **文档同步（docs lane）**：可在 `docs/nodu-json.md` / `docs/cli.md` 中补充说明钩子参数不可为空串、不可含 `[` `]`、`run[0]` 相对路径须使用正斜线 `/`，以及 `nodu upgrade` 需要工程已信任。

### 发现的范围外问题
- 无新增范围外阻塞问题（此前记录的快照基线 3 条 clippy 警告及 `nodu-delivery.ts` 独立副本将 `size-debug` 归一为 `debug` 配置的现象保持原状，未触碰范围外文件）。

