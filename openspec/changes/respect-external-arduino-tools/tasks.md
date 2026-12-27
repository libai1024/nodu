# Tasks

## 1. 工具选择与导入

范围为 desktop/scope-extension/src/node/nodu-arduino-{server,offline,language,pack}.ts、src/browser/nodu-arduino-storage.tsx、test/arduino-storage*.cjs。执行 `npm --prefix desktop/scope-extension run compile`、`node --test desktop/scope-extension/test/arduino-{storage*,language*,offline,download}.cjs`、`openspec validate --all --strict`。

- [x] 1.1 复现基础版显式外部工具无法使用的问题，验证完整工具、缺项、旧版行为、无自动启动和版本检查。
- [x] 1.2 验证正常程序在文件被占用时无需替换，补测受损资源、取消、保留用户文件和设置提示。

## 2. 成品复核

范围为 desktop/THIRD-PARTY-NOTICES.md、desktop/scripts/arduino-release.md、desktop/scripts/windows-installed-smoke.cjs、成品和本变更的证据。运行 `node scripts/package-electron.cjs --arch arm64 --profile base`、`node scripts/arduino-offline.e2e.cjs` 双目标验收和 GitHub Windows `verify-only`、完整 Node 与 Rust 测试、`openspec validate --all --strict`。

- [x] 2.1 在成品复验外部工具、可选包与默认工具路径，核对双平台包体和许可说明，保留回归记录。
