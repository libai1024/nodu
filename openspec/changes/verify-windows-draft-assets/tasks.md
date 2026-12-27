# Tasks

## 1. 校验格式和附件范围

负责 desktop/scripts/esp32-pack.py、esp32-pack.test.py、windows-draft.test.cjs、arduino-release.md 以及 .github/workflows/nodu-windows.yml 草稿步骤。运行 `python3 -I desktop/scripts/esp32-pack.test.py`、`node --test desktop/scripts/windows-draft.test.cjs` 和 `openspec validate --all --strict`。

- [x] 1.1 固定跨平台校验行，核验两种模式的发布文件，拒绝不完整或错配的组合，用隔离脚本复验。

## 2. 记录与回归

负责本变更内验收记录。在 Windows 的 `verify-only` 工作流检查 Python 跨平台校验和打包，在 desktop 运行 `node --test --test-concurrency=4 scope-extension/test/*.cjs scripts/*.test.cjs`，再运行 `openspec validate --all --strict`。

- [x] 2.1 记录本地演练结果与 GitHub 验证状态，确认未发布附件。
