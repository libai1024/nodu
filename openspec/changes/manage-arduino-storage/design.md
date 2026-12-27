# Design

## Context

受管环境可用性由 .environment-ready.json、组件身份与编译数据库共同决定。工作目录同时保存构建凭据和用户库，CLI 还会在 cache 内建立哈希目录。设置支持两种工作台和浅深主题。

## Goals / Non-Goals

**Goals** 只读计量、确认清理、按目标离线准备与修复，保持设备操作与构建证据独立。

**Non-Goals** 不允许从客户端传入删除路径，不删除工程、构建产物、下载、已安装工具和来源未知的目录，不引入后台定时任务、自动联网或设备访问。

## Decisions

1. 在 desktop/scope-extension/src/common 的 nodu-arduino-protocol 和存储协议中增加查询、清理、准备与修复契约。src/node 的 nodu-arduino-storage 负责无链接遍历和文件身份摘要，nodu-arduino-server、repair 和 offline 负责复用现有安装互斥与官方 CLI。只允许满足 CLI 命名和内容条件的缓存参与清理。清理过程通过重复检查和逐文件处理保护预览之外的内容。
2. 在 src/browser 的 nodu-arduino-storage、nodu-professional-settings、nodu-minimal-preferences 和 scope-workbench 接入统一的设置页，style 复用主题变量。左侧为芯片及状态，右侧对齐容量和动作。单独列出保留项与编译缓存，确认步骤在原处显示，提供键盘操作和读屏反馈。
3. test/arduino-storage、设置组件测试及 desktop/scripts/arduino-offline.e2e.cjs 覆盖空环境、链接、过期请求、正在构建、取消、失败、两种安装顺序和修复。验证只操作临时目录。

4. 工作台回归运行中发现老构建数据没有编号时容量面板抛出异常，调试互斥测试还在使用旧接口。由 nodu-embedded-panel.tsx 兼容无编号记录，GUI 测试沿用实际调试控制器接口，保留关闭观测后才可连接的断言。

## Risks / Trade-offs

- swe-2-1-max 的 audit-embedded-and-coordinator 第 3 项说明同名临时文件可能碰撞。沿用互斥和随机独占临时目录。预览只反映文件逻辑大小，不承诺实际可用磁盘变化。
- 遵守 BeautifulRust 的 C-GOOD-ERR、C-CUSTOM-TYPE、C-DTOR-BLOCK。本次无 Rust 移植，rust-port 不需新增映射。
