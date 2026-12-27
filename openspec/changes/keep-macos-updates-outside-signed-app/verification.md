# 在签名应用之外更新 Mac 版

本次验证使用 `a88e407e95bf0baa65344da2789fb1745a95787b`。基础版和完整离线版均为 2.1.0 私有验证构建，未上传到正式发布页。后续的带空格工程和离线回滚修复见 [STM32 验证](../verify-stm32-linker-paths-with-spaces/verification.md) 与 [更新重试验证](../retry-rolled-back-updates-offline/verification.md)。

## 签名和数据保护

在临时签名的 Apple Silicon 成品副本上，通过临时公钥和本机回环源模拟 2.1.0 到 2.1.10 的一次增量更新。版本号和签名仅用于试验，未对外发布。对照见 [修复前](before.json)、[控制实验](control.json) 和 [修复后](after.json)。

- CLI 与桌面共用应用外部的状态目录。暂存不会改变应用内的文件。已签名副本在暂存前、暂存后、重新签名后以及再次执行随包程序后均通过 `codesign --verify --deep --strict`。保留原有的两项执行权限。验证仅覆盖临时签名，未使用 Developer ID，未做公证或图形界面操作。
- 基础版下载一个 4,873 字节的补丁，完整离线版为 375 字节。两次均未请求资源数据块。此处只模拟小范围版本与清单变更，补丁大小不代表未来版本的实际流量。
- [升级后重用](macos-arm64-post-update.json) 和 [导入修复](macos-arm64-reimport.json) 验证 C3、S3 及两者切换时的复用。在已有资源目录被替换的情形下，应用拒绝直接信任替代目录，重新导入匹配 ZIP 后可恢复。对完整离线版和基础版又分别复核了 [内置模板](macos-arm64-full-post-core.json) 与 [基础工具](macos-arm64-base-post-core.json)。
- [回归结果](regression.json) 收录桌面测试、Python、Rust、打包、品牌、许可与 40 个仿真导出用例。未触碰实板、串口、用户工程和现有安装。

## Windows x64

[GitHub Actions 验证](https://github.com/libai1024/nodu/actions/runs/51995839161) 使用验证分支，跳过发布步骤。[运行记录](actions-run.json) 仅留存七份 JSON。安装器通过临时目录真实安装，使用 /NO_DRIVERS。基础版和完整离线版各自请求匹配的更新索引，回环服务按预期返回 404。另有 [独立重建](windows-x64-rebuild.json)、[语言服务](windows-x64-language.json)、[基础版](windows-x64-base.json) 和 [完整离线版](windows-x64-offline.json) 的记录。

| 项目 | 基础版 | 完整离线版 |
| --- | ---: | ---: |
| 单文件 EXE | 484.8 MB | 1,314.4 MB |
| 初装 | 1.400 GB | 2.374 GB |
| 单独编译两个 STM32 示例后 | 1.485 GB | 2.459 GB |
| ESP32 可选 ZIP | 826.5 MB | 已包含 |
| 添加资源后，尚未编译 | 2.278 GB | 2.374 GB |
| 仅编译 C3 | 3.620 GB | 3.716 GB |
| 仅编译 S3 | 3.483 GB | 3.578 GB |
| 先 C3 后 S3 | 4.565 GB | 4.661 GB |
| 先 S3 后 C3 | 4.565 GB | 4.661 GB |

## Apple Silicon

| 项目 | 基础版 | 完整离线版 |
| --- | ---: | ---: |
| 应用 ZIP | 406.9 MB | 1,164.2 MB |
| DMG | 481.0 MB | 1,265.5 MB |
| 初装 | 1.147 GB | 2.146 GB |
| 单独编译两个 STM32 示例后 | 1.252 GB | 2.252 GB |
| ESP32 可选 ZIP | 753.5 MB | 已包含 |
| 添加资源后，尚未编译 | 2.034 GB | 2.146 GB |
| 仅编译 C3 | 3.371 GB | 3.483 GB |
| 仅编译 S3 | 3.124 GB | 3.236 GB |
| 先 C3 后 S3 | 4.204 GB | 4.316 GB |
| 先 S3 后 C3 | 4.212 GB | 4.325 GB |

表中采用十进制 MB、GB 和逻辑文件长度，安装器与原始导入 ZIP 的留存另计。STM32 与两种 ESP32 首次编译顺序分别从独立环境起算，不能直接相加。基础版允许添加与应用绑定的本地 ZIP。[公开版本检查](public-release-read.json) 与 [受控下载测试](macos-arm64-download.json) 分开记录。公开的旧版尚不提供新资源。
