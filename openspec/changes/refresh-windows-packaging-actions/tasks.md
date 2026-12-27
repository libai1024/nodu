# Tasks

## 1. 固定官方操作

负责 .github/workflows/nodu-windows.yml 和 desktop/scripts/windows-draft.test.cjs。核对每个提交的 action.yml，执行 `node --test desktop/scripts/windows-draft.test.cjs` 和 `openspec validate --all --strict`。

- [x] 1.1 固定四个操作的版本，核实原有参数、权限与报告范围。

## 2. 实测

负责本变更内记录。运行 Windows `verify-only`，检查作业注释、`windows-verification` 附件及草稿跳过状态，运行 `openspec validate --all --strict`。

- [x] 2.1 核实 Windows 两种安装的完整打包过程及新操作的实际行为。
