// SPDX-License-Identifier: MIT
/* 轻量格式化输出，见 nodu_printf.h。整数与 %f 只用 32 位乘除法和移位：不调用 64 位除法库函数，
 * 也不做浮点运算，%f 的每一位都按 double 的精确值计算，并按“四舍六入五成双”舍入（与 C 库一致）。 */
#include "nodu_printf.h"

#include <limits.h>
#include <stdint.h>
#include <string.h>

#if defined(NODU_HOST_TEST)
#include <stdio.h>
#elif NODU_PRINTF_OUTPUT == 2
#include "nodu_rtt.h"
#endif

#if NODU_PRINTF_FLOAT_DIGITS > 40 || NODU_PRINTF_FLOAT_DIGITS < 1
#error "NODU_PRINTF_FLOAT_DIGITS 取 1 到 40"
#endif

/* %f 用到的大数组留在各自的函数里，只有打印浮点数时才占用这部分栈。 */
#if defined(__GNUC__) || defined(__clang__) || defined(__CC_ARM)
#define NODU_NOINLINE __attribute__((noinline))
#else
#define NODU_NOINLINE
#endif

enum
{
    FLAG_LEFT = 1u,
    FLAG_PLUS = 2u,
    FLAG_SPACE = 4u,
    FLAG_ALT = 8u,
    FLAG_ZERO = 16u,
    FLAG_UPPER = 32u,
    FLAG_POINTER = 64u
};

/* 写入缓冲区（output 为 NULL，满了只计数）或分段交给输出函数。 */
typedef struct
{
    char *buffer;
    size_t capacity;
    size_t used;
    size_t total;
    nodu_printf_output_fn output;
} nodu_sink;

static void put(nodu_sink *sink, char c)
{
    if (sink->output != NULL)
    {
        sink->buffer[sink->used++] = c;
        if (sink->used == sink->capacity)
        {
            sink->output(sink->buffer, sink->used);
            sink->used = 0u;
        }
    }
    else if (sink->used + 1u < sink->capacity)
    {
        sink->buffer[sink->used++] = c;
    }
    sink->total++;
}

static void put_repeat(nodu_sink *sink, char c, size_t count)
{
    while (count-- > 0u)
    {
        put(sink, c);
    }
}

static void put_text(nodu_sink *sink, const char *text, size_t len)
{
    for (size_t i = 0u; i < len; i++)
    {
        put(sink, text[i]);
    }
}

static size_t padding(int width, size_t length)
{
    return (width > 0 && (size_t)width > length) ? (size_t)width - length : 0u;
}

static void put_padded(nodu_sink *sink, const char *text, size_t len, unsigned flags, int width)
{
    size_t pad = padding(width, len);
    if ((flags & FLAG_LEFT) == 0u)
    {
        put_repeat(sink, ' ', pad);
    }
    put_text(sink, text, len);
    if ((flags & FLAG_LEFT) != 0u)
    {
        put_repeat(sink, ' ', pad);
    }
}

/* value /= 10，返回余数。高 32 位为 0 时只做一次 32 位除法。 */
static unsigned div10(uint64_t *value)
{
    uint32_t high = (uint32_t)(*value >> 32);
    uint32_t low = (uint32_t)*value;
    if (high == 0u)
    {
        *value = low / 10u;
        return (unsigned)(low % 10u);
    }
    uint32_t rest = high % 10u;
    uint32_t upper = (rest << 16) | (low >> 16);
    uint32_t lower = ((upper % 10u) << 16) | (low & 0xFFFFu);
    *value = ((uint64_t)(high / 10u) << 32) | ((uint64_t)(upper / 10u) << 16) | (lower / 10u);
    return (unsigned)(lower % 10u);
}

/* 倒序写出各位数字，返回位数。 */
static size_t reversed_digits(char *out, uint64_t value, unsigned base, int upper)
{
    const char *digits = upper ? "0123456789ABCDEF" : "0123456789abcdef";
    size_t count = 0u;
    do
    {
        unsigned digit;
        if (base == 16u)
        {
            digit = (unsigned)(value & 15u);
            value >>= 4;
        }
        else
        {
            digit = div10(&value);
        }
        out[count++] = digits[digit];
    } while (value != 0u);
    return count;
}

