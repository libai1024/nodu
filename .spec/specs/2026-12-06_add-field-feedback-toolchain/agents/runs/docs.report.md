# docs 报告（第三波）

## 结论
已完成本轮新增与扩展能力的全部用户文档与桌面开发说明编写，所有命令参数、`nodu.json` 字段、界面文案、路径布局与环境变量均已逐项与源码及各任务线定稿报告核对一致，并在隔离临时环境中对全部非硬件命令、实战指南 C 代码片段、外部无环境变量 CMake 构建及 MCP 握手工具列表完成了真实运行核验。全程仅写入允许范围内的 6 个文档文件，未执行任何 git 写操作，未访问任何下载器或实板。

## 做了什么
1. **新建 [`docs/cli.md`](file:///Users/wangwei/Model/k210-studio/docs/cli.md)**：
   - 说明通过桌面菜单 **工具 → 安装 nodu 命令到 PATH…** 的安装机制（macOS/Linux 优先 `~/.local/bin` 符号链接、回退 `/usr/local/bin` 且不使用 `sudo`、App Translocation 检测提示；Windows 只读检查并给出手动加入用户 `Path` 的步骤）以及 macOS 手动创建符号链接的命令。
   - 解释与桌面界面共用同一后端与共同服务链路的含义：工程信任门禁（`nodu trust` 仅限交互终端）、Keil 兼容门禁（准备阶段钩子与字模 → Keil 生成与检查 → GCC 编译）、跨进程设备互斥（观测/RTT 遇烧写自动挂起恢复、与停核 GDB 在线调试互斥、串口共享接收与 `--take-control`、多端观测 `polling: true` 回退）。
   - 完整覆盖全部 24 条子命令（`version`、`status`、`doctor`、`trust`、`build`、`flash`、`run`、`size`、`probes`、`ports`、`identify`、`reset`、`monitor`、`read`、`watch`、`write`、`mem`、`symbols`、`fb`、`test`、`fonts`、`upgrade`、`component`、`mcp`）的参数与示例；写明 `monitor`（含 `--rtt`）在交互终端默认过滤 C0/C1 控制字符及 `--raw` 原样输出行为、观测表达式语法与 `fb -o` 输出到 `build/` 的建议。
   - 给出 `--json` NDJSON 事件/结果流格式与 `0 / 1 / 2 / 3 / 130` 退出码对照表。
   - 详述 `nodu mcp` 的接入与安全模型：默认只读加编译 12 个工具（明确提示 `nodu_build` 会执行工程 CMake 脚本与构建钩子）、`--allow-device-write` 开启的 4 个设备写工具、启动参数 `--confirm-compatible`、工程白名单 `--project`（缺省当前工程，不在工程内则不允许任何工程）、串口显式授权 `--port`、外部数据 `untrusted: true` 标记，以及核对过 `package-electron.cjs` 打包布局后的 macOS 符号链接配置与 Windows `Nodu.exe` + `ELECTRON_RUN_AS_NODE=1` 客户端 JSON 配置。
   - 记录 `NODU_STM32_TOOLKIT`、`NODU_CLI_RUNTIME`、`NODU_EMBEDDED_BIN`、`NODU_EMBEDDED_HOME`、`NODU_DACIR_HOME` 环境变量。

2. **新建 [`docs/nodu-json.md`](file:///Users/wangwei/Model/k210-studio/docs/nodu-json.md)**：
   - 提供 `nodu.json` 原有字段（`schema`、`kind`、`name`、`sdk`、`target`、`build.preset/printfFloat/external/sourceOnly/adapter/clockHz/profile`、`flash.method/port/autoBoot`、`monitor`、`keil.autoSync`）与本轮新增字段（`size-debug`、`build.includeDirs`、`build.libraries`、`build.hooks.preBuild`、`flash.reserveTailKiB`、`debug.watch/framebuffers`、`fonts`）的完整参考表、缺省值与校验边界。
   - 核对并写明关键行为细节：
     - `build.libraries`：存在但省略 `scan` 时等同 `scan: []`；缺省 `**/*.c`、`warnings: "off"`（`-w` 加 `-isystem`）、自动推断库根与含 `.h` 子目录；`defines` 宏值禁逗号、空格、引号、反斜杠与 `$`；Keil 同步 `Lib <库名>` 分组。
     - `build.hooks.preBuild`：argv 数组不经 shell；参数禁空串、`;`、`$<`、`[`、`]` 与换行；`run[0]` 禁反斜线、含 `/` 相对工程根、裸程序名按发起客户端 `PATH`（macOS 合并登录 shell `PATH`）解析并在结果中带 `program`；不做按 `inputs` 的增量跳过；外部 `cmake --build` 由 `nodu_prebuild` 执行且改写源文件需下一次构建才重编。
     - `flash.reserveTailKiB`：F103 可选 `1`–`63` KiB，F407 只接受末尾整扇区之和（`128`、`256`、`384`、`512`、`640`、`768`、`896`、`960`、`976`、`992`、`1008` KiB）；三道拦截与“恢复整片备份”例外；GCC 与 Keil 共用的编译宏 `NODU_FLASH_RESERVE_START` / `NODU_FLASH_RESERVE_SIZE`（写明 Keil 不提供 `__nodu_reserve_start` / `__nodu_reserve_size` 链接符号）。
     - `debug.framebuffers[].format`：`ssd1306`、`ssd1306-col`、`mono-hmsb`、`rgb565`、`rgb565-be` 五种布局。
     - `fonts[]`：`builtin:12`（Fusion Pixel 12px，注明不含数学运算符区 U+2200–22FF）、`builtin:16`（GNU Unifont 16px）与自定义 `.bdf`/`.hex`；`scan`、`exclude`、`extra`、`output`、`symbol`、`layout`（含 `ssd1306` 别名）、`ascii`、`header`；缺字等警告不阻断构建；内置字体 OFL-1.1 声明自动写入生成文件头。
   - 说明“升级构建文件”托管的 3 个文件、保留修改并输出 `.nodu/upgrade/<路径>` 提案、C11→C99 提示、要求工程已信任及不覆盖/不改动的边界。
   - 说明在 Nodu 之外直接执行 `cmake --preset <档位> && cmake --build --preset <档位>` 的工具包查找顺序（含 `.nodu/configure.json` 免环境变量构建）与钩子/字模差异。

3. **增补 [`docs/embedded-workbench.md`](file:///Users/wangwei/Model/k210-studio/docs/embedded-workbench.md)**：
   - 新增“实时观测与显存镜像”“RTT 双向通道”“体积列表与保留区”“固件组件与构建文件升级”四节，逐节写明界面操作步骤、不停机边界、固件一致性核对状态（“与当前构建一致”与不一致警告及禁写保护）、与在线停核调试互斥及切换入口，并在对应小节按 `manual-todo.md` 标注验证范围；同步更新“开发验证”小节的测试命令。

4. **新建 [`docs/guides/f103-field-workflow.md`](file:///Users/wangwei/Model/k210-studio/docs/guides/f103-field-workflow.md)**：
   - 按“准备与升级老工程 → 第三方库（`ThirdParty/` 与 `build.libraries`）→ 跨平台中文字模与构建钩子（`fonts` 与 `preBuild`）→ 保留片内 Flash 参数区（`reserveTailKiB` 与保留区宏擦写代码）→ 体积控制与主机单测（`printf-lite`、`size-debug`、`nodu size`、`host-test`）→ 单根 ST-LINK 联调（不停机观测、RTT、OLED 显存镜像）→ 命令行脚本化与 `nodu mcp` AI Agent 闭环”的完整顺序编写实战指南。

5. **更新 [`docs/README.md`](file:///Users/wangwei/Model/k210-studio/docs/README.md) 与 [`desktop/README.md`](file:///Users/wangwei/Model/k210-studio/desktop/README.md)**：
   - 在 `docs/README.md` 顶部导航表中加入 `cli.md`、`nodu-json.md`、`embedded-workbench.md`、`guides/f103-field-workflow.md`、`stm32-components.md`、`keil-projects.md` 入口。
   - 在 `desktop/README.md` 补充 `npm run build:cli`、开发态 CLI 入口、新增原生 crate（`nodu-probe`、`nodu-font`）、调试覆盖环境变量及隔离环境下的 Rust 与 Node 回归测试命令。

6. **代码与提示核对结论**：
   - 主会话补充列出的全部规则均与当前代码实现一致（其中 `upgradeProject` 在 `service.rs` 中与 `build` 一样要求工程已信任，已在 `docs/cli.md`、`docs/nodu-json.md` 和实战指南中如实写明；当前工具包新建 F103 工程写入的 `sdk` 版本为 `stm32cube-f1@1.8.7`，文档示例已同步为 `1.8.7`）。

## 新增与修改的文件清单
- **新增**：
  - [cli.md](file:///Users/wangwei/Model/k210-studio/docs/cli.md)
  - [nodu-json.md](file:///Users/wangwei/Model/k210-studio/docs/nodu-json.md)
  - [f103-field-workflow.md](file:///Users/wangwei/Model/k210-studio/docs/guides/f103-field-workflow.md)
  - [docs.report.md](file:///Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/agents/runs/docs.report.md)
- **修改**：
  - [embedded-workbench.md](file:///Users/wangwei/Model/k210-studio/docs/embedded-workbench.md)
  - [README.md](file:///Users/wangwei/Model/k210-studio/docs/README.md)
  - [README.md](file:///Users/wangwei/Model/k210-studio/desktop/README.md)

## 运行过的验证命令与结果摘要
以下命令均在临时 `NODU_DACIR_HOME`、`NODU_EMBEDDED_HOME` 与临时工程目录下真实运行，结束后已清理临时目录：

1. **CLI 全子命令帮助与基础命令核验**：
   - 运行 `node scope-extension/resources/cli/nodu-cli.cjs --help` 及 `node scope-extension/lib/node/cli/main.js <子命令> --help`（覆盖全部 24 个子命令）：**24/24 通过**。
2. **实战指南全流程与代码示例端到端编译演练**（使用 `native/target/debug/nodu-embedded` 与 `.tools/stm32/darwin`）：
   - 在临时目录创建 `bluepill-f103c8@1` 工程 → 放入 v1 `nodu.cmake` 执行 `nodu upgrade` 与 `nodu upgrade --apply`（版本 1 → 2 通过）→ 写入实战指南中的 `ThirdParty/MQTTPacket`（含未使用变量以验证 `-w` 消警、含 `#error` 的 `samples/**` 以验证 `exclude`）、`tools/gen_table.py` `preBuild` 钩子、`reserveTailKiB: 1`、`builtin:12`（`layout: "ssd1306"`）字模配置，以及实战指南中的 `ui_draw_text_page`、`calib_read`、`calib_save` C 源码 → 依次执行 `nodu component list`、`nodu component add printf-lite --apply`、`nodu component add rtt --set upSize=1024 --set stdout=rtt --apply`、`nodu component add host-test --apply`、`nodu fonts`、`nodu build --preset size-debug --size`、`nodu size --top 10`、`nodu symbols g_scale --limit 10`、`nodu status`、`nodu test`：**全部零错误零警告通过**（Keil 兼容检查通过，字模生成 104 字形，固件 11.5 KiB / 63 KiB，主机测试 2/2 通过且启用 ASan+UBSan）。
3. **外部无环境变量 CMake 构建核验**：
   - 在 `unset NODU_STM32_TOOLKIT NODU_EMBEDDED_BIN`、仅保留 CMake 与 Ninja 在 `PATH` 的子 shell 中删除 `build/size-debug` 后执行 `cmake --preset size-debug && cmake --build --preset size-debug`：**通过**（自动读取 `.nodu/configure.json` 完成配置并生成 `firmware.elf` / `firmware.bin`）。
4. **MCP 握手与工具列表核验**：
   - 通过管道向 `nodu mcp --project <临时工程>` 发送 `initialize` + `tools/list`：返回 **12 个默认工具**；传入 `--allow-device-write --confirm-compatible` 后返回 **16 个工具**，与文档表格逐项一致。
5. **合规、文档相对链接与相邻 CLI 测试检查**：
   - `cd desktop && npm run check:licenses && npm run check:brand`：**全部通过**（1843 个文件许可检查 clean，品牌检查 clean）。
   - Python 脚本扫描本轮 6 份文档中的全部站内相对链接：**全部目标文件存在且有效（0 断链）**。
   - `cd desktop && node --test scope-extension/test/cli-contract.cjs scope-extension/test/cli-install.cjs`：**23/23 通过**。
   - `git status --short docs/ desktop/README.md`：确认未触碰 `docs/keil-projects.md`、`docs/stm32-components.md`、历史目录及任何源码文件。

## 未完成或未验证的部分及原因
- **连接下载器或实板的命令未运行**：遵守任务安全约束，未运行 `nodu probes`、`identify`、`flash`、`run`、`reset`、`read`、`watch`、`write`、`mem`、`fb`、`monitor --rtt` 连接真实硬件；文档中对应小节已按 `manual-todo.md` 用一句话说明当前验证范围。
- **Windows 实机命令与 MCP 启动配置未在 Windows 上运行**：当前会话运行于 macOS；Windows 下的 `Nodu.exe` + `nodu-cli.cjs` 路径与 `nodu.cmd` 已通过对照 `desktop/scripts/package-electron.cjs` 和 `resources/cli/nodu.cmd` 源码核对，并在文档中注明待 Windows 实机验证。

## 给主会话的集成请求
1. **打包或使用发行侧车前更新暂存二进制与单文件 CLI**：与 `integration`、`cli-ext`、`core-build-followup2` 的请求一致，合入收尾时请执行 `npm run build:native`（更新 `scope-extension/resources/bin/` 下的 `nodu-embedded`）和 `npm run build:cli`（使 `resources/cli/nodu-cli.cjs` 包含最新的后端变更），这样用户直接运行 `resources/cli/nodu` 时无需设置 `NODU_EMBEDDED_BIN`。
2. **修正 `nodu component --help` 中的示例选项名笔误**（见下方“发现的范围外问题”）。

## 发现的范围外问题
- [`desktop/scope-extension/src/node/cli/commands/project-tools.ts`](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/src/node/cli/commands/project-tools.ts#L99) 第 99 行的帮助附注写的是 `例：nodu component add rtt --set upBuffer=1024 --apply`，而 [`desktop/scope-extension/resources/stm32/components/manifest.json`](file:///Users/wangwei/Model/k210-studio/desktop/scope-extension/resources/stm32/components/manifest.json#L17) 中 `rtt` 组件的实际选项 ID 为 `upSize`（传入 `upBuffer=1024` 会报 `组件 rtt 没有选项 upBuffer；可用：upSize、downSize、mode、stdout、printf`）。本 lane 未修改源码，已在 `docs/cli.md` 和实战指南中使用正确的 `--set upSize=1024`，建议主会话顺手将 `project-tools.ts:99` 中的 `upBuffer` 改为 `upSize`。
