# Design

## Context

两个真实 Mac 安装的隔离副本执行升级。应用内容更新成功，随后 `codesign --verify --deep --strict` 报告新增回执和缺失的回滚文件，外层主程序原有的两项执行权限消失。两套补丁均未下载单独的资源。基于此复现增加签名完成后的验收。

## Goals / Non-Goals

让检查、暂存、应用、写回执及重启后的签名保持有效。保留现有 HTTP、Ed25519、CLI 参数与外部信任根，不接触正式密钥或用户安装。支持现有临时签名，不能用本地签名替换正式签名。

## Decisions

- desktop/native/crates/nodu-updater/src 下的安装路径模块、lib.rs、stager.rs、applier.rs、main.rs、paths.rs 管理位置、校验和签名。仅对 Mac 的真实应用布局将状态放在应用包同级的 `.nodu-update/<应用文件名>.state`，保证回滚和替换同卷。检查路径边界、单独保护每个应用名，拒绝重定向、交叉安装与包内暂存。普通目录使用原有位置。
- 应用前核对实际签名和目标路径，严格限制在 Nodu 自身。按现有事务日志备份主程序和签名目录，只对外层重新临时签名，保留已有的执行权限和标志。系统复核失败进入回滚。参考 swe-2-1-max 对路径越界、临时目录冲突的既有审查，使用独立目录、受约束的输入和已验证的根。错误沿用 UpdateError，保持 C-GOOD-ERR、C-CUSTOM-TYPE、C-DTOR-BLOCK，不移植签名工具，rust-port 无变化。
- desktop/scope-extension/src/node/cli/updater-runner.ts 与现有更新测试负责自动查找及显式指定计划。用新旧临时目录、不同应用、损坏签名、错误重定向和更新后再次启动的场景验证。

## Risks / Trade-offs

应用同级目录需要写权限。遇到只读卷或无法更新的签名类型时安全失败，不申请额外系统权限。应用名或位置变化需要重新暂存。早期包内暂存计划不跨安装迁移。
