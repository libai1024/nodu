# Nodu 基础版和 ESP32 可选包验收

同一份源码 `b030db2a55052c7f809589fdafbbe5c65b72ae46` 用于 Apple Silicon 和 Windows x64，内部版本 2.1.0。此次验收未发布新版本、上传正式附件或更改公开下载页。基础版随程序提供 K210 和 STM32 工具，首次启动无需下载 ESP32。要使用 ESP32-C3 或 S3，添加与平台、内容和应用版本匹配的一个资源包。离线教室也可一次分发完整离线版。

后续验收发现旧构建记录缺少日期时保存可能失败，上次上传记录损坏时旧固件可能提前淘汰。安装请优先选择完成[构建历史保护](../protect-arduino-build-history/verification.md)的版本。

## 选择安装方式

- 只使用 K210 或 STM32 时，Windows 基础版下载 484.84 MB，初装 1.400 GB。与 [公开的旧版数据](public-release-read.json) 相比，首次少下载 986.50 MB，初装少占 1.656 GB。其中 Arm GNU、STM32 SDK 及配套文件合计 746.71 MB。
- Windows 的 ESP32 资源 ZIP 为 826.54 MB，导入后的保留量为 878.58 MB。Mac 对应 ZIP 为 753.54 MB，保留量为 886.83 MB。ZIP 无需手动解压。首次准备编译器和 SDK 时还需要额外工作空间。
- 选择设置中的 Arduino 存储。当前验证包请用“选择文件…”导入本地 ZIP。正式配对附件上线后可用“下载并安装…”。导入不提前展开两套编译器。已经安装且内容一致的资源可跨应用升级复用。连接 K210 时板端需有兼容的 MaixPy v1。
- 如果确定要使用 ESP32，Windows 基础版和可选 ZIP 合计下载 1,311.38 MB，与完整离线版 1,314.37 MB 接近。只用 K210 或 STM32 的用户可以省去整个 ESP32 包。

## Windows x64

| 项目 | 基础版 | 完整离线版 |
| --- | ---: | ---: |
| 单文件 EXE | 484.8 MB | 1,314.4 MB |
| 初装 | 1.400 GB | 2.374 GB |
| 单独编译两个 STM32 示例后 | 1.485 GB | 2.459 GB |
| ESP32 可选 ZIP | 826.5 MB | 已包含 |
| 添加资源后，尚未编译 | 2.278 GB | 2.374 GB |
| 仅编译 C3 | 3.620 GB | 3.716 GB |
| 仅编译 S3 | 3.483 GB | 3.578 GB |
| 先 C3 后 S3 | 4.565 GB | 4.661 GB |
| 先 S3 后 C3 | 4.565 GB | 4.661 GB |

