# Nodu 文档导航

[产品与使用说明](../README.md) · [当前版本](../VERSION) · [2.0.0 发布说明](releases/2.0.0.md) · [源码开发](../desktop/README.md) · [增量自动更新](auto-update.md) · [0.2.4 说明](0.2.4/README.md) · [0.2.2 发布说明](releases/0.2.2.md)

当前源码已整合 STM32 HAL 开发、AI 教学、独立工作台与新极简界面。实际发行内容、安装包平台和验证结果以对应 Release 为准。历史目录按当时版本保留，不将旧文档中的“待开发”或“已完成”直接套用到最新版本。

## 当前实现与验收

| 入口 | 内容 |
| --- | --- |
| [`nodu` 命令行与 MCP](cli.md) | PATH 安装、全命令参考、`--json` 输出与退出码、MCP Server 接入与安全边界 |
| [增量自动更新与静态发版](auto-update.md) | 分层 CAS、`NoduPatch v1` 二进制差分、`Ed25519` 离线验签、双路径原子更新与静态发版流程 |
| [`nodu.json` 工程配置](nodu-json.md) | 全部配置字段参考、第三方库与钩子、Flash 保留区、中文字模、升级构建文件与外部 CMake |
| [嵌入式开发工作台](embedded-workbench.md) | 在线调试、不停机实时观测与显存镜像、RTT、体积明细、Keil 导入、外设接线、工程交付与云端联调 |
| [F103 综合实战指南](guides/f103-field-workflow.md) | 从第三方库、字模、保留参数区、体积控制到单根 ST-LINK 联调与 AI Agent 闭环 |
| [STM32 固件组件与板卡包](stm32-components.md) | `rtt`、`printf-lite`、`host-test`、`clock-hse72` 组件与 F103 核心板包 |
| [Nodu 与 Keil 5 共用工程](keil-projects.md) | 双目标工程生成、第三方库分组、保留区宏核对与兼容门禁 |
| [极简 IDE](design/minimal-ide/IMPLEMENTATION-2026-10-24.md) | 常驻功能栏、编译/烧录动作、设备设置、顶部搜索与设置入口 |
| [AI 教学](ai-tutor/README.md) | 功能文档与最新集成记录 |
| [工作台验收](ai-tutor/WORKBENCH-ACCEPTANCE-2026-10-24.md) | 新建、打开、参考项目与状态反馈 |
| [教学任务浮窗](ai-tutor/TASK-OVERLAY-IMPLEMENTATION-2026-10-24.md) | 跨编辑器步骤、修改任务与文件跳转 |
| [STM32 HAL](0.2.1/README.md) | 工程、编译、下载、串口、SDK与工具包设计及实测 |
| [第三方组件](../desktop/THIRD-PARTY-NOTICES.md) | 来源、许可证与发行注意事项 |

## 后续设计

[0.3 账号与授权](0.3/README.md)是调研与拟议方案，包含云服务、模型中转、计费、并发控制和电脑绑定授权，尚不代表已部署或交付。

## 历史资料

[0.1.4 交接](0.1.4/HANDOFF.md)、[0.1.3 实施计划](0.1.3/PLAN.md)、[0.1.2](0.1.2/README.md)、[0.1.1](0.1.1/README.md)保留 K210 工作流的演进记录。[0.2](0.2/README.md)和[0.2.1](0.2.1/README.md)保留 STM32 与教学早期设计。各记录中的环境、硬件条件和未完成项应与其时间点一起阅读。
