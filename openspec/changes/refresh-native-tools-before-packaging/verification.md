# 复用打包目录的原生程序刷新验收

[原成品](before.json) 记录的源码提交已包含新逻辑，但包内更新器仍和改动前逐字节相同。实际启动基础版更新器会访问完整版索引。仅凭构建号无法判断二进制是否已更新。

组装应用前显式调用原生构建脚本。Cargo 仍可复用已有缓存。构建失败会阻止交付，帮助、预备和查看版本的路径保持原有行为。执行 Mac 单架构版本检查时传入 `--arch arm64`。本机只准备 Apple Silicon 发布资源，未验证 Universal 的 x64 资源。

使用已有 Mac 构建目录分别制作两个应用并在解压后运行包内程序。固定返回 404 的本地服务记录了每个程序唯一的索引请求。

| 安装 | Mac | Windows |
| --- | --- | --- |
| 基础版 | [latest-darwin-arm64-base.json](../isolate-base-update-feed/macos-arm64-update-base.json) | [latest-win32-x64-base.json](../isolate-base-update-feed/windows-x64-base.json) |
| 完整离线版 | [latest-darwin-arm64.json](../isolate-base-update-feed/macos-arm64-update-full.json) | [latest-win32-x64.json](../isolate-base-update-feed/windows-x64-offline.json) |

两份 Mac 应用内的更新器 SHA-256 相同，已不同于原成品。Windows 通过 [GitHub 验证任务](https://github.com/libai1024/nodu/actions/runs/51992311274) 构建。[其他检查](../isolate-base-update-feed/regression.json) 覆盖打包前置条件、命令行和运行时。

进一步使用签名补丁实际更新副本时，发现旧 Mac 签名在事务清理后失效。[独立变更](../keep-macos-updates-outside-signed-app/proposal.md) 接续修复。请只使用包含签名事务修正的后续构建。
