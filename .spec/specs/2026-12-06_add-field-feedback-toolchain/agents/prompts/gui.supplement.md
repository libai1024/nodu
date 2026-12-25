
---

## 主会话补充（优先于上文）
- **时序**：后端接入（integration lane）此刻还在进行。它已经先交付了类型：`desktop/scope-extension/src/common/nodu-observe.ts` 与 `nodu-embedded-protocol.ts`（以它们为准，方法名、参数、事件形态都从这里取；契约说明在 `contracts.md`）。`agents/runs/integration.report.md` 要等它结束才会出现，开工时读不到是正常的。界面逻辑先按类型实现并用可注入的假服务测试；需要真实后端的渲染检查放到最后做：届时检查 `agents/runs/integration.status` 是否已有 `finished=`，没有就每隔几分钟看一次，最多等 40 分钟；仍未结束就跳过真实渲染检查并在报告里写明。
- 另一个实现者（cli-ext）同时在 `src/node/cli/**` 工作，integration 在后端文件里工作。你只写 `src/browser/**`、`src/electron-browser/**`、`style/**`、界面文案与界面测试；`src/common/nodu-observe.ts`、`nodu-embedded-protocol.ts` 归 integration，需要的字段写进集成请求。
- 来自其他 lane 的事项：
  1. `src/browser/nodu-embedded-model.ts` 的 `keilFilesChanged` 改为把工程清单传给 `affectsKeil(relative, structureChanged, this.project?.manifest)`（keil-libs 的请求，签名见 `src/common/nodu-keil.ts`）。
  2. “安装 nodu 命令到 PATH”：后端方法由 integration 暴露（预期名为 `cliStatus`、`cliInstall`，以协议文件为准）。结果字段 `installed`、`conflict`、`message`、`link`、`action`（`created` / `replaced` / `unchanged` / `conflict` / `manual`）；Windows 返回 `action: 'manual'` 加 `directory` 与 `manual` 步骤，界面要能展示。
  3. 板卡包新增了可展示字段 `clock.note`、`boot.verified`、`sources[].url/checked`（可选，放进板卡说明处即可）。
  4. `upgradeProject` 的结果带 `notes`（升级会改变编译行为时的说明），应用前要让用户看到。
  5. 构建结果的 `hooks`、`size`，容量的 `total`/`reserved`，工程状态的 `buildFiles`、`reserve`、`manifestError`（清单有误时在工程入口处给出可读的错误与定位到 `nodu.json` 的入口）。
- 显存格式有五种：`ssd1306`、`ssd1306-col`、`mono-hmsb`、`rgb565`、`rgb565-be`。
- 如果你的会话里有界面设计类技能（例如 impeccable、design-taste-frontend）可用，可以用它们自查；以本仓库 `DESIGN.md` 与品牌检查为最终标准。
- ST-LINK 已被用户拔掉；不要运行访问下载器的命令。真实渲染检查中设备相关面板展示“未连接”状态即可。
