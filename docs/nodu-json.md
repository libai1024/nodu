# `nodu.json` 工程配置参考

`nodu.json` 位于 STM32 工程根目录，是桌面界面、`nodu` 命令行、Keil 生成器与 CMake 构建脚本共用的唯一配置来源。修改 `nodu.json` 后，下次构建会自动重新配置，无需手改 `CMakeLists.txt` 或链接脚本。

相关文档：[`nodu` 命令行与 MCP](cli.md) · [Nodu 与 Keil 5 共用工程](keil-projects.md) · [STM32 固件组件与板卡包](stm32-components.md) · [嵌入式开发工作台](embedded-workbench.md)

---

## 1. 完整配置示例

```json
{
  "schema": 2,
  "kind": "stm32-hal",
  "name": "oled-scale",
  "target": {
    "mcu": "STM32F103C8Tx",
    "board": "bluepill-f103c8@1",
    "vendor": "st"
  },
  "sdk": "stm32cube-f1@1.8.7",
  "build": {
    "preset": "size-debug",
    "printfFloat": false,
    "includeDirs": ["Config"],
    "libraries": {
      "scan": ["ThirdParty", "Lib"],
      "items": [
        {
          "path": "ThirdParty/MQTTPacket",
          "sources": ["src/*.c"],
          "exclude": ["samples/**"],
          "includeDirs": ["src"],
          "defines": ["MQTT_CLIENT"],
          "warnings": "off",
          "optimize": "s"
        }
      ]
    },
    "hooks": {
      "preBuild": [
        {
          "name": "proto-table",
          "run": ["python3", "tools/gen_table.py"],
          "inputs": ["Config/table.csv"],
          "outputs": ["App/proto_table.c"],
          "timeoutSec": 60
        }
      ]
    }
  },
  "flash": {
    "method": "stlink",
    "port": null,
    "reserveTailKiB": 1
  },
  "monitor": {
    "baud": 115200,
    "encoding": "utf-8",
    "lineEnding": "lf"
  },
  "keil": {
    "autoSync": false
  },
  "debug": {
    "watch": ["g_scale.raw", "g_scale.weight", "g_net.state"],
    "framebuffers": [
      {
        "name": "oled",
        "symbol": "g_fb",
        "width": 128,
        "height": 64,
        "format": "ssd1306"
      }
    ]
  },
  "fonts": [
    {
      "name": "font12",
      "font": "builtin:12",
      "scan": ["App/*.c"],
      "exclude": ["App/test_*.c"],
      "extra": "℃",
      "output": "App/oled_font12.c",
      "symbol": "g_font12",
      "layout": "ssd1306",
      "ascii": false,
      "header": true
    }
  ]
}
```

