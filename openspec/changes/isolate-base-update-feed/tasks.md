# Tasks

## 1. 原生更新隔离

负责 desktop/native/crates/nodu-updater 的 src/profile.rs、lib.rs、repo.rs、stager.rs、applier.rs、tests/http_e2e_and_rollback.rs。执行 `cargo test --locked -p nodu-updater`、`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets --features nodu-embedded/test-doubles,nodu-device/mock -- -D warnings`、`cargo doc --workspace --no-deps`、`openspec validate --all --strict`。

- [x] 1.1 用相同平台和两个安装类型复现冲突并验证索引分离、缺失、交叉补丁、暂存和应用。

## 2. 静态发布与调用端

负责 desktop/scripts/build-update-release.cjs、build-update-release.test.cjs、incremental-update.e2e.test.cjs、相关更新测试及 arduino-release.md。在 desktop 运行 `node --test scripts/build-update-release.test.cjs scripts/incremental-update.e2e.test.cjs scope-extension/test/desktop-updater.cjs scope-extension/test/cli-update.cjs`、`openspec validate --all --strict`。

- [x] 2.1 生成两份同平台静态更新，复验原有 Electron、CLI 和增量更新行为。

## 3. 成品

负责 desktop/scripts 的 packaged-update-smoke.cjs、windows-installed-smoke.cjs 和本变更中的报告。运行 Windows `verify-only`、Mac 两种成品及本机回环更新验证，运行桌面与 Rust 全套测试、`openspec validate --all --strict`。

- [x] 3.1 确认成品更新器对两种安装选择不同的索引，复核体积与可选包工作流。
