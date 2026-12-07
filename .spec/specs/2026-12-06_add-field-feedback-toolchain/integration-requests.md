# 集成请求台账

各 lane 报告里提出、需要别的 lane 或主会话处理的事项。处理后勾选并写明落点。

## 来自 keil-libs
- [x] IR-1 `nodu-embedded-model.ts` 的 `keilFilesChanged` 传入工程清单：`affectsKeil(relative, structureChanged, this.project?.manifest)` → gui（已完成）
- [x] IR-2 `nodu-embedded-server.ts` 调 `buildWithKeil` 时转发其余构建参数（`size` 等） → integration（已完成）
- [x] IR-3（侧车一侧已由 core-build 续作完成）准备阶段与 Keil 门禁的先后（contracts §2 已登记 `prepare` / `prepared`）：侧车实现 → core-build 续作；`nodu-keil-build.ts` 调用改动 → integration（已完成）
- [x] IR-4 保留区的可移植接口改为编译宏 `NODU_FLASH_RESERVE_START` / `NODU_FLASH_RESERVE_SIZE`（contracts §2 已登记） → core-build 续作；Keil 侧随编译命令自动带上，文档说明 → docs
- [x] IR-5 `embedded-core/profiles.json` 登记新模板摘要（HAL72 用例）；`workbench-delivery` 的 `deliveryAbsolutePath` 对新 `nodu.cmake` 的误报 → core-build 续作 / integration
- [x] IR-6 contracts 写明 `libraries.scan` 缺省等同 `[]` → 主会话已改 contracts §1
- [x] IR-7 宏值含逗号会被 Keil `Define` 拆开：清单校验禁止宏值含逗号 → core-build 续作

## 来自 cli-mcp
- [x] IR-8 `nodu-embedded-server.ts` 保留 `detachTransport` 字段与 `extensionDir()` 的 try/catch（CLI 依赖） → integration（已完成）
- [x] IR-9 界面调用 `cliShimStatus()` / `installCliShim()`，macOS 传 `{loginShell: true}`，Windows 展示 `directory` 与 `manual` 步骤 → gui（后端入口 `cliStatus`/`cliInstall` 已由 integration 暴露，gui 已完成接线）
- [ ] IR-10 提交时 `resources/cli/nodu` 以 100755 入库 → 交接说明
- [x] IR-11 文档记录 `NODU_CLI_RUNTIME`、`NODU_EMBEDDED_BIN`、`NODU_STM32_TOOLKIT` → docs（已完成）
- 提示：共同服务校验资源树摘要，服务运行期间 `resources/stm32` 变化会让新连接 `versionMismatch`；端到端测试使用冻结的扩展根副本

## 来自 probe
- [x] IR-12 侧车接入方式：依赖登记、`stlink.rs` 抽出只含配置的启动参数、会话期间持探针锁、挂起即 `close()` 恢复即重新 `open()`、会话损坏时重建 → integration（已完成）
- [x] IR-13 contracts 登记函数内静态变量语法、`listSymbols.expression`、透传错误码、`readMemory` 可读范围、白名单实际形态 → 主会话已改 contracts
- [x] IR-14 `resources/licenses/native-dependencies/manifest.json` 的 `cargoLockSha256` 需在 Cargo.lock 定稿后重新生成（新增 gimli、object 等） → 主会话已完成（182 包 / 369 份材料，离线核验通过）
- [x] IR-15 增加显存格式 `ssd1306-col`（列优先 `GRAM[x][page]`，contracts §1 已登记） → probe 续作
- 待实板核对的 OpenOCD 行为假设 9 条，见 `agents/runs/probe.report.md`「未完成或未验证」→ task-hardware

