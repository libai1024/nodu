# Nodu 实战反馈改进 - 任务拆解

> 交接：2026-12-07 01:05 主会话暂停，接手者先读同目录 `handoff-guide.md`。

## 使用规则
- 每个任务写 `boundary`（可改什么）和 `verify`（首个反引号内是可直接执行的命令；无法机器验证写 `verify: manual: <理由>`）
- 有先后时写 `depends-on`；跑过 verify 才能勾选
- 发现的可执行问题追加为新任务，本轮做完
- 命令均在仓库根执行；`ENV` 指 `export PATH=/opt/homebrew/opt/node@24/bin:$HOME/.cargo/bin:$PATH`

## 阶段零：准备
- [x] 快照未提交基线、建立分支、记录基线回归
  - id: task-baseline
  - boundary: `.spec/specs/2026-12-06_add-field-feedback-toolchain/**`、Git 引用 `refs/nodu/snapshots/*`
  - verify: `git rev-parse --verify refs/nodu/snapshots/2026-12-06-pre-field-feedback`

## 阶段一：第一波（并行）
- [x] 清单新字段、构建文件版本 2、钩子、保留区、体积报告、size-debug、升级、工具包回退
  - id: task-core-build
  - boundary: assignments.md「core-build」Scope
  - verify: `export PATH=/opt/homebrew/opt/node@24/bin:$HOME/.cargo/bin:$PATH && (cd desktop/native && cargo test -p nodu-embedded --lib) && (cd desktop && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scripts/stm32-build-model.test.cjs)`
- [x] nodu-probe：DWARF 布局、不停机内存访问、RTT、显存
  - id: task-probe
  - boundary: assignments.md「probe」Scope
  - verify: `export PATH=$HOME/.cargo/bin:$PATH && cd desktop/native && NODU_STM32_TOOLKIT_DEV="$PWD/../.tools/stm32/darwin" cargo test -p nodu-probe`
- [x] nodu CLI 与 MCP Server（现有能力）、单文件打包、PATH 安装函数
  - id: task-cli-mcp
  - boundary: assignments.md「cli-mcp」Scope
  - verify: `export PATH=/opt/homebrew/opt/node@24/bin:$PATH && cd desktop && npm run compile --workspace @scope/studio-extension && node scripts/build-cli.cjs && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scope-extension/test/cli-*.cjs`
- [x] Keil 工程按库分组并与真实编译列表一致
  - id: task-keil-libs
  - boundary: assignments.md「keil-libs」Scope
  - verify: `export PATH=/opt/homebrew/opt/node@24/bin:$PATH && cd desktop && npm run compile --workspace @scope/studio-extension && node --test scope-extension/test/keil-*.cjs scripts/stm32-keil*.test.cjs`
- [x] 固件组件（RTT、轻量 printf、主机单测、HSE 时钟）与板卡包
  - id: task-firmware-kits
  - boundary: assignments.md「firmware-kits」Scope
  - verify: `export PATH=/opt/homebrew/opt/node@24/bin:$PATH && cd desktop && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scripts/stm32-components.test.cjs`
- [x] nodu-font：中文字模按需生成与内置点阵字体
  - id: task-font
  - boundary: assignments.md「font」Scope
  - verify: `export PATH=/opt/homebrew/opt/node@24/bin:$HOME/.cargo/bin:$PATH && (cd desktop/native && cargo test -p nodu-font) && (cd desktop && npm run check:licenses)`

## 阶段一续：第一波的集成请求（见 integration-requests.md）
- [x] core-build 续作：准备阶段与 Keil 门禁（prepare/prepared）、保留区编译宏、宏值校验、NMI 模板、blink 断言、升级说明
  - id: task-core-build-followup
  - boundary: assignments.md「core-build」Scope，另加 `templates/common/Core/**`
  - verify: `export PATH=/opt/homebrew/opt/node@24/bin:$HOME/.cargo/bin:$PATH && (cd desktop/native && cargo test -p nodu-embedded --lib) && (cd desktop && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scripts/stm32-build-model.test.cjs)`
