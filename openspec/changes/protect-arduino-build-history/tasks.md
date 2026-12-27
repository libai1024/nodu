# Tasks

## 1. 构建记录保护

负责 desktop/scope-extension/src/node 下的 nodu-arduino-records.ts 和 nodu-arduino-server.ts、test/arduino-history.cjs 以及本变更复现记录。执行 `npm --prefix desktop/scope-extension run compile`、`node --test desktop/scope-extension/test/arduino-{history,2.1,serial-lease}.cjs`、`openspec validate --all --strict`。

- [x] 1.1 复核旧版错误，验证新记录、上传保护、历史淘汰、损坏记录、变更文件、未知文件和独立构建。

## 2. 存储统计和成品检查

负责 desktop/scope-extension/src/common/nodu-arduino-storage-protocol.ts、src/node/nodu-arduino-storage.ts、src/browser/nodu-arduino-storage.tsx、test/arduino-storage.cjs、test/arduino-storage-panel.cjs、desktop/scripts/arduino-offline.e2e.cjs、windows-installed-smoke.cjs、arduino-release.md 与 .github/workflows/nodu-windows.yml 的历史记录测试步骤。执行 `npm --prefix desktop/scope-extension run compile`、`node --test desktop/scope-extension/test/arduino-storage*.cjs`、`node --check desktop/scripts/windows-installed-smoke.cjs`、`node --check desktop/scripts/arduino-offline.e2e.cjs`、`openspec validate --all --strict`。

- [x] 2.1 单列历史占用，验证新旧协议、总量、清理范围和真实安装服务。

## 3. 成品及交付

只在本变更目录写入验收报告。运行 `cargo fmt --all -- --check`、`cargo test --locked --workspace --features nodu-embedded/test-doubles,nodu-device/mock`、`cargo clippy --workspace --all-targets --features nodu-embedded/test-doubles,nodu-device/mock -- -D warnings`、`cargo doc --workspace --no-deps`、`node --test scope-extension/test/*.cjs scripts/*.test.cjs`、`npm run check:licenses`、`npm run check:brand`、两种 Mac 安装及配套 ZIP、Windows GitHub verify-only、`openspec validate --all --strict`。

- [x] 3.1 复验两个平台的基础和离线安装、旧记录载入、构建与缓存、ESP32 可选资源、签名和更新，保留实际大小与范围。
