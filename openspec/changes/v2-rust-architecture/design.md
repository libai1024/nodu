# Design

## Context

基于两份 `swe-2-1-max` 只读审计报告（`.spec/specs/2026-12-07_v2-rust-architecture/audit-embedded-and-coordinator.md` 与 `audit-k210-and-multichip.md`），当前仓库具备完善的硬件安全不变量与 1,385 项 Node 测试 + 192 项嵌入式 Rust 测试覆盖，但底层存在四项核心技术债：
1. `desktop/native` 存在 46 个文件未格式化、3 条未抑制 Clippy 警告、过宽的工作区 `allow`，以及 `nodu-kflash` 恢复包未限流解压、`nodu-probe` 低层 `TclClient::command` 绕过可读内存映射、`Session::drop` 阻塞等待、`nodu-embedded` `write_atomic` 临时名冲突、`nodu-device` `Queued` 排序契约不一致及公共 `String` 错误等问题。
2. `Chip(pub Value)` 以弱类型 JSON 指针承载芯片事实，擦除几何仅支持单区页或单区扇区，无法表达 STM32G0/G4/H7 双 Bank、DTCM/CCM/AXI-SRAM 多域内存与 GD32 兼容证据，且 Keil 导出对未知芯片静默当成 F103。
3. 跨窗口协调器 `embedded-core/service.cjs` 仍是 848 行动态类型 JS 进程。
4. 缺少统一的原生 Rust 硬件在环 AI `ToolBus` 内核。

## Goals / Non-Goals

**Goals:**
- 建立满足 BeautifulRust 与 `openspec validate --all --strict` 双重机器门禁的 Nodu 2.0 原生 Rust 架构。
- 引入强类型核心 crate：`nodu-target`（多芯片内核）、`nodu-coordinator`（原生跨进程协调守护进程）与基于成熟开源生态 `rmcp` + `rig-core` + `schemars` 的 `nodu-ai-bus`（硬件在环 AI 底座），形成无环依赖图（DAG）。
- 内置并全量校验 STM32F1/F4/G0/G4/H7、GD32F103/F303 与 K210 目标规格，支持外部 CMake / 自定义 SDK 工程与完整擦除规划。
- 将 `service.cjs` 完整迁入原生 Rust（`nodu-embedded --coordinator`），保持 `client.cjs`、`service.cjs` 启动垫片及全部 1,385+ 既有测试 100% 零破坏通过。

**Non-Goals:**
- 不在未获授权下连接物理 ST-LINK 执行烧写测试。
- 不修改锁定工具包 `desktop/.tools/stm32/darwin`（避免破坏 `toolkit.json` SHA-256 签名），新芯片家族在不随包内置对应 Cube SDK 时默认提供外部 CMake / 空板模板支持，并在新建工程“手动选芯片（`chip-*`）”列表中保持随包内置 SDK 的 F103/F407 不变。
- 不改动前端 UI 品牌令牌或向远端推送 Git 分支。

## Decisions

### 1. 无环 Crate 拓扑与成熟开源 AI 生态复用
多芯片与协调器内核复用既有轻量依赖，AI 底座直接采用社区成熟的 MIT/Apache-2.0 黄金组合 `rmcp`（MCP 官方 Rust SDK）+ `rig-core`（多厂商 LLM/Agent 框架，`native-tls` 复用系统安全框架免 C/ASM 交叉编译负担）+ `schemars`（自动 JSON Schema 派生）+ `tokio`，并在打包阶段通过 `package-licenses.cjs` 完整更新 `native-dependencies/manifest.json`：

```mermaid
graph TD
  T["nodu-target (TargetSpec, FlashGeometry, ErasePlanner)"]
  P["nodu-probe (Non-halting SWD, DWARF, RTT, Framebuffer)"]
  TU["nodu-tutor (tree-sitter C AST Checker)"]
  AI["nodu-ai-bus (ToolBus, OperationClass, UntrustedText, HardwareSnapshot)"]
  CO["nodu-coordinator (Native IPC Daemon, Leases, Journals, Snapshot Build)"]
  EM["nodu-embedded (Sidecar + --coordinator Binary)"]

  AI --> T
  AI --> TU
  CO --> T
  EM --> T
  EM --> P
  EM --> AI
  EM --> CO
```

