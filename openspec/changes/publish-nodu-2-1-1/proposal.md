# Proposal

## Why

K210 和 STM32 用户无需为两套 ESP32 编译器承担首次下载与安装成本。上次验证构建与已公开的 2.1.0 同名，无法保证从公开渠道取得匹配的可选资源，因此要把已验证的两种安装方式和两个平台的可选包作为同一份 2.1.1 发行交付。

## What Changes

- 统一产品版本、工作区依赖与 Windows 手动工作流的默认版本。
- 为 Windows x64 和 Apple Silicon 各提供基础版、完整离线版、ESP32-C3/S3 共用的主机专用资源包、校验文件和对应源码。
- 从同一个干净提交构建。先在 GitHub 草稿中核对交付，再公开发布并验收实际下载路径。
- 保留既有发布、网站、更新源及用户数据。不进行实板烧录、驱动安装或 DAPLink 开发。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `embedded-toolchain` 增加分平台配对发布与下载验证要求。

## Impact

涉及版本元数据、Windows 打包工作流、GitHub Release 和版本说明。使用已验收的桌面源码，不改变串口、烧录及调试所有权。