static void put_integer(nodu_sink *sink, uint64_t magnitude, char sign, unsigned base, unsigned flags, int width, int precision)
{
    char digits[24];
    size_t count = (precision == 0 && magnitude == 0u) ? 0u : reversed_digits(digits, magnitude, base, (flags & FLAG_UPPER) != 0u);
    size_t zeros = (precision > 0 && (size_t)precision > count) ? (size_t)precision - count : 0u;
    int prefixed = base == 16u && (flags & FLAG_ALT) != 0u && (magnitude != 0u || (flags & FLAG_POINTER) != 0u);
    size_t length = (sign != '\0' ? 1u : 0u) + (prefixed ? 2u : 0u) + zeros + count;
    size_t pad = padding(width, length);
    if ((flags & (FLAG_ZERO | FLAG_LEFT)) == FLAG_ZERO && precision < 0)
    {
        zeros += pad;
        pad = 0u;
    }
    if ((flags & FLAG_LEFT) == 0u)
    {
        put_repeat(sink, ' ', pad);
    }
    if (sign != '\0')
    {
        put(sink, sign);
    }
    if (prefixed)
    {
        put(sink, '0');
        put(sink, (flags & FLAG_UPPER) != 0u ? 'X' : 'x');
    }
    put_repeat(sink, '0', zeros);
    while (count > 0u)
    {
        put(sink, digits[--count]);
    }
    if ((flags & FLAG_LEFT) != 0u)
    {
        put_repeat(sink, ' ', pad);
    }
}

#if NODU_PRINTF_FLOAT

#define FRACTION_LIMBS 6u
#define INTEGER_LIMBS 33u
#define INTEGER_CHUNKS 78u

/* limbs /= divisor（divisor ≤ 65535），返回余数。按 16 位一段做长除法，只用 32 位除法。 */
static uint32_t big_divide(uint32_t *limbs, size_t count, uint32_t divisor)
{
    uint32_t rest = 0u;
    for (size_t i = count; i-- > 0u;)
    {
        uint32_t upper = (rest << 16) | (limbs[i] >> 16);
        uint32_t lower = ((upper % divisor) << 16) | (limbs[i] & 0xFFFFu);
        limbs[i] = ((upper / divisor) << 16) | (lower / divisor);
        rest = lower % divisor;
    }
    return rest;
}

/* 整数部分 ≥ 2^64 的数：value = mantissa × 2^shift（shift ≥ 12）。这时没有小数部分。 */
NODU_NOINLINE static void put_huge(nodu_sink *sink, uint64_t mantissa, unsigned shift, char sign, unsigned flags, int width, int precision)
{
    uint32_t limbs[INTEGER_LIMBS];
    uint16_t chunks[INTEGER_CHUNKS];
    size_t word = shift / 32u;
    unsigned bit = shift % 32u;
    uint32_t low = (uint32_t)mantissa;
    uint32_t high = (uint32_t)(mantissa >> 32);
    memset(limbs, 0, sizeof limbs);
    limbs[word] = low << bit;
    limbs[word + 1u] = bit == 0u ? high : (low >> (32u - bit)) | (high << bit);
    limbs[word + 2u] = bit == 0u ? 0u : high >> (32u - bit);
    size_t count = word + 3u;
    size_t chunk_count = 0u;
    while (count > 0u && limbs[count - 1u] == 0u)
    {
        count--;
    }
    while (count > 0u)
    {
        chunks[chunk_count++] = (uint16_t)big_divide(limbs, count, 10000u);
        while (count > 0u && limbs[count - 1u] == 0u)
        {
            count--;
        }
    }
    char lead[4];
    size_t lead_count = reversed_digits(lead, chunks[chunk_count - 1u], 10u, 0);
    size_t digits = lead_count + 4u * (chunk_count - 1u);
    int dot = precision > 0 || (flags & FLAG_ALT) != 0u;
    size_t length = (sign != '\0' ? 1u : 0u) + digits + (dot ? 1u : 0u) + (size_t)precision;
    size_t pad = padding(width, length);
    size_t zeros = 0u;
    if ((flags & (FLAG_ZERO | FLAG_LEFT)) == FLAG_ZERO)
    {
        zeros = pad;
        pad = 0u;
    }
    if ((flags & FLAG_LEFT) == 0u)
    {
        put_repeat(sink, ' ', pad);
    }
    if (sign != '\0')
    {
        put(sink, sign);
    }
    put_repeat(sink, '0', zeros);
    while (lead_count > 0u)
    {
        put(sink, lead[--lead_count]);
    }
    for (size_t i = chunk_count - 1u; i-- > 0u;)
    {
        unsigned chunk = chunks[i];
        put(sink, (char)('0' + chunk / 1000u));
        put(sink, (char)('0' + chunk / 100u % 10u));
        put(sink, (char)('0' + chunk / 10u % 10u));
        put(sink, (char)('0' + chunk % 10u));
    }
    if (dot)
    {
        put(sink, '.');
    }
    put_repeat(sink, '0', (size_t)precision);
    if ((flags & FLAG_LEFT) != 0u)
    {
        put_repeat(sink, ' ', pad);
    }
}