[GitHub Actions 任务](https://github.com/libai1024/nodu/actions/runs/52004180188) 使用验证分支和 verify-only。原生构建、更新失败后 CLI 离线重试、两个单文件安装器的实际安装和编译均通过。使用 /NO_DRIVERS。未进入草稿发布，仅保留七份 JSON，未留存新 EXE，详见[运行记录](actions-run.json)。[基础版](windows-x64-base.json)、[完整离线版](windows-x64-offline.json)、[编辑服务](windows-x64-language.json)、[独立重新生成 ESP32 包](windows-x64-rebuild.json) 分别可核对。

## Apple Silicon

| 项目 | 基础版 | 完整离线版 |
| --- | ---: | ---: |
| 应用 ZIP | 406.9 MB | 1,164.3 MB |
| DMG | 477.1 MB | 1,256.7 MB |
| 初装 | 1.147 GB | 2.146 GB |
| 单独编译两个 STM32 示例后 | 1.252 GB | 2.252 GB |
| ESP32 可选 ZIP | 753.5 MB | 已包含 |
| 添加资源后，尚未编译 | 2.034 GB | 2.146 GB |
| 仅编译 C3 | 3.371 GB | 3.483 GB |
| 仅编译 S3 | 3.124 GB | 3.236 GB |
| 先 C3 后 S3 | 4.204 GB | 4.317 GB |
| 先 S3 后 C3 | 4.213 GB | 4.325 GB |

应用和工作区使用普通文件逻辑长度，按十进制计算。初装不计另存的安装器。两个 STM32 示例、先 C3 和先 S3 是独立场景，包含各自工作目录。额外保存的原始 ZIP、旧应用、临时空间和历史缓存另计。实际磁盘分配会受文件系统影响。[安装组成](macos-arm64-installation.json) 将两种应用分别归类。只读挂载的 [基础 DMG](macos-arm64-base-image.json) 与 [完整 DMG](macos-arm64-full-image.json) 均与相应应用 ZIP 的文件内容一致，均通过严格签名核对。仅使用本地临时签名，未经 Apple Developer ID 签名和公证。

## 六个 F103C8 工程

表格中的值按字节记录，容量为 65,536 字节 Flash、20,480 字节 RAM。每种安装均模拟已保存的编辑器，在含空格的路径连续构建每个模板两次。两次的固件摘要、内存数字必须一致。测试不访问开发板。ESP8266 为 STM32 外设示例。

| F103C8 模板 | Windows Flash | Windows RAM | Mac Flash | Mac RAM |
| --- | ---: | ---: | ---: | ---: |
| 默认项目 | 2628 | 2576 | 2628 | 2576 |
| Hello World | 8192 | 3080 | 8192 | 3080 |
| 联动 HAL 72 MHz | 8220 | 3080 | 8220 | 3080 |
| 搭芯温湿度 OLED | 20324 | 3920 | 20324 | 3920 |
| 搭芯仓库温湿度 | 21636 | 4528 | 21636 | 4528 |
| 搭芯 ESP8266 | 11348 | 6168 | 11348 | 6168 |

- [基础版模板](macos-arm64-base-templates.json) 与 [完整离线版模板](macos-arm64-full-templates.json) 均显示六项板端内存数据。Mac 六份固件 BIN 与 [旧成品对照](../retry-rolled-back-updates-offline/macos-arm64-base-templates.json) 逐字节相同。两种主机有 4 份模板固件摘要相同。两平台各以本机的工具链和重复构建为准。
- [配置对照实验](cmake-experiment.json) 使用同一组经校验的搭芯工程，确认增加 GNU ld 输出后生成相同 BIN。[旧工程回归](old-projects.json) 仅在隔离环境切换新原生程序，原来的三个工作区重新配置后显示用量，连续两次构建相同，18 项文件核对未见改写。未修改用户工程、配方白名单或其他外部工程的参数。
- 另以原始 SDK 为基准核对 14 个 Arm 配置。F103C8 和 F407ZG 实际构建与输入校验通过。使用安装目录中的工具链，未另建共享工具链副本。K210 验证空项目、Hello 示例和设备工具帮助命令，未实测串口或板端运行。

## ESP32 资源与应用升级

[共用工作目录的安装切换](macos-arm64-switch-profile.json)在同一台 Mac 上，从完整离线版编译 C3，改用基础版打开现有工程。未导入时提示缺少匹配包，保留源文件和既有固件。只导入一次后编译 C3、S3 并来回切换，两个芯片的编译器和 SDK 均未被替换，同一芯片的固件摘要保持一致。此处验证同一构建的两种安装。

- [基础版离线测试](macos-arm64-offline.json) 与 [完整离线版](macos-arm64-offline-full.json) 覆盖两种芯片顺序、重开、编译、编辑、修复与缓存清理。[外部工具](macos-arm64-external.json) 可继续使用。[跨包复用](macos-arm64-reuse.json) 记录资源未变时的行为。
- [真实 GitHub 读取](public-release-read.json) 确认公开的 v2.1.0 没有对应的 Mac 资源包，应用收到 404 后提示改用本地文件。[受控下载](macos-arm64-download.json) 使用实际 ZIP 和受控响应流验证跳转、取消、校验与重试。不能据此认定公开渠道已经上线。
- [增量升级](after.json) 使用临时签名和本机回环源，在隔离安装副本上模拟 2.1.0 到 2.1.10 的小范围更新。基础版和完整离线版分别只取 4,873 和 374 字节的补丁，未重新下载工具数据块，工程和权限保留。此大小仅适用于本次版本与清单变化。[同卷回滚](macos-arm64-rollback.json)、[跨卷回滚](macos-arm64-cross-volume.json) 和 [exFAT 文件系统](macos-arm64-volume-tests.json) 均支持本次故障后的离线重试。[升级后编译](macos-arm64-post-update.json) 与 [相同内容重新导入](macos-arm64-reimport.json) 单独验收。
- [回归结果](regression.json) 包含 1,556 项桌面测试、561 项 Rust 测试和 56 项 Python 测试通过。桌面批次另有四项条件跳过，其中两个仿真入口已用 [40 个独立用例](macos-arm64-simulation.json) 另测，另两个上游同步用例缺少独立的搭芯源仓库输入。未执行驱动安装、实板烧录、ST-LINK、DAPLink 或物理调试。
