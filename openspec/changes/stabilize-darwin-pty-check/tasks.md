# Tasks

## 1. 伪终端恢复

仅改 desktop/native/crates/nodu-device/tests/pty_raw_mode.py 与本变更证据。在 desktop/native 运行 `cargo test -p nodu-device --test terminal_integration --features mock` 和 `cargo test --workspace --features nodu-embedded/test-doubles,nodu-device/mock`。另运行单独的 PTY 正反例与 `openspec validate --all --strict`。

- [x] 1.1 复现 PENDIN 状态，加入不消耗输入的就绪查询，复验真实控制字节、完整属性、未恢复负例与工作区回归。
