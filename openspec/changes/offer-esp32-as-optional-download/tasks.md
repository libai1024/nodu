# Tasks

## 1. 发行与压缩布局

范围为 desktop/scripts/esp32-pack.py、windows-esp32-pack.py、package-electron.cjs、package-windows-installer.cjs 及其测试。执行 `python3 -I desktop/scripts/esp32-pack.test.py`、`node --test desktop/scripts/windows-esp32-pack.test.cjs desktop/scripts/package-windows-installer.test.cjs desktop/scripts/package-electron*.test.cjs` 与 `openspec validate --all --strict`。

- [x] 1.1 用固定边界和摘要建立两平台的可选包，移出语言工具、索引和 Core，保留完整包及压缩许可，复核原始归档与可选包中的字节。
- [x] 1.2 验证签名和安装器写入顺序，补齐 K210 说明与 DMG 短暂占用恢复。失败时不把旧清单当作新结果。

## 2. 离线导入和运行

范围为 desktop/scope-extension 的 src/node/nodu-arduino-{pack,offline,language,storage}.ts、辅助模块及 test/arduino-storage.cjs。执行 `npm --prefix desktop/scope-extension run compile`、`node --test desktop/scope-extension/test/arduino-storage.cjs desktop/scope-extension/test/arduino-offline.cjs desktop/scope-extension/test/arduino-language*.cjs` 和 `openspec validate --all --strict`。

- [x] 2.1 验证第一版与新版可选包在导入、读取压缩内容、语言工具启动、校验损坏、修复与取消时的行为，覆盖路径、解压边界与摘要错误。

## 3. 显式下载与设置

范围为 desktop/scope-extension 的 src/common/nodu-arduino-storage-protocol.ts、src/node/nodu-arduino-server.ts、下载模块、src/browser/nodu-arduino-{storage,model}、样式和测试。执行 `npm --prefix desktop/scope-extension run compile`、`node --test desktop/scope-extension/test/arduino-*storage*.cjs desktop/scope-extension/test/arduino-*download*.cjs` 与 `openspec validate --all --strict`。

- [x] 3.1 验证用户确认、匹配主机的固定 GitHub 附件、跳转限制、进度、取消、连接故障、错误文件、并发限制、失败重试与清理。未确认时无网络访问。

## 4. 成品和交付

范围为 desktop/scripts/ 的安装验收、K210 测试、文档，.github/workflows/nodu-windows.yml 与本变更的实测证据。在干净构建运行 `node scripts/package-electron.cjs --arch arm64 --profile base`，执行双向 `arduino-offline.e2e.cjs`、GitHub Windows verify-only、全套桌面和 Rust 回归、`openspec validate --all --strict`。

- [x] 4.1 空配置、断网、安装目录只读，在导入前验证 K210 模板、工具和 STM32F103C8 工程，导入后验证 C3 和 S3 两种顺序、编辑、修复、清理、仿真包。
- [x] 4.2 复核成品大小、平台、来源和限制，保留报告并复查 GitHub 工作流权限。