- [x] probe 续作：显存格式 ssd1306-col
  - id: task-probe-followup
  - boundary: assignments.md「probe」Scope
  - verify: `export PATH=$HOME/.cargo/bin:$PATH && cd desktop/native && NODU_STM32_TOOLKIT_DEV="$PWD/../.tools/stm32/darwin" cargo test -p nodu-probe`
- [x] firmware-kits 续作：NMI 修改同步、新板卡 blink 模板
  - id: task-firmware-kits-followup
  - depends-on: task-core-build-followup
  - boundary: assignments.md「firmware-kits」Scope
  - verify: `export PATH=/opt/homebrew/opt/node@24/bin:$PATH && cd desktop && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scripts/stm32-components.test.cjs`

- [x] probe 续作 2：评审 R-M3 地址溢出与 R-L 三项（进程信号、严格启动、RTT 预检）
  - id: task-probe-followup2
  - boundary: assignments.md「probe」Scope
  - verify: `export PATH=$HOME/.cargo/bin:$PATH && cd desktop/native && NODU_STM32_TOOLKIT_DEV="$PWD/../.tools/stm32/darwin" cargo test -p nodu-probe`

## 阶段二：第二波
- [x] 观测、RTT、组件、字体、主机测试接入侧车、共同服务与后端
  - id: task-integration
  - depends-on: task-core-build, task-probe, task-firmware-kits, task-font
  - boundary: assignments.md「integration」Scope
  - verify: `export PATH=/opt/homebrew/opt/node@24/bin:$HOME/.cargo/bin:$PATH && (cd desktop/native && cargo test -p nodu-embedded -p nodu-probe -p nodu-font) && (cd desktop && npm run compile --workspace @scope/studio-extension && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scope-extension/test/observe-*.cjs scope-extension/test/components-*.cjs scope-extension/test/workbench-integration-*.cjs)`
- [x] CLI 与 MCP 补齐观测、体积、测试、字模、升级、组件命令
  - id: task-cli-ext
  - depends-on: task-cli-mcp, task-integration
  - boundary: assignments.md「cli-ext」Scope
  - verify: `export PATH=/opt/homebrew/opt/node@24/bin:$PATH && cd desktop && npm run compile --workspace @scope/studio-extension && node scripts/build-cli.cjs && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scope-extension/test/cli-*.cjs`

- [x] core-build 续作 2：评审 R-H1、R-M1（hostPath）、R-M2、R-M4 与 R-L 收紧
  - id: task-core-build-followup2
  - depends-on: task-integration
  - boundary: assignments.md「core-build」Scope，另加 `src/node/nodu-embedded-server.ts`（仅传 hostPath）
  - verify: `export PATH=/opt/homebrew/opt/node@24/bin:$HOME/.cargo/bin:$PATH && (cd desktop/native && cargo test -p nodu-embedded --lib) && (cd desktop && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scripts/stm32-build-model.test.cjs scripts/stm32-keil-libs.test.cjs)`
- [x] keil-libs 续作：保留区片段识别放宽（R-M5）、门禁 clean 时机（R-M2）
  - id: task-keil-libs-followup
  - depends-on: task-integration
  - boundary: assignments.md「keil-libs」Scope
  - verify: `export PATH=/opt/homebrew/opt/node@24/bin:$PATH && cd desktop && npm run compile --workspace @scope/studio-extension && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scope-extension/test/keil-*.cjs scripts/stm32-keil*.test.cjs`
- [x] cli-ext 续作：评审 R-M7 与 MCP/CLI 的 R-L 项
  - id: task-cli-ext-followup
  - depends-on: task-cli-ext
  - boundary: assignments.md「cli-ext」Scope
  - verify: `export PATH=/opt/homebrew/opt/node@24/bin:$PATH && cd desktop && npm run compile --workspace @scope/studio-extension && node scripts/build-cli.cjs && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scope-extension/test/cli-*.cjs`

