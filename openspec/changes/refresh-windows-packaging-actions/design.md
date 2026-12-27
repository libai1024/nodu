# Design

## Context

[Windows 验收](https://github.com/libai1024/nodu/actions/runs/51984583101) 通过但出现旧运行时提示。更新工作流使用的操作和应用使用的 Node.js 是两件事。

## Goals / Non-Goals

只更新 Windows 主流程中检出、安装、上传和下载的操作。保持原有运行条件和项目运行环境。无新增权限、无草稿写入，无其他工作流或硬件改动。

## Decisions

- `.github/workflows/nodu-windows.yml` 使用官方仓库的完整提交号并标注发布版本。核对锁定提交的 action.yml、运行时和参数，按原样保留产物归档格式。
- `desktop/scripts/windows-draft.test.cjs` 核对操作来源、固定版本、验证保留范围与主分支草稿下载的产物名。延续 swe-2-1-max 对临时目录碰撞和路径越界的既有审查，脚本演练沿用独立目录与模拟上传命令。不涉及 Rust 接口，C-GOOD-ERR、C-CUSTOM-TYPE、C-DTOR-BLOCK 和 rust-port 规则不变。

## Risks / Trade-offs

将来更新操作需核对新提交与兼容性。通过真实验证分支确认检出、构建与报告传输，草稿上传继续只做离线演练。
