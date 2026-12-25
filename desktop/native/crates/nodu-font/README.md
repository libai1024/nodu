# nodu-font

扫描工程源码字符串与字符字面量里用到的非 ASCII 字符（中文、`℃`、全角标点等），从点阵字体中取出这些字形，生成可直接编进固件的 C 字模表。全部逻辑用 Rust 实现，不依赖操作系统字体或 CoreText，macOS 与 Windows 对同一输入生成逐字节相同的文件。

- 库：侧车调用 `generate_fonts(root, fonts_dir, &configs)`，每个结果对应 contracts §3.3 `generateFonts` 的一项。
- 命令行：`nodu-font`，用于独立调试与内置字体转换。

## nodu.json 配置

`fonts` 是数组，每项生成一个 `.c`（默认另生成同名 `.h`）。

```jsonc
{
  "fonts": [
    { "name": "font12",              // 必填：1–64 个字母、数字、_ - .
      "font": "builtin:12",          // 必填：builtin:12、builtin:16，或工程内 .bdf / .hex 文件
      "scan": ["App/*.c"],           // 扫描的源文件 glob；可为空
      "exclude": ["App/test_*.c"],   // 可选：排除的 glob
      "extra": "℃",                  // 可选：额外加入的字符（ASCII 也会加入）
      "output": "App/oled_font12.c", // 必填：输出的 .c，必须在工程内
      "symbol": "g_font12",          // 必填：C 标识符，作为导出符号与内部数组的前缀
      "layout": "rows-msb",          // 可选：rows-msb（缺省）| rows-lsb | columns-lsb（别名 ssd1306）| columns-msb
      "ascii": false,                // 可选：是否加入 ASCII 可打印字符 0x20–0x7E，缺省 false
      "header": true }               // 可选：是否生成同名 .h，缺省 true
  ]
}
```

- 路径规则同 contracts §1：正斜线相对路径，不含 `..`、`.`、空路径段、盘符、`$<`、分号、换行和控制字符；`output` 不能用通配符且以 `.c` 结尾。符号链接指向工程外的输出目录、输出文件或字体文件一律拒绝（`badManifest`）。
- glob 支持 `*`、`?`、`[a-z]`、`[!x]` 和跨目录的 `**`。通配的目录层级不进入以 `.` 开头的目录（直接写出目录名时可以，如 `.config/*.c`），不跟随指向目录的符号链接；结果按路径排序。
- 生成的 `.c` / `.h` 本身永远不会被扫描。
- 输出文件已存在但不是 Nodu 生成的（文件开头没有“由 Nodu 生成”）时拒绝覆盖（`outputConflict`），两个文件都不写。
- 内容没有变化时不写文件，结果 `changed: false`。

## 扫描规则

1. 每个文件按 UTF-8 读取（可带 BOM，CRLF 与 LF 等价）。不是合法 UTF-8 的文件（通常是 GBK）跳过，并给出 `nonUtf8Source` 警告；超过 8 MiB 的文件跳过（`sourceSkipped`）。
2. 先做续行拼接（反斜线加换行），再识别 `//`、`/* */` 注释（注释内容不计入）和 `#include` / `#import` 的头文件名。
3. 字符串字面量（含 `L` `u` `U` `u8` 前缀与 `R"delim(...)delim"` 原始字符串）和字符字面量中的转义都会解码：`\"`、`\\`、`\n` 等，八进制 `\344`，十六进制 `\xe4`，`\u4e2d`、`\U0001F600`。窄字符串的相邻字面量先拼接、再按 UTF-8 解读，所以 `"\xe4\xb8" "\xad"` 得到 `中`；宽字符串里的 `\x4e2d` 直接是码点。
4. `1'000` 这类数字分隔符不会被当成字符字面量。未闭合的字面量在行尾结束。
5. 收集码点 ≥ 0x80 的字符，忽略 C1 控制字符（U+0080–U+009F）与 U+FEFF。`#if 0` 中的字面量同样会被收集。
6. 加上 `extra` 与（`ascii: true` 时）0x20–0x7E，去重后按码点升序排列。

## 字体输入

