# 验收结果汇总（RESULTS）— 2026-12-06_add-field-feedback-toolchain

记录时间：2026-12-07 03:08 CST

## 1. 全量自动化回归与合规门禁（`task-acceptance`）

均在隔离的临时 `NODU_DACIR_HOME` 与 `NODU_EMBEDDED_HOME` 下执行，全程未触碰 `~/.nodu`、`~/.nodu-dacir`、`/Applications/Nodu.app` 与用户毕设工程原目录，未访问任何 ST-LINK 或目标实板。

| 检查项 | 命令摘要 | 结果 | 证据文件 |
| --- | --- | --- | --- |
| TypeScript 编译 | `npm run compile --workspace @scope/studio-extension` | 0 错误 | [full-regression.log](file:///Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/evidence/acceptance/full-regression.log) |
| 原生双架构暂存与 CLI 单文件包 | `npm run build:native && node scripts/build-cli.cjs` | macOS `arm64 + x86_64` 通用二进制已暂存至 `resources/bin/darwin-{arm64,x64}/`；`resources/cli/nodu-cli.cjs`（2.6 MiB）已重打包 | — |
| Rust 三 crate 全量测试 | `cargo test -p nodu-embedded -p nodu-probe -p nodu-font` | **192/192 通过，0 失败，0 跳过**（`nodu-embedded` 106、`nodu-probe` 47、`nodu-font` 39；基线为 54） | [full-regression.log](file:///Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/evidence/acceptance/full-regression.log) |
| Node 全量回归套件 | `node --test --test-concurrency=4 scope-extension/test/*.cjs scripts/*.test.cjs` | **1385 项：1380 通过，0 失败，5 环境跳过**（相较开工前基线 1183/1178 新增 **202** 项测试，0 回归） | [full-regression.log](file:///Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/evidence/acceptance/full-regression.log) |
| 离线发布许可材料包重生成与核验 | `collectPackageLicenses` + `writeNativeLicenseBundle` + `package-licenses.test.cjs` | **848 包 / 1163 份材料 / 0 缺项**（含 `Cargo.lock` 181 个外部 crate + Rust 运行时共 182 条原生记录，以及内置 `Fusion Pixel Font` 与 `GNU Unifont`）；无 Rust/无网络离线核验通过；单测 **11/11 通过** | `resources/licenses/native-dependencies/manifest.json` |
| 源码许可与品牌视觉门禁 | `npm run check:licenses && npm run check:brand` | `check-licenses` 扫描 **1849** 个文件 clean；`check-brand` **219** 个 UI 源文件 clean、122 组对比度全部达标 | [full-regression.log](file:///Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/evidence/acceptance/full-regression.log) |
| 界面真实无头浏览器渲染检查 | `evidence/gui/ui-render.cjs` | **21/21 检查项通过**，深浅双主题与 800 px 窄窗口 18 张截图正常，0 运行时报错 | [ui-render.json](file:///Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/evidence/gui/ui-render.json) |
| 第一波 + 第二波独立安全与质量评审 | `review-wave1.md` + `review.md` | 全部严重/高/中/低风险项均已修复并由回归用例覆盖（0 未关闭项） | [review.md](file:///Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/review.md) |

## 2. 毕设工程临时副本端到端验收

将用户毕设工程 `/Users/wangwei/Project/BYSJ/2026/202613008N-基于STM32与颜色传感器的果实成熟度分级系统设计/stm32_firmware` 拷贝至隔离临时目录（原目录只读未改动），完整演练实战迁移闭环（证据日志：[thesis-copy-e2e.log](file:///Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/evidence/acceptance/thesis-copy-e2e.log)）：

1. **升级构建文件（`v1 → v2`）**：`nodu upgrade` 预览不写盘并准确给出 `gnu11 → C99` 兼容说明；`nodu upgrade --apply --json` 原地完成 3 个构建文件升级。
2. **声明式第三方库替代手写 `CMakeLists.txt`**：删除手写的 `file(GLOB NODU_VENDOR_MQTT ...)` / `target_sources` / `target_include_directories`，改由 `build.libraries`（`scan: ["ThirdParty"]`，`MQTTPacket` 与 `sha256` 设 `optimize: "s"`，`jsmn` 自动识别为纯头文件库）驱动，编译出独立目标 `nodu_lib_MQTTPacket`、`nodu_lib_sha256` 并通过 Keil 共用工程兼容门禁。
3. **跨平台内置点阵字模替代手写 Python + Swift 脚本**：删除 `tools/generate_font12.py`、`tools/raster12.swift` 与旧 `App/oled_font.c`，配置 `fonts`（`builtin:12`、`layout: "rows-lsb"`、`ascii: true`），`nodu fonts --json` 自动扫描 `App/` 与 `Core/Src/` 生成 `App/oled_font12.c/.h`（**281 个字形，7009 B，0 缺字警告**）。
4. **片内 Flash 末尾 1 KiB 标定页保留**：设置 `flash.reserveTailKiB: 1`，编译期 `#if NODU_FLASH_RESERVE_START != CALIB_FLASH_PAGE_ADDR`（`0x0800FC00`）断言通过；产物记录与擦除计划标注 `末尾 1 KB 保留区（0x0800FC00 起）不擦除`，可用 Flash 精确折算为 63 KiB（64512 B）。
5. **`debug` vs `size-debug` 与体积透视**：
   - `debug` 档位：Flash 占用 `52432 B / 64512 B (81.27%)`，自动触发 `≥ 80%` 构建体积报告。
   - `size-debug`（`-Os -g3`）档位：Flash 降至 **`47564 B / 64512 B (73.7%)`**（节省 **4.8 KiB** 同时保留完整 DWARF 调试符号）；`nodu size --top 8` 清晰拆分 `工程代码`（30357 B）、`MQTTPacket`（6909 B）、`HAL`（5789 B）、`sha256`（892 B）及最大符号 `g_font12_bitmaps`（5604 B）。
6. **离线 ELF 符号解析（含文件静态显存）**：`nodu symbols g_fb` 离线定位 `oled.c` 内的文件静态显存数组 `g_fb`（`0x2000128E`，`uint8_t[1024]`，`.bss` 段）。
7. **外部零环境变量 CMake 构建**：清空 `build/debug` 并在 `env -i`（无任何 `NODU_*` 环境变量，仅 `cmake` 与 `ninja` 在 `PATH`）下执行 `cmake --preset debug && cmake --build --preset debug`，通过 `.nodu/configure.json` 自动回退解析工具包，生成完全一致的固件（`FLASH: 52432 B, RAM: 10952 B`）。
8. **主机单元测试（`host-test` + `nodu test`）**：`nodu component add host-test --apply` 写入单测脚手架，`nodu test` 在本机 Clang + ASan + UBSan 下运行 **2/2 通过**。

## 3. 待人工授权与跨平台事项（`task-hardware` / `manual-todo.md`）

详见 [manual-todo.md](file:///Users/wangwei/Model/k210-studio/.spec/specs/2026-12-06_add-field-feedback-toolchain/manual-todo.md)：
- **实板只读验证**（请用户接回 ST-LINK 后授权执行）：不停机读取 `uwTick` 递增确认 CPU 未暂停、按符号读取 `g_cs`/`g_scale`、读取 `oled.c::g_fb` 转 PNG 与实屏核对，以及核对 `probe.report.md` 中的 OpenOCD 实机响应假设。
- **实板烧写类验证**（默认不执行，除非用户另行授权）：`nodu_rtt` 实板双向收发、`reserveTailKiB: 1` 烧写后 `0x0800FC00` 标定页不变、HSE 72 MHz + CSS 失效回退 HSI。
- **Windows 构建机与实机验证**：在 Windows 构建机运行 `npm run build:native` 更新 `resources/bin/win32-x64/nodu-embedded.exe`，并在 Windows 实机验证 CLI 启动器、PATH 指引、钩子进程树回收、Keil µVision AC5/AC6 实编及安装包资源装配。
