# Design

## Context

对含新应用代码和旧的暂存程序的一份 Mac 包执行本机 404 检查。基础版实际访问了 `/latest-darwin-arm64.json`。在完全相同的安装元数据下，当前 Rust 程序则访问 `/latest-darwin-arm64-base.json`。两种结果只差内置程序。

## Goals / Non-Goals

确保正常打包只使用当次 Cargo 检查过的程序。维持 JavaScript 工作区缓存、CPU 目标、工具链、CI 并行预热和已有输出文件名。不访问生产更新服务和硬件。

## Decisions

- desktop/scripts/package-electron.cjs 在早退出分支后、校验输入前调用现有 build-native.cjs，使用运行打包器的同一 Node、固定路径及桌面工作目录。沿用 Cargo 的锁定检查、平台约束及新文件原子替换，不另建一套时间戳缓存。
- desktop/scripts/package-electron.test.cjs 与 desktop/README.md 负责边界回归和使用说明。按 swe-2-1-max 既有的临时路径冲突审查，复验仅用隔离构建目录。未修改 Rust API 或移植代码，C-GOOD-ERR、C-CUSTOM-TYPE、C-DTOR-BLOCK 和 rust-port 保持不变。

## Risks / Trade-offs

真实组装需要 Rust 和相关目标。Windows CI 仍提前并行构建，组装时重复的 Cargo 检查会复用目标目录。禁止网络的 Mac 验收使用已就绪的依赖缓存。
