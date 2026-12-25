主会话已独立跑过 `cargo test -p nodu-probe`（35/35），通过；你建议的契约登记项已写入 `contracts.md`（请重读 §1 的 `framebuffers[].format` 与 §3.2）。一项续作，范围同前：

- 增加显存格式 `ssd1306-col`：列优先布局 `GRAM[x][page]`（常见于 `uint8_t OLED_GRAM[128][8]` 一类驱动，字节下标为 `x * pages + page`，每字节纵向 8 像素、最低位在上）。同时支持符号是二维数组 `[width][pages]` 的情况（按总字节数与宽高校验即可）。补测试（已知字节到已知像素、与 `ssd1306` 对同一画面的两种存放方式解码结果一致），更新 `README.md`。

此刻另一个实现者在 `nodu-embedded` crate 里工作，`cargo` 工作区级的暂时性报错与你无关时重试即可。完成后把续作报告追加到 `agents/runs/probe.report.md` 末尾（新增一节“续作”），并作为最后一条回复输出。
