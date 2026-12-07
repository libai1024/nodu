第二波的 integration lane 已经结束（它在 `nodu-embedded` crate、共同服务和后端文件里接入了观测、组件、字体与主机测试；先读任务包 `agents/runs/integration.report.md`，在它的改动之上工作，不要回退）。第一波的独立评审（任务包 `review-wave1.md`）对你负责的部分提了下面几项；`contracts.md` §2 已更新（“钩子程序解析”“准备阶段”两条），请重读。

范围：assignments.md「core-build」Scope，另外允许修改 `desktop/scope-extension/src/node/nodu-embedded-server.ts`（仅第 2 条传 `hostPath`）。此刻 keil-libs 在改 `nodu-keil-*.ts`，probe 在改 `nodu-probe`，cli-ext 在改 `src/node/cli/**`；这些文件不要动。

1. **高 · `flashImage` 保留区 fail-open**（`service.rs` 的 DACIR 桥接 `flashImage`）：带了 `projectPath` 却打不开工程、或芯片不一致时直接拒绝；打不开工程时退而只读 `nodu.json` 的 `flash.reserveTailKiB`，值非法时拒绝，不按 0 处理。请求没带 `projectPath` 时维持现状但在结果里标明“未做保留区检查”（`reserveChecked: false`）。补单元测试：工程无法打开时拒绝下载、值非法时拒绝。
2. **中 · 钩子程序解析**：按 contracts §2 新条目实现 `hostPath`，结果与事件带 `program`。`nodu-embedded-server.ts` 在 `build`、`configure` 请求里加上 `hostPath`：`process.env.PATH`，macOS 下合并 `src/node/cli/install.ts` 导出的 `loginShellPath()` 的结果（缓存一次；只读调用该函数，不改 cli 目录）。外部 `cmake --build` 的 `nodu_prebuild` 用进程 PATH，行为与此一致。测试：带不同 `hostPath` 时解析到不同程序；结果里 `program` 正确；`run[0]` 含反斜线被拒绝。
3. **中 · `build{clean, prepared}`**：`prepared` 生效时忽略 `clean`；`configure{prepare:true}` 接受 `clean`，在准备阶段之前清理构建目录。测试：钩子写进构建目录的产物在 `configure{prepare,clean}` → `build{prepared}` 后仍在。
4. **中 · 清单不接受 `ssd1306-col`**：`manifest.rs` 的显存格式允许列表改为从 `nodu_probe` 的格式定义导出（integration 已把 `nodu-probe` 接为依赖；若导出不便，至少列表一致并加测试对照 `nodu_probe` 的格式解析）。
5. **低 · 一组收紧**：
   - 钩子参数禁止空串与 `[`、`]`，侧车与 CMake 两处一致。
   - `nodu.cmake` 的路径校验：用正则判断 `..` 段并拒绝 `[`、`]`，评审给出的反例 `"[a/../../outside]"`、`"x[/../../y"` 必须被拒绝（用 `cmake -P` 测）。
   - 钩子超时用例断言孙进程已退出（后台进程写 pid 文件，超时后 `kill(pid,0)` 为 ESRCH）。
   - `upgradeProject`：写入前对目标父目录做 `canonicalize` 并要求在工程内（拒绝跟随指向工程外的符号链接）；`nodu.json` 只改 `schema` 一项，写前重新读盘合并；`to` 为实际版本；用户改过 `CMakePresets.json` 时，`size-debug` 的错误消息改为“已是版本 2，需要手动合并 `.nodu/upgrade/CMakePresets.json`”。升级应要求工程已信任（与 build 一致）。
   - `templates.json` 的 `buildFiles` 摘要表与 `profiles.json` 的 `hal72` 列表加一条“相对快照引用只增不减”的测试（快照里的摘要用 `git show refs/nodu/snapshots/2026-12-06-pre-field-feedback:<路径>` 读取，测试里没有 git 时跳过），并把第一波中途出现过的 v2 摘要 `ea595628…`（若能从你自己的报告或 cli-mcp 报告找到完整值）补回两张表。
   - `sizeReport` 缺省分支从 `current-build.json` 读到的 bundle 做与显式参数相同的格式校验。
6. 若 integration 把字体生成接入了 `build::prepare()`，确认第 3 条的清理顺序对字体输出同样成立。

完成后跑：`cd desktop/native && cargo test -p nodu-embedded --lib`、`cd desktop && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scripts/stm32-build-model.test.cjs scripts/stm32-keil-libs.test.cjs`，以及 integration 报告里列出的它的 Node 测试；把报告追加到 `agents/runs/core-build.report.md` 末尾（新增一节“续作 2”），并作为最后一条回复输出。
