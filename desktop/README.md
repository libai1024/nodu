# Nodu 开发入口

[产品说明](../README.md) · [当前版本](../VERSION) · [文档导航](../docs/README.md)

嵌入式开发工作台与命令行工具链提供在线调试、不停机 SWD 实时观测与显存镜像、RTT 双向通道、声明式第三方库与构建钩子、Flash 末尾保留区、体积报告、中文字模生成、主机单测、Keil 导入与共用维护、外设接线、交付验收、工具包管理和 OneNET/MQTT 联调。使用说明见[开发工作台](../docs/embedded-workbench.md)、[`nodu` 命令行与 MCP](../docs/cli.md)及[`nodu.json` 参考](../docs/nodu-json.md)。

本目录是应用源码。安装包使用者不需要安装以下开发依赖。已安装版本的架构、签名和实测范围以对应 Release 为准。

## 环境

- Node.js **24.x** 与 npm，启动器会检查 Node 主版本。
- Python 3、Git、Rust / rustup。
- macOS：Xcode Command Line Tools，媒体构建需要可用的 `clang`、`make` 等系统开发工具。默认原生构建生成 Apple Silicon 与 Intel 两个架构；Apple Silicon 上执行 x64 构建工具时需要 Rosetta。
- Windows：x64 Node、MSVC C++ 构建工具和 Windows SDK。在 Windows 本机执行 Windows 打包，不使用 macOS 产物替代。

Rust 版本在 [native/rust-toolchain.toml](native/rust-toolchain.toml) 中固定。图像 WASM 的 `wasm-bindgen-cli` 必须与 [native/Cargo.lock](native/Cargo.lock) 完全匹配，当前为 `0.2.129`。

macOS 初次准备，在本目录执行：

```sh
npm ci
npm exec -- install-electron
cd native
rustup show
rustup target add aarch64-apple-darwin x86_64-apple-darwin wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.129 --locked
cd ..
```

Windows 使用 `x86_64-pc-windows-msvc` 与 `wasm32-unknown-unknown`，不要使用 Apple 目标作为替代。

## 构建与启动

```sh
npm run build:electron
npm run start:electron
```

完整构建生成 Rust 侧车、媒体组件、图像 WASM、固定版本 clangd 插件、单文件 CLI（`npm run build:cli` → `scope-extension/resources/cli/nodu-cli.cjs`）与 Electron 应用。首次构建可能下载较大的依赖或源码归档，缓存仍需通过摘要校验。不指定项目时进入工作台；也可传入自己的项目：

```sh
npm run start:electron -- /absolute/path/to/project
```

仅修改扩展或命令行代码时，可单独编译并打包 CLI：

```sh
npm run compile --workspace @scope/studio-extension
npm run build:cli
node scope-extension/lib/node/cli/main.js version
```

[native/crates](native/crates) 中与 STM32 工具链相关的核心 crate：
- `nodu-embedded`：STM32 工程、CMake 构建（含第三方库、构建前钩子、Flash 保留区、体积汇总、构建文件升级）、下载与设备会话管理侧车（通过 `npm run build:native` 暂存到 `scope-extension/resources/bin/<platform>-<arch>/`）。
- `nodu-probe`：32 位 ARM ELF/DWARF 符号与类型布局解析、不停机 OpenOCD TCL 内存访问、SEGGER 兼容 RTT 通道、显存解码与确定性 PNG 编码库。
- `nodu-font`：源码非 ASCII 字面量扫描、BDF / Unifont HEX / 内置 `.nfnt` 点阵字模生成库与命令行工具；随包内置的两套 OFL-1.1 字体数据位于 `scope-extension/resources/fonts/`。

开发与测试常用覆盖环境变量：`NODU_STM32_TOOLKIT`（指定工具包目录）、`NODU_EMBEDDED_BIN`（指定未暂存的 `nodu-embedded` 可执行文件）、`NODU_CLI_RUNTIME`（指定 CLI 运行时）、`NODU_EMBEDDED_HOME` 与 `NODU_DACIR_HOME`（隔离服务状态与缓存目录，避免污染本机 `~/.nodu`）。

使用保留的 Python 设备适配路径时，可执行 `npm run setup:device`。它在用户目录创建独立 Python 环境，不是 STM32 工具链安装器。

浏览器开发目标使用 `npm run build:browser` 与 `npm run start:browser`；它不能代替 Electron 的工作台、原生窗口和打包验收。两个目标共享原生 Node 依赖，切换时按脚本重建 ABI，先保存正在编辑的文件。

## 额外资源

### STM32 工具包

应用需要包含 Arm GNU、CMake、Ninja、OpenOCD、stm32flash、clangd 与对应 HAL / CMSIS 的工具包。通过清单校验后使用，不从全局 PATH 随意选择其他版本。

