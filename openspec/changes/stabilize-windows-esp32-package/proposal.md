# Proposal

## Why

同一版本的两轮 Windows 验证使用相同的 ESP32 运行归档和编辑工具源码，启动器和可选 ZIP 的摘要却发生了变化。基础版严格绑定 ZIP 摘要，重打同版安装器可能迫使教学环境重新分发约 827 MB 的文件。需要排除链接时间造成的差异，并直接在真实产物上验证。

## What Changes

- 在固定 Windows 构建环境使用可重复的启动器链接参数。把编译方式纳入缓存判断，淘汰历史构建缓存。
- 在独立目录重新编译启动器并再次生成可选 ZIP，验证启动器、清单、范围与整包摘要，保留验证结果。
- 继续拒绝任何不匹配的 ZIP。不放宽版本或校验要求，不承诺跨工具链、跨签名或跨版本复用。不修改应用、公开发行或实板。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `embedded-toolchain` 增加 Windows 可选包在相同构建输入下的复验。

## Impact

仅影响发行构建脚本、相关测试、验证报告与 Windows 工作流。Mac 构建、Arduino CLI、设备操作权和应用协议不变。
