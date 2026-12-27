# Design

## Context

验证提交 `4a250441` 的基础版在读取显式配置的 CLI 前先查找可选包，结果见 `before-macos-arm64.json`。存储服务已标记为外部管理，因而没有可用的导入入口。之前 swe-2-1-max 审查提出跨目录写入和安装记录失效风险，修复仍须由工作目录锁控制，先校验后激活。

## Goals / Non-Goals

用户提供完整环境时可直接使用指定工具。缺少配置不自动补装。原有发行文件、开发模式、完整安装、硬件访问和调试语义保持不变。

## Decisions

- desktop/scope-extension/src/node/nodu-arduino-{server,language,offline}.ts 与 test/arduino-storage.cjs 识别基础版及外部 CLI。读取工程不调用外部 CLI，显式编译才核对 1.5.1。使用绝对路径定位独立语言程序与 Windows 专用启动器。保持原有 TypeScript RPC 与 rust-port 边界，遵循 BeautifulRust 的 C-GOOD-ERR、C-CUSTOM-TYPE、C-DTOR-BLOCK。
- desktop/scope-extension/src/node/nodu-arduino-pack.ts 逐个比较已存在的文件，保留安装前的校验与取消。先验证所有目标位置，确认需要替换的集合后才更新完整性记录。src/browser/nodu-arduino-storage.tsx 显示明确的受损和恢复提示。
- desktop/THIRD-PARTY-NOTICES.md、desktop/scripts/arduino-release.md 说明外部环境和许可位置。desktop/scripts/windows-installed-smoke.cjs 在一次性验证目录暂时移开激活记录，验证独立 CLI、语言程序、clangd 与 Windows 启动器后恢复记录。保留两个系统的成品验证报告。

## Risks / Trade-offs

完整重装需要读取已经安装的文件。换取的收益是在其他文件有问题时无需替换占用中的程序。工作目录锁无法阻止用户主动改动文件，启动和编译仍需复查实际内容。
