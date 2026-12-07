# keil-libs 报告

## 做了什么

1. **按库分组**：库位置读自工程清单 `build.libraries`（`scan` 下每个一级子目录、`items[].path` 各是一个库）。文件归入包含它的最深一层库根，进 `Lib <库根目录名>` 分组。分组顺序固定为 `Nodu Application` → 各 `Lib …`（按字符编码排序）→ `Nodu HAL` → `Nodu Startup`。两个库根目录同名时，分组名改用相对路径，如 `Lib ThirdParty/util`。只有头文件的库不建分组。清单没有 `libraries`，或 `scan: []` 且没有 `items` 时，输出与改动前完全一致。
   - 与 core-build 实际实现对齐：`libraries` 存在但缺少 `scan` 时不扫描。
2. **文件级选项以真实编译命令为准**：
   - 每个文件的 `Define`、`IncludePath` 原样取自它的编译命令。
   - 工程含库时，Target 级 `IncludePath` 取用户代码（Application 文件）编译命令共有的前缀，库的公开头文件目录因此进入 Target 级。只出现在库自身命令里的路径和宏只写在该库的文件上。
   - Target 级宏仍取全部文件共有的宏，未改。
3. **警告与优化映射（只作用于 Lib 分组的文件）**：
   - 带 `-w` 的文件：AC6 和 AC5 的 `wLevel` 都固定为 1（No Warnings，AC5 即 `-W`），AC6 的 MiscControls 另外追加 `-w`。
   - 库文件实际生效的 `-O`（命令中最后一个）与用户代码最常见的 `-O` 不同时，才写文件级的 `Optim`、`oTime` 和 MiscControls 优化标志。映射如下：

     | GCC | AC6 | AC5 |
     | --- | --- | --- |
     | `-O0` | `-O0` | `-O0` |
     | `-Og`、`-O1` | `-O1` | `-O1` |
     | `-O2` | `-O2` | `-Otime -O2` |
     | `-O3` | `-O3` | `-Otime -O3` |
     | `-Os` | `-Os` | `-Ospace -O2` |
     | `-Oz` | `-Oz` | `-Ospace -O3` |

   - 用户代码与 HAL 文件沿用原有的 Target 设置，所以老工程的输出不变。
4. **合并规则**（`mergeProject`）：
   - 新库的分组插在前一个 Nodu 分组之后。
   - Keil 中已有同名自建分组时报 `keilConflict`，不覆盖原工程。
   - 库移除时，只删该分组里 Nodu 生成的文件；用户在里面加的文件保留，分组随之成为自建分组；分组为空时删除。
   - 库仍存在时，在其分组里手工增删文件仍按原规则报冲突。用户自建分组不动。
5. **`affectsKeil(relative, structureChanged, manifest?)`**：
   - 原有规则不变：`nodu.json` 和任意 `.c/.h/.s` 都触发。
   - 新增：库位置里的结构变化（含目录本身，以及 `items` 路径的上级目录）也触发。
   - 不传清单时，按约定目录 `ThirdParty`、`Lib` 判断。
6. **Flash 保留区（超出本 lane 目标，但在我的文件范围内）**：
   - 原因：core-build 的 `nodu.cmake` 在设置 `reserveTailKiB` 时加了第二个 `-T …/nodu-reserve.ld`。原有的 `readLinkerLayout` 遇到它会报“多个 GNU 链接脚本”，凡是支持 Keil 的工程，只要设了保留区，每次构建都会被拦住。
   - 做法：只接受 Nodu 生成的这一种片段（位于工程内，且内容逐句匹配）。scatter 中的 `LR_IROM1`/`ER_IROM1` 缩小为 Flash 减保留区，`layout.reserve` 记入 `compatibility.json`。
   - 自定义 scatter 的一致性检查改为与“Flash 减保留区”比较。
   - 没有保留区的工程输出不变。
