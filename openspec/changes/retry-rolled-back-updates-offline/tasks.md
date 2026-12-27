# Tasks

## 1. 原生回滚

负责 desktop/native/crates/nodu-updater/src/applier.rs 与 tests/http_e2e_and_rollback.rs。在 desktop/native 运行 `cargo test --locked -p nodu-updater`、`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets --features nodu-embedded/test-doubles,nodu-device/mock -- -D warnings`、`cargo doc --workspace --no-deps`、`openspec validate --all --strict`。

- [x] 1.1 记录故障前后行为，恢复可重试计划并拒绝异常路径。覆盖签名失败、跨卷留存、异常目录和重试前改动。

- [x] 1.2 补充 src/stager.rs 和 src/applier.rs 的跨盘权限验证，复核重试前权限变化、跨盘内容摘要、真实 exFAT 和高负载下的签名失败重启。

## 2. 端到端

负责 desktop/scripts/incremental-update.e2e.test.cjs。在 desktop 运行 `node --test scripts/incremental-update.e2e.test.cjs scope-extension/test/cli-update.cjs scope-extension/test/desktop-updater.cjs` 及 `openspec validate --all --strict`。

- [x] 2.1 不重新暂存就通过随包命令行重试，保留用户数据。

## 3. 成品

负责本变更的验收记录及 `.github/workflows/nodu-windows.yml` 的 Windows 离线重试验证。在 desktop 运行 `node --test scope-extension/test/*.cjs scripts/*.test.cjs`、`npm run check:licenses`、`npm run check:brand`，在 desktop/native 执行 `cargo test --locked --workspace --features nodu-embedded/test-doubles,nodu-device/mock`，执行 Mac 成品回滚、GitHub Windows verify-only 和 `openspec validate --all --strict`。

- [x] 3.1 复核真实补丁、更新后签名和空间、两种安装与可选工具复用。
