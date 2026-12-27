# Proposal

## Why

实测基础版在「验证 工程」目录生成的 STM32F103C8 工程已链接成功，却在保存构建记录前报无法核验依赖。编译系统用一对引号包住含空格的整个链接参数，Rust 只识别文件名单独带引号的情形。用户无法获取已验证的构建产物，需要在统一的依赖采集层修复。

## What Changes

- 在 Rust 中按完整参数读取链接器脚本路径，保留 Windows 路径和 Ninja 转义，继续强制校验真实文件内容。
- 真正打包后的工程验收使用含空格的父目录，检查 F103C8、F407ZG 以及旧构建过期判定。
- 不访问开发板，不改现有用户工程和模板，不放松固件校验，不调整调试器或下载协议。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `embedded-toolchain` 支持在含空格目录中生成可验证的 STM32 固件。

## Impact

涉及 nodu-embedded 的依赖提取和打包后验收，适用于基础版和完整离线版。
