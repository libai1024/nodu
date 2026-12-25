# Spec Delta

## Purpose

建立 Nodu 原生 Rust 工作区的 BeautifulRust 工程治理规范，强制执行全量格式化、严格 Clippy 与文档门禁、标准库错误链、语义化参数类型、非阻塞析构以及边界输入资源上限保护。

## ADDED Requirements

### Requirement: Workspace Rustfmt, Clippy, and Rustdoc Hard Gate
整个 `desktop/native` 工作区 MUST 同时通过 `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets --features nodu-embedded/test-doubles,nodu-device/mock -- -D warnings` 与 `cargo doc --workspace --no-deps` 且零警告，并移除失效或过宽的工作区 lint 豁免。

#### Scenario: Mechanical quality gate runs cleanly across all crates
- **WHEN** 维护者在 `desktop/native` 运行格式化检查、全目标 Clippy（`-D warnings`）与工作区文档生成
- **THEN** 三项命令全部以退出码 `0` 完成且不产生任何警告

### Requirement: Structured Library Error Types With Preserved Sources
所有公共库 crate 的错误类型 MUST 实现 `std::error::Error + Display + Send + Sync + 'static` 并在包装底层 I/O 错误时保留 `source()`，严禁在公共库签名中使用裸 `String` 作为 `Err` 类型。

#### Scenario: Parsing and imaging failures expose typed error variants
- **WHEN** 调用方在 `nodu-imaging`、`nodu-repl::pyrepr`、`nodu-device::script` 或 `nodu-embedded::proto::Failure` 触发非法输入或底层错误
- **THEN** 返回的错误可作为标准 `&dyn std::error::Error` 检查分类与原因链

### Requirement: Bounded Decompression and Thread-Safe Atomic Persistence
任何解压外部归档或持久化关键状态文件的路径 MUST 在物化内存前强制执行声明大小硬上限，并使用带唯一随机或递增后缀的同目录临时文件完成原子重命名。

#### Scenario: Oversized DEFLATE payload in kfpkg is aborted before memory exhaustion
- **WHEN** `nodu-kflash` 验证包含膨胀超过声明大小或容许上限的压缩成员恢复包
- **THEN** 解压器在达到上限时立即中止并返回损坏包错误，不会完整分配超限缓冲区

#### Scenario: Concurrent atomic writes in the same process do not collide
- **WHEN** 同一进程内多个工作线程并发调用 `write_atomic` 写入同一目录或同一目标路径
- **THEN** 每次调用使用独立临时文件名完成 `sync_all` 与原子 `rename`，不会互相截断或误删

### Requirement: Semantic Mode Types and Consistent Ordering Contracts
公共函数签名 MUST 使用枚举或配置结构体替代裸 `bool` 行为开关，手写 `Ord` 的队列元素 MUST 与 `PartialEq` 比较键完全一致，且互斥锁中毒 MUST 立即终止而非静默恢复损坏状态。

#### Scenario: Priority queue ordering matches equality contract
- **WHEN** `nodu-device` 请求队列比较两个具有相同或不同优先级的 `Queued` 项
- **THEN** `Ord::cmp` 与 `PartialEq::eq` 基于同一组 `(priority, sequence)` 键返回一致结果
