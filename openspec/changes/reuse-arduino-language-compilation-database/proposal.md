# Proposal

## Why

C3、S3 的整份源码替换会让随包 Arduino Language Server 依次在两个临时目录生成编译数据库，空闲时的悬停响应仍需约 11 至 13 秒。第二次运行跳过了库发现，却重复执行其余准备操作。实际改用首次完整发现的结果可以减少等待，必须同时保护新库识别、中文位置和未保存文档。

## What Changes

- 在 Nodu 自带的独立 CLI 模式直接为 clangd 的构建目录生成带库发现的编译数据库。保留旧的守护进程模式和显式跳过库发现模式。
- 增加新增和移除库引用、连续结构编辑、真实 CLI 调用次数及源文件定位验收。保留修改源码、补丁、版本和许可证。
- 不变更用户项目、硬件操作、Arduino CLI、clangd 版本或线上发行。不将构建或语言服务移植到 Rust。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `embedded-toolchain` 增加受管 Arduino 编辑器的编译数据库复用及库发现约束。

## Impact

影响随包 Arduino Language Server 的 Go 源码、可复现构建、增量同步识别、打包校验和真实协议验收。
