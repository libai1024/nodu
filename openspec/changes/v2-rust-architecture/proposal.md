# Proposal

## Why

Nodu 1.x 的原生底座虽已在安全不变量上打下坚实基础，但仍存在三项制约 2.0 演进的底层瓶颈：其一，STM32 目标模型依赖无类型 `Chip(pub Value)` JSON 袋与 F1/F4 双分支特判（Keil 与桥接保留区甚至硬编码回退 F103），无法安全扩展 STM32G0/G4/H7 双 Bank/多 RAM 域及国产 GD32 家族；其二，跨窗口/跨应用协调器 `service.cjs` 仍运行在动态类型 Node.js 进程中，与原生 Rust 内核割裂；其三，MCP 与调试能力散落在协议胶水层，缺少面向未来硬件在环（HIL）自主调试 AI Agent 的统一强类型 `ToolBus`，且全工作区尚未完全满足 BeautifulRust 的格式、错误链与非阻塞析构门禁。

## What Changes

- **建立 BeautifulRust 全工作区硬门禁与安全加固**：统一执行 `cargo fmt`，收紧 `desktop/native/Cargo.toml` 工作区 lints 并新增 `clippy.toml`；修复 `swe-2-1-max` 审计识别的全部 `Must fix` 与核心 `Should fix` 项（含 `nodu-kflash` 恢复包解压限流防 zip-bomb、`nodu-probe` `TclClient` 可读内存边界与非阻塞 `Drop`、`nodu-embedded` 线程安全原子写与 `Failure: Error`、`nodu-device` 队列 `Ord`/`PartialEq` 一致性与锁中毒即停、公共库 `String` 错误结构化与去除公共 `bool` 模式参数）。
- **新增强类型多芯片目标内核 `nodu-target`**：以编译期校验的数据驱动模型（`TargetSpec`、`CompileTarget`、`FlashGeometry`［页/变长扇区/多 Bank］、`MemoryRegion`［Flash/MainRam/CCM/DTCM/ITCM/AXI-SRAM］、`IdentitySpec`、`DebugSpec`、`HalPack`）替代无类型 JSON 指针查询；内置经校验的 STM32F1/F4/G0/G4/H7、GD32F103/F303 与 K210 目标定义及擦除规划器，消除 Keil 与桥接层静默回退 F103 的隐患。
- **新增基于 `rmcp` + `rig-core` + `schemars` 的硬件在环 AI 底座 `nodu-ai-bus`**：拒绝重复造协议与模型适配轮子，直接引入 MCP 官方 Rust SDK `rmcp`、主流 Rust Agent/多模型框架 `rig-core` 与 `schemars` 自动 JSON Schema 派生；Nodu 自研层聚焦硬件安全策略（分级权限 `OperationClass`、类型级外部数据隔离 `UntrustedText`、融合 `nodu-target` 与 `nodu-tutor` 的新鲜度感知 `HardwareDebugSnapshot`），同时暴露 `rmcp` 标准工具路由、`rig::tool::Tool` 适配器与统一多厂商模型网关入口。
- **按 `rust-port` 将跨进程协调服务迁入原生 Rust `nodu-coordinator`**：完整移植 `service.cjs`、`hardware.cjs`、`encoding.cjs` 与 `legacy.cjs` 的单实例端点、`hello` 握手、工具包缓存切换、多窗口编辑器租约、停核调试与不停机观测互斥、多订阅孤儿事件重放、共享串口日志及 DACIR 快照/幂等操作日志，保留 `client.cjs`/`service.cjs` 100% 线协议与测试兼容。
- **明确不在本次范围内**：不访问未授权的物理 ST-LINK 烧写测试固件，不改动前端视觉与品牌色，不修改锁定工具包 `.tools/stm32/darwin` 内容，不向远端 `git push`。

## Capabilities

### New Capabilities
- `rust-workspace-governance`: 全工作区 BeautifulRust 格式化、Clippy/Rustdoc 门禁、结构化错误类型、无 `bool` 模式签名与跨 14 个 crate 的安全缺陷修复。
- `multi-chip-target-kernel`: 数据驱动的多芯片强类型目标模型（`nodu-target`），覆盖 STM32F1/F4/G0/G4/H7、GD32F103/F303 与 K210 的架构、FPU ABI、多域内存、双 Bank 擦除几何与身份证据。
- `hil-ai-tool-bus`: 面向 `nodu mcp` 与未来自主硬件在环调试 Agent 的强类型 Rust `ToolBus`（`nodu-ai-bus`），支持权限分级、`UntrustedText` 隔离与新鲜度感知的调试快照聚合。

### Modified Capabilities
- `embedded-toolchain`: 将 `nodu-embedded` 的芯片目录、末尾保留区、ST-LINK 识别与桥接检查迁移到 `nodu-target`，并在 Keil 导出层对不支持芯片执行显式失败而非默认回退 F103。
- `swd-observation`: 收紧 `nodu-probe` 低层 `TclClient` 内存可读边界、RTT 双通道方向校验、端口分配有界重试、显存 RAM 约束与非阻塞 `Drop` 析构语义。
- `shared-coordinator`: 按 `rust-port` 将 `embedded-core` 跨进程协调守护进程迁移为原生 Rust 实现（`nodu-coordinator` + `nodu-embedded --coordinator`），并支持基于目标配置的 OpenOCD 调试目标解析。
- `cli-and-mcp`: 在 100% 保持既有 CLI 命令与 MCP 工具兼容的前提下，新增基于 `nodu-ai-bus` 的只读硬件在环聚合上下文工具 `nodu_debug_context` 及原生侧车能力自省入口。

## Impact

- **Rust 工作区 (`desktop/native/`)**：新增 `crates/nodu-target`、`crates/nodu-ai-bus`（集成 `rmcp`、`rig-core`、`schemars`、`tokio`）与 `crates/nodu-coordinator`，重构并加固 `nodu-embedded`、`nodu-probe`、`nodu-font`、`nodu-tutor`、`nodu-resources`、`nodu-kflash`、`nodu-device`、`nodu-imaging`、`nodu-repl`、`nodu-serial`、`nodu-maix-ide`、`nodu-maix-connect`、`nodu-mockboard`、`nodu-protocol`，并同步再生 `native-dependencies/manifest.json` 第三方许可证材料。
- **TypeScript / Node 适配层 (`desktop/scope-extension/`)**：`resources/embedded-core/{client.cjs,service.cjs}` 切换为原生 Rust 协调器启动垫片，`src/node/nodu-keil-*.ts` 消除 F103 隐式回退，`src/node/cli/mcp/tools.ts` 接入 `nodu_debug_context`，新增多芯片扩展定义目录 `resources/stm32/targets/`。
