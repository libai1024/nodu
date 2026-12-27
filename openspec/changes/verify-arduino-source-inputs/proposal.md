# Proposal

## Why

Apple Silicon 的 Arduino 发行材料锁只完成了 25 项中的 5 项。Windows 已保留部分相同的 ESP32 SDK 和依赖源码，但两台主机的 CLI、发现工具、编译器和烧录工具不同。需要一套可重做的核验步骤，能复用真正相同的材料，同时阻止主机不符、文件缺失或未经核对的材料进入完整安装包。

## What Changes

- 比对两端运行包锁与实际文件，按目标主机检查源码、原始许可、Go 构建信息和模块摘要。缓存复用仅限锁中受信任的文件，不扫描开发者的工具安装。
- 补足能够确认的 Apple Silicon 来源，保留未确认项的阻断状态，输出可复查的报告，更新构建文档和反例。
- 保留 Windows 的独立审查结论，继续使用原版 Arduino CLI、GDB 和 Theia。不改变硬件操作权，不访问实板，不向公共仓库发布。

## Capabilities

### New Capabilities

- `arduino-release-inputs` 针对每种发行主机，核验离线环境的运行归档、对应源码和许可清单。

### Modified Capabilities

无。

## Impact

范围为 desktop/scripts 发行材料锁、来源收集与核验脚本、打包检查及测试，和本变更验收证据。用户工程、桌面协议、工具安装位置与 Rust 依赖保持不变。
