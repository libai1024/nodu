# 基础版更新索引隔离验收

两种安装共用一个托管目录时，基础版必须能独立升级，不得随补丁带入完整 ESP32 工具包。本次以发布输入 `a91197c5b08aa95fe3c1a394d7bfb207baab6cc1` 制作两个 Mac、两个 Windows 安装，检查真实更新器的首个请求。

| 平台 | 基础版请求 | 完整版请求 |
| --- | --- | --- |
| Windows x64 | [latest-win32-x64-base.json](windows-x64-base.json) | [latest-win32-x64.json](windows-x64-offline.json) |
| Mac ARM64 | [latest-darwin-arm64-base.json](macos-arm64-update-base.json) | [latest-darwin-arm64.json](macos-arm64-update-full.json) |

本地服务故意返回 404。每次只观察到表中的一次请求，基础版未转去查完整版。发行工具分别组装两个签名索引、清单与差分补丁。用不匹配的历史输入时中止。Rust 和桌面回归覆盖交叉清单、旧版无后缀索引、暂存及应用。

## 真实补丁

使用本地临时密钥签发测试版本 2.1.10，并放入同一个静态目录，未对外发布。两种 Mac 成品副本各自按正确索引请求一份补丁，基础版 4,872 字节、完整版 373 字节，没有请求任何独立工具文件。更新器随后报告成功，另行执行的系统签名检查发现签名失效。[原始记录](../keep-macos-updates-outside-signed-app/before.json) 和 [包外项目对照](../keep-macos-updates-outside-signed-app/control.json) 证实需要单独处理签名。

本次索引分流通过，**此提交不作为推荐安装包**。签名事务由[后续变更](../keep-macos-updates-outside-signed-app/proposal.md) 修复。后续变更的成品尺寸和验证记录优先。

## 同一提交的体积记录

[GitHub Windows 检查](https://github.com/libai1024/nodu/actions/runs/51992311274) 已通过安装、维护、便携入口、原位 STM32 工具和两种顺序的 ESP32 离线编译。每次从空工作目录开始，STM32 与 ESP32 独立测量。另见 [语言服务](windows-x64-language.json)、[独立重打包](windows-x64-rebuild.json) 和 [工作流记录](../refresh-windows-packaging-actions/actions-run.json)。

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

[Mac 基础应用](macos-arm64-base.json) 和 [完整应用](macos-arm64-full.json) 都通过了初始签名、安装检查及禁网验证。两种应用的 ZIP 与 [基础版 DMG](macos-arm64-base-image.json)、[完整版 DMG](macos-arm64-full-image.json) 均逐项匹配。对应的 [源码](macos-arm64-sources.json) 和 [工具清单](macos-arm64-resources.json) 单独保存。

| 项目 | 基础版 | 完整离线版 |
| --- | ---: | ---: |
| 应用 ZIP | 406.9 MB | 1,164.2 MB |
| DMG | 480.7 MB | 1,257.6 MB |
| 初装 | 1.147 GB | 2.146 GB |
| ESP32 可选 ZIP | 753.5 MB | 已包含 |
| 添加资源后，尚未编译 | 2.034 GB | 2.146 GB |
| 仅编译 C3 | 3.371 GB | 3.483 GB |
| 仅编译 S3 | 3.124 GB | 3.236 GB |
| 先 C3 后 S3 | 4.204 GB | 4.316 GB |
| 先 S3 后 C3 | 4.212 GB | 4.325 GB |

- [基础版](macos-arm64-offline.json) 和 [完整版](macos-arm64-offline-full.json) 验证两种芯片顺序、离线修复、整理缓存、重开工程、语言服务和固件导出。另有 [本地复用与损坏拦截](macos-arm64-reuse.json)、[外部工具](macos-arm64-external.json) 和 [独立仿真验收](macos-arm64-simulation.json)。
- [公开版检查](public-release-read.json) 确认现有公开版本无此配套附件。成功下载测试使用 [受控传输与真实 ZIP](macos-arm64-download.json)。[回归记录](regression.json) 中桌面 1,553 项、Python 56 项、Rust 550 项通过，另有 4 个依赖外部工程的测试跳过。
- 按十进制字节计量，编译后包含相应工作目录。另存的安装器、压缩包、历史数据及临时空间另算。本轮未连接开发板，未执行驱动安装、烧录或硬件调试。
