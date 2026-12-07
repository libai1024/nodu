# 你的 lane：docs（第三波）

为本轮新增能力写用户文档。只写已经实现并能运行的行为：每条命令和每个字段，先在代码与测试里核对（必要时用临时工程实际运行一次，使用临时 `NODU_DACIR_HOME`/`NODU_EMBEDDED_HOME`，不访问实板）。

先读任务包 `contracts.md`、`agents/runs/*.report.md`，再读现有文档的写法：`docs/README.md`、`docs/embedded-workbench.md`、`docs/keil-projects.md`、`desktop/README.md`。主会话在本提示末尾追加了“主会话补充”，其中的事项优先。

## 文档
1. `docs/cli.md`：安装到 PATH、每条命令的用途与示例、`--json` 输出与退出码、与界面共用一条链路意味着什么（Keil 门禁、设备互斥）、`nodu mcp` 的接入方法（给出一个通用的 MCP 客户端配置示例）、默认只读加编译与 `--allow-device-write`、工程白名单与信任。
2. `docs/nodu-json.md`：`nodu.json` 全部字段的参考（原有字段加本轮新增），每个字段的取值、缺省与示例；“升级构建文件”做什么、不做什么；在 Nodu 之外直接用 CMake 构建的前提。
3. `docs/embedded-workbench.md` 增补：实时观测与显存镜像、RTT、体积列表、保留区、组件；每节写操作步骤与边界（例如观测不停机、需要板内固件与当前构建一致才显示为已核对）。
4. 一篇面向实战的指南 `docs/guides/f103-field-workflow.md`：按“第三方库 → 字模 → 保留参数区 → 体积 → 只接 ST-LINK 的联调（观测、RTT、显存）→ 命令行与 AI Agent”的顺序，把这次反馈里的做法换成正式能力后的完整流程。
5. `docs/README.md` 导航、`desktop/README.md` 开发说明（新 crate、`build:cli`、新测试命令）。

写法：面向正在做板子的开发者，直接给步骤、命令和结果；中文；不写实现过程与任务代号；未经实板验证的能力在对应小节用一句话说明验证范围（依据任务包 `manual-todo.md`）。
