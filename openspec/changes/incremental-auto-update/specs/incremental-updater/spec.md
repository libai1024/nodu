# Spec Delta

## Purpose

定义 Nodu 桌面与命令行工具的分层增量更新契约：通过离线密码学签名清单、未变更工具链零下载跳过、文件级二进制差分合成、纯前端免重启热刷新以及跨平台进程外原子事务替换与失败自动回滚，在无需商业代码签名证书及保留用户便携数据目录的前提下实现安全可靠的秒级增量升级。

## ADDED Requirements

### Requirement: Cryptographically Signed Update Metadata and Downgrade Prevention
更新系统 MUST 在解析任何远端版本索引、文件清单或差分包前验证内置离线公钥对应的数字签名，校验目标平台与架构匹配性，并在默认更新流程中拒绝版本号不高于当前已安装版本的降级或重放清单。

#### Scenario: Tampered manifest or invalid signature is rejected before staging
- **WHEN** 远端返回的最新索引或目标版本清单缺少有效离线签名，或文件内容与签名摘要不一致
- **THEN** 更新器立即中止流程、清理临时下载字节并返回签名校验错误，绝不写入应用安装目录

#### Scenario: Older or equal target version is ignored or refused by default
- **WHEN** 远端声明的目标版本低于或等于当前运行版本且用户未显式指定受控回退模式
- **THEN** 更新检查报告当前已是最新版本，不触发任何补丁下载或替换操作

### Requirement: Content-Addressed Unchanged File Skipping and Binary Delta Reconstruction
更新系统 MUST 按文件级内容摘要比对本地安装树与目标版本清单，对哈希未变的工具链、语言服务与运行时文件执行零字节跳过；对存在直达差分包的变更文件基于本地旧文件合成新文件并严格核验目标 `SHA-256`；对跨多版本无直达差分包或差分基线不匹配的文件自动回退拉取对应的受校验完整文件块。

#### Scenario: Small UI text update downloads only a multi-kilobyte delta patch
- **WHEN** 新版本仅修改前端界面文案或样式且离线工具链、语言服务器与原生侧车文件摘要保持不变
- **THEN** 更新器跳过全部未变文件，仅下载并合成前端变更文件的差分补丁，且合成后文件摘要与目标清单严格一致

#### Scenario: Multi-version jump falls back cleanly to changed file blobs
- **WHEN** 客户端从较早版本跨多个中间版本升级至最新版且服务端未提供该起止版本对的直达差分包
- **THEN** 更新器自动仅下载与本地摘要不同的变更文件块并保留所有未变工具链文件完成暂存校验

### Requirement: Path Containment and Archive Extraction Safety
更新系统 MUST 拒绝任何包含绝对路径、`..` 上级目录跳转、安装根目录外符号链接逃逸、超限单文件体积或未声明删除越界路径的清单与补丁条目，且在 Windows 便携安装模式下 MUST 完整保护用户 `Data` 目录及外部工程目录不被修改或清理。

#### Scenario: Manifest entry attempting path traversal fails closed
- **WHEN** 清单或补丁包中任一条目包含 `..` 路径段或解析后逃逸出应用受管根目录
- **THEN** 更新器在暂存阶段即整体拒绝该更新包，不向应用目录执行任何替换或删除

#### Scenario: Windows portable upgrade preserves sibling Data directory
- **WHEN** Windows 便携目录（如 `D:\Nodu`）执行增量更新并清理旧版废弃应用文件
- **THEN** 同级或受保护的 `Data` 用户配置、缓存与工程目录保持完整无损

### Requirement: Dual-Mode Atomic Application With Frontend Hot-Reload and Rollback
更新系统 MUST 根据变更范围自动判定应用策略：当变更集仅限于纯前端静态与渲染bundle且后端及原生侧车摘要未变时，支持以新文件节点原子替换后直接热刷新界面而不中断活动硬件会话；当变更涉及后端、原生二进制或运行时文件时，MUST 通过独立进程外替换器在主进程退出后执行带备份的事务替换、在 macOS 无商业签名环境下重签新文件节点，并在任一步骤失败时自动回滚至升级前完整可用状态。

#### Scenario: Frontend-only change applies via window reload without dropping hardware sessions
- **WHEN** 已暂存通过校验的更新仅包含前端渲染资源变更且用户在桌面工作台触发立即刷新生效
- **THEN** 前端资源通过新文件节点原子落盘并重载界面窗口，后台协调守护进程与活动串口或观测连接保持不断开

#### Scenario: Mid-swap failure during out-of-process update restores previous version
- **WHEN** 进程外替换器在移动新版本文件或执行平台签名校验时遭遇权限不足或 I/O 错误
- **THEN** 替换器自动将备份目录中的旧版文件完整还原至原路径并记录失败诊断状态，确保应用仍可正常启动

### Requirement: Non-Intrusive Desktop Update Controls Respecting Minimal Mode
桌面端 MUST 在后台静默完成版本检查与增量暂存而不弹出遮挡编码区的模态对话框，在启动器与偏好设置面板展示当前版本、检查状态、待生效补丁体积及一键生效入口，且在硬件烧写或停核调试进行期间禁止触发应用退出重启。

#### Scenario: Minimal mode coding session receives silent background staging without modal interruption
- **WHEN** 用户处于极简模式编写代码或运行编译烧录期间后台检测到新版本并完成增量暂存
- **THEN** 编辑器主区不弹出任何打断焦点的弹窗，仅在设置入口与启动器版本区呈现低干扰待生效提示
