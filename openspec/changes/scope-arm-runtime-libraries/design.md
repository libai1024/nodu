# Design

## Context

首次 [Windows 验收](https://github.com/libai1024/nodu/actions/runs/51957491798) 测出两版安装都包含 8,332 个 Arm GNU 文件。Windows 使用固定旧发行版作为工具输入，最新的桌面代码和安装清单由本次构建生成。macOS 的开发和正式组装分别使用 Node.js 和 Python，均只保留两个多库目录。以 GCC 的实际选择验证目标库可用性。

## Goals / Non-Goals

- 在不触碰源文件树的前提下缩小 Windows 全新安装，修复 Apple Silicon 目标运行库缺失。保留原有 C、Windows C++、默认探测、GDB 和许可证。覆盖 10 个芯片配置及额外的软浮点兼容组合。
- 不增加新设备驱动或 MCU 支持，不卸载既有工具，不更改项目 ABI、启动、烧录、调试租约或网站，不改写既有发布资产。

## Decisions

1. desktop/scripts/stm32-arm-multilib.json 与 stm32-arm-multilib.cjs 维护 14.2.rel1 的受支持目标和工具库边界。只识别 GCC、Newlib 和 C++ 目标头文件的精确子路径，保留通用目录。Windows 在 package-stm32.cjs 的发行复制阶段选择，不删除输入。保留原有文件摘要，重建输出总量。未知编译器版本或目标缺失应明确报错。
2. desktop/scripts/build-toolkit.cjs 和 prepare-stm32-release.py 读取同一份目录列表。macOS 延续 C 工具包，明确排除未配套的语言库。对旧工具包或版本错误提示重新准备，不能通过改路径让编译器链接错误的 ABI。
3. desktop/scripts/stm32-arm-smoke.cjs 从项目芯片清单读取每个目标的实际参数，补测软浮点和软传参，核对 GCC 定位的真实库、链接映射和符号。Windows 在已安装环境执行同样的检查，另运行 C++。验证完成后只保留测量值。
4. .github/workflows/nodu-windows.yml 与 desktop/scripts/windows-installed-smoke.cjs 负责安装验收、离线重开、结果归档。目标参数不由工程脚本传入。遵从已有 swe-2-1-max 对临时文件碰撞的审计结论，使用新建独占目录并只移除本次生成的文件。保持 BeautifulRust 的 C-GOOD-ERR、C-CUSTOM-TYPE、C-DTOR-BLOCK 和 rust-port 边界，未移植 Rust 或新增硬件命令。

5. desktop/native/crates/nodu-embedded 的 src/toolkit.rs、src/service.rs 与 tests/toolkit_cache.rs 使用清单、工具根目录和文件元数据判别可复用的历史校验。快速检查只查文件状态，完整检查始终重新计算内容摘要，不能宣称快速检查能发现保留元数据的任意内容变化。与工程锁定、构建缓存和工具版本字符串相互独立。

## Risks / Trade-offs

- 原始交叉编译器用于更多架构。缩减限于当前 Nodu 声明的功能范围，完整原始输入仍可独立使用。若新增芯片，真实编译探测必须覆盖其多库目录。
- 发行包总大小随编译和归档顺序略有差异。只从两次实际 Windows 验收和清单推断变化。编译与符号读取成功不代表所有板卡的启动和硬件支持已经验证。
