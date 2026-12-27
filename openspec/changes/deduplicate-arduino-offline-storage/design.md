# Design

## Context

2.1.0 的每次 CLI 检查都在判断环境是否可复用之前执行全量补齐。原有就绪记录只由打开工程的引导流程写入。直接编译没有记录，且 macOS 的 GCC 自带同目录 `*-cc` 别名，使原扫描提前退出。仿真导出保存依赖文件位置，后续再次核对其内容。直接移除副本会破坏此前捕获的证据。

## Goals / Non-Goals

目标是让已装好的工具在有效期内不再需要持久化的第二份压缩包。官方 CLI 仍负责解包，保留首次准备和失效修复所需的临时空间。显式外部 CLI 和无随包资源的开发环境沿用原有行为。排除按芯片拆分、清空构建缓存、库清理、切换硬件租约及 Rust 移植。

## Decisions

1. `desktop/scope-extension/src/node/nodu-arduino-environment-cache.ts` 管理就绪证据。把工具已安装与默认工程已引导分开，记录主机、目录、清单、真实编译器、Core 和内置工具的状态。GCC 别名只接受同目录普通文件目标，目录及目标发生变化就失效。保留扫描异常时走正常准备的策略。
2. 同目录的 `nodu-arduino-offline.ts` 限定清单路径、按状态补齐及验证回收。有效环境继续处理索引、Core、原生文件。对于可回收归档，核对原件及副本，删除前复核文件身份，遇到链接、占用、变化或取消时保留。以流式摘要限制大文件内存，禁止可写工作区与应用原件共享硬链接。
3. `nodu-arduino-server.ts` 负责在 CLI 启动前决定准备策略，在引导、准备或直接编译成功后登记可复用状态。回收由成功路径触发，不能使已成功的构建失败。CLI 自身的恢复保留 `nodu-arduino-toolchain.ts` 的摘要门禁。
4. `nodu-arduino-simulation-package.ts` 对随包工具使用清单映射到的稳定归档路径，保留安装树和声明归档的不同校验语义。非随包工具保留原有缓存解析。
5. `desktop/scope-extension/test/arduino-{offline,environment-cache,storage}.cjs` 覆盖文件生命周期和异常路径。`desktop/scripts/arduino-offline.e2e.cjs` 与 `windows-installed-smoke.cjs` 通过同目录的 `arduino-archive-check.cjs` 验证冷启动、跨芯片复用和体积，`arduino-release.md` 说明复测口径。文件边界按上述模块划分，无共享编辑任务。

## Risks / Trade-offs

- 旧版审计 `audit-embedded-and-coordinator.md` 第 3 项记录了进程号临时文件名的并发冲突。沿用随机独占临时文件和原子替换，回收只对核实的单文件操作，避免整目录清空。
- 首次清理需读取大文件。只对实际存在的候选副本做摘要计算，后续无副本时跳过。就绪证据作为性能提示，不赋予删除权限。
- 只测文件逻辑大小，写时复制、文件系统分配和 CLI 临时占用会影响实际剩余空间。Windows 的清单值与 Windows 整机复测单独报告。
- 沿用 BeautifulRust 的 C-GOOD-ERR、C-CUSTOM-TYPE、C-DTOR-BLOCK。无 Rust 接口、析构函数或跨语言迁移变更，无需 rust-port 映射。

## Migration Plan

旧标记失效时走一次常规校验，成功后自动回收。回退到旧版时会从同一发行清单重新补齐副本，不需要导入用户工程或下载新包。