**通用路径校验规则**：`nodu.json` 中出现的所有工程内路径均必须使用正斜线 `/` 写成相对路径，不能为空，且**不得包含** `..`、盘符（如 `C:`）、反斜线 `\`、分号 `;`、方括号 `[` `]`、CMake 生成器表达式 `$<`、换行符或控制字符。Rust 侧车与 `cmake/nodu.cmake` 会做相同校验，违规时以错误码 `badManifest` 拒绝。侧车保存工程设置时会保留未知顶层字段。

---

## 2. 顶层基础字段与 `target`

| 字段 | 类型 | 必填 / 缺省 | 说明 |
| --- | --- | --- | --- |
| `schema` | 整数 | 可选（新建为 `2`） | 清单版本号。新建工程或升级构建文件到版本 2 后写入 `2`；旧工程为 `1`。各功能字段按构建文件版本判断，不依赖此数值本身 |
| `kind` | 字符串 | **必填** | STM32 工程固定为 `"stm32-hal"` |
| `name` | 字符串 | 缺省 `"firmware"` | 工程名称。新建工程时要求以英文字母开头，仅含字母、数字、`-`、`_`，最长 40 个字符 |
| `sdk` | 字符串 | 新建工程自动写入 | 锁定的 Cube SDK 标识与版本，如 `"stm32cube-f1@1.8.7"`、`"stm32cube-f4@1.28.1"` |
| `target.mcu` | 字符串 | **必填** | 芯片型号 ID：`"STM32F103C8Tx"`（64 KB Flash / 20 KB RAM）或 `"STM32F407ZGTx"`（1024 KB Flash / 128 KB RAM + 64 KB CCM） |
| `target.board` | 字符串 | **必填** | 板卡包引用（`<id>@<版本>`），须与 `target.mcu` 芯片一致。内置板卡包：F103 有 `chip-f103c8@1`、`generic-f103c8@1`、`bluepill-f103c8@1`、`lckfb-dkx-f103c8@1`、`dacir-f103-72mhz@1`；F407 有 `chip-f407zg@1`、`alientek-explorer-f407@1` |
| `target.vendor` | 字符串 | 缺省 `"st"` | `"st"`（原厂 ST 芯片）或 `"compatible"`（兼容芯片）。设为 `"compatible"` 时，烧写前需要确认具体型号（CLI 传 `--confirm-compatible`，MCP 启动传 `--allow-device-write --confirm-compatible`） |

---

## 3. `build`：编译档位、头文件、第三方库与钩子

### 3.1 基础编译选项

| 字段 | 类型 | 缺省 | 说明 |
| --- | --- | --- | --- |
| `build.preset` | 字符串 | `"debug"` | 构建档位：<br>• `"debug"`：`-Og -g3`，构建目录 `build/debug`<br>• `"size-debug"`：`-Os -g3`（体积优先调试，需构建文件版本 2），构建目录 `build/size-debug`<br>• `"release"`：`-Os -g3`，构建目录 `build/release` |
| `build.printfFloat` | 布尔 | `false` | 设为 `true` 时向 newlib-nano 传入 `-u _printf_float` 开启标准 `printf` 的 `%f` 支持（Flash 约增 10.5 KB）。若改用轻量 `printf-lite` 组件，保持 `false` 即可 |
| `build.includeDirs` | 字符串数组 | `[]` | 工程附加头文件目录（相对工程根，最多 64 项，需构建文件版本 2）。工程业务代码与所有第三方库都能看到这些目录 |

工程形态标记字段（由新建/导入/工作台自动维护，一般无需手改）：
- `build.external`（布尔，缺省 `false`）：CubeMX / Keil 导入或外部 CMake 工程为 `true`，使用工程自己的 `CMakeLists.txt`，不支持 `libraries`、`includeDirs` 和 `size-debug`。
- `build.sourceOnly`（布尔，缺省 `false`）：无 CMake 脚本、仅关联芯片型号的源码目录为 `true`。
- `build.adapter`（字符串，可选）：联动工程适配标识，如 `"nodu-hal-f103-72mhz-v1"` 或 `"dacir-directory-v1"`。
- `build.clockHz`（整数，可选）：记录系统主频（如 `72000000`），供 Keil 目标配置与联动读取。
- `build.profile`（字符串，可选）：工作台“多构建配置”当前激活的配置 ID。

### 3.2 `build.libraries`：声明式第三方 C 库

需构建文件版本 2。每个识别到的库编译为独立的 CMake `OBJECT` 库 `nodu_lib_<名称净化>`，并自动从 `firmware` 的默认递归扫描中剔除避免重复编译；Keil 共用工程会同步生成 `Lib <库名>` 分组（详见 [Nodu 与 Keil 5 共用工程](keil-projects.md#第三方库)）。

- **扫描缺省规则**：
  - 新建工程默认写入 `"libraries": { "scan": ["ThirdParty", "Lib"] }`。
  - 老工程若没有 `libraries` 字段，不扫描任何库目录。
  - **当 `libraries` 对象存在但省略了 `scan` 字段时，等同于 `"scan": []`（不自动扫描约定目录，仅编译 `items` 列出的库）**。

| 字段 | 类型 | 缺省 | 说明 |
| --- | --- | --- | --- |
| `libraries.scan` | 字符串数组 | 缺省同 `[]`（新建工程写入 `["ThirdParty", "Lib"]`） | 约定目录列表（最多 16 个）；传 `[]` 关闭自动扫描。每个目录下一级非隐藏子目录（不以 `.` 开头）各作为一个库；直接放在 `ThirdParty/` 根下的 `.c` 不作为库 |
| `libraries.items` | 对象数组 | `[]` | 最多 64 项。用于覆盖 `scan` 扫描到的同路径库的默认设置，或声明任意工程子目录下的库（目录必须存在；两个不同路径的库经 C 标识符净化后名称不能相同） |
| `items[].path` | 字符串 | **必填** | 库根目录相对路径，例如 `"ThirdParty/MQTTPacket"` |
| `items[].sources` | 字符串数组 | `["**/*.c"]` | 相对 `path` 的源文件 glob（仅允许字母、数字、`_ - . /` 及通配符 `*`、`**`、`?`，`**` 跨目录，`*` 不跨目录）。纯头文件库（匹配到 0 个 `.c`）只提供头文件目录 |
| `items[].exclude` | 字符串数组 | `[]` | 相对 `path` 的排除 glob，匹配到的 `.c` 和 `.h` 均被忽略（如 `["samples/**", "test/**"]`） |
| `items[].includeDirs` | 字符串数组 | 自动推断 | 相对 `path` 的头文件目录。**省略时自动推断为 `path` 本身加上库内所有含未被排除 `.h` 的子目录**；显式写出（如 `["include"]`）则只使用指定目录 |
| `items[].defines` | 字符串数组 | `[]` | 写法为 `NAME` 或 `NAME=value`，同时加给该库与 `firmware` 目标。**宏值不能含空格、制表符、引号、反斜杠、`$` 或逗号 `,`**（Keil 使用逗号分隔宏） |
| `items[].warnings` | 字符串 | `"off"` | `"off"`（为库编译加 `-w`，并以 `-isystem` 向 `firmware` 提供库头文件，屏蔽第三方代码警告）或 `"on"`（开启 `-Wall -Wextra`） |
| `items[].optimize` | 字符串 | `"default"` | `"default"`（跟随工程当前档位）、`"s"`（`-Os`）、`"2"`（`-O2`）、`"g"`（`-Og`） |

### 3.3 `build.hooks.preBuild`：构建前钩子

需构建文件版本 2，仅对**已信任**工程执行（联动工程不支持 `hooks`，返回 `linkedPrepareUnsupported`）。

| 字段 | 类型 | 缺省 | 说明 |
| --- | --- | --- | --- |
| `preBuild` | 对象数组 | `[]` | 最多 16 项，按数组顺序依次执行；任一钩子返回非零退出码或超时即中止构建（`hookFailed` / `hookTimeout`） |
| `preBuild[].name` | 字符串 | **必填** | 钩子名称（仅含字母、数字、`_`、`-`、`.`，最多 64 个字符，不可重名） |
| `preBuild[].run` | 字符串数组 | **必填** | 非空 `argv` 数组，第 0 项是可执行程序，后续为参数 |
| `preBuild[].inputs` | 字符串数组 | `[]` | 输入文件 glob 说明（仅作记录，不做增量跳过） |
| `preBuild[].outputs` | 字符串数组 | `[]` | 预期输出文件或 glob；不含通配符的输出路径在钩子成功后若不存在，会产生构建警告诊断 |
| `preBuild[].timeoutSec` | 整数 | `60` | 超时秒数，范围 `1`–`600`。超时后终止整个进程组（含孙进程） |

**钩子执行的确定性规则**：
1. **不经过 shell**：`run` 直接作为进程 `argv` 执行，不能写 `"sh -c 'a; b'"` 这类含分号字符串；复合逻辑请写成工程内的脚本文件（如 `["python3", "tools/gen.py"]`）。
2. **参数字符限制**：`run` 的每一项都必须是非空字符串，且**不得包含 `;`、`$<`、`[`、`]` 或换行符**。
3. **程序路径解析**：`run[0]` 禁止使用反斜线 `\`；若包含 `/`（如 `"tools/gen.sh"`），按相对工程根目录解析；若为裸程序名（如 `"python3"`），按发起构建客户端的 `PATH` 查找（macOS 桌面应用会合并登录 shell 的 `PATH`，因此能找到 Homebrew 等路径下的工具），构建结果的 `hooks[]` 与 `build.hook` 事件中会给出解析出的绝对路径 `program`。
4. **运行环境与执行次数**：工作目录固定为工程根目录，自动注入环境变量 `NODU_PROJECT_DIR`、`NODU_BUILD_DIR`、`NODU_PRESET`。钩子**不做按 `inputs` 修改时间的增量跳过**，每次构建都会执行一次。
5. **外部 CMake 差异**：通过 Nodu 界面或 `nodu build` 构建时，侧车先运行钩子（及字模生成）、更新 Keil 配置，再以 `NODU_HOOKS_DONE=1` 调用 CMake/Ninja，钩子新生成或改写的源文件当次即参与编译；若在终端直接运行 `cmake --build`，钩子由 `nodu_prebuild` 目标执行，此时 Ninja 已在钩子运行前算好依赖计划，**钩子改写的源文件要到下一次 `cmake --build` 才会重新编译**。

---

## 4. `flash`：下载方式与片内 Flash 保留区

| 字段 | 类型 | 缺省 | 说明 |
| --- | --- | --- | --- |
| `flash.method` | 字符串 | `"stlink"` | `"stlink"`（SWD 下载）或 `"uart"`（串口 ISP 下载） |
| `flash.port` | 字符串 / `null` | `null` | 串口下载及工程绑定的默认串口路径（如 `"/dev/cu.usbserial-1410"` 或 `"COM3"`） |
| `flash.reserveTailKiB` | 整数 | `0` | 片内 Flash 末尾保留的参数区大小（单位 KiB，`0` 表示不保留；大于 `0` 需构建文件版本 2） |
| `flash.autoBoot` | 对象 | 未启用 | 仅限已核对接线极性的 STM32F103C8T6 串口 DTR/RTS 自动进退 ISP：`{ "enabled": false, "confirmed": false, "boot0HighDtr": false, "resetActiveRts": true }`（实板待验证） |

### `flash.reserveTailKiB` 对齐与代码接口

1. **擦除单元边界要求**：保留区必须覆盖芯片 Flash 末尾整数个完整擦除单元，且至少给程序留出第一个擦除单元，否则报 `badManifest` 并提示可选值：
   - **STM32F103C8T6**（64 KiB，按 1 KiB 页擦除）：可选值为 **`1`–`63`**（例如设 `1` 时保留 `0x0800FC00`–`0x0800FFFF`）。
   - **STM32F407ZGT6**（1024 KiB，扇区大小依次为 4×16 KB、1×64 KB、7×128 KB）：只能取末尾若干完整扇区之和，可选值为 **`128`、`256`、`384`、`512`、`640`、`768`、`896`、`960`、`976`、`992`、`1008`**（例如设 `128` 时保留最后一个 128 KB 扇区，起点 `0x080E0000`）。
2. **三道越界保护**：
   - **链接期断言**：在构建目录自动生成附加链接脚本片段 `nodu-reserve.ld`（不修改工程自己的 `.ld` 文件），程序加载内容到达保留区时链接直接报错；
   - **产物校验**：侧车检查编译出的二进制长度与符号起点，越界时以 `flashReserved` 拒绝入库；
   - **烧写与擦除保护**：ST-LINK 与串口 ISP 下载前均校验映像不进入保留区，并按程序实际占用的页/扇区擦除，不擦除末尾保留区（唯一例外是“恢复整片备份”，会覆盖整片并在消息中明确提示）。容量统计 `capacity.FLASH.size` 与百分比均以扣除保留区后的可用容量计算。
3. **固件代码中的可移植访问接口**：
   - 设置 `reserveTailKiB > 0` 时，构建系统自动向 `firmware` 及所有第三方库目标注入两个无符号编译宏（未设置保留区时不定义）：
     - `NODU_FLASH_RESERVE_START`（如 `0x0800FC00u`）
     - `NODU_FLASH_RESERVE_SIZE`（字节数，如 `1024u`）
   - **GCC 与 Keil 5 共用工程均可直接使用这两个编译宏**（链接脚本 `MEMORY` 中须有且仅有一行字面数值形式的 `FLASH` 定义，如 `ORIGIN = 0x08000000, LENGTH = 64K`）。
   - GCC 链接下另提供链接符号 `__nodu_reserve_start` 与 `__nodu_reserve_size`，但 **Keil 工程没有这两个链接符号**；需要与 Keil 共用的工程请统一使用编译宏。

> 验证范围说明：保留区的三道拦截与按页/扇区擦除计划已在真实 GCC 构建与模拟下载中验证，实板烧写后核对保留页数据不变待授权执行。

---

## 5. `monitor` 与 `keil`

| 字段 | 类型 | 缺省 | 说明 |
| --- | --- | --- | --- |
| `monitor.baud` | 整数 | `115200` | 串口监视器默认波特率（`1200`–`4000000`） |
| `monitor.encoding` | 字符串 | `"utf-8"` | 串口与 RTT 收发文本编码：`"utf-8"` 或 `"gbk"` |
| `monitor.lineEnding` | 字符串 | `"lf"` | 发送行尾：`"lf"`、`"crlf"`、`"cr"` 或 `"none"` |
| `keil.autoSync` | 布尔 | `false` | 在 Nodu 打开受支持的原生 F103/F407 工程期间，源码或配置改动后是否空闲自动更新 `MDK-ARM/Nodu.uvprojx`（编译时的强制 Keil 检查始终开启，不受此开关控制） |

---

## 6. `debug`：实时观测与显存镜像

`debug` 字段直接由侧车与界面读取，不需要升级构建文件即可在老工程上使用。

| 字段 | 类型 | 缺省 | 说明 |
| --- | --- | --- | --- |
| `debug.watch` | 字符串数组 | `[]` | 默认不停机观测表达式列表（清单最多 64 项；单次观测会话最多同时采样 32 项）。支持 `symbol`、`file.c::symbol`、`func::symbol`、`file.c::func::symbol`、`.member`、`[index]`、`->member`（单层指针解引用，目标须在芯片 RAM 内） |
| `debug.framebuffers` | 对象数组 | `[]` | 最多 8 块显示屏显存镜像配置 |
| `framebuffers[].name` | 字符串 | **必填** | 显存名称（仅含字母、数字、`_`、`-`，最多 64 字符，不可重复） |
| `framebuffers[].symbol` | 字符串 | **必填** | 显存变量名或表达式，可为一维/二维数组（如 `g_fb`、`OLED_GRAM`）或指向芯片 RAM 的指针 |
| `framebuffers[].width` | 整数 | **必填** | 屏幕像素宽度（`1`–`4096`） |
| `framebuffers[].height` | 整数 | **必填** | 屏幕像素高度（`1`–`4096`；`ssd1306` 与 `ssd1306-col` 要求高度为 8 的整数倍） |
| `framebuffers[].format` | 字符串 | **必填** | 显存像素排列格式（见下表） |

**支持的显存格式（`format`）**：

| 取值 | 内存与像素映射 | 常见驱动场景 |
| --- | --- | --- |
| `"ssd1306"` | 页优先 `buf[x + page * width]`，每字节纵向 8 像素，最低位（LSB）在上方 | Nodu 外设库 SSD1306 驱动、标准一维/页优先 `[pages][width]` 缓冲 |
| `"ssd1306-col"` | 列优先 `GRAM[x][page]`，每字节纵向 8 像素，最低位（LSB）在上方 | 中景园等常见教程驱动的 `uint8_t OLED_GRAM[128][8]`（若误选 `ssd1306`，二维数组维度检查会直接提示改用 `ssd1306-col`） |
| `"mono-hmsb"` | 行优先，每行 `⌈width/8⌉` 字节，最高位（MSB）在左侧 | 单色图形帧缓冲 |
| `"rgb565"` | 小端 16 位彩色（每像素 2 字节，`RRRRRGGGGGGBBBBB`） | MCU 并口或内存小端 RGB565 帧缓冲 |
| `"rgb565-be"` | 大端 16 位彩色（高字节在前，便于字节流直发 SPI） | ST7735 / ST7789 / ILI9341 等 SPI 彩屏缓冲 |

---

## 7. `fonts`：跨平台按需中文字模生成

`fonts` 数组中的每一项会在构建准备阶段（`preBuild` 钩子之后、CMake 配置之前）或执行 `nodu fonts` 时自动扫描源码字符串，提取用到的非 ASCII 字符并生成 C90 兼容的常量字模表与二分查找函数。不依赖操作系统字体服务，macOS 与 Windows 对相同输入生成逐字节一致的源码（联动工程不支持 `fonts`）。

| 字段 | 类型 | 必填 / 缺省 | 说明 |
| --- | --- | --- | --- |
| `name` | 字符串 | **必填** | 字模项名称（1–64 个字母、数字、`_`、`-`、`.`，不可重复） |
| `font` | 字符串 | **必填** | 字体来源：<br>• `"builtin:12"`：内置 Fusion Pixel 12px 等宽简体子集（汉字 12×12、ASCII 6×12，21,824 字形；**缺少数学运算符区 U+2200–22FF 如 `≤ ≥ ≈ √ ∞`**）<br>• `"builtin:16"`：内置 GNU Unifont 16px 子集（汉字 16×16、ASCII 8×16，24,928 字形，完整覆盖 U+4E00–9FFF 及数学运算符区）<br>• 工程内相对路径：Unicode 编码的 `.bdf`（BDF 2.1/2.2）或 GNU Unifont `.hex` 文件 |
| `scan` | 字符串数组 | 缺省 `[]` | 要扫描的 UTF-8 C/C++ 源文件 glob（如 `["App/*.c", "App/*.h"]`）。自动处理续行与转义字符，忽略注释与 `#include` 头文件名；生成的 `output` 自身永远不会被扫描 |
| `exclude` | 字符串数组 | 缺省 `[]` | 从 `scan` 结果中排除的 glob 数组（如 `["App/test_*.c"]`） |
| `extra` | 字符串 | 缺省 `""` | 额外强制收录的字符（最多 4096 字符，其中包含的 ASCII 字符也会一并收录，如 `"℃±0123456789"`） |
| `output` | 字符串 | **必填** | 输出 `.c` 文件的工程内相对路径（如 `"App/oled_font12.c"`，放在 `App/` 下即可自动参与编译）。若目标已存在且不是 Nodu 生成的文件，以 `outputConflict` 拒绝覆盖；字符集未变时不改写文件（`changed: false`） |
| `symbol` | 字符串 | **必填** | 导出的 C 标识符（不可为 C/C++ 关键字，不可重复），生成 `extern const nodu_font_t <symbol>;` 与查找函数 `int <symbol>_find(uint32_t code, nodu_glyph_t *glyph);` |
| `layout` | 字符串 | 缺省 `"rows-msb"` | 字形位图排列方式：<br>• `"rows-msb"`：逐行自上而下，字节最高位（0x80）为最左像素<br>• `"rows-lsb"`：逐行自上而下，字节最低位（0x01）为最左像素（同 XBM）<br>• `"columns-lsb"`（别名 `"ssd1306"`）：每 8 行一页、页内从左到右每列 1 字节，最低位在页顶（可直接按字节或进 SSD1306 页缓冲）<br>• `"columns-msb"`：按页逐列，最高位在页顶 |
| `ascii` | 布尔 | 缺省 `false` | 设为 `true` 时将全部可打印 ASCII（`0x20`–`0x7E`）一并加入字模表 |
| `header` | 布尔 | 缺省 `true` | 设为 `true` 时同时生成同名 `.h` 头文件（如 `App/oled_font12.h`）；设为 `false` 时不生成 `.h`，将 `nodu_font_t` 类型定义直接写进 `.c` |

