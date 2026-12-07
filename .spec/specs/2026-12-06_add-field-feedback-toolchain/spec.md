# Nodu 实战反馈改进：CLI/MCP、SWD 运行态观测、工程模型与体积透视 - 项目范围

<!-- spec-format: 2 -->

## 1. 问题定义
- **项目目标**：把“F103C8T6 + OLED 中文 UI + HX711 + GY-31 + SG90 + ESP8266 OneNET”实战中不得不手写脚本绕过的 6 组问题，做成 Nodu 的正式能力：官方 CLI/MCP、不停机 SWD 观测与 RTT、声明式第三方库与构建钩子、Flash 参数区保留、体积透视与轻量档位、中文字模/时钟预设/主机单测。
- **目标用户**：用 Nodu 做 STM32 课程设计、毕业设计和小批量交付的开发者，以及通过命令行或 MCP 调用 Nodu 的 AI Agent。
- **核心价值**：GUI、命令行、外部 CMake 和 AI Agent 走同一条构建与设备链路；联调不再靠 halt CPU 和外接串口线；工程约定覆盖第三方库、资源生成和掉电参数区。

## 2. 假设与待确认

### 2.1 已确认事实
- 工作区在 `main`（29ae2017）之上带有未提交的 0.2.4 与开发工作台实现（约 53 个改动文件、181 个未跟踪文件），此前没有任何备份。本任务开始前已写入快照引用 `refs/nodu/snapshots/2026-12-06-pre-field-feedback`（69c24973，不含 `artifacts/`），并切到分支 `spec/2026-12-06_add-field-feedback-toolchain`，工作区文件未改动。
- 基线：`cargo test -p nodu-embedded --lib` 54/54 通过，`npm run compile --workspace @scope/studio-extension` 通过。Node 全量回归结果见 `evidence/baseline/`。
- 现有架构：Rust 侧车 `nodu-embedded`（stdio JSON 行）→ 共同服务 `resources/embedded-core/service.cjs`（跨进程设备互斥）→ Theia 后端 `NoduEmbeddedServer`（Keil 门禁、工作台）。在线调试已有 OpenOCD + GDB/MI（会停核）。Keil 生成器已基于 `compile_commands.json`。
- 打包后的应用不带 `scope-extension/lib`，后端被打进应用主包；因此 CLI 需要独立打包成单文件放进 `resources/cli/`。
- 工具包自带 OpenOCD 0.12.0（支持 `read_memory` / `write_memory` / `rtt`）、Arm GNU 14.2、CMake 4.4.3（支持 `string(JSON)`）。
- 本机当前接有 ST-LINK/V2（usb:3-1.2.1），目标板是用户的毕设实板。

### 2.2 关键假设
- 沿用 2026-11-04 工作台任务的做法：在现有工作区原地开发，不提交、不推送；多个实现者按 `assignments.md` 的文件所有权并行。
- 老工程（`cmake/nodu.cmake` 为旧版）行为保持不变；新能力通过 `nodu.json` 新字段和“升级构建文件”进入老工程。
- 实板验证默认只做不停机只读访问；烧写测试固件、复位、写内存属于需要用户授权的操作。
- 字体数据可从固定版本的开源像素字体取得并满足随包分发许可；若许可或来源核对不通过，改为“自带 BDF/HEX 字体输入”，不随包内置。

### 2.3 待确认问题
- 无

### 2.4 用户决定（authority: user:2026-12-06 会话内问答）
- 实现者以后台 `devin -p --model claude-opus-5-5-xhigh` 会话运行，由主会话分派与验收（自定义子代理档案 `.devin/agents/opus55-xhigh.md` 在本会话无法启动，保留供以后使用）。
- 实现者使用 dangerous 权限模式加禁止规则（`agents/worker-config.json`：git 写操作、sudo、直接调用 OpenOCD 与烧写工具、写 `~/.nodu`、用户毕设工程、`.git`、`.devin` 等）。
- 实现期间用户拔掉 ST-LINK 与实板；收尾时接回，由主会话做不停机只读验证。烧写测试固件未获授权，相关项留在 manual-todo.md。

## 3. 功能范围
按反馈优先级分为六组，全部在本轮范围内：