- 开发用生成器：[scripts/build-toolkit.cjs](scripts/build-toolkit.cjs)。先按 [P0 工具准备](../tools/stm32-p0/README.md#准备工具与-sdk)获取锁定版本；脚本接收 `--p0-local`、`--homebrew` 与 `--clangd` 参数，目前仅实现 macOS 开发配置。
- 开发包默认输出 `.tools/stm32/darwin/`；可通过 `NODU_STM32_TOOLKIT` 显式选择完整工具包。
- 发布包使用 `profile=release`，包含许可与对应源码归档，通过 [package-stm32.cjs](scripts/package-stm32.cjs) 检查。macOS 正式工具包已接入固定来源准备流程，命令、平台范围和验收见 [发布工具包](../docs/0.2.1/STM32-RELEASE-TOOLKIT.md)。不能把开发包中的 Xcode / Homebrew 文件改标签当作发布工具包。

[工具包分发设计](../docs/0.2.1/TOOLKIT-DISTRIBUTION.md)记录布局与来源，其中标为设计的步骤不代表已自动完成。

### 教学纯函数检查

macOS 按当前架构准备固定版本工具：

```sh
npm run prepare:tutor-tools
npm run test:tutor-tools
```

脚本使用 [tutor-tools.lock.json](scripts/tutor-tools.lock.json) 校验归档。Universal 打包需同时准备 `darwin-arm64` 与 `darwin-x64`，可分别传入 `-- --arch arm64` 与 `-- --arch x64`。当前 Windows 的纯函数执行因进程树隔离尚未接入而返回不可用。[执行说明](../docs/ai-tutor/PURE-FUNCTION-CHECKS.md)记录范围与复测方法。

## 检查与打包

```sh
npm run compile --workspace @scope/studio-extension
npm run build:cli
npm run check:brand
npm run check:licenses
npm run test:launcher --workspace @scope/studio-extension
npm run test:tutor --workspace @scope/studio-extension
npm run test:workbench --workspace @scope/studio-extension
node --test scope-extension/test/brand-theme.cjs
```

运行 STM32 原生 crate 与工具链集成回归时，请使用临时状态目录隔离用户环境：

```sh
export NODU_DACIR_HOME=$(mktemp -d) NODU_EMBEDDED_HOME=$(mktemp -d)

# 原生侧车、探针观测与字模库测试
cd native && NODU_STM32_TOOLKIT_DEV="$PWD/../.tools/stm32/darwin" cargo test -p nodu-embedded -p nodu-probe -p nodu-font && cd ..

# 构建模型、Keil 库同步、固件组件、运行态观测与 CLI/MCP 测试
NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test \
  scripts/stm32-build-model.test.cjs \
  scripts/stm32-keil-libs.test.cjs \
  scripts/stm32-components.test.cjs \
  scope-extension/test/observe-*.cjs \
  scope-extension/test/components-*.cjs \
  scope-extension/test/gui-*.cjs \
  scope-extension/test/cli-*.cjs
```

真实原生检查器和 WASI 回归需要已生成资源，分别运行 `test:tutor-native`、`test:tutor-wasi` 工作区脚本。固件编译、实板烧录、串口和模型测试另行验收。

准备好工具包、示例、媒体、许可材料与应用构建后：

```sh
npm run package:electron -- --help
npm run package:electron
```

默认在 macOS 生成 Universal `.app`、ZIP 与 DMG，在 Windows 生成 x64 便携 ZIP；macOS 可指定 `-- --arch arm64` 或 `-- --arch x64` 生成对应单架构应用、ZIP 与 DMG。缺少资源或清单不合规时会停止。打包代码只做 ad-hoc 签名，不代表完成 Apple Developer ID 签名、公证或 Windows Authenticode。

macOS 和 Windows 均可传入 `--profile stm32` 生成 STM32 离线版；macOS 文件名包含 `-stm32`，manifest 与 build-info 记录该范围。这个配置不包含 ESP32 完整离线环境，仍严格校验 STM32 正式工具包、对应源码和许可；默认 full 的 Arduino 发布资源校验保持不变。

macOS STM32 工具包 2026.11.01 修复 OpenOCD 在禁用 pkg-config 的确定性构建中遗漏 USB 端口选择功能的问题。固定 libusb 1.0.29 构建启用端口号支持，并增加只执行配置、不打开设备的功能检查，确保无可读序列号的 ST-LINK 可按 USB 位置识别。

正式组装前会运行 `scripts/build-native.cjs`，由 Cargo 检查并更新本次需要的原生程序。请准备仓库锁定的 Rust 工具链及编译目标。Mac 使用 `aarch64-apple-darwin` 和 `x86_64-apple-darwin`，Windows 使用 `x86_64-pc-windows-msvc`。仅执行 `--help`、`--stamp` 或 `--prepare` 时不会触发原生构建。

Mac 可运行 `npm run package:electron -- --arch arm64 --profile base` 生成自带 K210、STM32 的基础版和单独的 ESP32 资源包。Windows x64 使用 [GitHub Actions 工作流](../.github/workflows/nodu-windows.yml)，验证、准备草稿和可选包的配对方式见 [Arduino 发行说明](scripts/arduino-release.md)。

打包所需的上游示例由 `npm run vendor:examples` 准备，该命令要求匹配固定提交的来源仓库。请阅读 [第三方组件说明](THIRD-PARTY-NOTICES.md)，保留随包许可证、修改记录与对应源码材料。

安装包中的 `licenses/INDEX.json` 与 `licenses/SUMMARY.md` 记录精确生产依赖、字体和 Rust 依赖的许可材料。缺失材料会阻止打包；部分上游包未附完整文本时，保留其原始声明与署名，并从固定版本的 SPDX 文本补齐，清单明确标记该来源。详见 [许可收集说明](../docs/build/package-licenses.md)。
