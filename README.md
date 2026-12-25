<p align="center">
  <img src="brand/assets/app-icon-128.png" alt="Nodu" width="80" height="80">
</p>

# Nodu · 见微

**从第一行代码，到第一次点亮。**

Nodu 是面向入门教学的嵌入式桌面 IDE，让初学者先专注代码，再逐步理解工具链与工程。它把代码编辑、芯片工程、编译与烧录、串口观察放在同一个工作空间，提供 K210 的 MicroPython 工作流、STM32 的 HAL C 工作流、ESP32 的 Arduino 开发，以及由学习者亲自输入代码的 AI 教学模式。

日常编程可以使用不含 AI 入口的极简模式；需要完整工具视图和教学辅助时，再切换到专业模式。两种模式共享工程和编辑状态。

[官网与下载](https://nodu.top) · [GitHub Releases](https://github.com/libai1024/nodu/releases) · [源码开发](desktop/README.md) · [文档](docs/README.md) · [许可证](LICENSE)

## 2.0 架构升级与当前发行范围

Nodu 2.0 将嵌入式核心底座全面升级至纯安全 Rust（Edition 2024，`#![forbid(unsafe_code)]`），新增多芯片强类型目标内核（`nodu-target`）、原生跨窗口协调守护进程（`nodu-coordinator`）、硬件在环 AI 工具总线（`nodu-ai-bus`）、`Ed25519` 签名增量自动更新（`nodu-updater`），以及嵌入式开发工作台与 [`nodu` CLI / MCP Server](docs/cli.md)。源码仓库公开，采用 MIT 许可；随包第三方组件保留各自许可。

| 功能 | 当前范围 |
| --- | --- |
| STM32 / GD32 | HAL 工程、声明式第三方库、点阵字模、Flash 尾部保留区、体积透视、ST-LINK 在线调试与不停机 SWD 观测 / RTT；目标内核已覆盖 STM32F1/F4/G0/G4/H7 与 GD32F103/F303 |
| ESP32-C3 / S3 | Arduino 开发，内置 11 个常用库和语言服务；0.2.3 已验证两种芯片软件编译及 S3 COM 真板烧写和通信 |
| Keil 5 | 受支持 STM32 工程编译前核对共用源码、第三方库分组、保留区宏与 Keil 兼容性（不支持芯片显式报错，不回退 F103）；Windows 有 Keil 时实编已安装的 AC5/AC6，见 [Keil 使用说明](docs/keil-projects.md) |
| CLI / MCP 与自动更新 | 内置 [`nodu` 命令行与受权限隔离的 MCP Server](docs/cli.md)；基于分层 CAS 与 `NoduPatch v1` 的 [增量自动更新](docs/auto-update.md) |
| DACIR 与 ESP 仿真包 | 目录工程适配与 72 MHz HAL 模板（需 8 MHz 晶振）；C3/S3 仿真包导出见[仿真包说明](docs/arduino-esp-sim-package.md) |

ESP32 常用库包含 ArduinoJson、ArduinoMqttClient、SSD1306/GFX/BusIO、NeoPixel、DHT/Unified Sensor、OneWire、DallasTemperature 和 ESP32Servo。新建 ESP 工程只选择 C3 或 S3 一次；S3 默认使用 COM/UART0，环境与编译缓存复用。

此前 0.2.3 验收的真板是 CH343 串口桥、16 MB Flash / 8 MB OPI PSRAM 的 S3。C3 仍只有软件验收；原生 USB、其他板型与其他 USB 串口芯片驱动需分别验证。AI 教学及增装其他库需要联网，不能承诺所有网络都能增装成功；Arduino IDE 2.3.7 的 profile 兼容问题仍见[交接记录](docs/evidence/windows-esp32-20261029/README.md)。

当前线上发行已完成双端 2.0 同步：**macOS Apple Silicon 已上线 2.0.0 STM32 离线包与增量自动更新源**；**Windows x64 完整离线安装包已同步发布 [v2.0.0](https://github.com/libai1024/nodu/releases/tag/v2.0.0)**（见 [2.0.0 发布说明](docs/releases/2.0.0.md)，在 Windows 真机完成安装、便携 `nodu.cmd` CLI、STM32F103/F407 + Keil AC5/AC6 + Arm GCC、ESP32-C3/S3 十一库离线编译与增量更新回滚验收；早期真板硬件烧写证据保留于 [0.2.3 最终安装包验收](docs/evidence/windows-full-release-20261031/README.md)），未发布新的 Intel Mac 或 Linux 安装包。

## 安装

官网、仓库和 Release 均可公开访问，无需仓库授权。

| 平台 | 下载 | 安装方式 |
| --- | --- | --- |
| macOS 15+ / Apple Silicon | [2.0.0 STM32 离线包 DMG](https://nodu.top/dl/nodu/installers/Nodu-2.0.0-stm32-mac-arm64.dmg) · [SHA-256](https://nodu.top/dl/nodu/installers/Nodu-2.0.0-stm32-mac-arm64.sha256) | 打开 DMG，将 `Nodu.app` 移入“应用程序”；内含 `nodu` CLI 与 `Ed25519` 增量自动更新引擎 |
| Windows 10/11 x64 | [官网站内直连](https://nodu.top/#download) · [GitHub v2.0.0](https://github.com/libai1024/nodu/releases/tag/v2.0.0) · [SHA-256](https://nodu.top/dl/nodu/installers/Nodu-2.0.0-win32-x64-setup.sha256) | 下载 setup.exe 与全部三个 `.zip.001`–`.zip.003` 分卷，放在同一目录，再运行安装器 |

Windows 安装器逐卷校验 SHA-256，再本地合并、解压；默认目录 `D:\Nodu`，不能选择 C 盘。工程、设置、工具解包和缓存保存在同目录 `Data`，卸载保留该目录。首次打开 ESP 工程会解包本地环境，后续复用；这一过程不下载。ST-LINK 与 CH343 驱动随包提供，驱动目录由 Windows 管理。

Windows 2.0.0 来自干净提交 [`2703b003`](https://github.com/libai1024/nodu/commit/2703b003517646559679f1790c1e9e6642737681)。Windows 未作 Authenticode 签名；macOS 为 ad-hoc 签名，未经 Developer ID 签名或公证。SHA-256 与验证范围见对应发布说明及安装包 `manifest` / `build-info.json`；请核对来源与摘要，不要关闭全局系统保护。

## 芯片工作流

| | K210 / MaixPy v1 | STM32 / HAL C |
| --- | --- | --- |
| 编写内容 | MicroPython `.py` 脚本 | C 源码、头文件与 CMake 工程 |
| 板端前提 | 已安装兼容的 MaixPy 固件 | 芯片、SDK、启动文件与链接脚本匹配 |
| 执行方式 | 通过串口将脚本发送到板端 RAM 运行 | 在电脑编译，再将固件烧录到芯片 Flash |
| 常用操作 | 运行、停止、REPL、板端文件、相机帧缓冲 | 编译、烧录、编译并烧录、串口监视 |
| 产物 | Python 文件；可显式保存为板端文件或开机脚本 | ELF、BIN、HEX、MAP 与构建记录 |
| 持久化 | RAM 运行不会自动成为开机程序 | 成功烧录会改变芯片中的程序 |

K210 的脚本运行不需要每次重新烧写 MaixPy 固件。STM32 的“运行”指编译并烧录；电脑上的编译成功不代表目标芯片已经运行。

### ESP32：第一个 Arduino 工程

1. 新建项目时选择 ESP32-S3 或 ESP32-C3。首次使用等待本地环境解包完成。
2. S3 接开发板标注 COM 的接口；多个端口存在时，选择对应串口。Flash 与 PSRAM 设置须符合实际模组。
3. 编辑 `.ino`，点击编译；编译成功后烧写，再打开串口监视器观察输出。烧写会覆盖板上原程序。
4. 后续打开项目沿用本地环境和缓存。无需再安装 Arduino IDE；第三方 IDE 交接的兼容限制见上文。

### STM32：第一个工程

1. 从独立工作台新建项目，选择目标芯片与模板，或从示例项目创建自己的副本。
2. 打开源文件并编写代码。clangd 提供 C 语言补全、定义跳转、悬停和诊断。
3. 在极简模式左下角长按动作按钮，选择 **编译、烧录、运行（编译并烧录）**；短按执行当前动作。没有硬件时也可以编译。
4. 在目标设备设置中选择 ST-LINK 或串口 ISP。多个下载器同时连接时，核对所选探针及芯片身份；串口 ISP 按界面提示操作 BOOT 和复位。
5. 保存并编译后查看输出，打开固件所在目录，或连接设备烧录。源码或下载配置变化后，过期构建不能直接用于烧录。
6. 在串口监视器中选择实际连接的端口和波特率，检查本次运行的新输出。

工程以 `nodu.json` 描述目标，使用锁文件记录 SDK 版本。构建产物关联源码、工具链与目标信息；编译失败不会把旧固件标为本次成功产物。

推荐从 [STM32F103 串口课程](desktop/examples/stm32f103-uart-tutor/README.md)开始。[STM32F407 与 SHT30 课程](desktop/examples/stm32-sht30-tutor/README.md)提供多文件练习；其源码构建和纯函数测试已有记录，传感器接线与真实 I²C 通信需要单独验证。

### K210：第一个脚本

1. 打开或创建 Python 项目，连接装有兼容 MaixPy v1 固件的 K210。
2. 在设备入口选择串口并连接，点击运行执行脚本。
3. 在 REPL 或串口输出中查看结果；使用相机时打开帧缓冲视图。
4. 需要断电后继续运行时，再显式保存到开发板或设为开机脚本。

示例：[相机采集](desktop/examples/gc2145-camera/README.md)、[颜色跟踪](desktop/examples/green-tracker/README.md)。不同开发板的引脚、传感器和固件可能不同，请使用与实际硬件一致的配置。

## 界面与 AI 教学

**极简模式**保留常驻左侧功能栏、代码编辑区和底部动作按钮，侧面板可收起。编辑区右上角的设置提供主题、模式、字号、自动保存、换行与缩进；顶部项目搜索用于快速打开文件。

**专业模式**提供完整工具视图及 AI 侧栏。AI 有“提问”和“教学”两种模式：提问用于解释与答疑；教学从用户想实现的功能出发，结合当前芯片、SDK 和源码生成计划，确认后逐步引导。

- **固定位置的参考代码**：单行或多行范字显示在源码输入区域下方，以灰色、上下分界线和 AI 图标区分。它不写入源文件，也不会随光标移动或编辑器失焦而漂移、消失。
- **逐行与片段反馈**：用户亲自输入，完成行或片段后检查。支持等价写法和“缺少上下文”结果，不在每次按键时请求模型。
- **任务浮窗**：跨多个文件编辑器显示步骤与进度，支持暂停、继续、增加步骤、删除未完成步骤和跳转对应文件，由 AI 教学总开关统一管理。
- **代码定位与批注**：从消息打开经工程路径校验的文件。高光与浮动批注只显示在编辑器中，不改写源码。
- **进度恢复**：保存目标、步骤和部分检查状态；恢复时重新核对源码，过期结果不会继续作为已验证结论。

模型设置支持自定义服务地址、模型和 API Key，适配 Chat Completions、Responses 与 Anthropic Messages 协议。不同服务商的兼容程度可能不同，请使用与账户套餐对应的地址。应用不内置公共密钥或免费额度。

启用模型辅助后，所需的工程上下文、代码片段和对话内容会发送给你选择的服务商。模型不直接执行任意终端命令或硬件操作。模型评价、C 语法检查、受控纯函数测试、固件编译和真机输出分别记录：**教学步骤完成不等于固件通过真机验证。**

账号登录、云端计费、并发限制与绑定电脑的一次性授权码属于 [0.3 设计](docs/0.3/README.md)，尚未作为当前版本的可用服务交付。

## 支持与验证范围

| 范围 | 当前记录 |
| --- | --- |
| macOS Apple Silicon | 2.0.0 STM32 离线 DMG 已上线官网并接入 `Ed25519` 增量自动更新；0.2.2 历史完整包已验证欢迎页、新建 F103 工程及编译，另有教学与设备流程记录 |
| K210 | 有野火 K210 / GC2145 的真实设备运行、文件与图像流程记录，不代表所有 MaixPy 板卡兼容 |
| STM32F103C8T6 | 已验证 HAL 编译、ST-LINK 写入与读回、目标运行和新的串口输出；串口 ISP 另有实测记录 |
| STM32F407 | 有 ST-LINK 写入、读回与运行记录；SHT30 课程的真实传感器通信未完成验收 |
| macOS Intel | 部分 x64 工具在 Rosetta 下验证，完整 Intel 真机应用仍待验收 |
| Windows | 2.0.0 已在 Windows 10 x64 真机验证安装、多实例命名管道协调服务、便携 `nodu.cmd` CLI、F103/F407 的 GCC+AC5+AC6 编译、ESP32-C3/S3 十一库离线编译与错误恢复，以及增量自动更新原子回滚；硬件烧写及全套鼠标交互未在本版重测。0.2.3/0.2.4 的历史验收见上文；Windows 11 尚未另行真机验收 |
| 受控纯函数检查 | 当前用于 SHT30 CRC 与数据换算，macOS arm64 产品链路已验证；Windows 暂不可用 |

详细记录：[0.2.2 安装包与工作台验收](docs/releases/0.2.2-launcher-acceptance.md)、[界面实现与验收](docs/design/minimal-ide/IMPLEMENTATION-2026-10-24.md)、[教学集成及设备记录](docs/ai-tutor/NIGHTLY-2026-10-24.md)、[工作台验收](docs/ai-tutor/WORKBENCH-ACCEPTANCE-2026-10-24.md)、[任务浮窗](docs/ai-tutor/TASK-OVERLAY-IMPLEMENTATION-2026-10-24.md)、[纯函数检查](docs/ai-tutor/PURE-FUNCTION-CHECKS.md)。历史设计稿保留当时状态，最新发行范围以 Release 为准。

## 从源码开发

主要技术栈：**Eclipse Theia 1.76、Electron 42、React 19、TypeScript 5.9 与 Rust**。依赖分别由 `desktop/package-lock.json` 和 `desktop/native/Cargo.lock` 锁定。

macOS 开发需要 Node.js **24.x**、Python 3、Git、Xcode Command Line Tools，以及仓库指定的 Rust。先按[开发入口](desktop/README.md)准备 Rust 目标、WASM 工具和芯片工具包，再执行：

```sh
cd desktop
npm ci
npm exec -- install-electron
npm run build:electron
npm run start:electron
```

不指定工程时会打开独立工作台。首次完整构建会下载固定版本依赖并编译原生组件。应用构建、STM32 工具包准备和发布打包是不同步骤；具体环境与命令见开发入口。

常用检查：

```sh
cd desktop
npm run compile --workspace @scope/studio-extension
npm run check:brand
npm run test:launcher --workspace @scope/studio-extension
npm run test:tutor --workspace @scope/studio-extension
node --test scope-extension/test/brand-theme.cjs
```

当前采用本地构建与人工发布流程，暂不启用 CI/CD。

## 代码结构

```text
desktop/
  electron-app/        Electron 应用入口
  browser-app/         开发用浏览器目标
  scope-extension/     UI、工程服务、模型网关、教学与设备集成
  native/              Rust 设备、构建、串口、图像与教学检查服务
  examples/            K210 示例及 STM32 教学工程
  scripts/             本地构建、工具包准备、打包与回归检查
brand/                 品牌资产、设计令牌及生成脚本
docs/                  设计、开发记录与验收证据
openspec/              全局架构宪法与规范契约
tools/                 硬件探针、工具链锁定与验证材料
website/               nodu.top 静态官网源码
```

`scope` 是部分内部包与兼容标识的历史名称，产品名称为 Nodu。DACIR / 搭芯模板位于新建项目的模板选项中；模板资源不代表本仓库包含 DACIR 仿真应用。

## 参与贡献

提交问题时，请附上应用版本、操作系统与 CPU 架构、工程类型、芯片和连接方式、复现步骤，以及去除敏感信息后的日志。不要上传 API Key、个人资料、原始设备 Flash 备份或不允许公开的源码。

提交代码时请保持 UI、模型网关、教学状态、本地检查和设备执行之间的职责边界；功能修改附相关回归验证，UI 修改核对深浅主题、窄窗口与键盘操作。品牌颜色和标志由 [brand/](brand/README.md) 的单一来源生成。

## 许可证

Nodu 自行编写的代码使用 [MIT License](LICENSE)。第三方框架、SDK、工具链、字体、模板及移植代码保留各自许可与署名；本仓库的 MIT 许可证不覆盖它们的原有许可。

例如，Theia 使用 EPL-2.0，STM32 HAL / CMSIS 按各自文件许可分发，部分 DACIR 模板驱动为 AGPL-3.0-only。复用模板或重新分发安装包前，请阅读对应目录的许可证及 [第三方组件说明](desktop/THIRD-PARTY-NOTICES.md)，保留适用的许可、修改记录和对应源码材料。
