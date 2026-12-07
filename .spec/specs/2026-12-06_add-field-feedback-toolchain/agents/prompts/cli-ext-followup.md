主会话会独立复跑你的 Verification。第一波的独立评审（任务包 `review-wave1.md`）对 CLI / MCP 提了几项，请在你的范围内（`src/node/cli/**`、`test/cli-*.cjs`、`resources/cli/**`）处理。此刻 core-build 可能在改 `nodu-embedded-server.ts`（只加一个 `hostPath` 参数），不要动该文件。

1. **中 · MCP 让模型自己确认兼容芯片**：从 `nodu_flash` 的工具参数里删掉 `compatibleConfirmed`，改为启动参数 `nodu mcp --allow-device-write --confirm-compatible`（只在同时允许设备写时有效），工具描述据实说明；测试覆盖两种启动方式。
2. **低 · MCP 工程范围**：未给 `--project` 时，维持“当前目录所在工程”的缺省，但在 `initialize` 结果的 `instructions` 与标准错误里写明当前允许的工程；当前目录不在任何工程内时不允许任何工程。
3. **低 · untrusted 标注**：来自设备、工具与钩子的原文（`nodu_identify` 的 `probe`、失败结果的 `detail.output`、`nodu_build` 的 `output` 与钩子输出、观测读到的 `char[]` 文本、RTT 与串口数据）统一包成 `{untrusted: true, text}` 或在所在对象上标注，一处实现、所有工具复用。
4. **低 · `nodu_monitor_read` 串口约束**：有工程时只允许工程设置中的串口或 `rtt:<通道>`；没有工程时只允许唯一检测到的那个串口，否则要求用户在启动参数里给出 `--port`。
5. **低 · 注解与说明**：`nodu_build` 不标 `idempotentHint`，`instructions` 与 `nodu_build` 描述写明“编译会运行工程中的 CMake 脚本与构建钩子”。
6. **低 · 终端控制字符**：`monitor`（含 `--rtt`）的人读模式在 TTY 下过滤 C0/C1 控制字符（保留 `\n\r\t`），新增 `--raw` 保留原样输出；`--json` 不受影响。
7. **低 · App Translocation**：`install.ts` 检测到启动路径含 `/AppTranslocation/` 时返回 `action: 'manual'`，提示先把 Nodu 移到“应用程序”文件夹。

完成后重新 `node scripts/build-cli.cjs` 并跑你的 Verification，把报告追加到 `agents/runs/cli-ext.report.md` 末尾（新增一节“续作”），并作为最后一条回复输出。