/* fraction × 10，取出第 shift 位以上的部分（一位十进制数字）并清掉。fraction 始终小于 2^192。 */
static unsigned next_digit(uint32_t *fraction, unsigned shift)
{
    uint32_t carry = 0u;
    for (size_t i = 0u; i < FRACTION_LIMBS; i++)
    {
        uint64_t product = (uint64_t)fraction[i] * 10u + carry;
        fraction[i] = (uint32_t)product;
        carry = (uint32_t)(product >> 32);
    }
    if (shift >= 32u * FRACTION_LIMBS)
    {
        return 0u;
    }
    size_t word = shift / 32u;
    unsigned bit = shift % 32u;
    uint32_t digit = fraction[word] >> bit;
    if (bit != 0u && word + 1u < FRACTION_LIMBS)
    {
        digit |= fraction[word + 1u] << (32u - bit);
    }
    fraction[word] &= bit == 0u ? 0u : (1u << bit) - 1u;
    for (size_t i = word + 1u; i < FRACTION_LIMBS; i++)
    {
        fraction[i] = 0u;
    }
    return (unsigned)(digit & 15u);
}

/* 剩余部分与 1/2（第 shift - 1 位）比较：大于进位，等于时看末位奇偶。 */
static int rounds_up(const uint32_t *fraction, unsigned shift, int last_odd)
{
    if (shift == 0u || shift - 1u >= 32u * FRACTION_LIMBS)
    {
        return 0;
    }
    size_t word = (shift - 1u) / 32u;
    unsigned bit = (shift - 1u) % 32u;
    if (((fraction[word] >> bit) & 1u) == 0u)
    {
        return 0;
    }
    if ((fraction[word] & ((1u << bit) - 1u)) != 0u)
    {
        return 1;
    }
    for (size_t i = 0u; i < word; i++)
    {
        if (fraction[i] != 0u)
        {
            return 1;
        }
    }
    return last_odd;
}

/* 整数部分小于 2^64 的数：value = mantissa × 2^shift（shift ≤ 11）。 */
NODU_NOINLINE static void put_fixed(nodu_sink *sink, uint64_t mantissa, int shift, char sign, unsigned flags, int width, int precision)
{
    uint64_t integer = mantissa;
    uint32_t fraction[FRACTION_LIMBS] = {0u};
    unsigned fraction_shift = 0u;
    if (shift >= 0)
    {
        integer = mantissa << shift;
    }
    else
    {
        fraction_shift = (unsigned)-shift;
        uint64_t rest = mantissa;
        if (fraction_shift < 64u)
        {
            integer = mantissa >> fraction_shift;
            rest = mantissa & ((1ull << fraction_shift) - 1u);
        }
        else
        {
            integer = 0u;
        }
        fraction[0] = (uint32_t)rest;
        fraction[1] = (uint32_t)(rest >> 32);
    }

    char digits[NODU_PRINTF_FLOAT_DIGITS];
    size_t exact = (size_t)precision < (size_t)NODU_PRINTF_FLOAT_DIGITS ? (size_t)precision : (size_t)NODU_PRINTF_FLOAT_DIGITS;
    for (size_t i = 0u; i < exact; i++)
    {
        digits[i] = (char)('0' + (fraction_shift != 0u ? next_digit(fraction, fraction_shift) : 0u));
    }
    int last_odd = exact > 0u ? (digits[exact - 1u] - '0') & 1 : (int)(integer & 1u);
    if (rounds_up(fraction, fraction_shift, last_odd))
    {
        size_t i = exact;
        while (i > 0u && digits[i - 1u] == '9')
        {
            digits[--i] = '0';
        }
        if (i > 0u)
        {
            digits[i - 1u]++;
        }
        else
        {
            integer++;
        }
    }

    char whole[20];
    size_t whole_count = reversed_digits(whole, integer, 10u, 0);
    int dot = precision > 0 || (flags & FLAG_ALT) != 0u;
    size_t length = (sign != '\0' ? 1u : 0u) + whole_count + (dot ? 1u : 0u) + (size_t)precision;
    size_t pad = padding(width, length);
    size_t zeros = 0u;
    if ((flags & (FLAG_ZERO | FLAG_LEFT)) == FLAG_ZERO)
    {
        zeros = pad;
        pad = 0u;
    }
    if ((flags & FLAG_LEFT) == 0u)
    {
        put_repeat(sink, ' ', pad);
    }
    if (sign != '\0')
    {
        put(sink, sign);
    }
    put_repeat(sink, '0', zeros);
    while (whole_count > 0u)
    {
        put(sink, whole[--whole_count]);
    }
    if (dot)
    {
        put(sink, '.');
    }
    put_text(sink, digits, exact);
    put_repeat(sink, '0', (size_t)precision - exact);
    if ((flags & FLAG_LEFT) != 0u)
    {
        put_repeat(sink, ' ', pad);
    }
}

