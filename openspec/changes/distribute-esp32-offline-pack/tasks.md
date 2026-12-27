# Tasks

## 1. Windows 分发

范围为 desktop/scripts/windows-esp32-pack.py、windows-archive.py、package-windows-installer.cjs、windows-extract.ps1、windows-uninstall.ps1 及测试。执行 `node --test desktop/scripts/package-windows-installer.test.cjs desktop/scripts/windows-esp32-pack.test.cjs`，并用隔离的旧版完整包校验体积和来源。

- [x] 1.1 制作可复验的基础版、资源 ZIP 与校验信息，保留安装器兼容和完整包。修复根目录安装与通配符卸载可能删除用户内容的问题。

## 2. 运行时

范围为 desktop/scope-extension/src/common、src/node、src/browser、style 中的 Arduino 存储、离线资源、设置模块和 test。执行 `npm --prefix desktop/scope-extension run test:arduino` 和 `npm --prefix desktop/scope-extension run test:workbench`。

- [x] 2.1 校验并导入离线包，支持失败、取消、重试和按芯片取用，保持原件、仿真与完整包兼容。
- [x] 2.2 接通本地选择、状态、确认和进度，验证实际归档的安装、拒绝错包与恢复。

- [x] 2.3 验证基础版首次打开工程、缺包时的开发板信息、导入与工程工具状态衔接。补齐项目菜单草图预览和取消的回归，额外运行 `node --test desktop/scope-extension/test/project-menu.cjs`。

## 3. Windows 集成验收

范围为 .github/workflows/nodu-windows.yml、desktop/scripts 的打包验收与文档。执行 `node --check desktop/scripts/windows-installed-smoke.cjs`、Windows GitHub Actions 和 `openspec validate --all --strict`。

- [x] 3.1 集成基础版安装及断网补装验收，核实实际报告并记录大小、适用范围和限制。
- [x] 3.2 安装前检查应用类型、已有文件和目录链接，拒绝混装与重定向，在隔离目录验证同版升级和保留用户数据的重装。运行脚本测试和 Windows 小型 NSIS 安装验收。