- `fonts[]` 启用了严格字段检查，写入未知字段会返回 `badManifest`。
- **警告不阻断构建**：字体缺字（`missingGlyphs`，自动填入空心框或默认占位字形，并在诊断中列出首次出现的 `文件:行`）、字形超框裁剪（`glyphClipped`）、非 UTF-8 源文件跳过（`nonUtf8Source`）及未匹配到源文件（`noSourceFiles`）均作为警告诊断展示，不会导致编译失败。
- **字体许可**：两套内置字体均采用 SIL Open Font License 1.1，生成的 `.c` 文件顶部注释已自动写入上游版权声明与 OFL-1.1 许可全文，随固件分发无需额外整理署名。

---

## 8. “升级构建文件”做什么、不做什么

早期创建的 Nodu 原生工程使用版本 1 的构建脚本；当你在工程中使用 `build.libraries`、`build.includeDirs`、`build.hooks`、`flash.reserveTailKiB` 或 `size-debug` 档位时，构建会提示 `buildFilesOutdated`。可通过状态栏 **构建文件可升级**、菜单 **项目 → 升级构建文件…** 或命令 `nodu upgrade` → `nodu upgrade --apply` 升级到版本 2（`cmake/nodu.cmake` 首行后含 `set(NODU_BUILD_FILES 2)`）。

