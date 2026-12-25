第一波的独立评审（任务包 `review-wave1.md`）对 `nodu-probe` 提了几项，请在自己的范围内处理。此刻 integration lane 正在把本 crate 接入侧车并持续编译它，所以：**公开 API 只增不改**，每次改动保持 crate 可编译。

1. **表达式地址运算溢出**（中）：`expr.rs` 里 `u64::from(value) + offset` 与 `cursor.address += …` 没有溢出检查，debug 构建会 panic，release 构建会回绕并通过 RAM 检查（例：`g_table_ptr[0x7fffffffffffffff]`）。全部改用 `checked_*`，下标按“目标必须落在给定内存范围内”先行限制，溢出一律 `badExpression` 或 `notInRam`。补“超大下标被拒绝”“回绕下标被拒绝”的用例，并确认 `write_scalar` 路径同样受保护。顺带检查 crate 里其他由外部输入驱动的地址与长度运算。
2. **OpenOCD 子进程回收后仍 `killpg`**（低）：只在回收之前发信号；已经回收就跳过，`Drop` 不再重复发。
3. **`Launch` 的脚本来源**（低）：增加一个可选的严格模式（新增构造方式或选项，不改现有签名）：`-s` 必须等于调用方指定的脚本目录，`-f` 只能是 `interface/*.cfg`、`target/*.cfg`、`board/*.cfg` 形态的相对名，不接受 `-l`。README 建议侧车使用严格模式。
4. **RTT 启动前校验**（低）：已知控制块地址时（来自 ELF 的 `_SEGGER_RTT`），在 `rtt start` 之前先不停机读出控制块，核对标识与各通道缓冲区指针和大小都落在 RAM 内，不满足时返回明确错误而不启动 RTT。README 写明残余风险：TCL 与 RTT 端口只绑定回环地址，但对本机其他进程开放；RTT 下行写入的目标地址由固件里的控制块决定。

完成后跑 `cargo test -p nodu-probe`（带与不带 `NODU_STM32_TOOLKIT_DEV`）、clippy，把报告追加到 `agents/runs/probe.report.md` 末尾（新增一节“续作 2”），并作为最后一条回复输出。