1. **P0 命令行与外部构建**：`nodu` CLI（`build/flash/run/probes/ports/identify/reset/monitor/size/read/watch/write/mem/fb/test/upgrade/fonts/status/doctor`，`--json` 输出 NDJSON）；`nodu mcp` 内置 MCP Server（默认只读加编译，设备写操作需显式开启）；界面提供“安装 nodu 命令到 PATH”；`cmake --preset debug` 在 Nodu 之外可直接构建（未设环境变量时读取 `.nodu/configure.json`）。
2. **P0 SWD 运行态观测**：不停机读写内存与按 ELF 符号读写变量（结构体输出 JSON）、持续观测会话、RTT 双向通道（并入串口监视器）、显存镜像（SSD1306 等）。
3. **P1 工程模型**：`ThirdParty/`、`Lib/` 目录约定与 `nodu.json` 声明式库配置（含单库关闭警告、优化等级）；`preBuild` 钩子；Keil 工程按库分组并与真实编译列表一致；老工程“升级构建文件”。
4. **P1 Flash 参数区保留**：`flash.reserveTailKiB` 在链接期断言、产物校验、烧写与擦除三处生效，容量显示保留区。
5. **P2 体积**：`size-debug` 档位（`-Os -g3`）；Flash 占用超过 80% 时 `build` 结果附带最大符号与文件；`nodu size`；轻量 `printf` 组件。
6. **P2 高频场景**：跨平台中文字模按需生成；HSE 72 MHz（CSS 失效回退 HSI）与常见核心板预设；主机单元测试脚手架与 `nodu test`。

### 3.3 不在范围内
- 版本号变更、发行安装包制作、Windows 实机安装验收、对外发布与推送。
- 未经授权的实板烧写、复位、停核；修改用户毕设工程目录（验收只使用其副本）。
- 重写现有在线调试（GDB/MI）；归档或改动其他未完成的 spec 包。

## 4. 最小实现路径
- 清单为唯一来源：`nodu.json` 新字段由 Rust 侧车校验，`cmake/nodu.cmake` 用 `string(JSON)` 直接读取，GUI、CLI 和外部 CMake 得到同一构建结果。
- CLI 复用 `NoduEmbeddedServer`（Keil 门禁、共同服务互斥随之生效），用 esbuild 打成单文件，经 Electron 的 Node 模式启动；MCP 为同一命令层上的 stdio JSON-RPC。
- 运行态观测放在新 Rust crate `nodu-probe`（gimli/object 解析 DWARF 布局、OpenOCD TCL 客户端、RTT、显存解码），由侧车会话管理并与烧写互斥；共同服务负责与停核调试会话互斥。
- 固件侧组件（RTT、轻量 printf、主机单测、时钟与板卡包）作为版本化资源，经侧车写入工程并记入锁文件。
- 接口先在 `contracts.md` 固定，各实现者只在自己的文件范围内工作，主会话负责集成与验收。

## 5. 技术决策
- Workflow: LITE
- 证据协议：evidence: runs
- Git integration branch：`spec/2026-12-06_add-field-feedback-toolchain`（携带未提交基线，原地开发；快照引用见 2.1）

### 5.1 验证策略
- 范围级别：project
- 快速检查：`cd desktop && export PATH=/opt/homebrew/opt/node@24/bin:$HOME/.cargo/bin:$PATH && npm run compile --workspace @scope/studio-extension && (cd native && cargo test -p nodu-embedded -p nodu-probe -p nodu-font)`
- 集成检查：`cd desktop && export PATH=/opt/homebrew/opt/node@24/bin:$PATH && NODU_WORKBENCH_TOOLKIT="$PWD/.tools/stm32/darwin" NODU_PERIPHERAL_TOOLKIT="$PWD/.tools/stm32/darwin" node --test --test-concurrency=4 scope-extension/test/*.cjs scripts/*.test.cjs`
- 全项目检查：集成检查 + `npm run check:licenses` + `npm run check:brand` + 用毕设工程副本完成“升级构建文件 → 声明库与钩子 → 保留 1 KiB → CLI 构建 → 体积报告”的端到端验收

