# Design

## Context

用同一段发布命令在禁止网络的 Mac 上验证，CRLF 校验行中的回车导致本机 sha256sum 查找错误的文件名。改为 LF 后，缺少一份源码的输入仍进入了模拟上传。问题存在于校验文件与最终发布步骤，和启动器的编译结果独立。

## Goals / Non-Goals

固定跨平台的校验字节格式，确保成品与源码、报告配套。所有上传演练使用临时目录和本地替代命令，不使用账号、真实草稿或外网。没有增加发布触发器或修改生产权限。保持当前两个单文件安装器的交付范围，不引入新版本或分卷功能。

## Decisions

1. desktop/scripts/esp32-pack.py 与 esp32-pack.test.py 按原格式输出摘要，显式采用 LF，Windows 工作流上也运行字节级断言。
2. .github/workflows/nodu-windows.yml 的草稿步骤按所选模式逐项收集附件。检查文件大小、报告身份和两个源码文件，使用现有校验和草稿条件。沿用 swe-2-1-max 对临时文件和越界路径的审查原则，限定输入名称，避免目录内意外出现的文件被一并交付。
3. desktop/scripts/windows-draft.test.cjs 读取工作流中的脚本，隔离运行，替代 GitHub 命令，验证缺失项、错误版本、异常草稿、校验不符以及成功的文件集合。desktop/scripts/arduino-release.md 描述复验方法。遵守 BeautifulRust 的 C-GOOD-ERR、C-CUSTOM-TYPE 与 C-DTOR-BLOCK 和 rust-port 的分层要求，保持 Rust 与应用协议不变。

## Risks / Trade-offs

本地演练覆盖文件与命令参数，无法保证真实 GitHub 草稿状态。Runner 仍需在执行时查询草稿。仅验证分支运行时不授予上传步骤执行权。
