# Design

## Context

当前 Apple Silicon 与 Windows 的运行包有九个字节相同的 ESP32 SDK。Go 编译的程序在两端还包含不同的模块。来源收集器会从已固定归档提取许可证，但同名的错误缓存、旧主机的审查结果、伪造完整标记和引用失效都需单独防范。

## Goals / Non-Goals

- 以实际的官方归档和已审查输入作为证据，尽量补全 Mac 的对应来源。支持重复执行、断网检查及隔离验收。每项结论均限定发行主机和版本。
- 不以成功下载替代人工判断，不修改已发布版本、编译选项、用户缓存、Windows 许可结论或硬件行为。源码留存不等于逐字节重建或法律意见。

## Decisions

1. desktop/scripts/collect-arduino-release-sources.py 与同名测试负责收集固定条目。只复用显式给出的材料目录。所有候选均按目标锁验证，不合并另一主机的清单。参考已有 swe-2-1-max 关于临时文件碰撞和解包上限的检查结果，使用隔离临时路径、长度限制和校验后替换。
2. desktop/scripts/verify-arduino-sources.py 与同名测试核对运行锁、已收集材料、组件清单与构建信息。Go 通过读取 Mach-O 的构建信息检查版本和依赖，单独复算每个模块的内容校验和。主机工具只在构建机使用。真实摘要报告放在此变更目录。
3. desktop/scripts/arduino-release-sources.lock.json 记载确认的 Apple Silicon 组件。使用注明用途的固定归档作为输入。主机专用的编译器、调试器、DFU 与冻结 Python 工具分别核实。不把 Windows 的来源清单直接扩展为 Mac 可用。
4. desktop/scripts/package-arduino.cjs、prepare-arduino-release.cjs、package-arduino.test.cjs 与 arduino-release.md 负责发行边界、失败反例和操作说明。保留显式本地开发验收，与正式发布分开。遵守 BeautifulRust 的 C-GOOD-ERR、C-CUSTOM-TYPE、C-DTOR-BLOCK 和 rust-port 边界，未移植 Rust 或新增公共接口。

## Risks / Trade-offs

- 缺少来源或链接版本不确定时，报告具体组件，继续阻断正式完整包。离线运行验证可以独立完成。
- 只允许在已固定归档中读取特定常规文件，拒绝重复、越界、路径跳转和不匹配的清单。构建机上的 Go 和 Python 不随应用提供。

## Migration Plan

独立目录准备和核验，构建者可通过原有参数选择新目录。验证中不覆盖现有输入，恢复旧锁不影响用户工程。
