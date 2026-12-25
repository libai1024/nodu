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
 */
#ifndef NODU_FONT_G_TEST_H
#define NODU_FONT_G_TEST_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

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

/* test：8 个字形，高 8 像素 */
extern const nodu_font_t g_test;

/* 按 Unicode 码点查找字形：找到返回 1 并写入 *glyph（glyph 可为 0），否则返回 0 */
int g_test_find(uint32_t code, nodu_glyph_t *glyph);

#ifdef __cplusplus
}
#endif

#endif /* NODU_FONT_G_TEST_H */
