# Proposal

## Why

在断网演练中，Windows 生成的可选包校验文件在 Mac 上把回车识别成文件名的一部分。草稿上传步骤只检查匹配到的源码附件，即使缺少 Arduino 或 STM32 之一，也会继续。应保证跨平台校验可用，基础版和完整离线版交付的安装器、可选包与配套资料齐备。

## What Changes

- 统一生成 ASCII 和 LF 结尾的 ESP32 校验文件。明确两种发行方式所需的全部文件，核对大小、版本、平台、配置、提交与校验值。拒绝缺少任一源码包、不是草稿或对应其他提交的目标。
- 只允许上传经过检查的文件。验证使用离线小样和替代 GitHub 命令，不上传文件，不改动现有发行、令牌权限和版本。
- 不改动运行时、设备操作、硬件、项目数据或编译器。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `embedded-toolchain` 补充 Windows 两种发行方式的文件完整性和校验要求。

## Impact

影响校验文件生成、Windows 工作流的草稿检查、离线验收及文档。