**升级会做的事**（要求工程已信任）：
1. 检查 Nodu 托管的三个构建文件：`cmake/nodu.cmake`、`cmake/arm-gcc.cmake`、`CMakePresets.json`。
2. 对照 `nodu.lock.json` 记录的摘要与所有历史发布模板摘要（兼容 LF 与 CRLF 换行）：**未被用户修改过**的文件直接替换为版本 2（缺失则新建），并更新 `nodu.lock.json`。
3. 当 `cmake/nodu.cmake` 实际升至版本 2 后，将 `nodu.json` 中的 `schema` 更新为 `2`（完整保留其他字段），并清理 `.nodu/configure.json`，使下次构建从头完成 CMake 配置。
4. 若旧工程来自最早期的 C11 / GNU 扩展模板，预览与结果中的 `notes` 会提醒升级后将按标准 ISO C99（关闭 GNU 扩展，与 Keil AC5/AC6 共用规则一致）编译。

**升级不会做的事**：
1. **绝不覆盖你手动修改过的构建文件**：若你改过 `CMakePresets.json` 或 `cmake/arm-gcc.cmake`，原文件保持不动（`keepModified`），新版本另存到 `.nodu/upgrade/<原路径>`（例如 `.nodu/upgrade/CMakePresets.json`），可在界面点击“对比”手动合并所需条目。
2. **不触碰任何业务与芯片文件**：`CMakeLists.txt`、`Core/`、`Board/`、`App/`、`Startup/`、`Linker/` 与 `MDK-ARM/` 均不会被修改。
3. **不改造外部工程**：外部 CMake 工程（`build.external: true`）、仅源码工程（`sourceOnly: true`）以及非 `nodu-hal-f103-72mhz-v1` 的特殊适配工程不支持此升级（返回 `upgradeConflict`）。

