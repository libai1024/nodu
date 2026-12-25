# 你的 lane：keil-libs

让 Keil 工程（`.uvprojx`）跟上“第三方库”这一新概念：按库分组，头文件路径、宏、单文件警告与优化选项与真实编译列表一致，库目录或 `nodu.json` 变化能触发同步判断。

## 背景（已核实）
- 生成器 `desktop/scope-extension/src/node/nodu-keil-project.ts` 的 `generateKeil(project, compileFile, resources, reservation)` 已经以 `compile_commands.json` 为准（解析 `-I`、`-isystem`、`-D` 等），目前分组为 `Nodu Application`、`Nodu HAL`、`Nodu Startup`，有 AC5 与 AC6 两个 Target，并能与用户在 Keil 里的修改合并（`mergeProject`）。布局与兼容检查在 `nodu-keil-layout.ts`、`nodu-keil-compatibility.ts`；`nodu-keil-build.ts` 的 `buildWithKeil` 是每次正常构建的入口（先 configure，再生成 Keil，再可选 AC5/AC6 实编，最后本地 GCC 构建）。`src/common/nodu-keil.ts` 的 `affectsKeil` 决定哪些文件变化需要同步。
- 另一条 lane（core-build）正在让 `cmake/nodu.cmake` 支持库：`nodu.json` 的 `build.libraries`（见 contracts §1）会让每个库成为一个 OBJECT 库 `nodu_lib_<名称>`，库源文件出现在 `compile_commands.json` 里；关闭警告的库其编译命令里带 `-w`，库级优化以 `-O<级别>` 出现，库的宏与头文件目录以 `-D`、`-I` 出现。你不依赖它的实现进度：用手写的 `compile_commands.json` 夹具开发与测试。

## 要点
1. 分组：属于某个库的源文件进入组 `Lib <库名>`（库名为库根目录名；库根按 `nodu.json` 的 `build.libraries.scan` 与 `items[].path` 判定，读取工程清单即可；清单没有 `libraries` 时行为与现在完全一致）。组的顺序稳定（按库名排序），放在 `Nodu Application` 之后、`Nodu HAL` 之前或之后均可，但要固定并写进文档。
2. 单文件或分组选项：带 `-w` 的文件在 AC5 与 AC6 下都不产生警告（AC6 用对应的警告关闭方式，AC5 用其等价设置）；库级 `-O` 映射到 Keil 的优化等级；库自有的宏与头文件目录只作用于该库的文件或分组，库对外公开的头文件目录进入 Target 级头文件路径（以真实编译命令为准：用户代码的编译命令里出现的 `-I` 就是 Target 级）。
3. 与用户手工修改的合并规则保持不变：用户在 Keil 中新增的分组和文件不被删除；库被移除时，对应 `Lib <库名>` 分组里由 Nodu 生成的文件被移除。
4. `affectsKeil`：`nodu.json`、库目录（按清单判定）下的 `.c/.h/.s` 变化都算。
5. `docs/keil-projects.md` 增补库分组、警告映射和已知限制。
6. 本机没有 Keil，AC5/AC6 实编无法在这里验证：生成结果的 XML 结构用现有测试的方式断言，并把需要在 Windows 上实编确认的点列在报告的“未验证”里。
7. 准备一条在 core-build 落地后可运行的真实用例（用工具包做真实 configure 得到 `compile_commands.json` 再生成 Keil）：以环境变量和“`cmake/nodu.cmake` 是否含 `NODU_BUILD_FILES 2`”作为运行条件，不满足时跳过并打印原因。
