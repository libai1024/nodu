# Proposal

## Why

基础版服务已允许显式指定的外部 CLI，但 Windows 便携入口在创建 Data 目录时会把用户配好的 Arduino 工作目录改回默认路径。服务的单独测试绕过了这一步，用户仍可能遇到工具找不到的问题。同时，Windows 可选包只在先使用 C3 的路径实测过，缺少先使用 S3 时的安装、取消和占用证据。

## What Changes

- 保留 Windows 基础版中成对指定的 CLI 和独立工作目录。没有指定完整路径时仍使用安装盘上的 Data 目录。无效外部 CLI 不得通过 PATH 意外启动程序。
- 在一次性验证目录中模拟发行文件的下载与取消，使用真实可选包配对，验证两种冷启动顺序和外部工具重启。沿用真实本地 ZIP 导入。
- 不调整已发布版本、设备权限、硬件和默认下载行为，不改动其他项目和正式发行资源。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `embedded-toolchain` 把可选 ESP32 验收扩展到 Windows 便携入口与两种首次使用路径。

## Impact

涉及 Windows 便携配置、基础版 CLI 校验、成品验收脚本、相关测试与说明。保持完整离线版、K210 和 STM32 的原有工作目录。