| 格式 | 说明 |
| --- | --- |
| BDF 2.1 / 2.2 | 只接受 `CHARSET_REGISTRY` 为 ISO10646（或 ISO8859-1）的 Unicode 字体，否则 `fontUnsupported`。读取每个字形的 `DWIDTH`（前进宽度）与 `BBX`（宽、高、X/Y 偏移），支持字体级 `DWIDTH`。字体高度 = `FONT_ASCENT + FONT_DESCENT`（缺省取 `FONTBOUNDINGBOX`）。`DEFAULT_CHAR`（缺省 U+FFFE）字形作为缺字占位。`ENCODING -1` 与重复编码（保留第一个）被跳过。`COPYRIGHT`、`NOTICE`、`LICENSE` 属性写入生成文件的文件头。 |
| GNU Unifont HEX | `码点:位图`，每字形 16 行，宽 8、16、24 或 32 像素（32/64/96/128 个十六进制数字），基线以上 14 像素、以下 2 像素。 |
| `builtin:12` | Fusion Pixel Font 2026.11.10 12px 等宽 zh_hans 的子集：21,824 个字形，中日韩统一表意文字 U+4E00–U+9FFF 中有 19,546 个；拉丁字母 6 像素宽，汉字 12 像素宽；基线以上 10 像素。缺少数学运算符区（如 `≤ ≥ ≈ √`）。 |
| `builtin:16` | GNU Unifont 18.0.01 的子集：24,928 个字形，完整覆盖 U+4E00–U+9FFF；半角 8 像素宽，全角 16 像素宽；基线以上 14 像素。 |

两个内置字体都只收录下列区块：`0020-007E,00A0-024F,02B0-02FF,0370-03FF,0400-04FF,2000-206F,2070-209F,20A0-20CF,2100-214F,2150-218F,2190-21FF,2200-22FF,2300-23FF,2460-24FF,2500-257F,2580-259F,25A0-25FF,2600-26FF,2700-27BF,3000-303F,3040-309F,30A0-30FF,3100-312F,3200-32FF,3300-33FF,4E00-9FFF,FE30-FE4F,FF00-FFEF,FFFD`。其他字符请提供自己的 BDF / HEX 字体。

缺字时该字符仍然进入字模表，位图使用字体的 `DEFAULT_CHAR` 字形；字体没有该字形时画一个空心方框（宽度取字体中第一个汉字的前进宽度）。结果附带 `missingGlyphs` 警告，`chars` 列出全部缺字，消息列出前 10 个字符的首次出现位置（`文件:行`）。

字形先按基线放进高度为“字体高度”的字符单元：单元宽度 = max(前进宽度, X 偏移 + 字形宽度)。超出单元上下边界或左边界的像素被裁掉，并给出 `glyphClipped` 警告。

## 生成文件格式

生成的代码兼容 C90（`-std=c89 -pedantic -Wall -Wextra -Werror` 通过），只使用 `/* */` 注释，固定 `\n` 换行，不含时间戳与绝对路径。

### 文件头

```c
/*
 * 由 Nodu 生成，请勿手动修改。构建时按 nodu.json 的 fonts 配置自动更新。
 *
 * 名称：font12，符号：g_font12
 * 字体：builtin:12（Fusion Pixel Font 12px Monospaced zh_hans (Nodu subset) 2026.11.10）
 * 字形：187 个（占位 0 个），高 12 像素，基线以上 10 像素
 * 位图：rows-msb，行优先，每行 (width + 7) / 8 字节，字节最高位是最左侧像素
 * 扫描：["App/\u002a.c"]，排除：[]
 * 附加字符："℃"，包含 ASCII 可打印字符：否
 * 输入摘要：sha256:…
 *
 * 本文件中的字形数据来自上述字体，按 OFL-1.1 授权，随附以下声明：
 * （各上游版权声明与 SIL OFL 1.1 全文）
 */
```

`扫描`、`排除`、`附加字符` 以 JSON 表示，其中 `*` 写成 `\u002a`，避免在注释里出现 `/*` 或 `*/`。`输入摘要` 是对字体文件内容（换行统一为 `\n`）、全部配置项和最终字符集合计算的 SHA-256，与匹配到的文件数量无关：新增一个不含新字符的源文件不会改动输出。

### 类型（`.h`，或 `header: false` 时写在 `.c` 中）

