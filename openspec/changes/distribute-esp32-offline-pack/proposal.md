# Proposal

## Why

已发布的 Windows 完整包在首次打开 STM32 工程前就必须下载 ESP32 的整套编译归档。按芯片安装只能减小展开后的工作目录。需要保留原有的完整离线安装体验，同时给主要使用 STM32 的用户一条更小的安装路径，使他们以后可离线补充相同版本的 ESP32 工具，无需覆盖已有应用和工程。

## What Changes

- 从同一次通过校验的 Windows 完整发行目录生成基础安装包与独立 ESP32 归档包，保留原完整包、旧 STM32 版和源码交付链路。
- 基础包保留编辑器、所有声明及许可、Arduino 插件、索引、固定库、语言服务及驱动。只拆出 CLI 与工具的 14 份压缩归档。
- 在 Arduino 存储中显示离线包状态，按需从本地导入。跨窗口互斥、拒绝错包和路径重定向，无静默下载。
- 不改动发布版本或正式 Release，不触碰实板，不将网络下载器作为依赖。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `embedded-toolchain` 提供可离线扩展的 Windows 基础安装与本地导入。

## Impact

涉及 Windows 打包与安装脚本、GitHub Actions 验收、Arduino 资源定位和设置页。沿用原有硬件协调器及 CLI 协议，无新增运行时依赖。