### 5.4 编排策略
- route: build
- immediate blocker: 接口契约（contracts.md）与文件所有权（assignments.md）由主会话固定
- ownership: 第一波 core-build、probe、cli-mcp、keil-libs、firmware-kits、font 六条互不重叠；第二波 integration、cli-ext；第三波 gui、review、docs。共享文件只归一条 lane
- waiting strategy: 同一波并行，等全部完成后主会话跑各任务 verify，再放下一波
- verification gate: 主会话独立执行每个任务的 verify、全量回归、许可证与品牌检查、毕设工程副本端到端验收；实板项按授权执行或留在 manual-todo.md
- workflow: 实现者为后台 `devin -p` 会话（`claude-opus-5-5-xhigh`），提示词在 `agents/prompts/`，输出与报告在 `agents/runs/`

## 6. 成功标准与验证方式
- [x] 在 Nodu 之外的终端，对已构建过的工程直接 `cmake --preset debug && cmake --build --preset debug` 成功，且未设置任何 Nodu 环境变量 -> verify: task-core-build
- [x] `nodu build --json`、`nodu flash`、`nodu probes`、`nodu size` 等命令经共同服务工作，输出稳定的 NDJSON 与退出码；`nodu mcp` 通过 MCP 握手并列出工具，默认不暴露设备写操作 -> verify: task-cli-mcp
- [x] 不停机按符号读取结构体并输出 JSON、RTT 双向通道、显存转 PNG，在模拟 OpenOCD 与真实 ELF 上通过；全程不发出 halt/reset/program -> verify: task-probe
- [x] 观测与 RTT 经侧车、共同服务、CLI 贯通，与烧写和停核调试互斥且可自动恢复 -> verify: task-integration
- [x] `ThirdParty/` 约定与 `build.libraries` 声明的库参与编译且默认关闭警告；Keil 工程出现对应分组并通过兼容检查 -> verify: task-keil-libs
- [x] `build.hooks.preBuild` 在 GUI/CLI 构建与外部 `cmake --build` 中各执行一次，失败使构建失败并给出诊断 -> verify: task-core-build
- [x] `flash.reserveTailKiB` 使越界固件在链接期失败，产物校验与烧写拒绝覆盖保留区，容量结果带保留字节数 -> verify: task-core-build
- [x] `size-debug` 档位可用；Flash 占用达到 80% 时 `build` 结果带最大符号与文件 -> verify: task-core-build
- [x] 老工程可预览并应用“升级构建文件”，用户改过的文件不被覆盖 -> verify: task-core-build
- [x] RTT、轻量 printf、主机单测组件和新板卡包可写入工程并通过真实 GCC 编译；`nodu test` 输出结构化结果 -> verify: task-firmware-kits
- [x] 中文字模按源码用字生成 C 数组，macOS 与 Windows 同一输入得到相同输出 -> verify: task-font
- [x] 界面提供容量保留区与体积列表、`size-debug`、实时观测与显存镜像、RTT 监视来源、升级提示和 PATH 安装入口，深浅主题与窄窗口通过 -> verify: task-gui
- [x] 独立评审未留下未处理的高风险问题（设备安全、路径与命令注入、信任门禁、跨平台） -> verify: task-review
- [x] 全量回归、许可证与品牌检查通过，毕设工程副本端到端验收通过，文档更新 -> verify: task-acceptance

## 7. 风险与约束
- **未提交基线**：所有实现者禁止 `git checkout/restore/stash/reset/clean` 与提交；误改可从快照引用恢复单个文件。
- **实板安全**：观测只允许 `init`、`read_memory`、限定范围的 `write_memory`、`rtt`；任何烧写、复位、停核需要用户授权。保留区内的数据不得被烧写流程擦除。
- **共同服务**：`embedded-core` 变更会改变核心摘要，运行中的旧版 Nodu/DACIR 会提示版本不一致；开发与测试一律使用临时 `NODU_DACIR_HOME` 与 `NODU_EMBEDDED_HOME`，不接触 `~/.nodu`、`~/.nodu-dacir` 和已安装的 Nodu.app。
- **并行编译互扰**：同一 Cargo 工作区与同一 tsc 工程，其他 lane 的中间状态可能让编译暂时失败；只修自己范围内的错误，其余重试或上报。
- **钩子执行**：只对已信任工程运行，参数数组不经过 shell，工作目录限定在工程内，有超时。
- **第三方材料**：新增 Rust 依赖和字体数据需要通过许可证检查并记录来源与摘要；发布不足 7 天的版本不采用。
