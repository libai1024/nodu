# Tasks

## 1. 确认工具依赖与统计方法

范围为 `desktop/scripts/arduino-archive-check.cjs`、空间统计脚本和测试、隔离试验。执行 `node --test desktop/scripts/arduino-space.test.cjs`。

- [x] 1.1 用真实 CLI 证明 C3、S3 可分别独立断网准备，补充分目录测量与防越界测试。

## 2. 按目标安装与恢复

范围为 `desktop/scope-extension/src/node/nodu-arduino-*.ts` 和对应测试。执行 `npm --prefix desktop/scope-extension run test:arduino`。

- [x] 2.1 集成按芯片选择、可复用的安装证据、并发保护和失败恢复，覆盖旧版、启动入口与仿真兼容。

## 3. 集成验收

范围为 `desktop/scripts/arduino-offline.e2e.cjs`、`windows-installed-smoke.cjs`、相关验收脚本、`.github/workflows/nodu-windows.yml` 和说明。执行 `node desktop/scripts/arduino-offline.e2e.cjs --bundles desktop/.tools/arduino-release`、`node --check desktop/scripts/windows-installed-smoke.cjs` 与 `openspec validate --all --strict`。

- [x] 3.1 双向断网验证首次安装、修复、增量切换、编译与重启，增加独立的 Windows 验收模式。
- [x] 3.1a 修复真实仿真交叉导出中补装另一目标误报依赖已修改的问题。运行 Arduino 单测和断网 C3、S3 双向编译导出，验证真实变更仍拒绝。
- [x] 3.2 运行 GitHub Windows 安装验收，核对实际数据，更新验证记录及项目质量门禁。
- [x] 3.3 解决 Windows 裁剪编译器与官方索引重名时 CLI 重新下载的问题。覆盖两种编译器、签名索引不变、损坏修复、错误标识拒绝，完整版与基础版都阻止应用和 CLI 出网。
- [x] 3.4 将仿真包独立校验纳入 `arduino-offline.e2e.cjs --simulation`。以两个首次安装顺序和四份归档验证 `verify-arduino-simulation.py`，并以修改后的证据复测拒绝路径。
- [x] 3.5 让两个真实仿真导出测试支持仅验 Nodu 的显式模式，保留默认的上游接收端验证。仅能向独占新目录写入结果，验证重跑保护。范围为 desktop/scope-extension/test/arduino-simulation-*.cjs 与 desktop/scripts 的独立校验及文档。在断网条件用外部 CLI 和双目标种子分别执行 arduino-simulation-package.cjs 和 arduino-simulation-service.e2e.cjs 的 `--nodu-only`，再运行 `openspec validate --all --strict`。
