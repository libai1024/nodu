
---

## 主会话补充（优先于上文）
- 本轮只评审**第一波**的改动：core-build、probe、cli-mcp、keil-libs、firmware-kits、font（报告都在 `agents/runs/`）。第二波（侧车接入观测、组件、字体、主机测试）尚未开始，不在本轮范围。
- 产出写到 `/Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/review-wave1.md`（不是 `review.md`），最终报告写到 `agents/runs/review-w1.report.md`。这两个文件是你唯一可以写的文件。
- core-build 与 probe 此刻各有一项小的续作在进行（`nodu-embedded` crate、`templates/common`、`nodu-probe` crate 的个别文件可能在你阅读时变化）；以你读到的内容为准，发现前后不一致时注明读取时间。
- 第一波各 lane 已自报的未验证项（Windows、Keil 实编、实板）不必重复列出，除非你认为其中某项的风险被低估。
- 评审深度优先于覆盖面：设备安全（保留区、观测白名单、`write_memory` 地址校验）、钩子执行、清单与 CMake 的字符串处理、MCP 白名单与信任、升级构建文件对用户文件的影响，这几块请逐行读实现并尝试构造反例；能在临时目录里用真实命令复现的就复现。