7. **`buildWithKeil` 新增第 4 个参数 `buildArgs`**：原样转发给侧车 `build`（如 `size: true`），但不允许覆盖 `path`、`clean` 和 `expectedInputDigest`。
8. **其他**：
   - `docs/keil-projects.md` 新增“第三方库”一节（分组、头文件与宏、警告与优化映射表、更新规则、触发条件、已知限制），并补充了保留区说明和测试命令。
   - `README-Nodu.md` 加了一句库分组说明。
   - `GroupName` 改为 XML 转义。
   - 库源码与业务源码一样经过 C99 共用检查。

## 新增与修改的文件

- 修改：
  - `desktop/scope-extension/src/node/nodu-keil-project.ts`
  - `desktop/scope-extension/src/node/nodu-keil-layout.ts`
  - `desktop/scope-extension/src/node/nodu-keil-build.ts`
  - `desktop/scope-extension/src/common/nodu-keil.ts`
  - `desktop/scope-extension/test/keil-build.cjs`
  - `desktop/scope-extension/test/keil-layout.cjs`
  - `docs/keil-projects.md`
- 新增：
  - `desktop/scope-extension/test/keil-libraries.cjs`：手写编译数据库夹具，9 个用例。
  - `desktop/scripts/stm32-keil-libs.test.cjs`：真实 configure 用例。
- 未改：`nodu-keil-compatibility.ts`、`resources/stm32/keil/**`。

## 验证（均为真实运行）

- `npm run compile --workspace @scope/studio-extension`：通过。
- `node --test scope-extension/test/keil-*.cjs scripts/stm32-keil*.test.cjs`：42 个用例，40 通过，1 跳过（未设 `NODU_STM32_TOOLKIT_DEV`，跳过原因会打印），1 失败。
  - 失败的是 `stm32-keil-shared.test.cjs` 的 HAL72 用例，报 `unsupportedRecipe`。原因是 core-build 改了 `nodu.cmake`、`arm-gcc.cmake`、`CMakePresets.json`，但 `embedded-core/profiles.json` 还没有登记新摘要。
  - 我用改动前的编译产物（先复制的旧 `lib`）重跑这个用例，同样失败，确认与本 lane 无关。
- 设 `NODU_STM32_TOOLKIT_DEV=$PWD/.tools/stm32/darwin` 后运行 `node --test scripts/stm32-keil-libs.test.cjs`：通过。
  - core-build 的 `nodu.cmake` 已含 `set(NODU_BUILD_FILES 2)`，所以这条用例已经能真正运行。
  - 覆盖内容：真实侧车建 F103 工程，声明扫描库和 `items` 库（`includeDirs`、`defines`、`warnings: on`、`optimize: "2"`、`exclude`），另有纯头文件库和 `reserveTailKiB: 1`；真实 configure 后生成 Keil。
  - 断言：分组正确；每个文件的 Define/IncludePath 与编译数据库逐项一致；Target 级 IncludePath 等于用户代码的前缀；AC6 的 `-w` 和 `-O2` 映射正确；scatter 为 `0x0000FC00`；GCC 构建成功且 `-w` 的库没有警告；再次生成无变化；删除库后分组消失，仍能构建。
- 老工程逐字节对比：我写了临时脚本，同一夹具（含 ThirdParty 文件以及 `-w`/`-O2` 参数，但清单没有 `libraries`）分别用改动前和改动后的生成器生成。debug、release 及另一种清单共 3 种情况，`Nodu.uvprojx`、`.uvoptx`、`.nodu-keil.json`、`compatibility.json`、`.sct`、`retarget_arm.c`、startup 共 21 项全部一致。
- 相邻测试 `workbench-integration-bridge.cjs`、`workbench-keil-import.cjs`、`workbench-delivery.cjs`：31 个中 30 通过。失败的是 delivery 用例，报 `deliveryAbsolutePath`（`cmake/nodu.cmake`），来自 core-build 新模板的内容，不经过 Keil 代码。

## 未完成或未验证

本机没有 Keil，以下几点需要在 Windows 上用 AC5/AC6 实编确认：

