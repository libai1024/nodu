# Proposal

## Why

GitHub 已在 Windows 验证作业中提示旧版操作声明使用 Node.js 20，运行时被强制切换到 Node.js 24。项目需要反复验证两种安装和资源包，依赖平台临时兼容会使检出、安装 Node 和传递文件的行为难以追踪。应将打包流程固定在原生支持当前运行时的官方版本，并保持仓库已有权限和交付边界。

## What Changes

- Windows 工作流仅使用官方操作，固定经过核实的提交和版本。保留安装的 Node.js 版本和缓存配置。
- 核对 Windows 验证、文件名、保留期限和草稿上传权限。保持其他流水线及仓库设置不变，不创建发布，不接触硬件。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `embedded-toolchain` 保持桌面打包自动化可重复执行。

## Impact

仅影响 Windows 打包工作流、对应的本地检查和本次验收。
