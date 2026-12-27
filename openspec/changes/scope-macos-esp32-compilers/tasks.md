# Tasks

## 1. 固定来源和归档范围

范围为 desktop/scripts/arduino-compiler-scope.json、slim-arduino-compilers.py 和 slim-arduino-compilers.test.py。执行 `python3 -I desktop/scripts/slim-arduino-compilers.test.py` 和 `openspec validate --all --strict`。用两份实际官方工具重建并逐文件核对，再验证再次生成的摘要。

- [x] 1.1 先验证越界、路径冲突、跨范围链接、缺工具、许可、摘要错误和失败后的输出保护，再核对真实文件与两次独立生成的摘要。

## 2. 发行和安装

范围为 desktop/scripts/prepare-arduino-release.cjs、package-arduino.cjs、package-arduino.test.cjs、slim-arduino-bundle.py、arduino-release.md 与 desktop/scope-extension 的 nodu-arduino-target.ts 和 arduino-storage.cjs。执行 `npm --prefix desktop/scope-extension run compile`、`node --test desktop/scripts/package-arduino.test.cjs desktop/scope-extension/test/arduino-storage.cjs`、`openspec validate --all --strict`。

- [x] 2.1 固定两个主机的派生结果，拒绝额外声明、内容错配、配置错配和跨主机使用，保留原版安装路径。验证真实资源制作、同一目标的重新准备和官方索引不变。

## 3. 成品对照

范围为 desktop/scripts 的 Arduino 验收工具、使用说明和本变更目录。执行 `node desktop/scripts/arduino-offline.e2e.cjs --app "$APP" --first esp32c3 --language`、`node desktop/scripts/arduino-offline.e2e.cjs --app "$APP" --first esp32s3 --simulation`，GitHub 的 Windows verify-only、全套桌面测试和 `openspec validate --all --strict`。

- [x] 3.1 比对两个目标的实际编译器、库和固件，记录下载与工作目录体积，验证应用只读、断网双向安装、编辑、修复及仿真包。
- [x] 3.2 复核同一提交的 Windows 两种安装配置、两平台完整回归、发行材料与适用限制。
