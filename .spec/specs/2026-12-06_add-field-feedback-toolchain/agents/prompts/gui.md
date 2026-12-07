# 你的 lane：gui（第三波）

后端能力已经就绪并通过主会话验收。先读任务包目录下 `agents/runs/integration.report.md`、`core-build.report.md`、`cli-mcp.report.md`（其中的 `cliShimStatus()` / `installCliShim()`），以及 `desktop/scope-extension/src/common/nodu-observe.ts`、`nodu-embedded-protocol.ts`。主会话在本提示末尾追加了“主会话补充”，其中的事项优先。

## 设计依据
- 仓库根 `DESIGN.md`、`PRODUCT.md`、`brand/README.md`；`docs/design/stm32-ide-redesign-20261113/`（`DESIGN.md`、`mockups/`、`images/`）是进行中的界面方向，新面板与它保持一致。
- 现有实现：工作台容器 `src/browser/nodu-workbench-widget.tsx`、面板 `nodu-workbench-panes.tsx`、调试面板 `nodu-debug-pane.tsx`、设备与容量 `nodu-embedded-device.tsx` / `nodu-embedded-panel.tsx` / `nodu-embedded-toolbar.tsx`、串口监视 `nodu-device-panel.tsx` 与相关文件、工程设置对话框 `nodu-project-dialogs.tsx`、模型 `nodu-embedded-model.ts`、命令 `nodu-embedded-commands.ts` / `nodu-embedded-contribution.ts`。新代码沿用它们的组件、样式变量与交互方式。
- 界面不放过程说明文字（设计理由写在代码注释里）；文案用用户语言，简短；状态用现有的状态色。`npm run check:brand` 必须通过。

## 要做的入口
1. **容量与体积**：容量条显示保留区（与已用、可用区分）；Flash 占用达到 80% 或用户点开时显示最大符号与文件列表（来自构建结果的 `size` 或 `sizeReport`），列表项可定位到源文件。
2. **档位**：预设选择加入 `size-debug`（名称与说明简短，如“体积优先调试（-Os -g3）”）。
3. **工程设置**：Flash 末尾保留区（按芯片擦除单元给出可选值）；第三方库列表（扫描到的库与其警告、优化设置）；构建钩子只读展示（名称与命令），提示在 `nodu.json` 中编辑。
4. **升级构建文件**：工程的 `buildFiles.upgradable` 为真时，在工程打开后给出一次不打扰的提示入口；点开显示将替换、保留和提案的文件，确认后应用。
5. **实时观测**（开发工作台的新面板，或并入现有调试面板的“运行态”分区，按设计稿判断）：表达式列表（增删、来自 `debug.watch` 的默认项）、数值树、采样间隔、开始与停止、`verified` 状态；显存镜像（按 `debug.framebuffers`，像素放大显示，可保存 PNG）；会话被烧写挂起与恢复时状态可见。写变量属于有风险操作，放在明确的二次确认之后，默认收起。
6. **RTT**：串口监视器的来源里增加 RTT（不选串口也能用）；发送框沿用现有编码设置。
7. **组件**：在合适的位置（外设与接线面板或工程菜单）列出可添加的组件，预览将写入的文件，确认后添加，并显示安装后的那一步提示。
8. **命令行工具**：菜单或设置里的“安装 nodu 命令到 PATH”，显示当前状态；失败时给出需要手动执行的一步。后端入口若还没有暴露给前端（见 cli-mcp 报告），把所需的最小后端改动写进集成请求，并先把前端做到只差接线。

## 验证
- `npm run compile --workspace @scope/studio-extension`、`npm run check:brand`、`npm run test:workbench --workspace @scope/studio-extension`，以及你为新面板写的测试（沿用 `scope-extension/test/` 里现有界面测试的做法，如 `workbench-layout.cjs`、`problems-panel.cjs`、`launcher-view.cjs`）。
- 用浏览器目标做一次真实渲染检查并截图存到任务包 `evidence/gui/`：参考 `.spec/specs/2026-11-04_add-embedded-workbench/evidence/ui-acceptance.cjs` 的做法（真实后端、临时工程、临时数据目录），覆盖深色与浅色主题、800 px 窄窗口、键盘可达。做不到的部分在报告里写明原因。
