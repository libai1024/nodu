// SPDX-License-Identifier: MIT
// Fixture for nodu-probe: every type shape the DWARF reader must lay out.
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef enum { MODE_IDLE = 0, MODE_RUN = 1, MODE_FAULT = -1 } probe_mode_t;
enum color { COLOR_RED = 1, COLOR_GREEN = 2, COLOR_DEEP = 200 };

struct flags {
    unsigned ready : 1;
    unsigned mode : 3;
    signed delta : 4;
    unsigned wide : 20;
    bool on : 1;
    probe_mode_t state : 2;
};

struct point {
    int16_t x;
    int16_t y;
};

typedef struct scale {
    uint32_t raw;
    float grams;
    double avg;
    struct flags flags;
    struct point points[2];
    union {
        uint32_t word;
        uint8_t bytes[4];
    };
    struct {
        uint8_t lo;
        uint8_t hi;
    };
    char label[8];
    const char *name;
    void (*callback)(void);
    probe_mode_t mode;
    enum color color;
    int64_t big_neg;
    uint64_t big;
    volatile uint16_t counter;
} scale_t;
typedef scale_t scale_alias_t;

union value_u {
    uint32_t word;
    uint8_t bytes[4];
    float f;
};

struct opaque;
extern struct opaque g_opaque_obj;

scale_alias_t g_scale = {
    .raw = 123456,
    .grams = 1.5f,
    .avg = -2.25,
    .flags = { .ready = 1, .mode = 5, .delta = -3, .wide = 0xABCDE, .on = true, .state = MODE_FAULT },
    .points = { { 1, -2 }, { 300, -400 } },
    .word = 0x11223344u,
    .lo = 0x5A,
    .hi = 0xA5,
    .label = "abc",
    .name = "nodu",
    .callback = 0,
    .mode = MODE_RUN,
    .color = COLOR_DEEP,
    .big_neg = -5,
    .big = 0xFFFFFFFFFFFFFFFFull,
    .counter = 7,
};

volatile uint32_t g_tick = 42;
int32_t g_counter = -7;
uint8_t g_buf[8] = { 1, 2, 3, 4, 5, 6, 7, 8 };
int16_t g_matrix[3][4] = { { 0, 1, 2, 3 }, { 10, 11, 12, 13 }, { 20, 21, 22, 23 } };
char g_text[16] = "你好 nodu";
unsigned char g_raw_text[6] = "hi";
const uint16_t g_table[4] = { 100, 200, 300, 400 };
const uint16_t *g_table_ptr = g_table;
scale_t *g_scale_ptr = &g_scale;
int32_t *g_counter_ptr = &g_counter;
void *g_void_ptr = &g_counter;
struct opaque *g_opaque = &g_opaque_obj;
union value_u g_union = { .f = 1.0f };
bool g_flag = true;
double g_double = 3.5;
float g_float = -0.1f;
uint8_t g_fb[128 * 64 / 8];
uint8_t OLED_GRAM[128][8];
static int s_count = 11;

const uint32_t g_layout[] = {
    offsetof(scale_t, raw),     offsetof(scale_t, grams),   offsetof(scale_t, avg),     offsetof(scale_t, flags),
    offsetof(scale_t, points),  offsetof(scale_t, word),    offsetof(scale_t, lo),      offsetof(scale_t, hi),
    offsetof(scale_t, label),   offsetof(scale_t, name),    offsetof(scale_t, callback), offsetof(scale_t, mode),
    offsetof(scale_t, color),   offsetof(scale_t, big_neg), offsetof(scale_t, big),     offsetof(scale_t, counter),
    sizeof(scale_t),            sizeof(struct flags),       sizeof(union value_u),      sizeof(g_matrix),
};

int probe_aux(void);

int probe_calls(void)
{
    static int calls = 3;
    return ++calls;
}

void Reset_Handler(void)
{
    for (;;) {
        g_tick += (uint32_t)(s_count + probe_calls() + probe_aux());
    }
}
