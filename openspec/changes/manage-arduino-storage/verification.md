# Verification

2026-12-26 在 macOS arm64 临时目录运行，CLI 1.5.1、Core 3.3.12。使用 sandbox-exec 拒绝所有网络连接，限制 PATH，分别按 C3、S3 和 S3、C3 的顺序执行 desktop/scripts/arduino-offline.e2e.cjs。未连接实板。

- 两次均完成两个目标的真实编译、重启、丢失 g++ 恢复。清理各移除 504 个文件、103,819,776 个逻辑字节，实测差额与预览一致。重新编译后原 ELF 保持原摘要。新构建可带不同编译时间。
- 两个新建空环境均可独立无工程准备。C3 共 2,957,718,177 字节，S3 共 1,855,751,614 字节，另一目标各为零。分别改动 SDK flags/defines 的单字节，校验及修复各恢复一份，与原始内容完全相同。
- 扩展最终 test:arduino 通过 191 项，另有两项外部 Studio 集成未配置。test:workbench 通过 213 项。补齐了旧记录缺少构建 ID 的容量面板保护、调试互斥的 GUI 测试模型和 React 钩子模拟。组件验证包括键盘、取消、重试和窗口隔离，未宣称实板或实际窗口走查。

冷启动、清理和修复的分项目数据参见[两种芯片顺序的验收记录](../lazy-install-arduino-toolchains/macos-arm64-offline.json)。独立导出回归另见[模块和 RPC 的 40 项检查](../lazy-install-arduino-toolchains/macos-arm64-simulation.json)。