## 来自 firmware-kits
- [x] IR-16 `listComponents` / `addComponent` 按 `docs/stm32-components.md` 的清单格式与安装规则实现（`requires`、选项替换、`edits`、锁文件 `components.<id>`） → integration（已完成）
- [x] IR-17 `test` 方法按主机测试输出协议实现（`NODU_TEST_*` 行、崩溃判失败、`unavailable`） → integration（已完成）
- [x] IR-18 RTT 控制块地址优先取 ELF 的 `_SEGGER_RTT`，找不到再扫描 RAM → integration（已完成）
- [x] IR-19（core-build 续作改模板，firmware-kits 续作同步 edits 与测试）模板 `{{SERIES_LOWER}}_it.c` 的 `NMI_Handler` 改为调用 `HAL_RCC_NMI_IRQHandler()`，并同步 `clock-hse72` 的 `edits.find` 与测试断言 → core-build 续作（模板）+ firmware-kits 续作（组件与测试）
- [x] IR-20（Rust 断言与两块新板 blink 已完成；`stm32-host.test.cjs` 已由 integration 放宽）放宽“无已核对 LED 的板卡不提供 blink”的断言后，两块新板的 `templates` 加入 `blink` → core-build 续作（Rust 测试）+ firmware-kits 续作（board.json）+ integration（`stm32-host.test.cjs`）
- [x] IR-21 板卡包新增可展示字段 `clock.note`、`boot.verified`、`sources[].url/checked` → gui（已完成）
- 未核对：立创·地阔星晶振频率（按 8 MHz，`clock.verified: null`）；实板 RTT 与 CSS 回退 → manual-todo

## 来自 font
- [x] IR-22 侧车接入 `nodu_font::generate_project`，`setProjectOptions.fonts` 用 `parse_value` + `validate_all` 校验，警告不使构建失败 → integration（已完成）
- [x] IR-23 contracts 登记 `fonts[]` 可选字段、错误码与警告码、结果项 `warnings` → 主会话已改 contracts
- [x] IR-24 `package-licenses.cjs` 的发布清单登记两套内置点阵字体（材料在 `resources/fonts/licenses/`） → polish-followup（已完成）
- [x] IR-25 可选：根 `Cargo.toml` 加 `[profile.dev.package.nodu-font] opt-level = 3` → integration（已完成）
- 已知缺口：`builtin:12` 不含数学运算符区（U+2200–22FF），走缺字占位并告警 → docs 说明

## 第一波评审（review-wave1.md）的处理分派
无严重问题。高 1 项、中 8 项、低 15 项，分派如下（处理后在 review-wave1.md 勾选）：

| 编号 | 问题 | 落点 |
| --- | --- | --- |
| R-H1 | `flashImage` 打不开工程时保留区检查放行 | core-build 续作 2（integration 结束后） |
| R-M1 | 钩子裸程序名在侧车与外部 CMake 下解析到不同程序 | core-build 续作 2（侧车：按请求传入的 PATH 解析并回报解析结果）+ 主会话（后端与 CLI 传入 PATH） |
| R-M2 | `build{clean, prepared}` 删掉准备阶段产物 | core-build 续作 2（`prepared` 时忽略 `clean`；`configure{prepare}` 接受 `clean`）+ keil-libs 续作（门禁在 configure 时传 `clean`） |
| R-M3 | 表达式下标地址运算溢出 | probe 续作 2 |
| R-M4 | 清单校验不接受 `ssd1306-col` | core-build 续作 2 |
| R-M5 | Keil 门禁与保留区片段文本强耦合 | keil-libs 续作（只认标记行与 `__nodu_reserve_size`） |
| R-M6 | 端到端测试缺省用 11 月 5 日的暂存侧车 | 主会话：总验收前 `npm run build:native` 重新暂存；Windows 暂存二进制过期记入 manual-todo |
| R-M7 | MCP 让模型自己确认兼容芯片 | cli-ext 续作（改为启动参数 `--confirm-compatible`） |
| R-M8 | Windows 下 `nodu.cmd` 不能直接作 MCP `command` | docs（按平台给配置）；gui 的“复制 MCP 配置”按平台生成（可选） |
| R-L | 钩子参数含 `[`、`]`、空串；CMake 路径校验可被方括号绕过；`run[0]` 反斜线；钩子超时用例断言孙进程；升级跟随符号链接与整体重写清单；`size-debug` 提示循环与 `to`；摘要表只增不减的测试；`sizeReport` 缺省 bundle 校验 | core-build 续作 2 |
| R-L | `Launch::validate` 可限定工具包脚本；已回收后仍 `killpg`；RTT 启动前校验控制块缓冲区在 RAM 内；README 写明端口残余风险 | probe 续作 2 |
| R-L | MCP 未给 `--project` 时的行为；`untrusted` 标注范围；`nodu_monitor_read` 串口约束；`nodu_build` 注解；`monitor` 终端控制字符；App Translocation | cli-ext 续作 |
