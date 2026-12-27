# Design

## Context

基础版 b030db2a 在隔离环境中重放了九种历史目录。缺失 createdAt 使排序报错，上次上传指针被截断时其关联目录可能被清理。增加文件、更改固件或更改目录收据后，原逻辑仍递归删除整个目录。实测两种安装交替使用时，同一芯片的 ELF 内容一致但每次编译都有独立的构建编号。这与 CLI 可变缓存、重启后的崩溃定位及 Rust 协调器按 buildId 校验的契约相符。

## Decisions

- 记录层仅改 desktop/scope-extension/src/node/nodu-arduino-records.ts 和 nodu-arduino-server.ts。先检查目录和小文件，再解析记录，按已发布格式核对工程、标识、字段、日期与摘要。缺损的上传指针阻止自动淘汰，设备记录读取给出明确失败。兼容已有的非 UUID 上传查询标识，但不据此删除历史。Rust 协调器仍独占实际设备操作。
- 淘汰前逐份核对收据和原有固件集合摘要，不递归清理，不删除陌生文件。保留历史构建的独立快照，避免通过硬链接改写另一条上传记录。自动整理出错不能影响刚发布的有效固件。每次只为超过保留范围的候选做内容核验。沿用已有的工程目录锁与 24 小时保护期。
- 存储统计只改 desktop/scope-extension/src/common/nodu-arduino-storage-protocol.ts、src/node/nodu-arduino-storage.ts 和 src/browser/nodu-arduino-storage.tsx。在已有遍历中记录 builds 与 projects 两个目录的字节，作为 retained 的子集传递，界面分别显示，不修改可回收缓存白名单。
- 在 .github/workflows/nodu-windows.yml 的扩展编译后单独执行离线历史测试，覆盖 Windows 文件系统和目录联接，不改发布条件与权限。
- 沿用以往 swe-2-1-max 审阅提出的构建输入与设备写入边界。此次仅修改 TypeScript、测试和文档，不迁移语言或引入 Rust 接口，C-GOOD-ERR、C-CUSTOM-TYPE、C-DTOR-BLOCK 和 rust-port 规则保持不变。

## Risks / Trade-offs

碰到来源不明的记录时可能额外保留一些历史目录。对当前工程的自动整理要在有效构建发布之后进行。避免丢失固件比清空所有剩余空间更重要。多个窗口共享 Arduino 工作目录，保留原跨进程保护，不承诺在所有文件系统对外部进程并发改写实现事务隔离。不访问实板和用户工程，不改变现有安装及公开发布。
