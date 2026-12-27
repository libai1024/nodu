# Design

## Context

复现条件见 proposal.md。随包 ALS 0.7.7-nodu.1 在 fullbuild 目录运行 CLI，复制 libraries.cache 到 build 目录后，再在 build 目录跳过库发现，重新生成 .ino.cpp 和 compile_commands.json。现有 CLI 1.5.1 首次调用已能直接生成两者。

## Goals / Non-Goals

减少普通独立 CLI 模式的重复工作。每个服务实例使用自己的临时路径，正常处理最新文档和取消。范围不含串口、固件、编译器版本、自动下载或上游仓库提交。

## Decisions

1. 在 `desktop/scope-extension/resources/arduino/language` 的 ALS 源码包中调整 `ls/builder.go` 的路径选择，增加 Go 回归用例。复查发现 `ls/compilation_database.go` 在编译数据库缺失时会 panic，且忽略写入失败，改为沿原有构建错误路径返回失败。独立 CLI 默认在最终目录执行完整库发现，随后执行原有路径规范化。保留 daemon 和显式跳过发现选项的两阶段初始化。全局关闭库发现无法识别新头文件，增加 clangd 线程也不能消除 CLI 调用。
2. 同目录提供精确补丁、归档和摘要，`desktop/scripts/build-arduino-language-server.cjs`、打包器和 `desktop/scope-extension/src/node/nodu-arduino-language.ts` 按构建身份匹配。未经识别的二进制保留保守同步。使用现有 Go 工具与模块副本离线构建，保留所有源码和许可。
3. `desktop/scripts/arduino-language.e2e.cjs` 通过真实协议检查每次成功初始化和结构重建的调用次数、库引用增删、UTF-16、悬停和重叠输入。不将单台主机的毫秒数设为硬门槛。

## Risks / Trade-offs

- 上一轮 swe-2-1-max 对 audit-embedded-and-coordinator 的审阅指出临时文件碰撞风险。沿用 ALS 的每实例独立工作目录，无跨项目共享。重建失败或取消后禁止将旧结果作为本次成功。
- 依照 BeautifulRust 的 C-GOOD-ERR、C-CUSTOM-TYPE、C-DTOR-BLOCK 保留错误与生命周期边界。无 Rust 跨语言移植，rust-port 不产生映射变更。

## Migration Plan

随应用替换独立 ALS 二进制及对应源码。回退时恢复成套版本、摘要和识别逻辑，用户工程无需迁移。

## Windows Integration

Windows 旧版输入会带入以前的语言程序。windows-release-inputs.py 只恢复未变更的媒体与独立资源，工作流构建当前服务和适配器，安装验收读取实际清单。arduino-clangd-launcher.c 通过 Windows 宽字符接口传入独立参数，windows-language-smoke.cjs 在含空格、中文的临时目录中验证启动及编译器允许的路径。

Windows 上的 `TestNoduDirtyInsertionStillUpdatesEveryLine` 暴露了新文件盘符与编辑器 URI 不一致时找不到源行的问题。对尚未写盘的文件，系统无法通过解析符号链接统一盘符。随包源码的 `sourcemapper/ino.go` 提供同一个盘符转换函数，`ls/ls.go` 和 `ls/ls_ide_to_clang.go` 在追踪编辑器文档和反向定位时复用它。仅处理 Windows 绝对路径的首个 ASCII 字母，保留其他部分的大小写。

在 `windows-installed-smoke.ps1` 内先测量固件编译后的空间，再运行 `arduino-language.e2e.cjs`。分别检查实际安装的服务器、启动器、clangd 和 CLI 路径。删除头文件后先等待本次重建的开始和结束事件，再检查诊断，避免在高负载下把仍在进行的重建判成错误。仍要求首次初始化及每次结构重建都只调用一次 CLI，超时或缺少诊断均失败。
