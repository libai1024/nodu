# Design

## Context

已在基础版、完整离线版各新建六个工程。三个搭芯目录工程有固件和输入记录但没有内存表。对临时工程直接修改 CMakeLists.txt 会触发 unsupportedRecipe。保留原配方，在全新构建目录初始化链接参数后，三个原始 BIN 的 SHA-256 均保持不变，GNU ld 输出了内存表。

## Decisions

- `desktop/native/crates/nodu-embedded/src/build.rs` 在外部构建且适配器为 `dacir-directory-v1` 时设置 CMAKE_EXE_LINKER_FLAGS_INIT。已有配方和工具链文件不变，不覆盖目标或用户设置的链接参数。对应配置戳包含同一个选项，旧缓存按现有规则失效。使用现有解析器、预设维度缓存和构建结果，避免自行估算。从 swe-2-1-max 先前对构建输入边界的审阅出发，保留配方摘要和源码输入检查。使用现有 Project、Outcome 和 Failure，遵循 C-CUSTOM-TYPE、C-GOOD-ERR、C-DTOR-BLOCK。没有 rust-port 迁移。
- `desktop/scripts/stm32-arm-smoke.cjs` 使用隔离的工作区和已保存编辑器心跳，向实际随包服务请求新建、构建与第二次构建。覆盖六个模板、含空格目录、输入及固件摘要、容量和无 ESP32 数据。配套测试在 `desktop/scripts/stm32-arm-multilib.test.cjs`。Windows 的 `desktop/scripts/windows-installed-smoke.cjs` 在既有两工程体积测量完成后另测，不将额外工程计入该值。说明见 `desktop/scripts/stm32-runtime.md`。

## Risks / Trade-offs

选择链接器的原始统计而非按 BIN 长度推算 RAM。模板中的 ESP8266 是 F103C8 驱动的外设，不需安装 ESP32 平台。所有测试均在临时副本操作，不接入实板，不改用户工程、上游模板和公开发行。