## 阶段三：第三波
- [x] 界面入口：容量与体积、size-debug、工程设置、升级提示、实时观测与显存镜像、RTT 来源、组件、PATH 安装
  - id: task-gui
  - depends-on: task-integration
  - boundary: assignments.md「gui」Scope
  - verify: `export PATH=/opt/homebrew/opt/node@24/bin:$PATH && cd desktop && npm run compile --workspace @scope/studio-extension && npm run check:brand && npm run test:workbench --workspace @scope/studio-extension`
- [x] 独立评审并处理高风险问题
  - id: task-review
  - depends-on: task-integration, task-cli-ext, task-core-build-followup2, task-keil-libs-followup, task-cli-ext-followup, task-integration-followup, task-polish-followup
  - boundary: 只读评审产出 `review.md`；修复按问题所属 lane 的 Scope
  - verify: `test -s .spec/specs/2026-12-06_add-field-feedback-toolchain/review.md && ! grep -nE '^- \[ \] \*\*(高|严重)' .spec/specs/2026-12-06_add-field-feedback-toolchain/review.md`
- [x] 修复第二轮评审侧车/共同服务/后端问题（高 1–3、中 1–2、低 1 & 3）
  - id: task-integration-followup
  - depends-on: task-integration
  - boundary: assignments.md「integration」Scope
  - verify: `export PATH=/opt/homebrew/opt/node@24/bin:$HOME/.cargo/bin:$PATH && (cd desktop/native && NODU_STM32_TOOLKIT_DEV="$PWD/../.tools/stm32/darwin" cargo test -p nodu-embedded -p nodu-probe -p nodu-font) && (cd desktop && npm run compile --workspace @scope/studio-extension && NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scope-extension/test/observe-*.cjs scope-extension/test/components-*.cjs scope-extension/test/workbench-integration-*.cjs)`
- [x] 修复第二轮评审界面/CLI/打包与内置点阵字体许可登记（低 2/4/5 与 IR-24）
  - id: task-polish-followup
  - depends-on: task-gui, task-cli-ext-followup
  - boundary: `src/browser/nodu-project-tools.tsx`、`test/gui-tools-rtt.cjs`、`src/node/cli/commands/project-tools.ts`、`scripts/package-electron*.cjs`、`scripts/package-licenses*.cjs`
  - verify: `export PATH=/opt/homebrew/opt/node@24/bin:$PATH && cd desktop && npm run compile --workspace @scope/studio-extension && npm run check:brand && npm run check:licenses && node --test scope-extension/test/gui-tools-rtt.cjs scope-extension/test/cli-project-tools.cjs scripts/package-licenses.test.cjs scripts/package-electron.test.cjs`
- [x] 用户文档
  - id: task-docs
  - depends-on: task-cli-ext
  - boundary: assignments.md「docs」Scope
  - verify: `test -s docs/cli.md && test -s docs/nodu-json.md && grep -q 'nodu mcp' docs/cli.md`

## 阶段四：验收
- [x] 全量回归、许可证与品牌检查、毕设工程副本端到端验收
  - id: task-acceptance
  - depends-on: task-gui, task-review, task-docs
  - boundary: 仅 `.spec/specs/2026-12-06_add-field-feedback-toolchain/**` 的证据与结果；发现的问题回写为新任务
  - verify: `export PATH=/opt/homebrew/opt/node@24/bin:$HOME/.cargo/bin:$PATH && cd desktop && npm run compile --workspace @scope/studio-extension && (cd native && cargo test -p nodu-embedded -p nodu-probe -p nodu-font) && NODU_WORKBENCH_TOOLKIT="$PWD/.tools/stm32/darwin" NODU_PERIPHERAL_TOOLKIT="$PWD/.tools/stm32/darwin" NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test --test-concurrency=4 scope-extension/test/*.cjs scripts/*.test.cjs && npm run check:licenses && npm run check:brand`
- [ ] 实板验证
  - id: task-hardware
  - depends-on: task-acceptance
  - boundary: 按用户授权范围执行，结果写入 manual-todo.md 与 evidence
  - verify: manual: 需要用户授权访问其毕设实板，范围见 manual-todo.md