---

## 9. 在 Nodu 之外直接用 CMake 构建

升级到构建文件版本 2 的工程（或新建工程），`cmake/nodu.cmake` 会通过 CMake 原生 `string(JSON)` 直接解析 `nodu.json`。你可以在普通终端、CI 或其他编辑器中直接调用 CMake + Ninja 得到相同的二进制产物。

### 前提条件

1. 终端 `PATH` 中有 `cmake`（需支持 `CMakePresets.json` version 6 与 `string(JSON)`，如工具包自带的 CMake 4.x 或本机 CMake ≥ 3.25）和 `ninja`；
2. 工程可以通过以下任一顺序找到 STM32 工具包（SDK 与 `arm-none-eabi-gcc`）：
   - **已在 Nodu 界面或 `nodu build` 中配置/构建过一次**：工程内已生成 `.nodu/configure.json`，CMake 会自动读取其中的 `toolkit` 路径，**不需要设置任何环境变量**；
   - 设置环境变量：`export NODU_STM32_TOOLKIT=/path/to/toolkit`；
   - 传入缓存变量：`cmake --preset debug -DNODU_STM32_TOOLKIT=/path/to/toolkit`；
   - 经工作台导出的独立交付包自带 `Drivers/`，只需 `PATH` 中有 `arm-none-eabi-gcc`（或传 `-DARM_TOOLCHAIN_ROOT=/path/to/arm-gnu`）。

### 构建命令

```sh
cmake --preset debug
cmake --build --preset debug

# 或使用体积优先调试 / 发布档位
cmake --preset size-debug && cmake --build --preset size-debug
cmake --preset release && cmake --build --preset release
```

### 与 `nodu build` 的差异边界

- `libraries`、`includeDirs`、`printfFloat`、`reserveTailKiB` 和各编译档位完全由 `cmake/nodu.cmake` 执行，产物与 Nodu 内构建逐字节一致。
- `preBuild` 钩子由 `nodu_prebuild` 自定义目标执行；若钩子脚本改写了已有 `.c`/`.h` 源文件，由于 Ninja 在钩子运行前已算好当次编译计划，改写内容要到下一次 `cmake --build` 才会编译（使用 `nodu build` 时无此延迟）。
- `fonts` 字模生成与 `MDK-ARM` Keil 工程同步由 Nodu 侧车/后端负责，纯外部 `cmake --build` 不会重新运行字模扫描或更新 Keil 工程；新增了中文字符串时，先运行一次 `nodu fonts`（或直接使用 `nodu build`）。
