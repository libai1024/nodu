# Design

## Context

桌面在启动后自动检查更新，CLI 与 Electron 都传入同一类系统架构参数。此前生成同一平台与版本的两种更新时，latest、manifest 和 patch 使用完全相同的路径。完整离线版资源在更新扫描范围内，不能仅在安装器层区分这两个变体。

## Goals / Non-Goals

同一 URL 可同时服务基础版和旧式安装。基础版只接受对应签名清单。不修改原签名算法、公钥、安装器、设备或用户数据。无脚本自动向公共服务器写入。原生更新器调用端继续接受原平台参数。

## Decisions

1. desktop/native/crates/nodu-updater/src/profile.rs 与 lib.rs 负责读取有大小限制的受管元数据、识别基础版与保留旧式安装路径。复用受约束的路径函数和 UpdateError。按既有 swe-2-1-max 对符号链接越界及临时目录冲突的审查，拒绝链接指向的身份记录，不跟随用户路径。不引入 unsafe、裸布尔行为参数、阻塞式析构或跨语言移植，遵守 BeautifulRust C-GOOD-ERR、C-CUSTOM-TYPE、C-DTOR-BLOCK 与 rust-port。
2. 同目录 repo.rs、stager.rs、applier.rs 统一平台身份。使用现有签名平台字段区分基础版，无须改变已有结构。旧更新保留主机标识。基础版标识在主机名后加 `-base`。禁止从默认更新源回退。拒绝交叉生成与应用，测试只使用临时目录、回环服务器和一次性测试密钥。
3. desktop/scripts/build-update-release.cjs 与相关测试核对生成路径，检查两个更新源共存。desktop/scripts/arduino-release.md 记录旧版兼容方式及发布前检查。应用的命令行、触发时机和用户工作目录不变。

## Risks / Trade-offs

新基础版发布时必须提供匹配的索引。只有完整版索引时基础版将找不到可用的更新。旧版未标注类型的安装保持兼容，旧客户端不会选中新的基础版更新。