### 2. 数据驱动的多芯片模型 (`nodu-target`)
- 遵循 `rust-best-practices`（避免 `ChipManager`/`TargetFactory` 与每芯片一套 Trait）：`TargetSpec` 是加载期完成全量不变量校验的值类型，统一建模 `Architecture::{CortexM(CortexCore), KendryteK210}`、`Fpu`、`FloatAbi`、`MemoryRegion`（含 `dma_capable` 与 `executable`）、`FlashGeometry::{UniformPages, VariableSectors, Banks}`、`IdentitySpec`（含 `CompatibleId` 正向证据）及 `DebugSpec`。
- 既有 `resources/stm32/chips/{STM32F103C8Tx,STM32F407ZGTx}.json` 原地兼容解析，并在 `resources/stm32/chips/` 新增 `STM32G070RBTx.json`、`STM32G0B1RETx.json`、`STM32G431CBTx.json`、`STM32G474RETx.json`、`STM32H743VITx.json`、`STM32H750VBTx.json`、`GD32F103C8Tx.json`、`GD32F303CCTx.json`，在 `nodu-target` 内置 `K210` 异构目标描述；外部 CMake 板卡包使用 `ext-*` 前缀（保持 `chip-*` 仍对应内置 Cube SDK 的两款芯片）。
- `nodu-keil-project.ts`、`nodu-keil-layout.ts` 与 `nodu-keil.ts` 显式建立受支持芯片映射表，未知型号立即报不支持错误，彻底消除 F103 默认分支。

### 3. 原生 Rust 协调器迁移策略 (`rust-port` -> `nodu-coordinator`)
- 采用两阶段零破坏架构：`nodu-coordinator` 完整接管 Unix domain socket（`0600`）/ Windows named pipe（`mio` 安全管道）、`daemon-start` 锁、`hello` 五重摘要比对、工具包缓存与切换、多窗口编辑器租约、停核调试 OpenOCD 生命周期、不停机观测与 RTT 多订阅（含 400 条 / 10 秒孤儿事件重放）、共享串口 1 MiB 分片日志及 DACIR 快照构建与 `operationId` 幂等日志，并通过子进程 stdio 驱动配置的 `config.binary`（从而既支持真实 `nodu-embedded`，也 100% 兼容 `workbench-debug-shared.cjs`、`workbench-integration-toolkit.cjs` 与 `observe-shared.cjs` 中的 `fake-native` 测试替身！）。
- GBK 编码（`encodeText`）由编译期确定的紧凑查表实现，与 Node `TextDecoder('gbk', { fatal: true })` 字节级一致。
- `nodu-embedded` 主程序支持 `--coordinator --core-root <dir> --config <base64>` 模式，`build-native.cjs` 自动将其编译为 macOS 通用二进制并植入 `resources/bin/darwin-{arm64,x64}/nodu-embedded`；`service.cjs` 精简为薄启动垫片转发信号与生命周期，`client.cjs` 保持 `coreDigest` 算法与导出接口 100% 不变。

### 4. 基于 `rmcp` + `rig-core` + `schemars` 的硬件在环 AI 底座 (`nodu-ai-bus`)
- **开源职责边界**：`schemars` 负责从强类型 Rust 参数结构自动派生标准 JSON Schema；`rmcp` 负责标准 MCP 工具描述、路由与服务端协议；`rig-core` 负责统一封装 OpenAI（Chat & Responses）、Anthropic、Gemini、DeepSeek、Ollama 等多厂商模型配置与 `rig::tool::Tool` Agent 调用接口。
- **Nodu 领域安全层**：自研代码仅维护 `OperationClass`、`CapabilitySet`、`ApprovalPolicy` Trait、`UntrustedText`（实现 `JsonSchema`）与融合 `nodu-tutor` C AST 的 `HardwareDebugSnapshot`。
- 在 `nodu-embedded` 新增 `aiListTools`、`aiCallTool`、`aiDebugSnapshot` 与基于 `rig-core` 的模型网关自检/补全能力；在 `nodu mcp` 新增只读工具 `nodu_debug_context`。

