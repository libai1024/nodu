# Design

## Context

使用相同的 Mac 基础版，普通工程路径可以构建，中文带空格路径在依赖采集时失败。安装包内和升级后的副本行为相同。Ninja 报告的 72 个唯一编译依赖都存在。build.ninja 中的 `"-T…/验证 工程/…ld"` 让原正则表达式把空格之前的半截路径当作文件名。

## Goals / Non-Goals

既支持带空格的父目录，又保持不完整依赖不可使用的行为。只修复已执行的构建图中链接脚本参数的读取，不执行构建图内容，不解析任意 shell 命令，不自动修改工程、烧录或调试。

## Decisions

- `desktop/native/crates/nodu-embedded/src/inputs.rs` 负责解析 LINK_FLAGS 和单元测试。区分参数的引号、Ninja 转义和 GCC 传给链接器的参数。脚本和其他依赖仍经同一个 fingerprint 函数，保留链接脚本不在 Ninja 显式依赖中时的额外校验。遵循 C-GOOD-ERR、C-CUSTOM-TYPE、C-DTOR-BLOCK，沿用 Failure 和 Outcome，无 rust-port 跨语言迁移。
- `desktop/scripts/stm32-arm-smoke.cjs` 及配套测试覆盖从含空格的子目录创建两个工程、链接和检查构建记录。对照 swe-2-1-max 既有审阅中的输入边界和临时目录冲突，所有验收均在新工作目录中进行，保留缺失脚本拒绝和依赖改变失效检查。
- 不需要修改模板或项目版本。未验证的输入仍使构建记录失败。Windows 真实构建和 Mac 两种安装形式分开取证。

## Risks / Trade-offs

Ninja 文件、编译器命令行和链接器各自有转义规则。只处理生成的常见参数形式，不能把带引号的路径再次按空白拆开，也不能忽略找不到的脚本。用等长内容替换和移除脚本验证旧结果无法复用。
