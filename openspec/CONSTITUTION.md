# Nodu · 见微 全局架构与工程宪法 (Constitution)

本文件定义 Nodu 仓库跨版本、跨芯片、跨 AI 会话的最高工程准则，与 `openspec/config.yaml` 及 `openspec/specs/` 共同构成全局单一事实来源（Single Source of Truth）。

## 1. 架构分层原则

1. **强类型数据驱动的目标内核（Data-Driven Target Kernel）**：
   - 芯片与板卡事实在加载边界一次性解析并验证为强类型结构（如 `TargetSpec`、`FlashGeometry`、`MemoryRegion`、`CompileTarget`、`IdentitySpec`），业务层严禁直接操作无类型 `serde_json::Value` 袋。
   - 不支持的芯片家族、Keil 导出映射或擦除几何必须显式失败（fail-closed），严禁静默回退到 `STM32F103` 默认分支。
2. **能力隔离的硬件在环 AI 总线与开源生态复用（Capability-Scoped HIL ToolBus on `rmcp` + `rig-core` + `schemars`）**：
   - 严禁重复造协议与模型适配轮子：通用 MCP 服务端/工具路由直接复用官方 `rmcp`（`modelcontextprotocol/rust-sdk`），工具参数 JSON Schema 直接通过 `schemars` 从强类型 Rust 结构体自动派生，多厂商流式 LLM 与多轮 Tool-Calling Agent 循环直接复用 `rig-core`（`0xPlaygrounds/rig`）。
   - Nodu 自研代码（`nodu-ai-bus`）聚焦嵌入式领域独有的硬件安全壁垒：按 `OperationClass`（`ReadOnly`、`Compile`、`DeviceWrite`、`DebugHalt`、`ToolingMaintenance`）分级授权（未显式授予硬件写权限时，写工具对 Agent 不可调用）、`UntrustedText` 外部硬件/工具输出防提示词注入封装、以及融合 `nodu-target` 与 `nodu-tutor` 的 `HardwareDebugSnapshot` 新鲜度感知快照。
3. **单一原生所有权与幂等协调（Native Coordinator & Idempotent Journal）**：
   - 跨窗口（Nodu / DACIR / CLI / MCP）通过单一本地原生协调守护进程管理编辑器租约、工具包切换、停核调试互斥、不停机观测/RTT 多路订阅与串口发送权交接。
   - 超时或连接断开的硬件操作一律返回 `outcomeUnknown`，通过持久化 `operationId` 日志查询状态，绝不自动重发破坏性写入。

## 2. BeautifulRust 代码门禁

- 全工作区强制 `#![forbid(unsafe_code)]`。
- 每次交付必须通过：
  - `cargo fmt --all -- --check`
  - `cargo clippy --workspace --all-targets --features nodu-embedded/test-doubles,nodu-device/mock -- -D warnings`
  - `cargo doc --workspace --no-deps`
  - `openspec validate --all --strict`
- 公共库错误类型必须实现 `std::error::Error + Display + Send + Sync + 'static`，保留底层 `source()`，禁止以 `String` 作为公共 `Err`。
- 公共函数签名禁止使用裸 `bool` 表达行为模式，统一使用语义化枚举或配置结构体。
- `Drop` 析构函数禁止阻塞等待子进程或网络/串口 I/O；阻塞式优雅关闭由显式 `close()` 方法承担。
- 跨语言移植（如 JS -> Rust 协调器）必须遵循 `rust-port`：维护 `PORTING.md` 映射表，先建立 1:1 行为特征测试（characterization tests），再做内部结构演进。

## 3. 多 Agent 协作与环境红线

- **实现模型**：`agy` CLI（`--model gemini-4-carbon-high`），严格按非重叠文件边界并行分派。
- **审阅模型**：`devin` CLI（`--model swe-2-1-max`，严禁开启 `-fast` / `-priority` / `-lightning`），按 `rust-review` 独立审查。
- **环境隔离**：测试一律使用临时 `NODU_DACIR_HOME` 与 `NODU_EMBEDDED_HOME`；严禁触碰 `~/.nodu`、`~/.nodu-dacir`、`/Applications/Nodu.app`、`/Users/wangwei/Project/**` 或 `artifacts/`；未经用户明确授权严禁访问实板 ST-LINK。
