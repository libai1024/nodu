# Tasks

## 1. Rust 依赖采集

负责 desktop/native/crates/nodu-embedded/src/inputs.rs 与本变更的复现记录。在 desktop/native 执行 `cargo test --locked -p nodu-embedded --features test-doubles inputs::`、`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets --features nodu-embedded/test-doubles,nodu-device/mock -- -D warnings`、`cargo doc --workspace --no-deps` 和 `openspec validate --all --strict`。

- [x] 1.1 复现完整参数引号与含空格路径，覆盖常见转义、多个脚本和依赖改变。保留异常输入拒绝。

## 2. 发布验收

负责 desktop/scripts/stm32-arm-smoke.cjs、desktop/scripts/stm32-arm-multilib.test.cjs、desktop/scripts/stm32-runtime.md。执行 `node --test desktop/scripts/stm32-arm-multilib.test.cjs` 及 `openspec validate --all --strict`。

- [x] 2.1 两个目标都在带空格目录中创建并构建，核验记录与模板二进制。

## 3. 跨平台成品

负责本变更下的成品记录。在 desktop/native 执行 `cargo test --locked --workspace --features nodu-embedded/test-doubles,nodu-device/mock`，在 desktop 执行 `node --test scope-extension/test/*.cjs scripts/*.test.cjs`、`npm run check:licenses`、`npm run check:brand`、`node scripts/package-electron.cjs --arch arm64 --profile base` 与完整离线版，Windows 执行 GitHub verify-only，并执行 `openspec validate --all --strict`。

- [x] 3.1 两种安装在两个平台验证，覆盖安装、带空格的工程、离线编译和更新。记录尺寸以及实际验收边界。