static void put_double(nodu_sink *sink, double value, unsigned flags, int width, int precision)
{
    uint64_t bits;
    memcpy(&bits, &value, sizeof bits);
    char sign = (bits >> 63) != 0u ? '-' : (flags & FLAG_PLUS) != 0u ? '+' : (flags & FLAG_SPACE) != 0u ? ' ' : '\0';
    unsigned exponent = (unsigned)(bits >> 52) & 0x7FFu;
    uint64_t mantissa = bits & 0xFFFFFFFFFFFFFull;
    if (exponent == 0x7FFu)
    {
        /* 无穷大带符号；NaN 不带符号。 */
        int upper = (flags & FLAG_UPPER) != 0u;
        char text[4];
        size_t len = 0u;
        if (sign != '\0' && mantissa == 0u)
        {
            text[len++] = sign;
        }
        memcpy(text + len, mantissa != 0u ? (upper ? "NAN" : "nan") : (upper ? "INF" : "inf"), 3u);
        put_padded(sink, text, len + 3u, flags, width);
        return;
    }
    if (precision < 0)
    {
        precision = 6;
    }
    int shift = -1074;
    if (exponent != 0u)
    {
        mantissa |= 1ull << 52;
        shift = (int)exponent - 1075;
    }
    if (shift > 11)
    {
        put_huge(sink, mantissa, (unsigned)shift, sign, flags, width, precision);
    }
    else
    {
        put_fixed(sink, mantissa, shift, sign, flags, width, precision);
    }
}

#endif /* NODU_PRINTF_FLOAT */

static int read_number(const char **format)
{
    int value = 0;
    while (**format >= '0' && **format <= '9')
    {
        if (value < INT_MAX / 10)
        {
            value = value * 10 + (**format - '0');
        }
        (*format)++;
    }
    return value;
}

static unsigned read_flag(char c)
{
    switch (c)
    {
    case '-': return FLAG_LEFT;
    case '+': return FLAG_PLUS;
    case ' ': return FLAG_SPACE;
    case '#': return FLAG_ALT;
    case '0': return FLAG_ZERO;
    default: return 0u;
    }
}

static void format_all(nodu_sink *sink, const char *format, va_list args)
{
    while (*format != '\0')
    {
        if (*format != '%')
        {
            put(sink, *format++);
            continue;
        }
        const char *start = format++;
        unsigned flags = 0u;
        int width = 0;
        int precision = -1;
        char size = '\0';
        for (unsigned flag = read_flag(*format); flag != 0u; flag = read_flag(*++format))
        {
            flags |= flag;
        }
        if (*format == '*')
        {
            format++;
            width = va_arg(args, int);
            if (width < 0)
            {
                flags |= FLAG_LEFT;
                width = width == INT_MIN ? INT_MAX : -width;
            }
        }
        else
        {
            width = read_number(&format);
        }
        if (*format == '.')
        {
            format++;
            if (*format == '*')
            {
                format++;
                precision = va_arg(args, int);
                if (precision < 0)
                {
                    precision = -1;
                }
            }
            else
            {
                precision = read_number(&format);
            }
        }
        if (*format == 'h' || *format == 'l')
        {
            size = *format++;
            if (*format == size)
            {
                size = size == 'h' ? 'H' : 'L';
                format++;
            }
        }
        else if (*format == 'z')
        {
            size = *format++;
        }
        char conversion = *format;
        if (conversion == '\0')
        {
            put_text(sink, start, (size_t)(format - start));
            break;
        }
        format++;
        switch (conversion)
        {
        case 'd':
        case 'i':
        {
            long long value;
            if (size == 'L')
            {
                value = va_arg(args, long long);
            }
            else if (size == 'l')
            {
                value = va_arg(args, long);
            }
            else if (size == 'z')
            {
                value = (long long)(ptrdiff_t)va_arg(args, size_t);
            }
            else
            {
                int narrow = va_arg(args, int);
                value = size == 'H' ? (signed char)narrow : size == 'h' ? (short)narrow : narrow;
            }
            char sign = value < 0 ? '-' : (flags & FLAG_PLUS) != 0u ? '+' : (flags & FLAG_SPACE) != 0u ? ' ' : '\0';
            uint64_t magnitude = value < 0 ? 0u - (uint64_t)value : (uint64_t)value;
            put_integer(sink, magnitude, sign, 10u, flags, width, precision);
            break;
        }
        case 'u':
        case 'x':
        case 'X':
        {
            unsigned long long value;
            if (size == 'L')
            {
                value = va_arg(args, unsigned long long);
            }
            else if (size == 'l')
            {
                value = va_arg(args, unsigned long);
            }
            else if (size == 'z')
            {
                value = va_arg(args, size_t);
            }
            else
            {
                unsigned narrow = va_arg(args, unsigned);
                value = size == 'H' ? (unsigned char)narrow : size == 'h' ? (unsigned short)narrow : narrow;
            }
            put_integer(sink, value, '\0', conversion == 'u' ? 10u : 16u, flags | (conversion == 'X' ? FLAG_UPPER : 0u), width, precision);
            break;
        }
        case 'p':
            put_integer(sink, (uintptr_t)va_arg(args, void *), '\0', 16u, flags | FLAG_ALT | FLAG_POINTER, width, precision);
            break;
        case 'c':
        {
            char c = (char)va_arg(args, int);
            put_padded(sink, &c, 1u, flags, width);
            break;
        }
        case 's':
        {
            const char *text = va_arg(args, const char *);
            size_t len = 0u;
            if (text == NULL)
            {
                text = "(null)";
            }
            while ((precision < 0 || len < (size_t)precision) && text[len] != '\0')
            {
                len++;
            }
            put_padded(sink, text, len, flags, width);
            break;
        }
        case 'f':
        case 'F':
#if NODU_PRINTF_FLOAT
            put_double(sink, va_arg(args, double), flags | (conversion == 'F' ? FLAG_UPPER : 0u), width, precision);
#else
            (void)va_arg(args, double);
            put_text(sink, start, (size_t)(format - start));
#endif
            break;
        case '%':
            put_padded(sink, "%", 1u, flags, width);
            break;
        default:
            put_text(sink, start, (size_t)(format - start));
            break;
        }
    }
}

