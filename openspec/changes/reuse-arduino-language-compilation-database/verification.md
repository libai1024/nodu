# Verification

2026-12-26，Apple Silicon。通过 sandbox-exec 拒绝外部网络，使用隔离的 NODU_ARDUINO_HOME、CLI 1.5.1、Core 3.3.12 和 clangd 21.1.8，真实启动随包二进制。有线设备和外部仿真器不参与。

## 交替对照

使用同一份离线环境，分别运行正式构建的 0.7.7-nodu.1 与 0.7.7-nodu.2，顺序为旧、新、新、旧、新、旧、旧、新。每轮启动新的服务进程，依次测试 C3 和 S3。整份替换从发出编辑请求计时，直到悬停返回正确位置。每轮每个目标均获得 91 个补全项，初始错误为零，未保存诊断在第 11 行，全量替换后悬停在第 7 行。二进制摘要、各轮读数和另三组编辑结果见 [macos-arm64-language.json](macos-arm64-language.json)。

| 目标及编辑 | 原版中位数（毫秒） | 新版中位数（毫秒） | 每版轮数 |
| --- | ---: | ---: | ---: |
| C3 整份替换 | 12,619.5 | 7,078 | 4 |
| S3 整份替换 | 12,954 | 7,250.5 | 4 |
| C3 函数体多行编辑 | 37 | 37 | 4 |
| S3 函数体多行编辑 | 38 | 39.5 | 4 |

整份替换的等待时间中位数分别缩短 43.9% 和 44.0%。函数体内增量编辑无明显改善。结果只适用于本机的这组工程和编辑序列，未测量桌面绘制延迟、首次打开工程或固件编译速度。

## 回归

使用 Go 1.24.1 从两份独立解压的源码和空编译缓存分别运行全套 Go 与 vendored textedits 测试及离线构建，产物与项目构建脚本的 macOS ARM64 产物逐字节一致。SHA-256 为 `88308682887f884122a4a17f649bc13bcab1f003a0ad1f27743953df28c325b5`。另已交叉编译 macOS x64，未在 Intel 硬件运行。扩展 Arduino 测试 191 项通过，另有两项依赖外部 Studio 的测试跳过。打包签名后清单刷新测试通过。

以下各命令在已准备好的临时工具目录各执行一次，每条命令分别测 C3 和 S3。使用真实服务器、clangd、CLI 和适配器中间件。测试客户端经脚本驱动，无桌面窗口操作。

```sh
node desktop/scripts/arduino-language.e2e.cjs --middleware --incremental --check-libraries
node desktop/scripts/arduino-language.e2e.cjs --middleware --gui-sequence
node desktop/scripts/arduino-language.e2e.cjs --middleware --edge-only
```

- 两目标每次初始化各一次库发现，三次结构修改各一次。新增 DHT 头文件后可跳转到 DHT.h，移除后第 3 行出现类型诊断。正文多行编辑悬停为 40 和 42 毫秒。
- 回车后 C3 和 S3 的响应分别为 41 和 50 毫秒，粘贴分别为 43 和 44 毫秒。重建期间撤销重做的最终位置正确。行尾无换行、同一行表情符号、中文连续编辑、撤销后悬停、未保存诊断及原始源码映射通过。

## Windows 安装后语言服务

2026-12-26 [GitHub Windows x64 实测](https://github.com/libai1024/nodu/actions/runs/51957491798)，验证提交 `de7fb24bfa848636fef172aa366afbbbaf2f3ca2`，VERSION 为 2.1.0。本次仅验证，未创建或更新发行版。摘要与逐目标结果见 [windows-x64-language.json](windows-x64-language.json)。

- Windows 原生编译并运行 Go 回归和启动器参数测试。在安装后的两种版本核验语言服务源码、补丁、ALS、clangd、启动器与工具清单。安装的 ALS 版本为 0.7.7-nodu.2，SHA-256 为 `6e33b52c3cb54c82bbecc5db62b7117ba39db1fffbb333e4d91a44af64ec0ccb`，与 macOS 上从同一份源码交叉编译的 Windows 二进制逐字节一致。
- 从基础版真实导入离线包后，在含空格和中文的路径进行中间件验收。核对启动的 ALS、CLI、clangd 和启动器都来自安装目录及其 Data。C3 和 S3 各返回 91、91 个补全项，初始错误均为 0。验证定义跳转、未保存诊断、整份替换和中文连续编辑。
- 两目标均在初始化时发现依赖一次，三次结构改动各一次。增加 DHT 头文件后可跳转，移除后第 3 行得到预期诊断。实际使用已安装的工具二进制，驱动来自测试脚本，未操作桌面窗口。Windows 只测了新版，未拿跨系统耗时估计提速。
