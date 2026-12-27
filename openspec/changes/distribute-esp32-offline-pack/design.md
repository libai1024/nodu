# Design

## Context

Windows 2.1.0 完整发行中受管离线目录含 14 份已压缩归档及大量许可、Core、索引文件。程序安装目录可以只读，Data/arduino 是原有的可写受管目录。安装器已有完整性检查、独立注册表项及保留 Data 的卸载约定。

## Goals / Non-Goals

**Goals** 保留原完整发行和来源证明，降低 STM32 用户的首次下载量，提供离线补装及失败恢复。

**Non-Goals** 不改变既有 MCU 功能或 GDB 和 Theia 的边界，不自动下载、运行外部安装脚本、升级线上版本或修改正在使用的其他安装。

## Decisions

1. desktop/scripts 的 windows-esp32-pack.py、windows-archive.py、package-windows-installer.cjs 和 windows-extract.ps1 负责从已验证目录制作基础版和标准 ZIP。基础包固定版本、主机、整包及清单摘要、每条归档的存储偏移。ZIP 内直接存放不可再压缩的原始文件，偏移由生成器从写入结果复核。导入端只读取固定范围，不解析用户 ZIP 的目录或文件名，不需要新增解压依赖。基础安装使用独立默认目录及卸载标识。
2. desktop/scope-extension/src/node 的 nodu-arduino-pack、offline、storage、server、toolchain、simulation-package 统一定位已校验的归档。只在受管目录下暂存，逐份核对摘要后原子发布。错误时保持旧包，成功后可删除用户自己下载的 ZIP。不得由客户端提供目标目录或摘要。
3. src/common 存储协议与 src/browser 设置页复用现有 Theia 文件选择和操作取消。test 和 desktop/scripts 的隔离验收覆盖本地模拟、真实发行资源、缺包及错误包、Windows 安装与离线编译。测试分支只保留体积和验收证明，正式发行需原发布入口。

4. 实测 NSIS 直接嵌入 31,000 多条卸载命令会增加约 10 MB，同时使内嵌 ZIP 的末尾距离安装包文件末尾过远。改由 package-windows-installer.cjs 生成压缩的发行文件清单，在卸载器中固定其摘要。windows-uninstall.ps1 先校验清单和目录重定向，再逐项移除发行文件，保留用户新增内容和 Data。安装拒绝卷根目录。

5. 首次工程检查区分缺少可选包与资源损坏，前者返回带缺包提示的工程，后者保持失败。nodu-arduino-device、nodu-arduino-model 与 scope-workbench 连接到同一设置入口。导入仅移除缺包提示，按需准备才使对应工程补全生效。现有 project-menu 测试夹具同步覆盖 previewSketch 和导入副本。

6. 安装与卸载共用 `windows-uninstall.ps1` 中的清单校验，模式参数必填。安装使用 NSIS 临时区的清单，先检查路径、安装标记、同名文件、类型冲突与重定向，再写入应用载荷。卸载使用安装器固定的清单摘要，只处理确属发行包的文件与空目录。两种模式不进入 Data 及清单以外的目录。使用 `windows-installer-smoke.cjs` 在临时中文目录执行安装、阻止不同类型覆盖、同类型升级、卸载与重装。

## Risks / Trade-offs

- 遵循 swe-2-1-max 的 audit-embedded-and-coordinator 第 3 项，使用随机暂存路径、互斥和失败清理。与现有完整包共用工具链版本和原始内容，避免更新后误用旧离线包。
- 保留元数据、语言服务及驱动占用一定空间，可避免导入后重新部署应用。文件逻辑大小、网络下载大小与安装临时空间分开记录。
- 遵守 BeautifulRust 的 C-GOOD-ERR、C-CUSTOM-TYPE、C-DTOR-BLOCK。未进行 Rust 移植，rust-port 无新增映射。