```c
#ifndef NODU_FONT_TYPES_V1
#define NODU_FONT_TYPES_V1
#define NODU_FONT_ROWS_MSB 0u
#define NODU_FONT_ROWS_LSB 1u
#define NODU_FONT_COLUMNS_LSB 2u
#define NODU_FONT_COLUMNS_MSB 3u

typedef struct nodu_glyph {
    const uint8_t *bitmap; /* 位图首字节 */
    uint8_t width;         /* 位图宽度（像素） */
    uint8_t height;        /* 位图高度（像素），等于字体高度 */
    uint8_t advance;       /* 绘制后光标右移的像素数 */
    uint8_t layout;        /* 位图布局，NODU_FONT_* */
} nodu_glyph_t;

typedef struct nodu_font {
    uint8_t height;   /* 字体高度（像素） */
    uint8_t ascent;   /* 基线以上的像素数 */
    uint8_t layout;
    uint8_t reserved;
    uint32_t count;   /* 字形数量 */
    int (*find)(uint32_t code, nodu_glyph_t *glyph);
} nodu_font_t;
#endif

extern const nodu_font_t g_font12;
/* 按 Unicode 码点查找字形：找到返回 1 并写入 *glyph（glyph 可为 0），否则返回 0 */
int g_font12_find(uint32_t code, nodu_glyph_t *glyph);
```

同一工程里的多个字模共用 `NODU_FONT_TYPES_V1` 保护的类型，绘制代码可以处理任意一个 `nodu_font_t`。

### 数据

所有数组都是 `static const`，名称以 `symbol` 为前缀，按码点升序排列：

| 数组 | 类型 | 内容 |
| --- | --- | --- |
| `<symbol>_codes[N]` | 码点都 ≤ 0xFFFF 时 `uint16_t`，否则 `uint32_t` | Unicode 码点，严格升序，供二分查找 |
| `<symbol>_offsets[N]` | 位图总字节数 ≤ 0xFFFF 时 `uint16_t`，否则 `uint32_t` | 每个字形在位图数组中的起始下标 |
| `<symbol>_widths[N]` | `uint8_t` | 位图宽度 |
| `<symbol>_advances[N]` | `uint8_t` | 前进宽度；与宽度全部相同时省略，查找函数改用宽度 |
| `<symbol>_bitmaps[]` | `uint8_t` | 位图，每个字形一行并带 `/* U+4E2D 中 */` 注释，占位字形另注“缺字占位” |

`<symbol>_find` 在 `codes` 上二分查找，时间 O(log N)。结果里的 `bytes` 是上述数组的总字节数（不含查找函数与 `nodu_font_t`）。字模表为空时不生成数组，查找函数总是返回 0。

### 位图布局与位序

每个字形是 `width × height` 的单元，原点在左上角，`height` 等于字体高度（12 或 16 等）。

| `layout` | 宏 | 字节顺序 | 字节内位序 | 每字形字节数 |
| --- | --- | --- | --- | --- |
| `rows-msb`（缺省） | `NODU_FONT_ROWS_MSB` | 自上而下逐行，每行 `(width + 7) / 8` 字节，从左到右 | 最高位（0x80）是最左侧像素 | `height × ⌈width/8⌉` |
| `rows-lsb` | `NODU_FONT_ROWS_LSB` | 同上 | 最低位（0x01）是最左侧像素（XBM / U8g2 `DrawXBM` 顺序） | 同上 |
| `columns-lsb` / `ssd1306` | `NODU_FONT_COLUMNS_LSB` | 按页：每 8 行一页，自上而下；页内从左到右每列 1 字节 | 最低位是该页最上方像素（SSD1306 显存格式） | `⌈height/8⌉ × width` |
| `columns-msb` | `NODU_FONT_COLUMNS_MSB` | 同上 | 最高位是该页最上方像素 | 同上 |

像素 (x, y) 的位置：行优先为 `bitmap[y * ((width + 7) / 8) + x / 8]` 的第 `7 - x % 8`（msb）或 `x % 8`（lsb）位；列优先为 `bitmap[(y / 8) * width + x]` 的第 `y % 8`（lsb）或 `7 - y % 8`（msb）位。不足一字节的部分补 0。

## 绘制示例（SSD1306 128×64）

下面的代码在测试中与生成的字模一起用 `cc -std=c89 -pedantic -Wall -Wextra -Werror` 编译运行，并核对显存内容（`tests/fixtures/oled_draw.c`）。`oled_draw_text` 适用于任意布局；`oled_blit_page` 是 `columns-lsb` 布局下按页对齐时的快速写法。把 `g_fb` 发送到屏幕的部分沿用工程原有驱动。

