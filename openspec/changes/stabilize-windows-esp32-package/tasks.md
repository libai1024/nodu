# Tasks

## 1. 启动器构建

范围为 desktop/scripts/windows-arduino-launcher.cjs、build-arduino-language-tools.cjs、windows-esp32-pack.test.cjs。运行 `node --test desktop/scripts/windows-esp32-pack.test.cjs`、`node desktop/scripts/windows-language-smoke.cjs`、独立 PE 链接实验和 `openspec validate --all --strict`。

- [x] 1.1 记录既有漂移，验证无时间戳的构建参数、旧缓存淘汰和用户显式指定的其他编译方式。

## 2. 可选包复验

范围为 desktop/scripts/windows-esp32-pack.py、esp32-pack.test.py、arduino-release.md 与 .github/workflows/nodu-windows.yml。运行 `python3 -I desktop/scripts/esp32-pack.test.py`、`node --test desktop/scripts/windows-esp32-pack.test.cjs desktop/scripts/package-windows-installer.test.cjs`、`openspec validate --all --strict`。

- [x] 2.1 加入独立重编、重打包与一致性检查，测试错误输出中止、临时清理与旧文件保留。

## 3. Windows 实测

范围为本变更验收报告。运行 GitHub Windows `verify-only`，检查两次启动器和 ZIP 的摘要、安装与所有目标的编译结果。运行桌面全套回归及 `openspec validate --all --strict`。

- [x] 3.1 保存两次输出的复验证据，复核两种安装、两条激活路径、首次使用顺序和应用占用。
