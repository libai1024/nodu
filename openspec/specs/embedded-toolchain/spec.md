# Embedded Toolchain Specification

## Purpose

定义 Nodu 嵌入式工程清单、CMake 构建、构建前准备（钩子与字模生成）、Flash 末尾保留区保护、体积分析、主机单元测试与 Keil 工程同步的核心行为契约，确保离线可重复编译与烧写前安全校验。

## Requirements

### Requirement: Manifest Validation and Trusted Build Execution
系统在执行任何构建、配置、构建前钩子、字模生成、主机测试或固件写入前 MUST 校验 `nodu.json` 字段白名单并确认工程已在 `TrustStore` 中登记信任。

#### Scenario: Untrusted project refuses build and hooks
- **WHEN** 用户或客户端对尚未登记信任的工程调用 `build`、`configure` 或 `test`
- **THEN** 系统返回 `untrusted` 错误且不执行任何 CMake 脚本或 `build.hooks` 子进程

### Requirement: Flash Reserve Tail Protection Across Pipeline
当工程配置 `flash.reserveTailKiB` 时，系统 MUST 在清单校验、CMake 链接脚本容量、Keil 分散加载布局、擦除计划以及全部烧写入口（含 `flash` 与桥接 `flashImage`）拦截越界镜像，仅整片备份恢复 `restore` 例外并显式提示。

#### Scenario: Firmware exceeding usable Flash before reserved tail is rejected
- **WHEN** 工程设置保留末尾页/扇区且待烧写二进制大小超过可用 Flash 上限
- **THEN** 系统拒绝烧写并返回越界错误，开发板末尾保留区数据保持原样

### Requirement: Verified Flash Artifact and Readback Integrity
系统在烧写前 MUST 核对芯片身份、首次写入自动整片备份、ELF 段加载地址与二进制一致性，并在写入后读回校验 SHA-256 一致才允许复位运行。

#### Scenario: Mismatched target chip aborts before erase
- **WHEN** 连接开发板的设备 ID 或容量不满足当前工程目标要求
- **THEN** 系统返回 `wrongChip` 或 `tooLarge` 且不执行任何擦除指令

### Requirement: Keil Synchronization Compatibility Gate
系统在生成或同步 Keil 工程时 MUST 仅对受支持且定义完整的目标芯片生成对应启动文件与分散加载配置，不支持的目标必须显式拒绝。

#### Scenario: Supported F103 and F407 projects generate matching Keil targets
- **WHEN** 用户对受支持的 `STM32F103C8Tx` 或 `STM32F407ZGTx` 工程执行 Keil 生成
- **THEN** 系统按库分组与链接脚本可用容量产出与 CMake 输入一致的 `.uvprojx`
