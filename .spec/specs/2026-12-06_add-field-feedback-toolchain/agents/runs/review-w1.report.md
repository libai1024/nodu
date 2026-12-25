# review-w1 报告（第一波独立评审，只读）

## 结论
第一波没有严重问题，有 1 项高、8 项中、18 项低。评审结果在 `review-wave1.md`，每条都附文件行号、依据或复现命令，以及修改建议。

- 观测白名单、`write_memory` 只能写 RAM，这两条没有找到绕过的路径。
- 保留区在链接期、产物检查、ST-LINK/串口烧写三处都生效。
- 唯一的绕过点是 DACIR 桥接下载：打不开工程时，保留区检查被静默跳过（高 1）。

源码一个字节都没改，只写了 `review-wave1.md` 和本报告两个文件。

## 做了什么
- 范围：逐行读了以下部分，都和快照 `refs/nodu/snapshots/2026-12-06-pre-field-feedback` 对比过：
  - `nodu-probe`：`tcl`、`openocd`、`session`、`memory`、`expr`、`rtt`，以及 `value` 中的写入编码。
  - `nodu-embedded`：`reserve`、`hooks`、`manifest`、`upgrade`，以及 `build`/`flash`/`service`/`project` 的改动。
  - `templates/common`：`nodu.cmake`、`arm-gcc.cmake`、`CMakePresets.json`。
  - CLI/MCP：`main`、`output`、`backend`、`operations`、`mcp/*`、`install`、启动脚本、`build-cli`。
  - Keil：`nodu-keil-layout`、`nodu-keil-build`、`nodu-keil-project`、`nodu-keil.ts` 的改动。
  - `nodu-font` 的路径与输出写入，组件清单和新板卡包。
- 读取时间：2026-12-06 23:59 至 12-07 00:22。期间 core-build 和 probe 的续作还在改文件，`review-wave1.md` 开头列出了各文件的修改时间。

## 已复现的问题（全部在临时目录中进行，未访问设备）
| 问题 | 方法 | 结果 |
| --- | --- | --- |
| 钩子在侧车里和外部 CMake 中用的不是同一个 python3 | 用侧车（`native/target/debug`）构建钩子为 `["python3","--version"]` 的临时工程，再在终端执行 `cmake --build --preset debug` | 侧车输出 `Python 3.9.6`（`/usr/bin`），外部 CMake 输出 `Python 3.15.2`（Homebrew） |
| `build{clean, prepared}` 删掉准备阶段的钩子产物 | 先 `configure{prepare:true}`，再 `build{clean:true, prepared:true, expectedInputDigest}` | 钩子写在构建目录的文件被删掉，`hooks: []` |
| 表达式下标溢出 | 在 /tmp 建一个依赖 `nodu-probe` 的小程序，对夹具 ELF 求 `g_table_ptr[0x7fffffffffffffff]` | debug 构建在 expr.rs:215 panic；release 构建回绕到指针值减 2 的地址 |
| Keil 门禁拒绝保留区片段 | `node --test scripts/stm32-keil-libs.test.cjs` | 00:10 失败（报"片段不是 Nodu 生成的格式"）；续作 00:11 改回片段后，00:21 复测通过 |
| CMake 脚本模式改变钩子 argv | `cmake -P nodu.cmake` | 未配对的 `[`/`]` 让两个参数并成一个，空串被丢掉 |
| CMake 侧路径校验可用方括号绕过 | 把 `nodu_check_path` 抽出来单独运行 | `"[a/../../outside]"` 被接受 |

## 运行过的验证命令与结果
- `NODU_STM32_TOOLKIT_DEV=… node --test scripts/stm32-build-model.test.cjs`：11/11 通过（00:14）。
- `NODU_STM32_TOOLKIT_DEV=… node --test scripts/stm32-keil-libs.test.cjs`：00:10 失败，00:21 通过。
- `node --test scope-extension/test/cli-e2e.cjs`：两种侧车各跑一次，都是 3/3 通过。
  - 缺省使用 11 月 5 日的暂存侧车。
  - 用 `NODU_EMBEDDED_BIN=native/target/debug/nodu-embedded` 指定新侧车。
