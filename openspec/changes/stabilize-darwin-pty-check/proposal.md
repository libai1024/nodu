# Proposal

## Why

在重跑 Rust 全工作区时，macOS 的伪终端测试观测到了 PENDIN 状态位，测试持续读取设备属性五秒仍报告未恢复。隔离实验在不运行产品的情况下复现了相同差异。需要让终端驱动处理待定输入状态，然后继续检查全部终端属性，避免真实故障与系统瞬时状态混淆。

## What Changes

- 测试在 macOS 出现待处理输入状态时查询输入就绪情况，仍要求终端完整恢复，使用单调时钟判断超时。
- 不更改运行时、设备协议、发布文件、现有工作目录或权限，不访问硬件。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `cli-and-mcp` 的终端退出验证明确要求实际终端属性完整还原。

## Impact

仅调整 nodu-device 的 Python 伪终端测试和本变更记录。
