# Tasks

## 1. 依赖与本地材料复核

范围为 desktop/scripts 内的 collect-arduino-release-sources.py、verify-arduino-sources.py 及其测试。在 desktop 执行 `python3 -I scripts/collect-arduino-release-sources.test.py` 与 `python3 -I scripts/verify-arduino-sources.test.py`，根目录执行 `openspec validate --all --strict`。

- [x] 1.1 先复现错误缓存、许可证覆盖与目录跳转，再验证隔离复用和拒绝无效材料，确认未接触原目录及网络。
- [x] 1.2 核对实际归档、源码、主机、构建提交和 Go 模块；测试重复、缺失、错版本、错误校验和及不允许的主机。

## 2. Apple Silicon 材料核实

范围为 desktop/scripts/arduino-release-sources.lock.json、明确记录来源的补充输入及该变更的验证报告。在 desktop 运行 `python3 -I scripts/collect-arduino-release-sources.py --verify-only --out "$SOURCES" --cache-dir "$MAC_INPUT" --cache-dir "$WIN_INPUT"` 与 `python3 -I scripts/verify-arduino-sources.py --bundle "$BUNDLE" --sources "$SOURCES"`。

- [x] 2.1 逐一检查同版本 SDK、Go 工具、DFU、编译器、GDB 与 Python 冻结程序的主机差异。锁定可核实的材料并单独列出尚无充分证据的项。
- [x] 2.2 在禁网环境中生成独立材料和运行包，复核 25 项运行文件、实际源码与许可证字节，确认严格检查的实际结果和未满足条件。

## 3. 打包边界与文档

范围为 desktop/scripts 内的 package-arduino.cjs、prepare-arduino-release.cjs、package-arduino.test.cjs、arduino-release.md 与本变更记录。运行 `node --test desktop/scripts/package-arduino.test.cjs`、`openspec validate --all --strict` 和全套桌面回归。

- [x] 3.1 验证主机、源码和许可失配时无法制作正式完整包，验证 Windows 已有检查不回退，更新说明与验证边界。

## 4. 成品验证

范围为 desktop/scripts/arduino-offline.e2e.cjs、arduino-language.e2e.cjs 及本目录的实测证据。使用同一提交在 Apple Silicon 上执行 `node desktop/scripts/arduino-offline.e2e.cjs --app "$APP" --first esp32c3 --language` 与 `node desktop/scripts/arduino-offline.e2e.cjs --app "$APP" --first esp32s3 --simulation`，Windows 执行 GitHub Actions 的 verify-only 并下载 JSON 报告复核。执行 `openspec validate --all --strict`。

- [x] 4.1 禁网使用 Mac 成品的 Electron、后端、CLI 与语言工具，验证 11 库的两个目标、顺序切换、重开、修复、清理、仿真导出与编辑响应。核对同提交 Windows 的两个安装配置。
