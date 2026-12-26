# Nodu 的 STM32 工具包

## 目标与目录

Arm GNU 14.2.rel1 的运行库范围由 `stm32-arm-multilib.json` 管理。GCC 根据芯片描述与浮点参数选择目录。不能把缺失的库替换为另一目录下的同名文件。现有十份描述和四组补充参数覆盖 M0+、M3、M4 和 M7 的七个目录，应用到新增芯片前要重新跑链接检查。

- Windows 只在制作安装副本时排除清单中点名的目录。保留通用探测、C 和 C++ 头文件、目标库、GDB、来源信息和许可。原工具包不变。此副本用于 Nodu 支持的 MCU，其他目标请使用上游完整发行版。
- macOS 的开发和发行组装共用该目录清单。当前配套的是 C 运行库。旧包只含两种组合，须用固定输入重新制作。包版本相同也不代表文件相同。

## 在 Apple Silicon 上准备发行输入

进入 `desktop`，准备好 `stm32-release.lock.json` 中的原始下载和 `stm32-sdk.lock.json` 对应的 SDK。下列命令使用新的输出目录。SDK 来源可以是以前工具包中的 sdk 目录，每个文件都会复核。若由构建机预先准备好缓存的 sdk 子目录，可省略 `--sdk-source`。

```sh
work=$(mktemp -d)
python3 scripts/prepare-stm32-release.py --offline \
  --cache "$PINNED_DOWNLOADS" --sdk-source "$VERIFIED_SDK" \
  --work-dir "$work/build" --out "$work/toolkits/darwin-arm64"
node scripts/stm32-arm-smoke.cjs "$work/toolkits/darwin-arm64/arm-gnu"
export NODU_STM32_RELEASE_TOOLKITS="$work/toolkits"
```

完成原生程序、CLI 和 Electron 生产构建后，在同一终端运行 `node scripts/package-electron.cjs --arch arm64 --profile stm32`。完整 Arduino 版另需主机匹配、通过对应源码检查的资源。打包生成的源码索引随应用保留，实际发布还要交付与索引匹配的对应源码。重新签名后以包内的最终清单为准。

## 安装后首次使用

发行副本的 `toolkit.json` 可以声明 `builtinStorage: "in-place"`。Rust 协调器只对来自本机内置路径、身份和平台匹配的发行包启用该行为。它先验证清单和实际文件，再把只读目录交给后端。应用目录不写入工程、缓存和修复文件。

同摘要的已安装修复副本优先。损坏、链接跳转或摘要不一致会报告错误。修复须经现有维护租约。工程固定的其他版本、开发工具和无标记旧包仍走原有路径。升级不会删除历史目录，已有工作区占用可能更高。

快速检查会比对目录、清单与文件状态。需要直接核对内容时使用完整检查，特别是怀疑有文件在保留元数据的情况下被改写时。完整检查成功后才更新历史记录。

## 离线验收

在空白测试目录设置独立的 `NODU_DACIR_HOME`、`NODU_EMBEDDED_HOME`、`NODU_PROFILE_DIR`、`NODU_ARDUINO_HOME` 和 `NODU_PROJECTS_DIR`。成品验收应取消指向开发机二进制或工具包的环境覆盖。

- `node --test scripts/package-stm32.test.cjs scripts/stm32-arm-multilib.test.cjs scripts/stm32-debug-offline.test.cjs` 与 `python3 scripts/test-stm32-release.py` 检查复制、拒绝错误库、来源与离线调试。
- `stm32-arm-smoke.cjs` 从实际芯片描述取参数，用 GCC 查询库路径、检查链接映射、用 GDB 读 ELF，再生成 BIN。成品测试把 F103C8 和 F407ZG 两个独立工程放在带空格的目录，核实带引号的链接参数、构建凭据中的依赖摘要和固件。Windows 还执行 G++ 检查。跨主机上游库可能有差异，应分别和同主机完整工具包对照。
- GitHub Windows 工作流的 `verify-only` 用两种已安装的应用分别检查首次使用、完整和快速校验以及 F103C8、F407ZG 工程的构建凭据。统计共享工具目录、安装目录及测试数据的逻辑长度。STM32 和 ESP32 使用独立目录，不能将两项的总量直接相加。

以上步骤不连接调试器、不烧录。硬件与驱动需要单独验收。

## STM32F103C8 模板内存表

搭芯目录适配器在独立的构建目录初始化 `CMAKE_EXE_LINKER_FLAGS_INIT=-Wl,--print-memory-usage`。GNU ld 的输出由原有构建服务解析，记录 Flash 和 RAM 的容量、用量与比例。重新打开已有搭芯工程时，旧配置会在下一次构建刷新。用户工程里的 CMake 文件、工程清单、工具链文件和配方摘要不变。普通外部 CMake 工程和 HAL 72 MHz 联动工程保留原参数。

`inspectF103Templates` 在临时目录用成品服务新建全部六个 F103C8 模板，模拟已保存的编辑器心跳，各构建两次。检查 64 KiB Flash、20 KiB RAM 的读数、固件一致性和构建输入摘要。搭芯的 ESP8266 示例由 STM32 编译，不依赖 ESP32 工具包。Windows 成品检查在既有两个工程的空间测量之后运行此项，避免将六份示例计入初次编译占用。
