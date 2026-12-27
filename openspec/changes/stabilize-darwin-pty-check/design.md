# Design

## Context

失败记录的本地标志从 0x5cb 变为 0x200005cb，异或值等于本机 termios.PENDIN。用独立 PTY 复现 20 次，单独 tcgetattr 均未清除该状态，非阻塞可读性查询 20 次均使属性完全一致。

## Goals / Non-Goals

让恢复检查反映终端驱动真正处理状态后的结果。保持 Ctrl-C、Ctrl-R、Ctrl-]、原始模式与完整属性检查。不变更生产代码和 Rust 设备协调语义。

## Decisions

仅修改 desktop/native/crates/nodu-device/tests/pty_raw_mode.py，保留原 Rust 测试入口。仅在 Darwin 上 PENDIN 从无到有时执行零等待的 select 查询，不读取或写入终端内容。用单调时钟管理截止时间。此前 swe-2-1-max 审查强调临时目录隔离，全部实验只用新伪终端和回环连接。遵守 BeautifulRust 的 C-GOOD-ERR、C-CUSTOM-TYPE、C-DTOR-BLOCK 与 rust-port 边界。

## Risks / Trade-offs

其他系统不依赖 Darwin 标志。用保持回显关闭的负例证明完整比较仍能检测实际故障。
