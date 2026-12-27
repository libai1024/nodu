# Design

## Context

Windows 2.1.0 的 Core 安装描述同时包含 esp-rv32、esp-x32 和两套芯片库。原服务用固定的 C3 临时工程判断所有目标是否可用。CLI 按平台的工具声明解析依赖，只省略归档会触发失败或联网尝试。旧安装与现有完整包需要继续兼容。

## Goals / Non-Goals

先从固定版本的发行信息推导可用组件，在隔离环境里证明 CLI 编译、重启、反向切换和故障恢复。保留归档回收与正式打包校验。非受管环境沿用原逻辑。范围不含实板、升级正式版本、删除既有解压工具或大范围替换 CLI。

## Decisions

1. 在 `desktop/scope-extension/src/node/nodu-arduino-*.ts` 中由独立目标规划模块核对原始清单、固定 Core 和主机组件。只派生受管目录的依赖声明。原件、用户工程和源索引保持可验证。记录已验证目标与默认引导状态，补装时优先复用已验证的公共工具。缺乏分组信息的兼容包保留既有模式。
2. 同目录的 server、offline、environment-cache、simulation-package 和 language 负责一致的选择、准备、修复、输出及依赖证据。临时引导工程跟随已验证芯片。互斥范围覆盖变更安装状态的过程，支持中断重试，避免旧请求对不同目标误报成功。
3. `desktop/scripts` 的归档检查、离线验收、Windows 安装验收及 `.github/workflows/nodu-windows.yml` 负责独立测量与可重复的验证模式。对比冷启动的两个方向，不从压缩文件大小推算用户最终占用。测试只在隔离目录操作，不使用实板。
4. Windows 的 `package_index.json` 收录了上游完整的 RISC-V 和 Xtensa 编译器。CLI 1.5.1 在 `commands/instances.go` 中先加载默认索引，再合并 `installed.json`。`internal/arduino/cores/packageindex/index.go` 的 `extractAndMergeFlavours` 会保留同版本同主机最先遇到的归档。对照 2.1.0 清单与 Windows 实测，文件名相同的 Xtensa 下载从 188,253,759 增至 413,859,845 字节，旧版报告只有目录总量，不能把全部差额归因于下载清理。受管工具规划器只给清单内已确认大小与摘要的两种裁剪编译器分配版本 `2601.0.0-nodu.1`，同时更新工具和依赖引用。官方索引、签名、上游版本记录、工程、未裁剪的资源和用户下载原件均不更改。修复、地址定位、仿真和安装证据使用一致的本地版本。
5. `desktop/scripts/windows-installed-smoke.ps1` 在一次性 Windows runner 上对两个独立的 CLI 路径及应用设置出站阻止规则，HTTP 和 HTTPS 指向关闭的本机端口。最终检查签名索引与编译器目录。安装目录按组件统计，后续各阶段只测 Data，用户目录和临时路径不会写入体积报告。`verify-arduino-simulation.py` 在 macOS 的离线验收进程内独立读取 ZIP、重算摘要、重建分段镜像，不会执行固件。

6. 两项历史仿真导出集成用例默认要求外部 Studio。增加显式 `--nodu-only`，只检验 Nodu 编译、导出、依赖与连接生命周期。单独记录验证范围，外部接收端测试保留。独占创建证据目录，避免失败退出时覆盖上次结果。测试使用独立的外部 CLI 和含归档的双目标种子，另有受管目录断网验收覆盖清理后的导出。

## Risks / Trade-offs

- 沿用既有 swe-2-1-max 协调器审计对临时文件碰撞及重复操作的发现，采用独占写入、原子替换和安装互斥，不改变硬件租约。遵守 BeautifulRust 的 C-GOOD-ERR、C-CUSTOM-TYPE、C-DTOR-BLOCK。未移植 Rust，无 rust-port 映射。
- 同一 Core 的工具集合变化可能影响导出证据。对变更中的材料执行摘要核对，测试切换后已有工程与仿真。准备失败需要维持可恢复状态。
- 完整开发包、裁剪版发行包分别验收。Windows 安装结果只引用实际运行证据。
- 为保留旧工具和未知内容，不删除原有版本的解压目录。旧 Windows 工作区第一次切换到新标识可能同时保留两版编译器。自动回收只处理与清单及原件完全相符的下载副本。首次安装数据不能代表已有工作区的迁移结果。
