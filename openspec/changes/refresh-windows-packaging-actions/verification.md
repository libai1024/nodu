# Windows 打包操作验收

针对 [之前的运行](https://github.com/libai1024/nodu/actions/runs/51984583101) 中 Node.js 20 动作被强制切换运行时的提示，把四种 GitHub 官方操作固定到采用 Node.js 24 的完整提交。工作流中共六个调用点，[逐项核对输入](actions.json)，保留原有触发条件、验证分支隔离与发布权限。

| 操作 | 固定版本 | 验证结果 |
| --- | --- | --- |
| checkout | [7.0.1](https://github.com/actions/checkout/releases/tag/v7.0.1) | 真实检出成功，关闭凭据保留 |
| setup-node | [7.2.0](https://github.com/actions/setup-node/releases/tag/v7.2.0) | 真实安装 Node 与 npm 缓存成功 |
| upload-artifact | [7.0.2](https://github.com/actions/upload-artifact/releases/tag/v7.0.2) | 验证任务只归档 7 个 JSON 文件，另两处发布及诊断调用跳过 |
| download-artifact | [8.0.2](https://github.com/actions/download-artifact/releases/tag/v8.0.2) | 已核实运行时、输入和产物名，验证分支不执行草稿任务 |

[Windows 实测](https://github.com/libai1024/nodu/actions/runs/51992311274) 使用提交 `a91197c5b08aa95fe3c1a394d7bfb207baab6cc1`，执行基础版和完整离线版安装流程并检查 K210、STM32 与 ESP32。检查项注释数为 0。对应的 [GitHub 返回记录和七份报告摘要](actions-run.json) 与 [成品实测](../isolate-base-update-feed/verification.md) 均已保留。

GitHub Actions 保持开启并继续只允许 GitHub 自有操作，未扩大第三方操作权限。草稿上传已在本地模拟验证。此次未在远端创建或修改发行、标签及草稿。
