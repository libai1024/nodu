# STM32F103C8T6 综合项目实战指南：从外设库、字模、参数保留到单线 SWD 联调

做一块典型的 STM32F103C8T6 综合控制板（例如 **SSD1306 OLED 中文界面 + HX711 称重 + 传感器 + SG90 舵机 PWM + ESP8266 接 OneNET/MQTT**）时，常会连续撞上六件事：第三方协议库满屏警告、跨平台中文字模难维护、烧程序冲掉片内标定参数、64 KB Flash 不够放浮点 `printf`、唯一串口被 Wi-Fi 模块占走又不能断点停舵机、想让命令行或 AI Agent 帮忙自动编译联调。

本指南按实战落地顺序，使用 Nodu 的原生能力把整套流程串起来，无需手写外部补丁脚本或自改链接文件。

相关参考：[`nodu.json` 配置参考](../nodu-json.md) · [`nodu` 命令行与 MCP](../cli.md) · [嵌入式开发工作台](../embedded-workbench.md) · [STM32 固件组件与板卡包](../stm32-components.md)

---

## 0. 准备工程与升级构建文件

- **新建工程**：在创建向导中选择 `bluepill-f103c8@1`（蓝色小板）或 `lckfb-dkx-f103c8@1`（立创·地阔星，晶振频率需按实物确认）。两块板卡包均内置 8 MHz 晶振倍频 72 MHz 并在晶振失效时经 CSS 回退内部 HSI 的时钟配置，且默认启用构建文件版本 2。
- **已有老工程**：先在顶部菜单选择 **工具 → 安装 nodu 命令到 PATH…** 配置 `nodu` 命令，然后在工程根目录预览并升级构建文件（若工程尚未信任，先运行一次 `nodu trust`）：

```sh
nodu upgrade            # 预览将替换或保留的构建文件与说明
nodu upgrade --apply    # 升级到构建文件版本 2（手动改过的文件保留，新版本写入 .nodu/upgrade/）
```

若老工程仍使用默认 64 MHz HSI 时钟、希望改用外部 8 MHz 晶振倍频 72 MHz 并带失效保护，可添加时钟组件：

```sh
nodu component add clock-hse72 --apply
```

> 验证范围说明：`clock-hse72` 与两块核心板包已通过真实 Arm GCC 编译及 NMI 衔接单测；实板晶振拔除/短接下的 CSS 回退与地阔星实物晶振核对待现场验证。

---

## 1. 第三方库：放进 `ThirdParty/`，按库消警与同步 Keil

把下载好的第三方 C 库（例如 Eclipse Paho 的 `MQTTPacket`，或传感器官方 C 驱动）直接放入工程根目录下的 `ThirdParty/<库名>/`（或 `Lib/<库名>/`）：

```text
oled-scale/
├── App/
├── Core/
├── ThirdParty/
│   └── MQTTPacket/
│       ├── src/
│       └── samples/
└── nodu.json
```

新建工程的 `nodu.json` 默认包含 `"libraries": { "scan": ["ThirdParty", "Lib"] }`：
- 自动将每个一级子目录编译为独立目标，默认匹配 `**/*.c`；
- 默认启用 `warnings: "off"`（`-w` 并以 `-isystem` 提供头文件），第三方库的旧式写法不会刷屏冲掉你自己业务代码的 `-Wall -Wextra` 警告；
- 自动把库根目录及所有含 `.h` 的子目录加入包含路径。

如果库目录里带有不能在单片机上编译的 `samples/` 示例，或需要单独指定宏与体积优化，在 `nodu.json` 的 `build.libraries.items` 中补充覆盖即可（注意：若写了 `libraries` 对象，请保留 `"scan": ["ThirdParty", "Lib"]`，省略 `scan` 等同不自动扫描）：

```json
{
  "build": {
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
    }
  }
}
```

> 注意：`defines` 中的宏值不能包含逗号、空格、引号、反斜杠或 `$`。编译时 `MDK-ARM/Nodu.uvprojx` 会自动同步出 `Lib MQTTPacket` 分组，文件列表、宏和关闭警告设置与 GCC 完全一致。

---

## 2. 中文字模与构建钩子：按源码用字跨平台自动取模

