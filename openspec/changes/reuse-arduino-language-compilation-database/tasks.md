# Tasks

## 1. 随包语言服务与版本

范围为 desktop/scope-extension/resources/arduino/language、src/node/nodu-arduino-language.ts、desktop/scripts 中的 ALS 构建和打包脚本以及 desktop/THIRD-PARTY-NOTICES.md。

- [x] 1.1 只消除独立 CLI 模式的重复编译数据库生成。更新构建、补丁、许可与识别，运行 `go test -mod=vendor ./... ./vendor/go.bug.st/lsp/textedits`、`npm --prefix desktop/scope-extension run test:arduino`、`node --test desktop/scripts/package-arduino-language.test.cjs`，核对两次离线构建摘要。

## 2. 实际编辑器协议验证

范围为 desktop/scripts/arduino-language.e2e.cjs、使用说明及本变更的 verification.md。测试使用已隔离的离线环境。

- [x] 2.1 验证两芯片库引用变化、调用次数、UTF-16 和重叠输入。运行 `node desktop/scripts/arduino-language.e2e.cjs --middleware --incremental --check-libraries`、`--middleware --gui-sequence`、`--middleware --edge-only` 三组并记录对照，执行 `openspec validate --all --strict`。

## 3. Windows 打包与路径

范围为 .github/workflows/nodu-windows.yml 和 desktop/scripts 的 windows-release-inputs.py、Arduino 语言工具、启动器与 Windows 安装验收。

- [x] 3.1 从当前源码构建语言服务并核对安装后的版本与摘要。修复含空格和中文路径的参数传递，运行 `node desktop/scripts/windows-language-smoke.cjs`、GitHub Windows 验收及 `openspec validate --all --strict`。
- [x] 3.2 在 GitHub Windows 上对导入 ESP32 离线包的基础版运行真实 ALS、clangd 与 CLI。核实可执行文件路径、补全、跳转、未保存诊断、增删库和编译数据库调用次数。