static int finish(const nodu_sink *sink)
{
    return sink->total > (size_t)INT_MAX ? -1 : (int)sink->total;
}

int nodu_vsnprintf(char *buffer, size_t size, const char *format, va_list args)
{
    nodu_sink sink;
    sink.buffer = buffer;
    sink.capacity = buffer != NULL ? size : 0u;
    sink.used = 0u;
    sink.total = 0u;
    sink.output = NULL;
    format_all(&sink, format, args);
    if (sink.capacity > 0u)
    {
        buffer[sink.used] = '\0';
    }
    return finish(&sink);
}

int nodu_snprintf(char *buffer, size_t size, const char *format, ...)
{
    va_list args;
    va_start(args, format);
    int result = nodu_vsnprintf(buffer, size, format, args);
    va_end(args);
    return result;
}

#if defined(NODU_HOST_TEST)
static void default_output(const char *data, size_t len)
{
    (void)fwrite(data, 1u, len, stdout);
}
#define NODU_PRINTF_DEFAULT default_output
#elif NODU_PRINTF_OUTPUT == 1
int Board_DebugWrite(const char *data, int len);
static void default_output(const char *data, size_t len)
{
    (void)Board_DebugWrite(data, (int)len);
}
#define NODU_PRINTF_DEFAULT default_output
#elif NODU_PRINTF_OUTPUT == 2
static void default_output(const char *data, size_t len)
{
    (void)nodu_rtt_write(data, (unsigned)len);
}
#define NODU_PRINTF_DEFAULT default_output
#else
#define NODU_PRINTF_DEFAULT NULL
#endif

static nodu_printf_output_fn s_output = NODU_PRINTF_DEFAULT;

static void discard(const char *data, size_t len)
{
    (void)data;
    (void)len;
}

void nodu_printf_set_output(nodu_printf_output_fn output)
{
    s_output = output;
}

int nodu_vprintf(const char *format, va_list args)
{
    char chunk[NODU_PRINTF_CHUNK];
    nodu_printf_output_fn output = s_output;
    nodu_sink sink;
    sink.buffer = chunk;
    sink.capacity = sizeof chunk;
    sink.used = 0u;
    sink.total = 0u;
    sink.output = output != NULL ? output : discard;
    format_all(&sink, format, args);
    if (sink.used > 0u)
    {
        sink.output(chunk, sink.used);
    }
    return finish(&sink);
}

int nodu_printf(const char *format, ...)
{
    va_list args;
    va_start(args, format);
    int result = nodu_vprintf(format, args);
    va_end(args);
    return result;
}