- `resources/cli/nodu status --json`（临时 home）：stdout 只有 1 行，是合法 JSON。结束后共同服务在 30 秒内自行退出。
- 上表中的各项临时复现。临时目录和临时程序都已删除。
- 没有运行 `cargo test`：续作正在使用同一个 Cargo 工作区，为避免争用构建锁。

## 未完成或未验证
- 第二波还没写的部分无法评审：观测会话管理、设备队列挂起/恢复的竞态、组件/字体/主机测试的写入与执行。
- 没有逐行读的部分：
  - `nodu-probe` 的 DWARF/类型/解码细节和 PNG 编码。
  - `nodu-font` 的 BDF/HEX 解析和 `.nfnt` 编码。
  - 固件 C 源码。
  - `size.rs` 的 map 解析。
  - Keil 的 AC5/AC6 选项映射。
- 真实 OpenOCD 的行为、Windows、Keil 实编、实板：沿用各 lane 自报的结论，没有补验证。
- 00:22 之后续作的改动不在本次评审范围内。

## 给主会话的集成请求
1. **高 1**（core-build 续作或 integration）：`service.rs:542-546` 改为默认拒绝——带了 `projectPath` 却打不开工程、或芯片不一致时，直接拒绝下载。打不开工程时直接读 nodu.json 里的 `reserveTailKiB`。补对应的测试。
2. **core-build 续作**：
   - `manifest.rs:247` 加入 `ssd1306-col`。
   - `build.rs:267` 在 `prepared` 时不再删除构建目录，或把清理挪到 `configure{prepare}` 之前。
   - 钩子的裸程序名不再预置 `/usr/bin`，并在结果中返回解析出的程序路径。
3. **probe 续作**：`expr.rs` 的地址运算全部改用 `checked_*`；`openocd.rs` 在进程已被回收后不再调用 `killpg`。
4. **门禁**：把 `scripts/stm32-keil-libs.test.cjs` 加进 task-core-build-followup 和 task-acceptance 的 verify。
5. **第二波开工前**：运行 `npm run build:native` 重新暂存侧车。`cli-e2e.cjs` 和 `stm32-components.test.cjs` 改为优先使用 `native/target` 下的侧车。cli-mcp 的 IR-2（"侧车不接受 size-debug"）是用旧二进制测出来的误判，可以关闭。
6. **cli-ext**：MCP 中的 `confirmCompatible` 改成启动参数；无工程时 `nodu_monitor_read` 不能打开任意串口；设备、工具、钩子的原文统一标 `untrusted`。
7. **docs/gui**：
   - Windows 的 MCP 配置要直接写 `Nodu.exe` 加 `ELECTRON_RUN_AS_NODE`，不能用 `nodu.cmd`。
   - 说明"编译会执行工程中的 CMake 和钩子"。
   - App Translocation 状态下不要安装 PATH 链接。

## 发现的范围外问题
- 联动快照构建（`embedded-core/service.cjs` 的 `inputs()`）保留了 `build.hooks` 和 `build.libraries`，但不复制 `tools/`、`ThirdParty/` 等目录，也丢掉了 `flash`；快照目录会被自动信任。这与 core-build 集成请求 3 一致，属 integration。
- 常驻共同服务会原样继承第一个启动它的客户端的环境（`client.cjs:30`，`service.cjs:222`），所以 GUI、CLI、DACIR 之间的 PATH 等环境会互相影响。
- 任何客户端发出 `cancel{queue:'build'|'device'}`，都会取消侧车当前的任务，不检查任务属于谁。这是原有行为，但 CLI/MCP 让客户端变多了。
