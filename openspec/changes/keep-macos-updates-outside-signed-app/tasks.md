# Tasks

## 1. 更新状态与签名事务

负责 desktop/native/crates/nodu-updater 的 src、tests 及本变更的复现报告。执行 `cargo test --locked -p nodu-updater`、`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets --features nodu-embedded/test-doubles,nodu-device/mock -- -D warnings`、`cargo doc --workspace --no-deps`、`openspec validate --all --strict`。

- [x] 1.1 记录原成品失败，复验状态隔离、签名和回滚。拒绝跨安装及重定向路径。

## 2. 调用方与回归

负责 desktop/scope-extension/src/node/cli/updater-runner.ts、调用端测试及 desktop/scripts 下的更新验收和说明。在 desktop 运行 `node --test scope-extension/test/cli-update.cjs scope-extension/test/desktop-updater.cjs scripts/incremental-update.e2e.test.cjs`、`openspec validate --all --strict`。

- [x] 2.1 覆盖 CLI 发现、显式计划、桌面调用和旧布局。

## 3. 成品与交付

负责此变更的成品记录。执行隔离 Mac 构建、签名升级、`codesign --verify --deep --strict`、Windows 的 `verify-only`、桌面与 Rust 全套测试和 `openspec validate --all --strict`。

- [x] 3.1 复验两种安装、状态清理与工具复用，记录文件及限制。
