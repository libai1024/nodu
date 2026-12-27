# Tasks

## 1. 构建层

负责 desktop/native/crates/nodu-embedded/src/build.rs 和本变更的复现记录。在 desktop/native 运行 `cargo test --locked -p nodu-embedded --features test-doubles`、`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets --features nodu-embedded/test-doubles,nodu-device/mock -- -D warnings`、`cargo doc --workspace --no-deps` 和 `openspec validate --all --strict`。

- [x] 1.1 记录原始六模板和 CMake 对照实验，限定适配器，覆盖已有配置戳的失效和其他预设不变。

## 2. 模板验收

负责 desktop/scripts/stm32-arm-smoke.cjs、stm32-arm-multilib.test.cjs、windows-installed-smoke.cjs 和 stm32-runtime.md。执行 `node --test desktop/scripts/stm32-arm-multilib.test.cjs`、`node --check desktop/scripts/windows-installed-smoke.cjs` 和 `openspec validate --all --strict`。

- [x] 2.1 六个模板验证实际内存数字、工作目录、重复编译与可选包隔离。缺表或数据不一致必须让验收失败。

## 3. 成品交付

验收报告仅写入本变更目录。运行 `cargo test --locked --workspace --features nodu-embedded/test-doubles,nodu-device/mock`、`node --test scope-extension/test/*.cjs scripts/*.test.cjs`、`npm run check:licenses`、`npm run check:brand`、Mac 两个应用及 ESP32 包、Windows GitHub verify-only、`openspec validate --all --strict`。

- [x] 3.1 两种安装复验默认功能和离线导入，核实报告、可选包尺寸、旧项目和签名更新。
