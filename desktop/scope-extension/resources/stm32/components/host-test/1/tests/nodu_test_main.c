// SPDX-License-Identifier: MIT
/* 主机测试运行器：按源文件与行号的顺序运行用例，每行输出一条机器可读的结果（见 nodu_test.h）。
 * 用法：nodu_tests [--list] [名称片段 ...]，给出名称片段时只运行名称包含其中任一片段的用例。 */
#if !defined(_WIN32) && !defined(_POSIX_C_SOURCE)
#define _POSIX_C_SOURCE 200809L
#endif

#include "nodu_test.h"

#include <setjmp.h>
#include <stdarg.h>
#include <stdio.h>
#include <string.h>

#if defined(_WIN32)
#include <windows.h>
#else
#include <time.h>
#endif

#ifndef NODU_TEST_SANITIZERS
#define NODU_TEST_SANITIZERS "none"
#endif

static nodu_test_case *s_cases;
static nodu_test_case *s_current;
static int s_failed;
static jmp_buf s_stop;

static int before(const nodu_test_case *a, const nodu_test_case *b)
{
    int order = strcmp(a->file, b->file);
    return order != 0 ? order < 0 : a->line < b->line;
}

void nodu_test_register(nodu_test_case *test_case)
{
    nodu_test_case **slot = &s_cases;
    while (*slot != NULL && before(*slot, test_case))
    {
        slot = &(*slot)->next;
    }
    test_case->next = *slot;
    *slot = test_case;
}

static double now_ms(void)
{
#if defined(_WIN32)
    LARGE_INTEGER frequency;
    LARGE_INTEGER counter;
    QueryPerformanceFrequency(&frequency);
    QueryPerformanceCounter(&counter);
    return (double)counter.QuadPart * 1000.0 / (double)frequency.QuadPart;
#else
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    return (double)now.tv_sec * 1000.0 + (double)now.tv_nsec / 1000000.0;
#endif
}

/* 结果保持在一行内：换行、制表等控制字符写成转义形式。 */
static void print_escaped(const char *text)
{
    for (; *text != '\0'; text++)
    {
        unsigned char c = (unsigned char)*text;
        if (c == '\n')
        {
            fputs("\\n", stdout);
        }
        else if (c == '\r')
        {
            fputs("\\r", stdout);
        }
        else if (c == '\t')
        {
            fputs("\\t", stdout);
        }
        else if (c < 0x20u || c == 0x7Fu)
        {
            printf("\\x%02x", c);
        }
        else
        {
            putchar(c);
        }
    }
}

void nodu_test_fail(const char *file, int line, int fatal, const char *format, ...)
{
    char message[1024];
    va_list args;
    va_start(args, format);
    vsnprintf(message, sizeof message, format, args);
    va_end(args);
    s_failed = 1;
    fflush(stdout);
    fflush(stderr);
    printf("NODU_TEST_FAIL %s %s:%d: ", s_current != NULL ? s_current->name : "-", file, line);
    print_escaped(message);
    putchar('\n');
    fflush(stdout);
    if (fatal && s_current != NULL)
    {
        longjmp(s_stop, 1);
    }
}

/* 带引号并转义的字符串，过长时截断。 */
static void quote(char *out, size_t size, const char *text)
{
    size_t used = 0u;
    if (text == NULL)
    {
        snprintf(out, size, "NULL");
        return;
    }
    out[used++] = '"';
    for (; *text != '\0' && used + 8u < size; text++)
    {
        unsigned char c = (unsigned char)*text;
        if (c == '"' || c == '\\')
        {
            out[used++] = '\\';
            out[used++] = (char)c;
        }
        else if (c < 0x20u || c == 0x7Fu)
        {
            used += (size_t)snprintf(out + used, size - used, "\\x%02x", c);
        }
        else
        {
            out[used++] = (char)c;
        }
    }
    if (*text != '\0')
    {
        out[used++] = '.';
        out[used++] = '.';
        out[used++] = '.';
    }
    out[used++] = '"';
    out[used] = '\0';
}

void nodu_test_check_string(const char *file, int line, int fatal, const char *expression, const char *actual, const char *expected)
{
    if (actual == expected || (actual != NULL && expected != NULL && strcmp(actual, expected) == 0))
    {
        return;
    }
    char shown_actual[400];
    char shown_expected[400];
    quote(shown_actual, sizeof shown_actual, actual);
    quote(shown_expected, sizeof shown_expected, expected);
    nodu_test_fail(file, line, fatal, "%s 期望 %s，实际 %s", expression, shown_expected, shown_actual);
}

void nodu_test_check_memory(const char *file, int line, int fatal, const char *expression, const void *actual, const void *expected, size_t size)
{
    const unsigned char *a = (const unsigned char *)actual;
    const unsigned char *b = (const unsigned char *)expected;
    for (size_t i = 0u; i < size; i++)
    {
        if (a[i] != b[i])
        {
            nodu_test_fail(file, line, fatal, "%s 第 %zu 字节期望 0x%02x，实际 0x%02x（共 %zu 字节）", expression, i, b[i], a[i], size);
            return;
        }
    }
}

static int selected(const nodu_test_case *test_case, int count, char **filters)
{
    if (count == 0)
    {
        return 1;
    }
    for (int i = 0; i < count; i++)
    {
        if (strstr(test_case->name, filters[i]) != NULL)
        {
            return 1;
        }
    }
    return 0;
}

int main(int argc, char **argv)
{
    int list = 0;
    int filter_count = 0;
    for (int i = 1; i < argc; i++)
    {
        if (strcmp(argv[i], "--list") == 0)
        {
            list = 1;
        }
        else if (argv[i][0] == '-')
        {
            fprintf(stderr, "用法：%s [--list] [名称片段 ...]\n", argv[0]);
            return 2;
        }
        else
        {
            argv[1 + filter_count++] = argv[i];
        }
    }
    char **filters = argv + 1;

    int total = 0;
    for (nodu_test_case *test_case = s_cases; test_case != NULL; test_case = test_case->next)
    {
        if (selected(test_case, filter_count, filters))
        {
            total++;
            if (list)
            {
                printf("NODU_TEST_CASE %s %s:%d\n", test_case->name, test_case->file, test_case->line);
            }
        }
    }
    if (list)
    {
        return 0;
    }

    int passed = 0;
    printf("NODU_TEST_BEGIN %d sanitizers=%s\n", total, NODU_TEST_SANITIZERS);
    fflush(stdout);
    for (nodu_test_case *test_case = s_cases; test_case != NULL; test_case = test_case->next)
    {
        if (!selected(test_case, filter_count, filters))
        {
            continue;
        }
        s_current = test_case;
        s_failed = 0;
        printf("NODU_TEST_START %s\n", test_case->name);
        fflush(stdout);
        double started = now_ms();
        if (setjmp(s_stop) == 0)
        {
            test_case->run();
        }
        double elapsed = now_ms() - started;
        fflush(stdout);
        fflush(stderr);
        printf("NODU_TEST %s %s %.3f\n", test_case->name, s_failed ? "fail" : "ok", elapsed);
        fflush(stdout);
        passed += s_failed ? 0 : 1;
    }
    s_current = NULL;
    printf("NODU_TEST_END total=%d passed=%d failed=%d\n", total, passed, total - passed);
    return passed == total ? 0 : 1;
}