不需要编写依赖本机字体的 Python 取模脚本。在 `nodu.json` 顶层添加 `fonts` 配置，Nodu 会扫描 `App/*.c` 字符串与字符字面量中的非 ASCII 字符（含转义解码，自动跳过注释），从内置开源点阵字体生成 C90 常量表，macOS 与 Windows 输出逐字节一致：

```json
{
  "fonts": [
    {
      "name": "font12",
      "font": "builtin:12",
      "scan": ["App/*.c", "App/*.h"],
      "exclude": ["App/test_*.c"],
      "extra": "℃",
      "output": "App/oled_font12.c",
      "symbol": "g_font12",
      "layout": "ssd1306",
      "ascii": true,
      "header": true
    }
  ]
}
```

- `builtin:12` 为 12×12 中文 / 6×12 ASCII 像素字体（不含数学运算符区 `U+2200–22FF` 如 `≤ ≥ ≈`；需要这些符号时改用 16×16 的 `"builtin:16"` 或放入工程内 `.bdf` 字体文件）。
- `layout: "ssd1306"`（即 `columns-lsb`）按每 8 行一页、每列 1 字节且低位在上排列，可直接与 SSD1306 页显存对齐。

先单独运行一次字模生成，查看收录了多少个字形、占用多少字节以及是否有缺字警告（缺字警告会指出首次出现的 `文件:行` 并生成占位框，不会使构建失败）：

```sh
nodu fonts
```

在 `App/ui.c` 中包含生成的 `oled_font12.h`，按 UTF-8 码点二分查找字形并写入显存 `g_fb`：

```c
#include <stdint.h>
#include "oled_font12.h"

uint8_t g_fb[128 * 64 / 8];

static uint32_t next_utf8(const char **s)
{
    const unsigned char *p = (const unsigned char *)*s;
    if (p[0] < 0x80u) { *s += 1; return p[0]; }
    if ((p[0] & 0xE0u) == 0xC0u && (p[1] & 0xC0u) == 0x80u) {
        *s += 2; return ((uint32_t)(p[0] & 0x1Fu) << 6) | (p[1] & 0x3Fu);
    }
    if ((p[0] & 0xF0u) == 0xE0u && (p[1] & 0xC0u) == 0x80u && (p[2] & 0xC0u) == 0x80u) {
        *s += 3; return ((uint32_t)(p[0] & 0x0Fu) << 12) | ((uint32_t)(p[1] & 0x3Fu) << 6) | (p[2] & 0x3Fu);
    }
    *s += 1;
    return 0xFFFDu;
}

void ui_draw_text_page(unsigned x, unsigned page, const char *text)
{
    nodu_glyph_t g;
    while (*text != '\0') {
        if (!g_font12.find(next_utf8(&text), &g)) continue;
        for (unsigned p = 0; p < (g.height + 7u) / 8u && page + p < 8u; ++p) {
            for (unsigned col = 0; col < g.width && x + col < 128u; ++col) {
                g_fb[(page + p) * 128u + x + col] |= g.bitmap[p * g.width + col];
            }
        }
        x += g.advance;
    }
}
```

每次运行 `nodu build` 或界面编译时，若源码里的中文字有增减，字模文件会在 CMake 配置之前自动更新。如果工程还有其他自定义脚本（如查找表生成），可在 `build.hooks.preBuild` 中用 `argv` 数组声明（直接执行进程不经 shell，参数不可为空或含 `;`、`$<`、`[`、`]`、换行；`run[0]` 含 `/` 时相对工程根）。

---

## 3. 保留参数区：留出末尾 1 KB Flash 存掉电标定值

HX711 电子秤的零点偏移、比例系数与 Wi-Fi 阈值需要掉电保存在片内 Flash 最后一页（`0x0800FC00`–`0x0800FFFF`）。在 `nodu.json`（或 **工程设置 → 下载与调试 → Flash 末尾保留区**）中声明保留 1 KiB：

```json
{
  "flash": {
    "method": "stlink",
    "reserveTailKiB": 1
  }
}
```

设置后，程序可用 Flash 自动变为 63 KB（64512 字节）：
- 代码体积一旦挤进 `0x0800FC00`，链接期、产物检查与下载前检查都会报错阻断；
- 日常 `nodu flash` 与界面烧写只按程序实际覆盖的页擦除，不会擦掉 `0x0800FC00` 这一页。

