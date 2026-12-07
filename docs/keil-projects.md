# Nodu 与 Keil 5 共用工程

0.2.4 支持原生 **STM32F103C8T6 / STM32F407ZGT6** HAL 工程及 F103 HAL 72MHz 适配；支持每文件独立的宏和头文件路径。`nodu.json` 声明的第三方 C 库按库分组（见[第三方库](#第三方库)）。外部 CMake、搭芯 SPL 目录适配、额外 GNU 汇编/C++ 或预编译库（`.a`）需先适配，不能丢弃后继续生成。业务源码采用 GCC、AC5、AC6 共用的 C99 写法，详见 [0.2.4 约定](0.2.4/README.md)。

## 使用

- 在文件菜单选择 **Keil 工程 → 生成 Keil 工程**。生成后同一位置变为 **更新 Keil 工程**。
- 每次编译受支持的 STM32 工程都会强制检查并更新 Keil 配置；与后台维护开关无关。Windows 检测到 Keil 后，使用已安装的 AC5/AC6 后台实编，任何验证失败都会阻止本次构建。
- 在项目的 **工程设置** 中可开启 **自动维护 Keil 工程**，默认关闭，保存于当前项目的 `nodu.json`；此开关只控制编辑后的空闲维护。
- 自动维护在 Nodu 打开该项目期间生效，新增、删除、重命名源码或修改 CMake/HAL 配置后更新；正在编译或有未保存修改时等待。
- Windows 检测到已安装的 Keil 后显示 **在 Keil 中打开**，先保存并更新工程，再启动 µVision。Mac 可以生成、更新并交付工程给 Windows。
- 文件和项目菜单均提供 **打开项目… / 最近项目**；未知芯片由用户手动选择。

生成的入口为 `MDK-ARM/Nodu.uvprojx`，包含 `Nodu AC6` 和 `Nodu AC5` 两个目标。选择本机已安装并授权的 Arm Compiler 6 或 5。Keil 和 Nodu 引用同一套 `Core`、`Board`、`App` 及第三方库源码，无需复制编辑内容。

HAL/CMSIS 和编译器专用启动、串口运行库文件由本地工具包提供，生成过程不下载文件。Keil 本身、编译器许可和匹配的 STM32F1xx DFP 由用户现有 Keil 环境提供，本功能不安装 Keil。初始下载配置为 ST-LINK/SWD；其他探针可在 Keil 中自行配置。智慧教室完整工程已通过 AC5/AC6 编译；AC6 固件通过此前实板下载、读回及云端上传验证。0.2.4 转换后的 AC6 程序与该实板版本逐字节一致。

本机没有 Keil 时保留本地编译和烧写，输出明确区分“兼容检查通过”和“Keil 实编通过”。静态检查不冒充编译器实测。验证前清除旧构建指针，GCC 开始时在编译锁内核对输入摘要，期间源码改变则拒绝或标为过期。

## 更新边界

Nodu 维护自身文件分组、宏、包含路径、优化级别和芯片配置，并使用实际 CMake 编译数据库作为来源。Keil 调试设置、用户自建分组、已有文件的单独配置和 `.uvoptx` 保留。手动修改 Nodu 管理的编译设置或支持文件时，更新停止并提示冲突，不自动覆盖。

`MDK-ARM/.nodu-keil.json` 是维护基线，应随工程保留。已有其他内容的 `MDK-ARM` 目录不会被接管。首次生成不更改 GCC 启动文件或 newlib 的 `syscalls.c`；Keil 输出不使 Nodu 的 GCC 构建变为过期。

转换依据实际 GNU 应用区、RAM 段、堆栈和配置保留区。自定义 Keil scatter/启动参数若与 GNU 配置不一致，会停止并要求合并。

`nodu.json` 的 `flash.reserveTailKiB` 由 `nodu.cmake` 在构建目录生成的链接脚本片段实现；生成器按 Nodu 标记与 `__nodu_reserve_size` 赋值识别该片段，并与工程和库编译命令中的保留区宏交叉核对，其他附加链接脚本仍需先适配。Keil scatter 的 `LR_IROM1`/`ER_IROM1` 相应缩小为应用区，程序进入保留区时 armlink 报错，保留区大小记入 `MDK-ARM/compatibility.json` 的 `layout.reserve`。保留区在 Keil 共用工程里的可移植接口是编译宏 `NODU_FLASH_RESERVE_START` 与 `NODU_FLASH_RESERVE_SIZE`（Keil 工程不提供链接符号 `__nodu_reserve_start`、`__nodu_reserve_size`，引用这两个符号的代码在 Keil 下无法链接）；在 Keil 的下载设置中选择 Erase Full Chip 会清掉保留区。

## 第三方库

### 分组

- 库由 `nodu.json` 的 `build.libraries` 决定：`scan` 中每个目录的一级子目录各是一个库，`items[].path` 也各是一个库；文件属于包含它的最深一层库根。直接放在 `ThirdParty/` 根下的 `.c` 不属于任何库，仍在 `Nodu Application`。
- 分组名为 `Lib <库名>`，库名取库根目录名。两个库根目录同名时（例如 `ThirdParty/util` 与 `Lib/util`），改用工程内相对路径：`Lib Lib/util`、`Lib ThirdParty/util`。
- 分组顺序固定：`Nodu Application`，各 `Lib <库名>`（按名称的字符编码排序），`Nodu HAL`，`Nodu Startup`。新增的库分组插在前一个 Nodu 分组之后；用户自建分组保持原位置。
- 分组中的文件以实际编译数据库为准，`sources`、`exclude` 排除的文件不出现；只有头文件的库不建分组，只通过头文件路径体现。
- 清单没有 `libraries`，或 `"scan": []` 且没有 `items` 时，生成结果与之前完全一致：所有业务文件都在 `Nodu Application`。

### 头文件路径与宏

- 每个文件的宏与头文件路径（文件级 `Define`、`IncludePath`）与该文件的实际编译命令一致，`-D`、`-I`、`-isystem` 按原顺序写入。
- 工程含库时，Target 级 `IncludePath` 取用户代码（`Nodu Application` 中的文件）编译命令共有的路径，所以库对外公开的头文件目录在 Target 级，Keil 中新建的文件也能直接包含库头文件。只出现在库自身编译命令里的路径与宏只写在该库的文件上。Target 级宏仍取全部文件共有的宏。

### 警告与优化

库文件按实际编译命令设置文件级选项；用户代码与 HAL 文件沿用 Target 设置，与之前相同。

| 库文件的 GCC 选项 | AC6（`Nodu AC6`） | AC5（`Nodu AC5`） |
| --- | --- | --- |
| `-w`（`warnings: "off"`，缺省） | Warnings 为 No Warnings，Misc Controls 追加 `-w` | Warnings 为 No Warnings（`-W`） |
| `-O0` | Optimization `-O0`，Misc Controls `-O0` | Level 0，`-O0` |
| `-Og`、`-O1` | `-O1`（armclang 没有 `-Og`） | Level 1，`-O1` |
| `-O2` | `-O2` | Level 2 并勾选 Optimize for Time，`-Otime -O2` |
| `-O3` | `-O3` | Level 3 并勾选 Optimize for Time，`-Otime -O3` |
| `-Os` | `-Os balanced` | Level 2，`-Ospace -O2` |
| `-Oz` | `-Oz image size` | Level 3，`-Ospace -O3` |

- 以文件编译命令中最后一个 `-O` 为准。库文件的级别与用户代码相同时（例如 `optimize: "default"`），沿用 Target 的体积优化（AC6 `-Oz`，AC5 `-Ospace -O2`）；不同时才写入上表的文件级设置。
- Nodu 的 Keil Target 本身使用 No Warnings，GCC 的 `-Wall -Wextra`（含 `warnings: "on"` 的库）不映射为 Keil 警告；HAL 的 `-w` 也无需单独设置。

### 更新规则

- 新增库时插入对应分组。Keil 中已有同名的自建分组时，更新停止并提示先改名，原工程不被覆盖。
- 库仍存在时，在它的分组里手工增删文件与其他 Nodu 分组一样视为冲突，更新停止。
- 库被移除（目录删除或从清单移除）时，只删除该分组中由 Nodu 生成的文件；用户自己添加的文件保留，分组随之成为自建分组；分组为空时删除。
- 用户自建分组及其文件不会被删除。

### 自动维护的触发

`nodu.json`、任意 `.c/.h/.s` 的修改，以及库位置（`scan` 目录及其中的库目录、`items[].path` 及其上级目录）里的新增、删除和重命名（包括目录）都会触发自动维护判断；结果不变时不改写文件。

### 已知限制

- 库源码与业务源码一样经过 C99/Keil 共用检查。检查按文本进行，条件编译分支里的 GCC 专用头文件也会被报告。
- 库只能包含 C 源文件；库中的汇编或 C++ 源文件需要先适配。导出的独立工程自带 `Drivers/` 时，其中的文件按 SDK 处理，不归入库分组。
- 库的选项写在文件级，没有使用分组级选项。在 Keil 中修改 `Lib` 分组的分组级选项会叠加到这些文件上，Nodu 不检查分组级选项。
- Target 级加入了库的公开头文件目录，Keil 中的 HAL 文件也能看到这些目录；库与工程或 HAL 有同名头文件时，搜索顺序可能与 GCC 不同。Keil 的 `IncludePath` 不区分 `-I` 与 `-isystem`。
- 宏的值不能含逗号或空格（Keil 的 `Define` 以它们分隔）。

发生冲突时，在 Keil 中核对配置：自定义源码放入自建分组；需要两边共用的宏、头文件路径和文件列表在 Nodu 工程配置中维护。修正冲突后从文件菜单手动更新。

## 维护与验证

生成器：`desktop/scope-extension/src/node/nodu-keil-project.ts`。官方 ST 启动文件、许可和固定来源哈希在 `desktop/scope-extension/resources/stm32/keil/`，随已有 STM32 resources 打包。

```sh
cd desktop
npm run compile --workspace @scope/studio-extension
node --test scope-extension/test/keil-*.cjs
node --test scripts/stm32-keil*.test.cjs
cd native
cargo test -p nodu-embedded --lib
```

真实主机测试需要本地 STM32 工具包和已编译的 native sidecar；缺失时明确跳过。测试通过环境变量 `NODU_STM32_TOOLKIT`、`NODU_EMBEDDED_BIN` 指向目标平台资源。`scope-extension/test/keil-libraries.cjs` 用手写的编译数据库覆盖库分组、文件级选项与合并规则；`scripts/stm32-keil-libs.test.cjs` 用真实 CMake 配置的库工程生成 Keil 工程并编译，需要设置 `NODU_STM32_TOOLKIT_DEV`（或 `NODU_STM32_TOOLKIT`），且模板 `cmake/nodu.cmake` 为构建文件版本 2（含 `set(NODU_BUILD_FILES 2)`），否则跳过并打印原因。库分组在 AC5/AC6 下的实编尚需在 Windows 上确认。

实测记录见 [Keil 集成验证](evidence/keil-integration-20261028.md)。
