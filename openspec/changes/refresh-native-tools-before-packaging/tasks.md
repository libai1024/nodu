# Tasks

## 1. 原生程序暂存

负责 desktop/scripts/package-electron.cjs、package-electron.test.cjs 和 desktop/README.md。执行 `node --test desktop/scripts/package-electron.test.cjs`、`openspec validate --all --strict`。

- [x] 1.1 核实旧成品行为和暂存来源，保证正常打包先刷新原生程序，失败时立即停止。保留诊断命令。

## 2. 成品检查

负责本变更的证据和说明。执行独立目录的 `node scripts/package-electron.cjs --arch arm64 --profile base` 和 `--profile full`、两次成品回环检查、GitHub Windows 的 `verify-only`、桌面全部回归与 `openspec validate --all --strict`。

- [x] 2.1 验证复用已有工作目录也能交付两种正确索引的安装，核实所有包内检查结果。
