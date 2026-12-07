
---

## 主会话补充（优先于上文）
- 写文档前核对以下已经确定的行为（以代码为准，有出入时以代码为准并在报告里列出）：
  - 保留区：`flash.reserveTailKiB`；用户代码的可移植接口是编译宏 `NODU_FLASH_RESERVE_START` / `NODU_FLASH_RESERVE_SIZE`（GCC 与 Keil 共用工程都可用）；GCC 另有链接符号 `__nodu_reserve_start` / `__nodu_reserve_size`，Keil 工程没有。F407 只接受末尾整扇区（可选值见 core-build 报告）。
  - 钩子：argv 数组不经 shell；参数不能含 `;`、`$<`、换行、`[`、`]`、空串；`run[0]` 含 `/` 时相对工程根，裸程序名按发起构建的客户端 PATH 解析（macOS 桌面应用合并登录 shell 的 PATH），结果里有解析出的 `program`；外部 `cmake --build` 时由 `nodu_prebuild` 执行，钩子改写的源文件要到下一次构建才编译；不做增量跳过。
  - 库：`libraries` 存在但缺 `scan` 时等同 `scan: []`；默认 `**/*.c`、`-w`、自动推断头文件目录；宏值不能含逗号；Keil 分组 `Lib <名称>`。
  - 字体：`builtin:12`（Fusion Pixel 12px，缺数学运算符区 U+2200–22FF）、`builtin:16`（GNU Unifont 16px）；字段 `exclude`、`layout`、`ascii`、`header`；警告不使构建失败。
  - 显存格式：`ssd1306`、`ssd1306-col`、`mono-hmsb`、`rgb565`、`rgb565-be`。
  - 环境变量：`NODU_STM32_TOOLKIT`、`NODU_CLI_RUNTIME`、`NODU_EMBEDDED_BIN`（开发与测试用）。
  - MCP：默认只读加编译（编译会运行工程的 CMake 脚本与钩子）；`--allow-device-write` 才有烧写、复位、写变量、串口发送；兼容芯片的确认是启动参数 `--confirm-compatible`；未给 `--project` 时只允许当前目录所在工程。
  - Windows 下 MCP 客户端通常不经 shell 启动，`nodu.cmd` 不能直接作为 `command`：给出 `"command": "<安装目录>\\Nodu.exe", "args": ["<安装目录>\\resources\\app\\node_modules\\@scope\\studio-extension\\resources\\cli\\nodu-cli.cjs", "mcp", ...], "env": {"ELECTRON_RUN_AS_NODE": "1"}` 形式的配置（路径以打包布局为准，先在 `desktop/scripts/package-electron.cjs` 核对）。macOS 给出 `nodu` 的符号链接用法。
- 未经实板或 Windows 验证的能力，按 `manual-todo.md` 在对应小节用一句话说明验证范围。
