
---

## 主会话补充（优先于上文）
- 本轮评审**第二波及之后**的改动：integration、cli-ext、gui，以及 core-build 续作 2、keil-libs 续作、cli-ext 续作、probe 续作 2（报告都在 `agents/runs/`）。第一波已有独立评审 `review-wave1.md`，其中已勾选的项不必重复；未勾选的项请核对是否已被续作修复，修复了就在你的 `review.md` 里列入“已核对”，没修复就重新列为问题。
- 产出写到 `/Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/review.md`，最终报告写到 `agents/runs/review-w2.report.md`；这两个文件是你唯一可以写的文件。
- 评审重点（逐行读、尽量构造反例并在临时目录复现）：
  1. 侧车观测会话管理：挂起与恢复的竞态（两个 OpenOCD 同时占用下载器、烧写在观测进程未完全退出时开始）、服务退出时的清理、`writeSymbol` 的信任与地址门禁、`verified` 判断。
  2. 共同服务 `service.cjs`：新方法与停核调试会话的互斥、多客户端事件分发、联动快照对库目录/保留区/钩子/字体的处理、核心摘要握手。
  3. OpenOCD 替身机制是否在发行路径上留下可被滥用的入口。
  4. `addComponent` 的覆盖判断、路径与锁文件；`test` 的进程与超时；`generateFonts` 的输出路径。
  5. CLI/MCP 新命令：`write`、`watch`、`fb`、`monitor --rtt` 的门禁与输出契约；MCP 设备写工具的开关；`untrusted` 标注。
  6. 界面：写变量的二次确认、PATH 安装入口的错误展示、升级确认前展示 `notes`。
- 实板已拔掉；不要运行访问下载器的命令。
