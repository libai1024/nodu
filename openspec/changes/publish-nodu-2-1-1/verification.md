# Nodu 2.1.1 发布验收

[GitHub Release](https://github.com/libai1024/nodu/releases/tag/v2.1.1) 于 2026-12-27T01:09:02Z 公开。标签 `v2.1.1` 对应 [构建提交 4e408814](https://github.com/libai1024/nodu/commit/4e40881484adc2a238514a3e647f972ee0856012)。Windows 和 Mac 使用同一个源码提交。发布后复查了远端标签、最新稳定版、29 个附件及发布说明。此次未修改网站和应用内增量更新源。

## 构建和安装

- [Windows x64 工作流](https://github.com/libai1024/nodu/actions/runs/52031219671) 以 `full-and-base` 运行。Windows 在新目录静默安装两种 EXE，关闭驱动安装，另用独立测试包检查安装与卸载。Linux 作业校验提交、版本、文件名、字节数、平台和哈希后上传到草稿。另从两个 EXE 直接读取内嵌 ZIP，核对归档哈希、完整性、应用 x64 架构、版本标记和对应源码清单。
- [Windows 基础版](https://github.com/libai1024/nodu/releases/download/v2.1.1/Nodu-2.1.1-base-win32-x64-space.json) 安装器为 484.8 MB，空白安装占 1.30 GiB。安装目录中 ESP32 工具归档为 0 字节。[完整离线版](https://github.com/libai1024/nodu/releases/download/v2.1.1/Nodu-2.1.1-win32-x64-space.json) 安装器为 1,314.4 MB，空白安装占 2.21 GiB。两份报告分别记录了 C3、S3 首次使用顺序、缓存和构建历史。
- [Mac Apple Silicon 安装与离线记录](macos-arm64.json) 来自本次两份 ZIP 解出的成品。两份 DMG 经过 `hdiutil verify` 和只读挂载，逐文件比对了应用内容、符号链接目标与可执行标志，并用 `codesign --verify --deep --strict` 复验。基础版应用占 1.07 GiB，完整离线版占 2.00 GiB。体积按文件逻辑大小合计，不计文件系统分配差异。
- 基础版与完整离线版分别请求各自的更新索引。空白本机测试源返回 404，检查过程中没有安装更新。Windows 安装器未做 Authenticode 签名。Mac 包使用 ad-hoc 签名，未经 Apple Developer ID 签名或公证。

## 工具和工程验证

- 两个平台都验证了 K210 的空白和 Hello 模板、本机工具帮助、14 个 Arm 编译链接目标、STM32F103C8 和 F407ZG 工程，以及 6 个 F103C8 模板的重复构建。使用应用内的 STM32 工具链，未在用户环境生成第二份工具链。两种 Mac 包的 F103C8 和 F407ZG 的 BIN 逐字节相同。带调试信息的 ELF 摘要不同，去掉调试信息后逐字节相同。
- 基础版先验证 K210 与 STM32，再导入配套 ZIP。两个平台的两种版本分别以 C3 和 S3 为第一个目标，再使用另一颗芯片并重开首个工程。Mac 四份独立临时环境在禁网下运行，每个目标均使用 11 个库，检查了缓存清理、历史固件保留、重编译、缺失编译器恢复和无工程准备。两版均验证了代码补全和仿真包导出。
- Rust 的格式、Clippy、文档检查通过，工作区测试通过 561 项。Python 通过 56 项。Node 主测试通过 1,564 项、失败 0 项、跳过 4 项。两项仿真集成随后使用外部 CLI 和完整的测试缓存，以 `--nodu-only` 分别通过 22 项包内容检查与 18 项 RPC 检查。未运行外部 Studio 消费端。另两项同步测试需要独立的搭芯上游源码，本次没有设置 `DAXIN_SOURCE`。发行包内的搭芯模板已实际编译。

## 发布附件和公开下载

- [附件清单与公开验证](release-assets.json) 记录了 29 份附件的大小与 SHA-256。公开前比对了 GitHub 草稿和本地完整文件，按发行清单交叉检查了 12 份二进制和源码包。两个 ESP32 ZIP 均与配套基础版的内置索引逐条匹配，每包 303 个条目。逐条核验 Mac 的 409 份 Arduino、5 份 STM32 源码记录，以及 Windows 的 372 份 Arduino、5 份 STM32 源码记录。
- 公开后从匿名下载地址检查了全部 29 份文件。两个 Windows EXE 和两个 Mac DMG 均已重新完整下载并核对摘要。本次匿名检查对 22 份文件做了全量校验，另 7 份核对了总长度和前 16 KiB。Windows 的 ESP32 ZIP 从公开地址完整下载并核验 SHA-256。Windows 成品的下载、取消和重试在发布前使用本地响应模拟，离线导入与编译运行在实际安装目录。
- Mac 另用空白目录运行基础版成品后端的「下载并安装」操作，从公开地址完整下载 ESP32 ZIP，由应用按索引校验并安装。随后关闭网络，用该目录实际编译 C3 和 S3 的 Hello 工程。未替换下载逻辑或请求地址。

## 验收边界

本次覆盖本机软件和工作流，未使用实板、串口、驱动安装、烧录、探针调试或 DAPLink。应用安装包和源码附件请从[发布页](https://github.com/libai1024/nodu/releases/tag/v2.1.1)获取。使用与升级说明见[发行说明](../../../docs/releases/2.1.1.md)。
