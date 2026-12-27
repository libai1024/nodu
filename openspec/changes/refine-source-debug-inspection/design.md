# Design

## Context

内置 ARM GDB 15.2.90 在实际执行原有的 `-stack-list-variables --frame 0 --simple-values` 时报告 `Cannot specify --frame without --thread`，旧测试对子进程只模拟了成功。原有 Watch 缺少帧选择，外设选择后仍可显示原寄存器；停核调试和实时观测使用不同的表达式语法。

## Goals / Non-Goals

保留现有协议，准确定位当前暂停的栈帧与 CPU，按上下文显示相邻停机值的差异。不改固件、工程的 debug.watch、设备租约、单步行为或实时观测，避免将表达式保存为可执行脚本。无需实板。

## Decisions

1. desktop/scope-extension/src/node/nodu-debug-controller.ts、nodu-debug-mi.ts 和 src/common 的调试类型负责 GDB/MI。查询并限定当前线程，按名称解析 ARM 寄存器，只查询存在的白名单编号，不切换全局线程或栈帧。每次异步读取前后检查会话与暂停身份，联系中断即作废。
2. src/browser/nodu-source-debug.ts、nodu-debug-pane.tsx 和调试检查模块负责工程存储、只读筛选、帧选择、差异、单项错误与乱序响应。按工程键在本机保存受限列表，禁止写入 nodu.json 或恢复原始值。层级、函数或文件变化时重置局部比较。变化不能仅用颜色表示。
3. test/workbench-debug*.cjs、test/gui-observe.cjs 以及 desktop/scripts/stm32-debug-offline* 分别验证控制器、界面和工具包。真实 GDB 只与临时测试 ELF 和模拟目标通信，不加载用户初始化文件，不访问 USB 设备。
4. 沿用 swe-2-1-max 的 audit-embedded-and-coordinator 第 94、106、123 行对表达式边界、信任和 unknown 校验的建议，第 3 项临时文件冲突用独立随机目录规避。遵循 BeautifulRust C-GOOD-ERR、C-CUSTOM-TYPE、C-DTOR-BLOCK；未迁移 Rust，rust-port 无新映射。

## Risks / Trade-offs

GDB 不同目标的寄存器编号有差异，以返回的名字为准，缺项明确提示。自动恢复限制为有限的简单表达式，保留临时只读复杂表达式。失效的读取在等待期间结束，不再发起后续读取。