1. AC6 文件级 MiscControls 里的 `-w` 能否消除库文件的警告。µVision 文档写 AC6 的 No Warnings 传 `-W`，所以我额外加了 `-w`。
2. AC5 文件级 `wLevel=1` 是否等于 `-W`。
3. 优化下拉序号是否正确：AC6 1–7 依次为 `-O0/-O1/-O2/-O3/-Ofast/-Os/-Oz`，AC5 1–4 加 `oTime`。还要确认 MiscControls 排在 Optim 生成的 `-O` 之后，原生成器本来就依赖这个顺序。
4. 文件级 Define/IncludePath/MiscControls 叠加在 Target 级之上（原有假设），在库分组下仍然成立。
5. 含 `/` 的分组名和插入的新分组，µVision 能正常打开并保存。
6. 缩小后的 `LR_IROM1` 在溢出时报 L6220E，下载时按扇区擦除不碰保留区。
7. 典型库（如 MQTTPacket）在 AC5 C99 下能编过。

另外：

- 设置 `reserveTailKiB` 后，Keil 工程不定义 `__nodu_reserve_start` 和 `__nodu_reserve_size`。见集成请求 4。
- 钩子与 Keil 检查的先后顺序问题没有解决。见集成请求 3。

## 给主会话的集成请求

1. **gui**：`src/browser/nodu-embedded-model.ts` 的 `keilFilesChanged` 改为 `affectsKeil(relative, structureChanged, this.project?.manifest)`。不改的话，`items` 声明在约定目录以外的库，目录级的增删改名不会触发维护。`docs/keil-projects.md` 的“自动维护的触发”按传入清单的情况描述。
2. **cli-mcp / integration**：`nodu-embedded-server.ts` 调用 `buildWithKeil` 时转发其余构建参数，例如 `const { path: _p, clean: _c, ...rest } = args; buildWithKeil(project, args.clean === true, host, rest)`。否则 CLI 的 `build --size` 在支持 Keil 的工程上会丢掉 `size`。
3. **core-build + contracts**：
   - 问题：侧车 `build` 会在内部 configure 之前跑钩子和字体，而 `buildWithKeil` 先单独调 `configure` 来生成 Keil 并取得输入摘要。钩子产物在 Keil 检查之后才写出，结果是：钩子输入变化后的第一次构建会得到 `stale` 或 `keilInputsChanged`，新生成的文件也进不了 Keil 检查。
   - 建议在 contracts 登记：`configure` 接受 `prepare: true`（先跑钩子和字体，返回 `hooks`），`build` 接受 `prepared: true`（跳过钩子和字体）。
   - 届时 `nodu-keil-build.ts` 只需在 configure 时传 `prepare: true`、在 build 时传 `prepared: true`，可由我或主会话改。
4. **需要决定**：contracts §2 允许用户代码 `extern __nodu_reserve_start/__nodu_reserve_size`，但 Keil 下没有这两个符号。在装了 Keil 的 Windows 上，引用它们的代码会让 Keil 实编失败，进而拦住构建。两个办法：
   - 生成一个 Arm 语法的 `EQU` + `EXPORT` 汇编文件，或 armlink symdefs 文件，需要在 Windows 上验证；
   - 在文档中说明 Keil 共用工程不要依赖这两个符号。
5. **core-build**：`embedded-core/profiles.json` 追加新模板的摘要（HAL72 用例在等它）；检查 `workbench-delivery` 的 `deliveryAbsolutePath` 误报。
6. **contracts 措辞**：写明 `libraries.scan` 缺省等同于 `[]`，与 CMake 和 `manifest.rs` 的现状一致。

## 发现的范围外问题

- 原生成器的 Target 和所有文件都用 `wLevel=1`（No Warnings），所以 GCC 的 `-Wall -Wextra` 在 Keil 中从来不报警告。为保持老工程不变，我没有改，已写进文档。
- Keil 的 `Define` 以逗号或空格分隔，含逗号的宏值会被拆开，生成器没有检查。core-build 的宏校验禁止空格，但允许逗号。
- 基线 `affectsKeil` 已去掉 App/Board/Core 目录的结构变化判断，这些目录被删除时，若没有逐文件事件就不会触发维护。这是原有行为，没有改。
- core-build 用 `MAKE_C_IDENTIFIER` 生成库名，名称冲突时 CMake 直接报错，因此 Keil 侧“同名改用相对路径”的处理目前不会真正用到，只作兜底。

