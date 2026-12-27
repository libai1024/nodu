# Tasks

## 1. 启动和配置

涉及 desktop/scripts/portable-profile.cjs、package-electron.test.cjs、desktop/scope-extension/src/node/nodu-arduino-server.ts 和 test/arduino-storage.cjs。执行 `npm --prefix desktop/scope-extension run compile`、`node --test desktop/scripts/package-electron.test.cjs desktop/scope-extension/test/arduino-storage.cjs` 及 `openspec validate --all --strict`。

- [x] 1.1 复现并修复外部工作目录被重置的问题，检查默认配置、完整安装、异常路径和显式 CLI 版本验证。

## 2. 两种安装来源

涉及 desktop/scripts/windows-installed-smoke.cjs、windows-installed-smoke.ps1、可选包下载验收脚本、测试及 arduino-release.md。执行 `node --test desktop/scripts/*esp32*.test.cjs desktop/scope-extension/test/arduino-download.cjs`、Apple Silicon 真实 ZIP 验收、`openspec validate --all --strict`。

- [x] 2.1 复用成品服务，在隔离环境中覆盖受控下载、取消、重试和导入，补齐双向测量与外部目录生效检查。

## 3. 成品与记录

范围为本变更内的成品证据和 Windows、Mac 验收。运行 GitHub Windows `verify-only`、两种 Mac 安装的 `node scripts/arduino-offline.e2e.cjs`、桌面全套测试、`cargo test --workspace --features nodu-embedded/test-doubles,nodu-device/mock`、`openspec validate --all --strict`。

- [x] 3.1 复核两种安装、两个目标、K210 与 STM32、工作目录占用及验证边界，记录结果。
