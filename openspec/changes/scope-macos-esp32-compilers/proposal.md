# Proposal

## Why

Apple Silicon 完整包里，两个 ESP32 编译器归档合计约 917 MB。解压后还会安装未启用芯片与另一套 C 标准库的文件。Windows 已按目标精简，但旧打包校验允许清单自行声明裁剪后的摘要。需要让同一套目标规则在两端都能复核，既减少离线存储，又能证明保留的编译器、头文件和库与上游相同。

## What Changes

- 从固定的原始归档生成可重复核验的 Apple Silicon 编译器。保留 C3、S3 默认 Newlib 工具、通用文件和许可。拒绝跨目录的无效链接。两个发行主机分别固定派生归档的字节身份。
- 用 Arduino CLI 验证冷启动、补装、修复和已有工程。分别测量压缩包、应用与实际工作目录，并与完整工具对照。
- 保留既有未裁剪包、原始缓存和用户数据。不启用其他芯片、Picolibc、DAPLink 或额外调试工具，不做全量 Rust 移植，不接触实板，不发布。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `embedded-toolchain` 为 ESP32-C3 和 ESP32-S3 的主机编译器增加固定输入、目标范围和成品兼容性约束。

## Impact

涉及 desktop/scripts 的 Arduino 资源准备、归档范围、发行校验和测试，desktop/scope-extension 的按需安装与验收，以及本次变更记录。沿用 CLI、GDB、Theia 和 Rust 协调器，公开协议不变。
