/*
 * 由 Nodu 生成，请勿手动修改。构建时按 nodu.json 的 fonts 配置自动更新。
 *
 * 名称：test，符号：g_test
 * 字体：fonts/test.bdf（Nodu Test 1.0）
 * 字形：8 个（占位 1 个），高 8 像素，基线以上 7 像素
 * 位图：columns-lsb，列优先按页（SSD1306），每 8 行一页、每页 width 字节，字节最低位是最上方像素
 * 扫描：["App/\u002a.c"]，排除：[]
 * 附加字符："Ag°"，包含 ASCII 可打印字符：否
 * 输入摘要：sha256:3098a93de320d06459d37426177aff2c4be51c68498bfc7dd29b324a9be7f0f7
 *
 * 字体文件中的声明（字形数据的使用条件以字体提供者的声明为准）：
 * Copyright (c) 2026 Nodu "fixture"
 */
#include <stdint.h>

#ifndef NODU_FONT_TYPES_V1
#define NODU_FONT_TYPES_V1
/* 位图布局（nodu_glyph_t.layout） */
#define NODU_FONT_ROWS_MSB 0u    /* 行优先，每行 (width + 7) / 8 字节，字节最高位是最左侧像素 */
#define NODU_FONT_ROWS_LSB 1u    /* 行优先，每行 (width + 7) / 8 字节，字节最低位是最左侧像素 */
#define NODU_FONT_COLUMNS_LSB 2u /* 列优先按页（SSD1306），每页 8 行、width 字节，字节最低位在上 */
#define NODU_FONT_COLUMNS_MSB 3u /* 列优先按页，每页 8 行、width 字节，字节最高位在上 */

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
    uint8_t layout;   /* 位图布局，NODU_FONT_* */
    uint8_t reserved;
    uint32_t count;   /* 字形数量 */
    int (*find)(uint32_t code, nodu_glyph_t *glyph); /* 按 Unicode 码点查找，找到返回 1 */
} nodu_font_t;
#endif /* NODU_FONT_TYPES_V1 */

extern const nodu_font_t g_test;
int g_test_find(uint32_t code, nodu_glyph_t *glyph);

static const uint32_t g_test_codes[8] = {
    0x0041u, 0x0067u, 0x00B0u, 0x2191u, 0x4E2Du, 0x6587u, 0x7F3Au, 0x1F600u,
};

static const uint16_t g_test_offsets[8] = {
    0u, 5u, 10u, 14u, 17u, 27u, 35u, 41u,
};

static const uint8_t g_test_widths[8] = {
    5u, 5u, 4u, 3u, 10u, 8u, 6u, 8u,
};

static const uint8_t g_test_bitmaps[49] = {
    /* U+0041 A */ 0x78,0x14,0x14,0x78,0x00,
    /* U+0067 g */ 0x18,0xA4,0xA4,0x7C,0x00,
    /* U+00B0 ° */ 0x00,0x02,0x05,0x02,
    /* U+2191 ↑ */ 0x01,0xFF,0x01,
    /* U+4E2D 中 */ 0x3C,0x24,0x24,0x24,0xFF,0x24,0x24,0x24,0x3C,0x00,
    /* U+6587 文 */ 0x42,0x46,0x2A,0x13,0x2A,0x46,0x42,0x00,
    /* U+7F3A 缺 缺字占位 */ 0x7F,0x41,0x41,0x41,0x7F,0x00,
    /* U+1F600 😀 */ 0x3C,0x42,0x95,0xA1,0xA1,0x95,0x42,0x3C,
};

int g_test_find(uint32_t code, nodu_glyph_t *glyph)
{
    uint32_t lo = 0u;
    uint32_t hi = 8u;
    while (lo < hi) {
        uint32_t mid = lo + (hi - lo) / 2u;
        uint32_t found = g_test_codes[mid];
        if (found == code) {
            if (glyph != 0) {
                glyph->bitmap = &g_test_bitmaps[g_test_offsets[mid]];
                glyph->width = g_test_widths[mid];
                glyph->height = 8u;
                glyph->advance = g_test_widths[mid];
                glyph->layout = NODU_FONT_COLUMNS_LSB;
            }
            return 1;
        }
        if (found < code) {
            lo = mid + 1u;
        } else {
            hi = mid;
        }
    }
    return 0;
}

const nodu_font_t g_test = { 8u, 7u, NODU_FONT_COLUMNS_LSB, 0u, 8u, g_test_find };
