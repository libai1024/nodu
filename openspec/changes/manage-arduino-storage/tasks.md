# Tasks

## 1. 受管存储服务

范围为 desktop/scope-extension/src/common、src/node 的 Arduino 协议、存储、安装与维护模块和 test/arduino-storage.cjs。执行 `npm --prefix desktop/scope-extension run test:arduino`。

- [x] 1.1 实现只读计量与缓存清单、过期拒绝、互斥、取消和安全清理测试。
- [x] 1.2 支持无工程按芯片准备、校验修复与重新验证，加入服务连接、损坏和重试测试。

## 2. 设置交互

范围为 desktop/scope-extension/src/browser 的存储面板、设置入口、style 和相应组件测试。执行 `npm --prefix desktop/scope-extension run test:workbench` 及 `npm --prefix desktop/scope-extension run test:arduino`。

- [x] 2.1 接通两种工作台设置，提供显示、刷新、确认、进度、取消、失败与重试。

- [x] 2.2 修复工作台回归发现的缺少构建编号时的容量显示崩溃，更新 GUI 测试的调试控制器和 React 钩子模拟。范围为 nodu-embedded-panel.tsx、test/fixtures/gui-harness.cjs、test/gui-observe.cjs 和 test/gui-tools-rtt.cjs。

## 3. 离线验收

范围为 desktop/scripts/arduino-offline.e2e.cjs、arduino-release.md 和本变更记录。执行 `node desktop/scripts/arduino-offline.e2e.cjs --bundles desktop/.tools/arduino-release` 和 `openspec validate --all --strict`。

- [x] 3.1 在断网环境验证无工程准备、修复、清理和再次编译，核对证据并记录可复验步骤。
