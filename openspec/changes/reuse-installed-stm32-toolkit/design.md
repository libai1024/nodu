# Design

## Context

原生协调器在启动子进程之前，以内置清单摘要确定共享目录。旧逻辑先复制整个种子目录，再读文件计算摘要，最后用空状态表重新计算一次。工程选择用摘要，不记录物理安装地址。工作台的 selectedRoot 已优先采用已存在的同摘要副本。

## Goals / Non-Goals

- 新安装首次使用 STM32 时，直接读取打包工具，仍校验每个受管文件。已安装的同摘要目录优先，损坏的目录必须明确报错。不得覆盖、清理或修改应用资源。
- 保持握手、硬件互斥、调试、编辑租约和工作台选择记录不变。旧工具、开发用可变输入和其他应用无需修改。无新服务、下载或授权。

## Decisions

1. desktop/scripts/package-stm32.cjs 只在经过核验、重建清单的内置发行副本写入 builtinStorage 为 in-place。原始归档、开发包和第三方导入不获此特殊选择权。新字段参与清单摘要，旧版程序可忽略。
2. desktop/native/crates/nodu-coordinator/src/toolkit.rs 在运行时选择根目录。仅当当前候选为内置路径、清单明确标记且没有同摘要副本时才从安装目录运行。存在的替换目录必须通过校验，不允许损坏、歧义或链接导致回落。维修完成后原生子进程必须重新选择并验证，工程切换和回退仍由 coordinator.rs 控制。
3. 清单按同一份读取数据核验摘要并反序列化。对新包验证主机、路径、唯一性、文件类型、大小和 SHA-256，拒绝清单或成员链接。完整校验建立文件状态缓存，再次使用时核对清单、文件状态并重算变化内容。状态不能在清单或目录切换后复用。验证失败不能启动子进程。修复通过已有维护租约和受管目录完成。
4. 测试落在 nodu-coordinator 的模块测试、现有工程切换测试和桌面验收脚本。desktop/scripts/windows-installed-smoke.cjs 用独立空数据目录测安装后首次完整检查和两项 IDE 工程构建。比较临时安装副本和已发布的旧逻辑，记录原始字节与构建摘要。
5. 参考既有 swe-2-1-max 的 audit-embedded-and-coordinator 对锁范围、错误路径及多工具包切换的审阅。沿用 BeautifulRust 的 C-GOOD-ERR、C-CUSTOM-TYPE、C-DTOR-BLOCK 及 rust-port 行为特征测试，更新 PORTING.md 的差异记录。保持 Rust 为唯一操作协调者。

## Risks / Trade-offs

用户移走应用或过程中损坏文件时，原址调用会失败。需要从可用的同清单来源修复或重新安装。完整性检查防止误用已变化的资源，不能取代发布签名或保证不受并发篡改。旧版缓存继续占用空间，只有用户显式维护时才会改变。一次首次验证仍会读取全部文件。

## 接口兼容检查

desktop/scope-extension/src/node/nodu-toolkit-manager.ts 与工作台测试覆盖摘要和文件身份的一致性，保留原有修复入口。desktop/scope-extension/src/node/nodu-embedded-server.ts 只同步首次启动的注释。Rust 协调器在 src/coordinator.rs 完成替换工具检查后再关闭原有进程。验证失败的选择不改变活动目录。