```c
#include <stdint.h>
#include "oled_font12.h"

#define OLED_WIDTH 128u
#define OLED_HEIGHT 64u

/* SSD1306 显存：按页排列，每字节纵向 8 像素，最低位在上 */
uint8_t g_fb[OLED_WIDTH * OLED_HEIGHT / 8u];

static void oled_set_pixel(unsigned x, unsigned y)
{
    if (x < OLED_WIDTH && y < OLED_HEIGHT) {
        g_fb[(y / 8u) * OLED_WIDTH + x] |= (uint8_t)(1u << (y % 8u));
    }
}

/* 读取字形中 (x, y) 处的像素，适用于全部四种布局 */
static unsigned glyph_pixel(const nodu_glyph_t *g, unsigned x, unsigned y)
{
    unsigned stride = (g->width + 7u) / 8u;
    switch (g->layout) {
    case NODU_FONT_ROWS_MSB: return (g->bitmap[y * stride + x / 8u] >> (7u - x % 8u)) & 1u;
    case NODU_FONT_ROWS_LSB: return (g->bitmap[y * stride + x / 8u] >> (x % 8u)) & 1u;
    case NODU_FONT_COLUMNS_LSB: return (g->bitmap[(y / 8u) * g->width + x] >> (y % 8u)) & 1u;
    default: return (g->bitmap[(y / 8u) * g->width + x] >> (7u - y % 8u)) & 1u;
    }
}

/* 取出下一个 UTF-8 码点；遇到非法字节返回 0xFFFD 并只前进一个字节 */
static uint32_t utf8_next(const char **text)
{
    const unsigned char *p = (const unsigned char *)*text;
    uint32_t code;
    unsigned extra, i;
    if (p[0] < 0x80u) {
        *text += 1;
        return p[0];
    }
    if ((p[0] & 0xE0u) == 0xC0u) {
        code = p[0] & 0x1Fu;
        extra = 1u;
    } else if ((p[0] & 0xF0u) == 0xE0u) {
        code = p[0] & 0x0Fu;
        extra = 2u;
    } else if ((p[0] & 0xF8u) == 0xF0u) {
        code = p[0] & 0x07u;
        extra = 3u;
    } else {
        *text += 1;
        return 0xFFFDu;
    }
    for (i = 1u; i <= extra; ++i) {
        if ((p[i] & 0xC0u) != 0x80u) {
            *text += 1;
            return 0xFFFDu;
        }
        code = (code << 6) | (p[i] & 0x3Fu);
    }
    *text += extra + 1u;
    return code;
}

/* 在 (x, y) 绘制 UTF-8 文本，y 是字形顶部；缺字时画 '?'，返回结束位置的 x */
unsigned oled_draw_text(const nodu_font_t *font, unsigned x, unsigned y, const char *text)
{
    nodu_glyph_t g;
    unsigned gx, gy;
    while (*text != '\0') {
        if (!font->find(utf8_next(&text), &g) && !font->find('?', &g)) {
            continue;
        }
        for (gy = 0u; gy < g.height; ++gy) {
            for (gx = 0u; gx < g.width; ++gx) {
                if (glyph_pixel(&g, gx, gy)) {
                    oled_set_pixel(x + gx, y + gy);
                }
            }
        }
        x += g.advance;
    }
    return x;
}

/* columns-lsb（ssd1306）布局且字形顶部对齐到页时，可以整字节写入显存 */
void oled_blit_page(const nodu_glyph_t *g, unsigned x, unsigned page)
{
    unsigned p, col;
    for (p = 0u; p < (g->height + 7u) / 8u && page + p < OLED_HEIGHT / 8u; ++p) {
        for (col = 0u; col < g->width && x + col < OLED_WIDTH; ++col) {
            g_fb[(page + p) * OLED_WIDTH + x + col] |= g->bitmap[p * g->width + col];
        }
    }
}
```

用法：

```c
oled_draw_text(&g_font12, 0u, 0u, "温度 25℃");
```

## 库 API

```rust
use nodu_font::{generate_fonts, parse_manifest};

let configs = parse_manifest(&manifest_json)?;          // 读取并校验 nodu.json 的 fonts（缺省为空）
let outcomes = generate_fonts(project_root, fonts_dir, &configs)?;
for o in &outcomes {
    // o.result: FontResult { name, glyphs, bytes, output, changed }（contracts §3.3）
    // o.warnings: Vec<Warning { code, message, file?, chars }>
}
```

- `fonts_dir` 指向随应用分发的 `scope-extension/resources/fonts`。
- `FontOutcome` 序列化为 `{name, glyphs, bytes, output, changed, warnings}`；`glyphs` 包含占位字形。
- 第一项失败即停止并返回 `FontError { code, message }`。
- 其他入口：`parse_value`（只反序列化）、`validate_all`、`generate`（单项）、`generate_project`（读取 `<root>/nodu.json`）、`collect`（只扫描）、`builtin_fonts` / `load_builtin` / `load_file`。

