主会话已独立跑过你的两条 Verification（76/76、10/10），通过。其他 lane 的报告带来几项需要你在自己范围内续作的事（契约已由主会话更新，请重读 `contracts.md` §2 的“保留区”“准备阶段”两条）。范围同前，另外允许修改 `desktop/scope-extension/resources/stm32/templates/common/Core/**`。其他实现者此刻只在 `nodu-probe` crate 里工作。

1. **准备阶段与 Keil 门禁**（contracts §2）：`configure` 接受 `prepare: true`，先执行准备阶段（钩子；第二波会在钩子之后接入字体生成，请把“准备阶段”做成一个明确的函数，字体步骤留好位置）再配置，结果带 `hooks`；`build` 接受 `prepared: true` 时跳过准备阶段。`prepared: true` 只在同时带 `expectedInputDigest` 时有效（否则忽略并照常执行准备阶段），避免外部调用者借此跳过钩子。测试覆盖：`configure{prepare:true}` 后 `build{prepared:true, expectedInputDigest}` 全程钩子只执行一次且输入摘要一致；钩子新生成的源文件出现在这次 configure 产生的 `compile_commands.json` 里。后端 `nodu-keil-build.ts` 的调用改动由第二波处理，你不用改。
2. **保留区的可移植接口**：设置了 `reserveTailKiB` 时，对 `firmware` 与每个库目标定义编译宏 `NODU_FLASH_RESERVE_START`（形如 `0x0800FC00u`）与 `NODU_FLASH_RESERVE_SIZE`（形如 `1024u`）；未设置时不定义。它们要出现在 `compile_commands.json`（Keil 生成器从那里取宏）。链接符号保留。测试用真实 GCC 编译一段使用这两个宏的代码并核对值（F103 与 F407）。
3. **宏值校验**：`libraries.items[].defines` 的值不允许含逗号（Keil 的 `Define` 以逗号分隔），侧车与 CMake 两处一致，报 `badManifest`。
4. **NMI 模板**：`templates/common/Core/Src/{{SERIES_LOWER}}_it.c` 的 `NMI_Handler` 改为调用 `HAL_RCC_NMI_IRQHandler()`（CSS 未开启时只检查标志）。确认 F1 与 F4 新建工程零警告编译，`templates.json` 里模板版本或摘要相关的记录、依赖模板原文的现有测试（包括 Keil 相关测试对 `*_it.c` 的假设）仍然成立；有需要别的 lane 同步的地方写进报告（firmware-kits 的 `clock-hse72` 组件用 `edits.find` 匹配旧的 `NMI_Handler` 写法，它会在你完成后同步）。
5. **blink 断言**：`catalog.rs` 的 `shipped_packs_load_and_list` 目前断言任何板卡都不提供 blink。放宽为“没有已核对 LED 的板卡不提供 blink”。新板卡包 `bluepill-f103c8`、`lckfb-dkx-f103c8` 有已核对的 LED，firmware-kits 随后会把 `blink` 加进它们的 `templates`；请让你的测试在加入前后都通过。
6. **升级说明**：`upgradeProject` 的结果增加 `notes`（字符串数组），在升级会改变编译行为时给出一句话说明（例如最早模板版本的 C11 改为 C99 且关闭 GNU 扩展）。预览与应用都返回。

完成后重跑两条 Verification 与相邻测试（`scripts/stm32-*.test.cjs`、`scope-extension/test/keil-*.cjs`、`workbench-delivery.cjs`、`workbench-peripheral-build.cjs`），把续作报告追加到 `agents/runs/core-build.report.md` 末尾（新增一节“续作”），并作为最后一条回复输出。
