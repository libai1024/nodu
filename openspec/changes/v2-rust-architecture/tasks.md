# Tasks

## 1. Workspace Formatting Baseline & Crate Scaffolding

- [x] 1.1 在 `desktop/native` 执行纯机械 `cargo fmt --all`，新增 `desktop/native/clippy.toml`，更新 `desktop/native/Cargo.toml` 工作区依赖与 lints，并初始化 `nodu-target`、`nodu-ai-bus`、`nodu-coordinator` 空骨架 crate 通过 `cargo check --workspace` 验证。

## 2. Wave 1 Parallel Core Refactoring (`agy --model gemini-4-carbon-high`)

- [x] 2.1 **Lane A (`hygiene-k210`)**：修复 `nodu-kflash`（`kfpkg` 限流解压防 zip-bomb、`kflash` 必传 deadline 与 I/O 错误保留）、`nodu-device`（`Queued` `Ord`/`PartialEq` 一致、锁中毒即停、`FormatError`/`PathAccess`）、`nodu-imaging`（`ImagingError`、`ThresholdPolarity`）、`nodu-repl`（`ReplError::source`、`pyrepr::ParseError` 与转义处理、RAII timeout guard）及 `nodu-serial`/`nodu-maix-ide`/`nodu-maix-connect`/`nodu-media`/`nodu-mockboard`/`nodu-protocol`/`nodu-resources`/`nodu-font` 的 BeautifulRust 项，通过对应全部 crate 单测与 Clippy `-D warnings`。
- [x] 2.2 **Lane B (`probe-hardening`)**：加固 `crates/nodu-probe`（`TclClient` 强制 `MemoryMap::can_read`、RTT 上下行通道存在性校验、`Session`/`OpenOcd` 非阻塞 `Drop`、临时端口冲突有界重试、`read_framebuffer` 直接数组 RAM 约束、`MemoryMap::can_read` 零堆分配），通过 `cargo test -p nodu-probe --all-features` 与 Clippy `-D warnings`。
- [x] 2.3 **Lane C (`target-kernel`)**：实现 `crates/nodu-target`（`TargetSpec`、`Architecture`、`CompileTarget`、`MemoryRegion`、`FlashGeometry`［页/变长扇区/双 Bank］、`IdentitySpec`、`DebugSpec`、`HalPack`、`ErasePlanner`）及 `resources/stm32/chips/` 下 STM32G0/G4/H7 与 GD32F103/F303 芯片定义，确保与既有 F103/F407 擦除计划 100% 黄金兼容并通过多芯片单测与属性测试。
- [x] 2.4 **Lane D (`ai-bus`)**：完成 `crates/nodu-tutor` C AST 结构检查加固与 `crates/nodu-ai-bus` 硬件安全域核心（`OperationClass`、`CapabilitySet`、`ApprovalPolicy`、`UntrustedText`、`HardwareDebugSnapshot`），随后接入 `rmcp`（MCP 官方 Rust SDK）+ `rig-core`（多厂商 LLM/Agent 框架）+ `schemars`（自动 JSON Schema 派生），实现标准 `rmcp` 工具路由、`rig::tool::Tool` 适配器与统一 `rig` 模型网关封装，通过 `cargo test -p nodu-ai-bus -p nodu-tutor` 与严格 Clippy。
- [x] 2.5 **Lane E (`coordinator-port`)**：按 `rust-port` 实现 `crates/nodu-coordinator`（含 `PORTING.md`、Unix socket / `mio` Windows named pipe IPC、`hello` 握手、工具包校验与切换、多窗口编辑器租约、停核调试与不停机观测互斥、孤儿事件重放、共享串口日志、GBK 查表编码、DACIR 快照与幂等 `operationId` 日志）及 1:1 Rust 特征测试，通过 `cargo test -p nodu-coordinator`。

## 3. Wave 2 Integration & Protocol Wiring (`agy --model gemini-4-carbon-high`)

- [x] 3.1 **Lane F (`embedded-and-ts-wiring`)**：将 `crates/nodu-embedded` 迁移到 `nodu-target`、`nodu-ai-bus` 与 `nodu-coordinator`（支持 `--coordinator` 模式、`aiListTools`/`aiCallTool`/`aiDebugSnapshot`、`write_atomic` 线程安全后缀、`Failure: Error`、消除 `bridge_reserve_kib` 硬编码 F103、消除生产 `unwrap` 与公共 `bool` 参数）；更新 `embedded-core/service.cjs` 启动垫片、Keil 导出防 F103 误回退与 `nodu mcp` 的 `nodu_debug_context` 工具，通过 `cargo test -p nodu-embedded` 与相关 Node 集成测试。

## 4. Wave 3 Independent `swe-2-1-max` Code Review & Closure

- [x] 4.1 使用 `devin` CLI（`--model swe-2-1-max`）按 `rust-review` 与 `rust-port` 对全部 2.0 改动执行独立代码审阅，产出结构化审查报告。
- [x] 4.2 使用 `agy` CLI（`--model gemini-4-carbon-high`）闭环修复 `swe-2-1-max` 审阅提出的全部 `Must fix` 与 `Should fix` 问题并复测。

## 5. Packaging, Staging & Dual-Gate Acceptance

- [x] 5.1 运行 `npm run build:native` 重编并植入 macOS 通用架构侧车（`arm64 + x86_64`），运行 `npm run compile --workspace @scope/studio-extension && node scripts/build-cli.cjs` 重编 CLI/MCP 单文件包，并校验或更新原生许可证清单。
- [x] 5.2 执行全套双门禁验收：`openspec validate --all --strict`、`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets --features nodu-embedded/test-doubles,nodu-device/mock -- -D warnings`、`cargo doc --workspace --no-deps`、`cargo test --workspace`、全量 Node 回归测试（≥1,385 项 0 失败）、`npm run check:licenses` 与 `npm run check:brand`。
