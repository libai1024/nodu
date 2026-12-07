主会话已独立跑过你的 Verification（42/42），通过。第一波的独立评审（任务包 `review-wave1.md`）与契约更新带来两项续作，范围同前（`nodu-keil-*.ts`、`src/common/nodu-keil.ts`、Keil 测试、`docs/keil-projects.md`）。此刻 integration lane 也会小幅修改 `nodu-keil-build.ts`（把门禁改为 `configure{prepare:true}` → Keil → `build{prepared:true, expectedInputDigest}`，见 `contracts.md` §2“准备阶段”）；动这个文件前先看它当前的内容，在它的改动之上做，不要回退。

1. **保留区片段识别放宽**（中）：`nodu-keil-layout.ts` 现在逐句匹配 `nodu-reserve.ld` 的文本，core-build 续作期间片段多了一行就让所有带保留区的 Keil 工程被拦。改为：片段位于工程构建目录内、含 Nodu 的固定标记与 `__nodu_reserve_size` 的赋值即可识别，保留区大小以该赋值为准，并与编译命令里的宏 `NODU_FLASH_RESERVE_SIZE` / `NODU_FLASH_RESERVE_START`（core-build 已为 firmware 与库目标定义）交叉核对，不一致时报错。片段里出现无法识别的其他语句不再导致拒绝。若片段当前没有稳定的标记行，把你需要的标记写进报告的集成请求（模板归 core-build），并先按现有内容里最稳定的特征识别。
2. **`clean` 与准备阶段**（中）：`build{clean, prepared}` 会删掉准备阶段刚写进构建目录的产物。契约的处理是：门禁在 `configure{prepare:true}` 时传 `clean`，随后的 `build{prepared:true}` 不再带 `clean`（侧车会在 `prepared` 时忽略 `clean`，并让 `configure` 接受 `clean`；这部分由 core-build 稍后实现）。请把 `nodu-keil-build.ts` 的调用按此调整，并更新 `keil-build.cjs` 的断言。
3. `docs/keil-projects.md`：补一句保留区在 Keil 共用工程里的可移植接口是编译宏 `NODU_FLASH_RESERVE_START` / `NODU_FLASH_RESERVE_SIZE`（Keil 工程不提供链接符号 `__nodu_reserve_*`）。

完成后跑你的 Verification，外加 `NODU_STM32_TOOLKIT_DEV="$PWD/.tools/stm32/darwin" node --test scripts/stm32-keil-libs.test.cjs`，把报告追加到 `agents/runs/keil-libs.report.md` 末尾（新增一节“续作”），并作为最后一条回复输出。
