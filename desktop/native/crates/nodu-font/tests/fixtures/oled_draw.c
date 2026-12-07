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
