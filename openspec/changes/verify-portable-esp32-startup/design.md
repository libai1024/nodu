# Design

## Context

在验证提交 `42228122` 的便携入口中，真实调用 `configurePortableProfile` 并注入 Windows 平台标志后，外部 CLI 得以保留，目录却变成 Data/arduino。复现记录见 `before-portable.json`。原来的服务测试在初始化便携目录之后才设置变量，未覆盖启动过程。此前 swe-2-1-max 审查关注跨目录写入与安装记录失效，验收必须保护外部数据并在隔离目录中运行。

## Goals / Non-Goals

保留明确指定的独立环境。默认 Windows 数据、完整安装及原有隔离开关保持原样。验证两个目标均能作为第一颗芯片使用。未授权真机、已安装应用、公开附件、用户缓存和正式发布均不在范围内。

## Decisions

1. desktop/scripts/portable-profile.cjs 和 package-electron.test.cjs 负责启动配置与便携约束。仅 Windows 基础版收到两个绝对路径时保留既有变量，不创建用户选择的外部目录。desktop/scope-extension/src/node/nodu-arduino-server.ts 和 test/arduino-storage.cjs 负责外部 CLI 检查。保持服务协议及 rust-port 边界，沿用 BeautifulRust 的 C-GOOD-ERR、C-CUSTOM-TYPE 与 C-DTOR-BLOCK 原则，不改 Rust。
2. desktop/scripts/windows-installed-smoke.cjs、windows-installed-smoke.ps1 与下载验收辅助脚本使用一次性目录。复用正式服务和下载代码，用本地文件流提供受控的重定向及响应。仅在测试进程替换传输并在退出时恢复。S3 与 C3 各用新目录，避免顺序污染。先运行独立目录，再测默认目录。已有应用程序和两个 CLI 路径的网络阻断覆盖两种顺序。
3. desktop/scripts/arduino-release.md 说明可选包来源和外置目录。报告只含版本、大小、校验值与状态。使用 Windows x64 和 Apple Silicon 主机核对产物，不对外发布。

## Risks / Trade-offs

多跑一轮双目标编译增加 Windows 验证时间。顺序执行并及时移除本次创建的临时目录，避免多套 SDK 同时常驻。传输测试无法证明未来公开附件的可访问性，需在发布时另行验证。