## 续作

### 做了什么

1. **保留区链接脚本片段识别放宽与编译宏交叉核对**（[nodu-keil-layout.ts](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/src/node/nodu-keil-layout.ts)）：
   - `parseReserveFragment` 不再逐句完全匹配片段全文，改为要求含 Nodu 固定头注释标记 `/* Generated by Nodu from nodu.json flash.reserveTailKiB. */` 以及唯一的 `__nodu_reserve_size` 正整数赋值（排除注释、字符串字面量及 `==`/`<=` 等比较运算符干扰），保留区字节数以该赋值为准；片段内附加额外 `ASSERT` 或其他语句不再导致拒绝。
   - `readLinkerLayout` 收紧片段路径校验：要求唯一 `nodu-reserve.ld` 必须位于当前工程构建目录（`compile_commands.json` 所在目录）内、为普通文件且不经符号链接越界（位于工程外、`Linker/` 目录或符号链接均以 `keilLayout` 拒绝）；同时改进 `build.ninja` 中 `LINK_FLAGS` 的引号与 `$:`/`$ ` 转义切分。
   - 新增 `verifyReserveDefines`：按链接脚本算出的 `flashBase + flashSize - reserve` 与 `reserve` 交叉核对 `compile_commands.json` 中工程业务源码与各第三方库 `.c` 编译单元的 `NODU_FLASH_RESERVE_START` 与 `NODU_FLASH_RESERVE_SIZE`（HAL 目标不要求定义这两个宏，但若任意单元定义了它们也核对数值）；缺失或数值不一致时报错（`keilLayout`）；未链接保留区片段但编译命令出现这两个宏时同样拒绝。
2. **`clean` 与准备阶段的调用顺序调整**（[nodu-keil-build.ts](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/src/node/nodu-keil-build.ts)）：
   - `checkedBuild` 在 `configure{prepare: true}` 请求中传入 `clean`（并在 `buildArgs` 含 `hostPath` 时一并转发给 `configure`），使清理发生在钩子与字模生成之前。
   - 随后的 `build{prepared: true, expectedInputDigest}` 请求不再携带 `clean`（即使调用方在附加 `buildArgs` 中混入了 `clean` 也会剔除，同时保护 `path`、`expectedInputDigest`、`prepared` 不被覆盖），避免删除准备阶段刚写入构建目录的产物。
