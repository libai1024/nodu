# Tasks

## 1. 让 GDB 正确读取选中帧和 CPU

范围为 desktop/scope-extension/src/node/nodu-debug-*.ts、src/common 调试类型、test/workbench-debug.cjs、desktop/scripts/stm32-debug-offline*。执行 `npm --prefix desktop/scope-extension run compile`、`node --test desktop/scope-extension/test/workbench-debug.cjs` 和 `node --test desktop/scripts/stm32-debug-offline.test.cjs`。

- [x] 1.1 以实际 ARM GDB 验证线程与帧的绑定、监视和内核寄存器读取，并拒绝跨暂停和会话的过期读数。

## 2. 调试面板与工程隔离

范围为 desktop/scope-extension/src/browser/nodu-{source-debug,debug-*}、style、test/workbench-debug*.cjs、test/gui-observe.cjs。执行 `npm --prefix desktop/scope-extension run test:workbench` 和 `openspec validate --all --strict`。

- [x] 2.1 增加按工程记忆、同帧刷新、变化提示和单项错误隔离，清除已失效的外设及内存现场。
- [x] 2.2 补充会话切换、连续单步、面板关闭与本地存储异常回归并记录验证边界。
