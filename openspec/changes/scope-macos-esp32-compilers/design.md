# Design

## Context

2601 的官方编译器同时提供多个架构的 Newlib 和 Picolibc。两个已开放板型使用 Newlib。CLI 1.5.1 按名称和版本合并多套索引，若派生包沿用上游版本会选择完整归档并尝试联网。现有 Windows 发行脚本已验证独立的本地版本方案，但校验器尚未独立锁定衍生包内容。

## Goals / Non-Goals

降低 Apple Silicon 发行下载和首次使用占用。只处理已核对的 RISC-V 与 Xtensa 两个工具，不改 SDK、开发板定义、构建参数、调试协议或用户缓存。上游工具链可供开发者另行选择。

## Decisions

1. desktop/scripts/arduino-compiler-scope.json 共享目录范围并按主机记录成品摘要。slim-arduino-compilers.py 与测试负责已验证 tar.gz 的顺序处理和内容复核。参考已有 swe-2-1-max 关于临时文件碰撞与解包上限的发现，使用同目录的独立文件、输入大小限制、归档成员上限和精确路径，不向文件系统展开成员。保留链接关系和原文件模式。
2. desktop/scripts/prepare-arduino-release.cjs、package-arduino.cjs、slim-arduino-bundle.py、package-arduino.test.cjs 与 arduino-release.md 负责派生配置和包装校验。Windows 继续使用已验证的 ZIP 流程。Apple Silicon 保留上游索引和签名，只修改派生平台中的对应系统条目。发布校验将派生清单同时与官方锁和成品锁比对。
3. desktop/scope-extension/src/node/nodu-arduino-target.ts 与 test/arduino-storage.cjs 只允许已标识编译器使用既有本地版本。保留未裁剪档案的行为。沿用 BeautifulRust 的 C-GOOD-ERR、C-CUSTOM-TYPE、C-DTOR-BLOCK 与 rust-port 规则，不新增原生接口或移植边界。
4. desktop/scripts/arduino-offline.e2e.cjs、独立探针与本变更证明文件记录成品对照。验证同一编译参数下的工具解析结果与输出，另用真实项目检查编译、缓存、修复、语言工具和仿真包。

## Risks / Trade-offs

- 上游版本或打包编码器变化可能更改压缩摘要。拒绝自动采信，核对保留文件、授权材料与实测结果后方可更新。未指定精简选项时仍可使用原版。
- 已安装过完整工具的旧用户会保留其他版本目录，磁盘节省以全新环境为准。未覆盖用户自行指定的其他芯片或 C 库。
