# Tasks

## 1. 内置资源的身份与校验

范围为 desktop/native/crates/nodu-coordinator/src/toolkit.rs、src/toolkit/tests.rs、tests/toolkit_integration.rs 和 PORTING.md。进入 desktop/native 运行 `cargo test --locked -p nodu-coordinator toolkit` 以及 `cargo test --locked -p nodu-coordinator --test toolkit_integration`。

- [x] 1.1 先用临时清单和实际副本复现额外占用，再实现原址加载、单轮完整校验、变化复核和旧快照兼容。测试同长度损坏、链接、目录与清单替换、错误平台和受管修复。
- [x] 1.2 核对维护租约、工程选择、回退、错误处理与活跃会话互斥，补齐兼容情况与移植差异记录。

## 2. 打包与使用

范围为 desktop/scripts/package-stm32.cjs、stm32-arm-multilib.test.cjs、windows-installed-smoke.cjs、stm32-runtime.md 和本变更的实测记录。执行 `node --test desktop/scripts/package-stm32.test.cjs desktop/scripts/stm32-arm-multilib.test.cjs`、`node desktop/scripts/stm32-arm-smoke.cjs <临时工具包>/arm-gnu`、隔离正式后端的 inspectProjects 与 GitHub Actions Windows verify-only。

- [x] 2.1 写入内置发行清单标记，验证 macOS 正式包校验、原址构建、相同固件摘要、无重复快照和安装文件不变。
- [x] 2.2 两种 Windows 安装分别验收 STM32 和 ESP32，核实原始 SDK 与安装后摘要、工具目录实际占用和来源信息。保留新旧对照报告。

## 3. 整体验收

范围为上述测试、版本说明和 OpenSpec。执行 `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets --features nodu-embedded/test-doubles,nodu-device/mock -- -D warnings`、`cargo doc --workspace --no-deps`、`cargo test --locked --workspace --features nodu-embedded/test-doubles,nodu-device/mock`、`node --test --test-concurrency=4 scope-extension/test/*.cjs scripts/*.test.cjs`、`npm run check:licenses`、`npm run check:brand` 与 `openspec validate --all --strict`。

- [x] 3.1 完成跨层回归，记录适用范围及硬件和外部依赖限制。

## 4. 工作台显示与校验

范围为 desktop/scope-extension/src/node 的 nodu-toolkit-manager.ts、nodu-embedded-server.ts、test/workbench-toolkits.cjs。进入 desktop 执行 `npm run compile --workspace @scope/studio-extension`、`node --test scope-extension/test/workbench-toolkits.cjs scope-extension/test/workbench-integration-toolkit.cjs scope-extension/test/workbench-integration-bridge.cjs`。

- [x] 4.1 修复工作台把摘要错误的共享副本显示为可用、检查误报正常的问题，测试修复副本校验与目录链接拒绝。
