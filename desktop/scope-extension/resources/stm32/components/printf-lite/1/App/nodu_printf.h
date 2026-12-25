// SPDX-License-Identifier: MIT
/* 轻量格式化输出（Nodu 组件 printf-lite）：不用堆，不依赖 newlib 的浮点格式化。
 * 支持 %d %i %u %x %X %c %s %p %% %f %F，标志 - 0 + 空格 #，宽度与精度（数字或 *），
 * 长度 hh h l ll z。其余写法原样输出，并且不读取对应的参数。 */
#ifndef NODU_PRINTF_H
#define NODU_PRINTF_H

#include <stdarg.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

/* 1：支持 %f；0：去掉 %f 以减小程序（%f 原样输出，对应的参数照常跳过）。 */
#ifndef NODU_PRINTF_FLOAT
#define NODU_PRINTF_FLOAT {{NODU_PRINTF_FLOAT}}
#endif

/* nodu_printf 的默认输出：1 调试串口（Board_DebugWrite），2 RTT（nodu_rtt_write，需要 rtt 组件），
 * 0 不输出，直到调用 nodu_printf_set_output。 */
#ifndef NODU_PRINTF_OUTPUT
#define NODU_PRINTF_OUTPUT {{NODU_PRINTF_OUTPUT}}
#endif

/* %f 最多精确计算的小数位数；更多的位数补 0。 */
#ifndef NODU_PRINTF_FLOAT_DIGITS
#define NODU_PRINTF_FLOAT_DIGITS 40
#endif

/* nodu_printf 在栈上攒满这么多字节再交给输出函数。 */
#ifndef NODU_PRINTF_CHUNK
#define NODU_PRINTF_CHUNK 64
#endif

#if defined(__GNUC__) || defined(__clang__)
#define NODU_PRINTF_FORMAT(format_index, first_arg) __attribute__((format(printf, format_index, first_arg)))
#else
#define NODU_PRINTF_FORMAT(format_index, first_arg)
#endif

typedef void (*nodu_printf_output_fn)(const char *data, size_t len);

/* 与 C 库的 snprintf 相同：最多写 size - 1 个字符并补 '\0'，返回完整结果的长度。 */
int nodu_snprintf(char *buffer, size_t size, const char *format, ...) NODU_PRINTF_FORMAT(3, 4);
int nodu_vsnprintf(char *buffer, size_t size, const char *format, va_list args);

/* 经输出函数发送，返回字符数。可以在中断里调用（输出函数本身也要允许）。 */
int nodu_printf(const char *format, ...) NODU_PRINTF_FORMAT(1, 2);
int nodu_vprintf(const char *format, va_list args);

/* 替换 nodu_printf 的输出函数；传 NULL 丢弃输出。 */
void nodu_printf_set_output(nodu_printf_output_fn output);

#ifdef __cplusplus
}
#endif

#endif /* NODU_PRINTF_H */