### 5. 并行文件所有权矩阵（严禁跨 Lane 并发改同一文件）

| Wave / Lane | 负责模块与文件边界 | 执行引擎 |
|---|---|---|
| **Wave 0 (Orchestrator)** | 全工作区 `cargo fmt` 基线归一化 + `Cargo.toml` / `clippy.toml` 骨架与新 crate 占位注册 | 主会话 |
| **Wave 1 - Lane A (`hygiene-k210`)** | `crates/{nodu-kflash,nodu-device,nodu-imaging,nodu-repl,nodu-serial,nodu-maix-ide,nodu-maix-connect,nodu-media,nodu-mockboard,nodu-protocol,nodu-resources,nodu-font}` 安全与 BeautifulRust 修复 | `agy` (`gemini-4-carbon-high`) |
| **Wave 1 - Lane B (`probe-hardening`)** | `crates/nodu-probe/**`（`TclClient` 内存边界、RTT 双向校验、非阻塞 `Drop`、端口重试、显存 RAM 校验、零分配 `can_read`） | `agy` (`gemini-4-carbon-high`) |
| **Wave 1 - Lane C (`target-kernel`)** | `crates/nodu-target/**` + `scope-extension/resources/stm32/chips/{STM32G0*,STM32G4*,STM32H7*,GD32*}.json` | `agy` (`gemini-4-carbon-high`) |
| **Wave 1 - Lane D (`ai-bus`)** | `crates/nodu-ai-bus/**` + `crates/nodu-tutor/**` | `agy` (`gemini-4-carbon-high`) |
| **Wave 1 - Lane E (`coordinator-port`)** | `crates/nodu-coordinator/**`（含 `PORTING.md` 与 1:1 Rust 特征测试） | `agy` (`gemini-4-carbon-high`) |
| **Wave 2 - Lane F (`embedded-and-ts-wiring`)** | `crates/nodu-embedded/**` + `scope-extension/resources/embedded-core/{client.cjs,service.cjs}` + `scope-extension/src/{common,node}/**` + CLI/MCP 打包与测试 | `agy` (`gemini-4-carbon-high`) |
| **Wave 3 - Review & Gate** | 全量 `devin` (`swe-2-1-max`) 独立 `rust-review` 审阅 -> `agy` 闭环修复 -> 通用二进制重编与全套门禁验收 | `devin` (`swe-2-1-max`) + 主会话 |

## Risks / Trade-offs

- **[Risk] 协调器移植遗漏边缘竞态（如孤儿事件重放、编辑器保存 2s 等待或 `fake-native` 替身兼容）** → **Mitigation**：保留子进程 `config.binary` 托管契约，先在 `nodu-coordinator` 建立一对一 Rust 特征测试，再原封不动运行全部既有 Node 共享测试（`observe-shared.cjs`、`workbench-debug-shared.cjs`、`workbench-integration-toolkit.cjs`、`workbench-integration-editor.cjs`、`workbench-integration-bridge.cjs`）。
- **[Risk] 新增芯片定义影响 UI 新建工程默认测试 (`stm32-catalog.cjs`)** → **Mitigation**：仅在 `chips/` 增加芯片定义（以及非 `chip-*` 前缀的扩展板卡定义），保持 `chip-*` 手动芯片项与内置 Cube SDK 严格对齐，并新增多芯片专项测试验证。
- **[Risk] 严格收紧 Clippy 导致历史大模块误伤** → **Mitigation**：在根 `Cargo.toml` 移除无触发与机械可修的 `allow`，而在新增的 3 个 2.0 核心 crate（`nodu-target`、`nodu-ai-bus`、`nodu-coordinator`）显式开启 `missing_errors_doc`、`must_use_candidate`、窄化转换等严格检查。
