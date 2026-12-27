# Proposal

## Why

只使用 K210 或 STM32 的用户不该承担全部 ESP32 环境的下载与占用。当前 Windows 基础版已分离编译器和 SDK，但仍保留 Arduino 的索引、Core 源文件和编辑器二进制，且必须自行寻找 ZIP。Apple Silicon 还缺少能在安装后添加 ESP32 的基础包。需要一个在两端保持一致的入口，并让断网教室沿用已有文件。

## What Changes

- Windows x64 和 Apple Silicon 的基础安装包含 K210 和 STM32。ESP32-C3、ESP32-S3 的归档、平台、语言工具和配套材料单独交付。保留完整离线安装方案。
- 在 Arduino 存储提供按用户确认下载和本地导入两个入口。仅接受应用绑定的版本、平台、摘要与字节范围。可取消、可重试，无后台下载。
- 检查未装 ESP 时的 K210 项目和 STM32 实际构建、安装 ESP 后的 C3/S3 编译、语言服务和修复。已有工程与外置工具不变。本次不改发布版本、公开下载和设备权限，不访问实板。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `embedded-toolchain` 扩展此前的离线包导入。基础版保留编辑器语法支持，Arduino 原生语言工具与其他 ESP32 运行资源一起按需安装。

## Impact

涉及离线包的生成、验收、安装存储服务与设置界面。已有完整包与第一版仅含归档的可选包仍使用原有的本机读取方式。保留应用内的版本、兼容清单和必要的模板、源码声明。
