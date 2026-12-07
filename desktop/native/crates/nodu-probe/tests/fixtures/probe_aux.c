// SPDX-License-Identifier: MIT
#include <stdint.h>

struct opaque {
    int32_t value;
    uint8_t tag;
};

struct opaque g_opaque_obj = { 99, 7 };

typedef struct {
    const char *name;
    char *buffer;
    unsigned size;
    unsigned write_offset;
    unsigned read_offset;
    unsigned flags;
} rtt_buffer_t;

typedef struct {
    char id[16];
    int max_up;
    int max_down;
    rtt_buffer_t up[2];
    rtt_buffer_t down[1];
} rtt_control_t;

static char s_rtt_up[256];
static char s_rtt_down[16];
rtt_control_t _SEGGER_RTT = {
    "SEGGER RTT",
    2,
    1,
    { { "Terminal", s_rtt_up, sizeof s_rtt_up, 0, 0, 0 }, { 0, 0, 0, 0, 0, 0 } },
    { { "Terminal", s_rtt_down, sizeof s_rtt_down, 0, 0, 0 } },
};
static int s_count = 22;

int probe_aux(void)
{
    return s_count + g_opaque_obj.value;
}
