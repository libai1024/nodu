# Nodu 开发工作台验收记录

2026-11-05 完成八项功能的软件实现与开发版验收。当前交付位于现有工作区，入口为项目菜单“开发工作台”或 F1 搜索“Nodu 开发工作台”。

## 已实现功能

| 功能 | 当前能力 |
| --- | --- |
| ST-LINK 在线调试 | OpenOCD/GDB、断点、暂停/继续/单步、局部变量、Watch、调用栈、内存、基础寄存器和 SVD |
| Keil 导入 | Target 检查、文件/宏/头文件/链接语义报告、独立目录转换、真实 GCC 构建后发布 |
| 外设与接线 | OLED、DHT11、BH1750、继电器、有源/无源蜂鸣器、资源冲突、接线存储、事务更新及模块测试副本 |
| 故障与运行观测 | HardFault 状态及异常栈、源码定位、串口数值曲线、范围/超时统计、报告及 AI 草稿上下文 |
| 多构建配置 | 具名配置、宏/路径/源码/优化设置、切换、正常构建入口批量验收及恢复 |
| 工程交付 | 独立依赖和固件、接线/报告/校验摘要、最终目录 GCC 重建、原生工程 Keil 更新及可用实编 |
| 工具包管理 | 本地/HTTPS 安装、摘要验证、损坏修复、按工程选择、回退与共享服务并发保护 |
| OneNET/MQTT | 私有配置、物模型、查询/设置/回读、独立 MQTT 测试身份、订阅/上报和平台回执区分 |

## 软件验证

| 验证 | 结果 | 证据 |
| --- | --- | --- |
| Node 全量回归 | 1183 项，1178 通过，0 失败，5 环境跳过 | evidence/node-regression.txt |
| TypeScript 编译 | 通过 | evidence/typescript-build.txt |
| Rust macOS | 54/54 通过 | evidence/native-regression.txt |
| Rust Windows | 49/49 通过 | evidence/windows/native-guard/rust-tests-windows-r2.txt |
| 原生资源构建 | macOS arm64/x64 构建并暂存，Windows exe 实机验证后暂存 | evidence/native-build-stage.txt、evidence/windows/native/metadata.json |
| 外设真实 GCC | F103/F407 组件全集及五类模块副本共 12 个工程通过 | Node 回归中的 peripheral build 用例 |
| 交付 Keil 合同 | Windows 4/4，F103/F407 的 GCC、AC5、AC6 通过，Keil 零警告 | evidence/windows/delivery-keil-contract-tests.txt、delivery-keil-contract/summary.json |
| 真实浏览器流程 | 11 项通过，800px 无页面横向溢出，零运行时错误 | evidence/ui-acceptance.json |
| 真实 Electron | 八个面板可达，零运行时错误 | evidence/electron-smoke.json、electron-workbench.png |
| 许可证 | desktop 下 1681 文件扫描通过 | evidence/license-check.txt |
| 差异检查 | git diff --check 通过 | 当前工作区检查 |

五个环境跳过项分别为两项需要私有种子的仿真集成、两项上游工具包发行更新，以及一项 Windows 安装器装配。Windows 实际后端、原生程序、GDB、导入、构建与交付另有实机证据。

在仓库 desktop 目录执行核心命令。

```sh
export PATH=/opt/homebrew/opt/node@24/bin:$PATH
npm run compile --workspace @scope/studio-extension
NODU_WORKBENCH_TOOLKIT="$PWD/.tools/stm32/darwin" \
NODU_PERIPHERAL_TOOLKIT="$PWD/.tools/stm32/darwin" \
node --test --test-concurrency=4 scope-extension/test/*.cjs scripts/*.test.cjs
npm run check:licenses
cd native
/Users/wangwei/.cargo/bin/cargo test -p nodu-embedded --lib
```

浏览器和 Electron 的界面验收脚本保存在 evidence/ui-acceptance.cjs 与 evidence/electron-smoke.cjs，使用真实后端、独立临时工程及测试配置。

## 实物与云端核对

ST-LINK/V2 已只读识别 STM32F103、ID 0x410、64 KiB，读保护关闭。本次比较了从 Flash 起点开始的 63136 字节，摘要与当前智慧教室源码副本的构建产物不同。源码级停核调试和 HardFault 实板验收需要匹配 ELF/固件。

新 CloudController 完成真实 OneNET HTTPS 只读查询，HTTP 200、平台 code 0，45 个字段类型校验通过。上报年龄约 73.6–75.5 小时，0 个字段满足 15 秒时效。证据为 evidence/cloud/readonly-onenet-result.json。

## 支持范围与现场待办

Keil 导入首批覆盖经过检查的 F103C8/F407ZG C 工程，复杂汇编、库和链接语义通过转换报告列出适配项。局部变量随所选栈帧显示，Watch 使用当前停点上下文。

用户休息前要求将人工协助项集中记录，manual-todo.md 保留未完成复选框，覆盖匹配固件调试/HardFault、实际模块声光数据、新鲜云上报与控制恢复、Windows 交互桌面及后续发行安装验收。

使用流程见 docs/embedded-workbench.md。