在业务代码中直接使用自动注入的编译宏 `NODU_FLASH_RESERVE_START` 与 `NODU_FLASH_RESERVE_SIZE`（GCC 与 Keil 5 共用工程均可编译，不要依赖仅 GCC 才有的链接符号）：

```c
#include <stdint.h>
#include <string.h>
#include "stm32f1xx_hal.h"

typedef struct {
    uint32_t magic;
    int32_t  zero_offset;
    float    gram_scale;
    uint32_t crc;
} scale_calib_t;

#define CALIB_MAGIC 0x4E4F4455u

const scale_calib_t *calib_read(void)
{
    const scale_calib_t *stored = (const scale_calib_t *)(uintptr_t)NODU_FLASH_RESERVE_START;
    return stored->magic == CALIB_MAGIC ? stored : NULL;
}

HAL_StatusTypeDef calib_save(const scale_calib_t *cfg)
{
    FLASH_EraseInitTypeDef erase = {
        .TypeErase   = FLASH_TYPEERASE_PAGES,
        .PageAddress = NODU_FLASH_RESERVE_START,
        .NbPages     = NODU_FLASH_RESERVE_SIZE / FLASH_PAGE_SIZE,
    };
    uint32_t page_error = 0;
    HAL_FLASH_Unlock();
    HAL_StatusTypeDef st = HAL_FLASHEx_Erase(&erase, &page_error);
    const uint32_t *words = (const uint32_t *)cfg;
    for (size_t i = 0; st == HAL_OK && i < sizeof(*cfg) / 4u; ++i) {
        st = HAL_FLASH_Program(FLASH_TYPEPROGRAM_WORD, NODU_FLASH_RESERVE_START + i * 4u, words[i]);
    }
    HAL_FLASH_Lock();
    return st;
}
```

> 验证范围说明：保留区越界拦截与擦除计划已完成真实编译和模拟烧写测试，实板烧写后标定页内容核对待授权执行。

---

## 4. 控制体积与主机单测：守住 63 KB 可用边界

在 F103C8T6 上开启标准库 `printfFloat: true` 会一下吃掉约 14.4 KB Flash，再加上 HAL、中文字模与 MQTT 很容易突破 80% 甚至溢出。按下面四步收敛体积并加速算法验证：

1. **替换轻量格式化组件**：保持 `nodu.json` 中 `"printfFloat": false`，添加 `printf-lite` 组件（带精确舍入的 `%f`，在 F103 Release 下比 newlib 浮点 `printf` 省约 11 KB Flash）：

   ```sh
   nodu component add printf-lite --apply
   ```

   在代码中 `#include "nodu_printf.h"`，用 `nodu_snprintf(buf, sizeof buf, "%.1f g", weight)` 格式化上屏与上报文本。

2. **使用 `size-debug` 档位编译**：切换到 `-Os -g3` 档位，既把代码体积压到 `-Os` 水平，又完整保留 DWARF 变量与类型信息供下一步 SWD 实时观测使用：

   ```sh
   nodu build --preset size-debug --size
   ```

3. **透视空间去向**：随时运行体积报告查看各段、最大符号、最大目标文件与每个第三方库的 Flash/RAM 占用（Flash ≥ 80% 时界面“体积明细”也会自动展开）：

   ```sh
   nodu size --top 15
   ```

4. **把纯算法放回电脑跑单测**：将去皮滑动滤波、RGB 颜色判定、OneJSON 报文拼装抽到不依赖 `stm32f1xx_hal.h` 的独立 `.c` 模块，添加主机测试脚手架：

   ```sh
   nodu component add host-test --apply
   ```

   把被测源文件路径加入 `tests/sources.cmake` 的 `NODU_TEST_SOURCES`，在 `tests/` 下编写 `NODU_TEST(...)` 用例后直接运行：

   ```sh
   nodu test
   ```

   主机编译器会自动启用 AddressSanitizer 与 UndefinedBehaviorSanitizer，在电脑上秒级抓出数组越界和有符号溢出。

---

## 5. 只接一根 ST-LINK 联调：不停机观测、RTT 与 OLED 显存镜像

当板上的 `USART1` 已经接给 ESP8266，且舵机 PWM 和云端保活不能因为断点停核而卡死时，只插一根 4 线 ST-LINK 即可同时看变量、打中文日志、抓 OLED 屏幕画面。

