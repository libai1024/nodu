/*
 * 由 Nodu 生成，请勿手动修改。构建时按 nodu.json 的 fonts 配置自动更新。
 *
 * 名称：test，符号：g_test
 * 字体：fonts/test.bdf（Nodu Test 1.0）
 * 字形：8 个（占位 1 个），高 8 像素，基线以上 7 像素
 * 位图：rows-msb，行优先，每行 (width + 7) / 8 字节，字节最高位是最左侧像素
 * 扫描：["App/\u002a.c"]，排除：[]
 * 附加字符："Ag°"，包含 ASCII 可打印字符：否
 * 输入摘要：sha256:49b178ee8dd33bd6de563889052ae030fc4a602cc2007dcbf2a992efc5135392
 *
 * 字体文件中的声明（字形数据的使用条件以字体提供者的声明为准）：
 * Copyright (c) 2026 Nodu "fixture"
 */
#include "font_test.h"

static const uint32_t g_test_codes[8] = {
    0x0041u, 0x0067u, 0x00B0u, 0x2191u, 0x4E2Du, 0x6587u, 0x7F3Au, 0x1F600u,
};

static const uint16_t g_test_offsets[8] = {
    0u, 8u, 16u, 24u, 32u, 48u, 56u, 64u,
};

static const uint8_t g_test_widths[8] = {
    5u, 5u, 4u, 3u, 10u, 8u, 6u, 8u,
};

static const uint8_t g_test_bitmaps[72] = {
    /* U+0041 A */ 0x00,0x00,0x60,0x90,0xF0,0x90,0x90,0x00,
    /* U+0067 g */ 0x00,0x00,0x70,0x90,0x90,0x70,0x10,0x60,
    /* U+00B0 ° */ 0x20,0x50,0x20,0x00,0x00,0x00,0x00,0x00,
    /* U+2191 ↑ */ 0xE0,0x40,0x40,0x40,0x40,0x40,0x40,0x40,
    /* U+4E2D 中 */ 0x08,0x00,0x08,0x00,0xFF,0x80,0x88,0x80,0x88,0x80,0xFF,0x80,0x08,0x00,0x08,0x00,
    /* U+6587 文 */ 0x10,0xFE,0x44,0x28,0x10,0x28,0xC6,0x00,
    /* U+7F3A 缺 缺字占位 */ 0xF8,0x88,0x88,0x88,0x88,0x88,0xF8,0x00,
    /* U+1F600 😀 */ 0x3C,0x42,0xA5,0x81,0xA5,0x99,0x42,0x3C,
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
                glyph->layout = NODU_FONT_ROWS_MSB;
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

const nodu_font_t g_test = { 8u, 7u, NODU_FONT_ROWS_MSB, 0u, 8u, g_test_find };
