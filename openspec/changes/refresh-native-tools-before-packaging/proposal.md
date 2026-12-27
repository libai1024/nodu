# Proposal

## Why

在 Mac 的独立工作目录中直接打包，应用源版本与签名都正确，内置更新器却仍请求完整离线版索引。原因是打包器会重建 JavaScript，而只检查 Rust 程序文件存在，前一轮暂存的旧程序也能通过。需要在实际组装应用前以本轮源代码确认原生程序，防止基础版升级时改变 ESP32 安装选择。

## What Changes

- 正式组装前统一调用已有的锁定 Rust 构建和暂存流程。复用 Cargo 的增量判断，构建失败时停止，保留只查看标记、帮助和仅准备前端的行为。
- 在已有旧程序的目录里完整复验，将包内的更新器指向本机回环并核对访问路径。说明构建依赖和验证用途。保留 Windows 验证边界与仓库权限。
- 不重写 Rust 原生构建流程，不更换用户安装，不发布，不接触设备。

## Capabilities

### New Capabilities

无。

### Modified Capabilities

- `embedded-toolchain` 在生产打包环节使用当前构建的原生程序。

## Impact

涉及 desktop/scripts 的 Electron 打包入口、验证和桌面说明。正常打包需要本地 Rust 构建工具以及已有的目标工具链。