### 5.1 配置默认观测项与显存（`nodu.json`）

根据工程中 OLED 驱动的数组定义选择显存格式——一维页缓冲 `uint8_t g_fb[1024]` 用 `"ssd1306"`；常见教程驱动的二维列优先数组 `uint8_t OLED_GRAM[128][8]` 用 `"ssd1306-col"`：

```json
{
  "debug": {
    "watch": ["g_scale", "g_servo_angle", "g_net.mqtt_connected", "uwTick"],
    "framebuffers": [
      {
        "name": "oled",
        "symbol": "g_fb",
        "width": 128,
        "height": 64,
        "format": "ssd1306"
      }
    ]
  }
}
```

### 5.2 添加 RTT 组件并烧写

```sh
nodu component add rtt --set upSize=1024 --set stdout=rtt --apply
nodu run
```

在固件主循环中，除了直接用 `nodu_rtt_printf("称重=%ld g\n", g_weight)` 打印中文状态，还可以用 `nodu_rtt_read(cmd, sizeof cmd)` 接收电脑发来的模拟按键或标定指令。

### 5.3 在界面或终端不停机联调

- **看变量与在线改参数**：打开工作台 **实时观测** 页点击“开始观测”（确认顶部状态显示“与当前构建一致”），或在终端执行：

  ```sh
  nodu symbols scale                            # 查变量无歧义表达式
  nodu read g_scale g_net                       # 一次读出完整结构体各字段
  nodu watch g_scale.raw g_scale.weight --interval 200
  nodu write g_scale.zero_offset -128           # 不停机在线微调零点并读回确认
  ```

- **双向收发 RTT 日志**：在底部串口监视器来源选择 **RTT（ST-LINK）**，或在另一终端窗口运行：

  ```sh
  nodu monitor --rtt
  ```

  期间如果你修改代码重新执行 `nodu run`，观测会话与 RTT 会自动暂停让出 ST-LINK，烧写完成后换用新 ELF 自动恢复。

- **抓取与预览 OLED 显存**：无需拿手机拍屏幕，直接在“实时观测”页查看放大后的像素画面，或在终端执行：

  ```sh
  nodu fb oled                                  # 直接在终端输出盲文点阵预览
  nodu fb oled -o build/oled-home.png --scale 4 # 导出放大 4 倍的清晰 PNG（存放在 build/ 避免使构建过期）
  ```

> 验证范围说明：不停机符号读写、RTT 双向通道与显存镜像已在真实 GCC 产物和 OpenOCD 模拟替身下完成端到端验证，连接实板 ST-LINK 的现场只读与 RTT 烧写核对待授权执行。

---

## 6. 命令行脚本化与接入 AI Agent

### 脚本化检查

在提交作业或打包交付前，可以用 `--json` 串联自动验收脚本：

```sh
nodu test --json
nodu build --preset size-debug --size --json
```

即使脱离 Nodu，只要工程已在 Nodu 中构建过一次（存在 `.nodu/configure.json`），在任意终端直接运行 `cmake --preset size-debug && cmake --build --preset size-debug` 也能得到完全一致的固件。

### 接入 AI Agent（`nodu mcp`）

把 `nodu mcp` 配入你的 AI 编程工具（macOS 与 Windows 的完整客户端 JSON 配置见 [`nodu` 命令行与 MCP](../cli.md#54-客户端配置示例)）：

```sh
# 默认只读加编译：允许编译、跑单测、查体积、读变量、读 RTT 日志、看 OLED 显存图像
nodu mcp --project /path/to/oled-scale
```

在此默认模式下，AI Agent 可以独立完成闭环：
1. 修改 `App/` 业务代码 → 调用 `nodu_test` 验证纯逻辑单测；
2. 调用 `nodu_build`（自动生成新字模并过 Keil 兼容门禁）与 `nodu_size` 检查 63 KB Flash 余量；
3. 调用 `nodu_read_symbols`、`nodu_monitor_read`（`source: "rtt"`）和 `nodu_framebuffer` 直接“看到”板子当前的传感器结构体数值、RTT 日志与放大后的 OLED 屏幕画面，核对 UI 排版是否错位；
4. 当你确认需要让 AI 直接烧写固件或写 RAM 调参时，再在 MCP 启动参数中显式加上 `--allow-device-write`（兼容芯片另加 `--confirm-compatible`）。
