# Design

## Context

此前 Windows 初版将 14 个运行归档与基础版分离。这个方案已经验证可用，但用户仍需手工寻找 ZIP，基础安装中还带有平台、索引和全部语言工具。Apple Silicon 需要一致的安装入口和安全的签名顺序。当前全量打包中也复现过 hdiutil 创建后暂未释放 DMG 句柄的问题。

## Goals / Non-Goals

基础版直接支持 K210、STM32。仅用户主动确认后采用同一来源的 ESP32 包，离线版可导入 ZIP。保留现有项目、旧包读法、显式外部工具设置和完整离线版。不接触实板，不替换公开附件，不做静默下载或第三方镜像回退。

## Decisions

1. desktop/scripts/ 的 windows-esp32-pack.py、esp32-pack.py、package-electron.cjs、package-windows-installer.cjs 及打包测试负责分离、签名与复核。先验证完整资源，Apple Silicon 先完成内层签名，再生成可选包，最后签外层应用。按既有 swe-2-1-max 对临时文件碰撞与解包上限的审查，采用隔离暂存、固定字节范围和校验后安装。
2. desktop/scope-extension/src/node/ 的 nodu-arduino-pack.ts、nodu-arduino-offline.ts、nodu-arduino-language.ts 和相关模块负责本机读取与激活。保留来源归档，Core、索引与配套资料以压缩形式存放。所有文件名和摘要以应用内清单为准。编辑工具与用户工程隔离。
3. desktop/scope-extension 的 src/common/nodu-arduino-storage-protocol.ts、src/node/nodu-arduino-server.ts、src/browser/nodu-arduino-storage.tsx、nodu-arduino-model.ts、style/arduino-storage.css 和测试负责用户确认、取消、失败提示与文件导入。通过既有维护锁、进度通知和取消接口，公开 API 仅增加操作类型。沿用 BeautifulRust 的 C-GOOD-ERR、C-CUSTOM-TYPE、C-DTOR-BLOCK 和 rust-port 边界，设备操作继续交由 Rust 协调器。
4. desktop/scripts/ 内两个主机成品测试、K210 模板和工具探针、.github/workflows/nodu-windows.yml 及发行文档负责验证流程和交付约束。下载只用固定版本的 GitHub Releases 路径，测试使用受控响应，不把公开发行当作默认验证步骤。

## Risks / Trade-offs

- 外部同名资源未随版本发布时下载应给出明确提示，用户可使用本地 ZIP。发行包保持版本、主机和内容一一对应。
- 在线安装需要临时空间，导入和修复不能覆盖非受管文件。证据区分安装、按目标编译、下载保留与临时空间。兼容升级时保留原有工具，实际用量可能高于全新安装。