| 错误码 | 含义 |
| --- | --- |
| `badManifest` | 配置无效：字段、路径、重复的 name / symbol / 输出文件、指向工程外的链接 |
| `fontNotFound` | 内置字体或字体文件不存在 |
| `fontInvalid` / `fontUnsupported` | 字体文件格式错误（消息带行号）/ 非 Unicode 编码的 BDF |
| `fontCorrupt` | 内置字体数据与 `fonts.json` 的摘要不符或无法解码 |
| `outputConflict` | 输出位置已有非 Nodu 生成的文件 |
| `io` | 读写失败 |

| 警告码 | 含义 |
| --- | --- |
| `missingGlyphs` | 字体缺字，已用占位字形 |
| `glyphClipped` | 字形超出字符单元被裁剪 |
| `nonUtf8Source` | 源文件不是 UTF-8（可能是 GBK），已跳过 |
| `sourceSkipped` | 源文件过大或是指向工程外的链接，已跳过 |
| `noSourceFiles` | `scan` 没有匹配到文件 |

## 命令行

```sh
nodu-font generate [--project <目录>] [--fonts-dir <目录>] [--json]   # 按 nodu.json 生成
nodu-font scan --scan 'App/*.c' [--exclude ..] [--extra ℃] [--ascii] [--json]
nodu-font render builtin:12 '温度℃' --fonts-dir <目录> [--layout ssd1306]   # 终端预览
nodu-font info <builtin:N|字体文件|文件.nfnt>
nodu-font convert --input <bdf|hex> --output <文件.nfnt> --range 4E00-9FFF ...
nodu-font unpack <文件.nfnt> --output <文件.bdf>
```

`--fonts-dir` 缺省取环境变量 `NODU_FONTS_DIR`。退出码：0 成功，1 失败（`--json` 时标准输出为 `{"error":{code,message}}`），2 用法错误。

## 内置字体数据

`scope-extension/resources/fonts/` 中：`fonts.json` 是目录，`builtin-12.nfnt`、`builtin-16.nfnt` 是数据，`licenses/` 是上游许可文件原样副本。

`.nfnt` 容器：8 字节标识 `NODUFNT1`，4 字节小端头长度，UTF-8 JSON 头（family、version、像素尺寸、ascent、descent、字形数、缺字字形码点、SPDX 许可、版权声明、负载 SHA-256），然后是一段自适应二进制区间编码（LZMA 式 11 位概率）负载：先是可选的缺字字形，再按码点顺序依次编码码点间隔（LEB128）、五项度量（与上一字形相同时只记一位）和字形框内的像素（以 12 个已解码的邻近像素为上下文）。只用整数运算，编码结果与平台无关；读取时校验 `fonts.json` 中的文件摘要和头中的负载摘要。

### 复现

`fonts.json` 记录了每个字体的上游下载地址、版本、压缩包与成员文件的 SHA-256、区块范围和完整的转换命令。复现步骤：

1. 下载 `source.url`，核对 `source.sha256`；Fusion Pixel 解压出 `fusion-pixel-12px-monospaced-zh_hans.bdf`，Unifont 用 `gunzip` 得到 `unifont-18.0.01.hex`，核对 `source.memberSha256`。
2. 在 `resources/fonts/` 目录中执行 `convert` 数组给出的命令（`--input` 换成上一步的文件路径）。
3. 输出的 SHA-256 应等于 `sha256`。也可以把两个成员文件放进同一目录，运行 `NODU_FONT_UPSTREAM_DIR=<目录> cargo test -p nodu-font --test builtin` 自动核对。

### 许可

两套字体都使用 SIL Open Font License 1.1（Unifont 为 OFL-1.1 与 GPL-2.0-or-later 加字体嵌入例外的双许可，Nodu 选择 OFL-1.1）。上游许可文件都没有声明保留字体名（Reserved Font Name），转换格式并取子集后的数据属于 OFL 所称的修改版本，命名为 “(Nodu subset)”。OFL 允许随软件分发修改版本，也允许嵌入固件（OFL FAQ 1.21），条件是修改版本仍按 OFL 授权并附带版权声明与许可全文：`.nfnt` 头中保存了各上游的版权声明，生成的每个 `.c` 文件头都写入这些声明和 OFL 全文。