3. **文档与测试更新**：
   - [keil-projects.md](file:///Users/wangwei/Model/k210-studio/docs/keil-projects.md)：更新保留区片段识别与宏核对说明，写明保留区在 Keil 共用工程里的可移植接口是编译宏 `NODU_FLASH_RESERVE_START` 与 `NODU_FLASH_RESERVE_SIZE`（Keil 工程不提供链接符号 `__nodu_reserve_start`、`__nodu_reserve_size`）。
   - [keil-build.cjs](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/test/keil-build.cjs)：更新断言，验证 `clean` 与 `hostPath` 传入 `configure{prepare: true}`，且 `build{prepared: true}` 不再携带 `clean`。
   - [keil-layout.cjs](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/test/keil-layout.cjs)：覆盖片段附加语句放行、缺失标记或非法/重复 `__nodu_reserve_size` 拒绝、工程与库编译单元 `NODU_FLASH_RESERVE_*` 交叉核对（含数值漂移、缺失宏、无片段残留宏）、以及构建目录内外路径与符号链接边界。
   - [stm32-keil-libs.test.cjs](file:///Users/wangwei/Model/k210-studio/desktop/scripts/stm32-keil-libs.test.cjs)：在真实 CMake + 侧车流程上新增断言——验证业务与库文件在 Keil 中均带 `NODU_FLASH_RESERVE_START`/`NODU_FLASH_RESERVE_SIZE`、向 `build/debug/nodu-reserve.ld` 追加额外 `ASSERT` 后 `generateKeil` 仍通过、篡改库单元 `NODU_FLASH_RESERVE_SIZE` 后以 `keilLayout` 拒绝，以及 `buildWithKeil(..., clean=true)` 配合写构建目录的 `preBuild` 钩子会清掉旧文件并保留本次钩子写入 `build/debug/` 的产物。

### 新增与修改的文件

- 修改：
  - [nodu-keil-layout.ts](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/src/node/nodu-keil-layout.ts)
  - [nodu-keil-build.ts](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/src/node/nodu-keil-build.ts)
  - [keil-build.cjs](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/test/keil-build.cjs)
  - [keil-layout.cjs](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/test/keil-layout.cjs)
  - [stm32-keil-libs.test.cjs](file:///Users/wangwei/Model/k210-studio/desktop/scripts/stm32-keil-libs.test.cjs)
  - [keil-projects.md](file:///Users/wangwei/Model/k210-studio/docs/keil-projects.md)
- 新增（测试与源码无新增文件，仅新增报告文件）：
  - [keil-libs-followup.report.md](file:///Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/agents/runs/keil-libs-followup.report.md)

### 运行过的验证命令与结果摘要（均为真实运行）

以下命令均在临时 `NODU_DACIR_HOME` 与 `NODU_EMBEDDED_HOME` 下执行，未访问任何下载器或实板：

1. `cd desktop && npm run compile --workspace @scope/studio-extension`：通过（0 错误）。
2. `cd desktop && node --test scope-extension/test/keil-*.cjs scripts/stm32-keil*.test.cjs`：43 项测试，42 通过，0 失败，1 跳过（未设 `NODU_STM32_TOOLKIT_DEV` 时按约定跳过 `stm32-keil-libs.test.cjs` 并打印原因）。
3. `cd desktop && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scripts/stm32-keil-libs.test.cjs`：1/1 通过（含保留区宏核对、片段附加语句放行、宏漂移拦截，以及 `buildWithKeil(clean=true)` + `preBuild` 钩子保留构建目录产物的真实侧车端到端验证）。
4. `cd desktop && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scope-extension/test/keil-*.cjs scripts/stm32-keil*.test.cjs`：43/43 全部通过。
5. 相邻测试：
   - `cd desktop && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" NODU_WORKBENCH_TOOLKIT="$PWD/.tools/stm32/darwin" node --test scope-extension/test/workbench-keil-import.cjs scope-extension/test/workbench-integration-bridge.cjs scope-extension/test/workbench-delivery.cjs`：31/31 通过。
   - `cd desktop && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scope-extension/test/components-linked.cjs`：1/1 通过。
   - `cd desktop && npm run check:brand`：通过。

### 未完成或未验证的部分及原因

- Windows 实机与 Keil µVision（AC5/AC6）编译未在本机运行（macOS 环境无 Keil），`build.ninja` Windows 盘符转义（`$:`）仅在解析逻辑层面覆盖。
- 按任务约束未连接 ST-LINK 或实板。

### 给主会话的集成请求

- **保留区片段固定标记约定（供 core-build 知悉，无需额外改动）**：`nodu-keil-layout.ts` 当前以模板 `cmake/nodu.cmake` 已有的首行注释 `/* Generated by Nodu from nodu.json flash.reserveTailKiB. */` 作为固定标记行，并读取 `__nodu_reserve_size` 赋值。当前模板无需修改，后续若调整 `nodu-reserve.ld` 生成内容，保留该注释行与 `__nodu_reserve_size = <字节数>;` 即可自由增删断言或符号语句。

### 发现的范围外问题

- 无新的范围外阻塞问题（此前第一波报告提到的 `nodu-embedded-server.ts` 转发 `buildArgs`、`profiles.json` 摘要与宏值禁逗号均已在第二波及并行续作中解决）。
