# 验证记录

2026-12-26 使用 macOS arm64 工具包、隔离的 HOME 和临时工程验证。未访问 ST-LINK、串口或实板，没有执行烧写。真实调试器验证仅涵盖 GDB/MI 和符号解析，现场时序与设备租约使用测试替身。

## 真实 GDB

- 工具为随包的 Arm GNU Toolchain 14.2.Rel1。原命令只传帧号时，GDB 报 `Cannot specify --frame without --thread`。
- 使用真实 GCC 编译临时 Cortex-M3 项目。测试通过 ELF 符号确定 PC 和返回地址，并构造两个栈帧的 ELF32 core。用 GDB 读取同名变量，子函数为 22，切换到调用者为 11，切回仍为 22。每次局部变量与监视结果相同，全局帧保持为 0，PC 和 SP 与夹具一致。
- 运行 `node --test desktop/scripts/stm32-debug-offline.test.cjs`。默认查找 `desktop/.tools/stm32-release/<platform>-<arch>/arm-gnu/bin`，可用 `NODU_TEST_ARM_BIN` 指向配套工具目录。缺少工具时显式跳过，本次已运行且通过。

## 控制器与界面

- `npm --prefix desktop/scope-extension run compile` 与 `npm --prefix desktop/scope-extension run test:workbench` 通过。初始集成后的 213 项包括控制器、编辑器断点、监视与外设界面测试。另行运行共享协调器测试，验证独占及断开释放。
- 覆盖重复单步、过期和错序结果、同一暂停刷新、跨会话不比较、寄存器缺值、断开不重试、帧级错误、按工程保存、禁用存储和自定义 SVD 手动读取。监视项限 32 条，复杂表达式仅在面板内有效，清空列表不改工程。
- GUI 使用项目组件测试环境。实板断点、实际窗口焦点与特定探针的寄存器集合仍需硬件环境验证。
