// SPDX-License-Identifier: MIT
/* 主机单元测试的最小断言库（Nodu 组件 host-test）。用法：
 *
 *     #include "nodu_test.h"
 *     NODU_TEST(filter_average)
 *     {
 *         NODU_EXPECT_EQ_INT(average(2, 4), 3);
 *     }
 *
 * NODU_EXPECT_* 失败后继续执行本用例；NODU_ASSERT_* 失败后立即结束本用例。
 * 每个用例输出一行结果：NODU_TEST <名称> ok|fail <毫秒>，格式见 docs/stm32-components.md。 */
#ifndef NODU_TEST_H
#define NODU_TEST_H

#include <string.h>

#ifdef __cplusplus
extern "C" {
#endif

#if !defined(__GNUC__) && !defined(__clang__)
#error "主机测试需要 GCC 或 Clang"
#endif

typedef struct nodu_test_case
{
    const char *name;
    const char *file;
    int line;
    void (*run)(void);
    struct nodu_test_case *next;
} nodu_test_case;

void nodu_test_register(nodu_test_case *test_case);
void nodu_test_fail(const char *file, int line, int fatal, const char *format, ...) __attribute__((format(printf, 4, 5)));
void nodu_test_check_string(const char *file, int line, int fatal, const char *expression, const char *actual, const char *expected);
void nodu_test_check_memory(const char *file, int line, int fatal, const char *expression, const void *actual, const void *expected, size_t size);

/* 定义一个用例。名称必须是合法的 C 标识符，并且在整个测试程序里唯一。 */
#define NODU_TEST(name)                                                                          \
    static void nodu_test_body_##name(void);                                                     \
    static nodu_test_case nodu_test_case_##name = {#name, __FILE__, __LINE__, nodu_test_body_##name, 0}; \
    __attribute__((constructor)) static void nodu_test_register_##name(void)                     \
    {                                                                                            \
        nodu_test_register(&nodu_test_case_##name);                                              \
    }                                                                                            \
    static void nodu_test_body_##name(void)

#define NODU_CHECK_(fatal, condition)                                                       \
    do                                                                                      \
    {                                                                                       \
        if (!(condition))                                                                   \
        {                                                                                   \
            nodu_test_fail(__FILE__, __LINE__, fatal, "期望 %s 成立", #condition);           \
        }                                                                                   \
    } while (0)

#define NODU_CHECK_INT_(fatal, actual, expected)                                                        \
    do                                                                                                  \
    {                                                                                                   \
        long long nodu_actual_ = (long long)(actual);                                                   \
        long long nodu_expected_ = (long long)(expected);                                               \
        if (nodu_actual_ != nodu_expected_)                                                             \
        {                                                                                               \
            nodu_test_fail(__FILE__, __LINE__, fatal, "%s 期望 %lld，实际 %lld", #actual, nodu_expected_, nodu_actual_); \
        }                                                                                               \
    } while (0)

#define NODU_CHECK_UINT_(fatal, actual, expected)                                                       \
    do                                                                                                  \
    {                                                                                                   \
        unsigned long long nodu_actual_ = (unsigned long long)(actual);                                 \
        unsigned long long nodu_expected_ = (unsigned long long)(expected);                             \
        if (nodu_actual_ != nodu_expected_)                                                             \
        {                                                                                               \
            nodu_test_fail(__FILE__, __LINE__, fatal, "%s 期望 %llu（0x%llx），实际 %llu（0x%llx）", #actual, \
                           nodu_expected_, nodu_expected_, nodu_actual_, nodu_actual_);                 \
        }                                                                                               \
    } while (0)

#define NODU_CHECK_NEAR_(fatal, actual, expected, tolerance)                                            \
    do                                                                                                  \
    {                                                                                                   \
        double nodu_actual_ = (double)(actual);                                                         \
        double nodu_expected_ = (double)(expected);                                                     \
        double nodu_delta_ = nodu_actual_ - nodu_expected_;                                             \
        if (!(nodu_delta_ <= (tolerance) && -nodu_delta_ <= (tolerance)))                               \
        {                                                                                               \
            nodu_test_fail(__FILE__, __LINE__, fatal, "%s 期望 %.9g ± %.3g，实际 %.9g", #actual,         \
                           nodu_expected_, (double)(tolerance), nodu_actual_);                          \
        }                                                                                               \
    } while (0)

#define NODU_EXPECT(condition) NODU_CHECK_(0, condition)
#define NODU_ASSERT(condition) NODU_CHECK_(1, condition)
#define NODU_EXPECT_EQ_INT(actual, expected) NODU_CHECK_INT_(0, actual, expected)
#define NODU_ASSERT_EQ_INT(actual, expected) NODU_CHECK_INT_(1, actual, expected)
#define NODU_EXPECT_EQ_UINT(actual, expected) NODU_CHECK_UINT_(0, actual, expected)
#define NODU_ASSERT_EQ_UINT(actual, expected) NODU_CHECK_UINT_(1, actual, expected)
#define NODU_EXPECT_NEAR(actual, expected, tolerance) NODU_CHECK_NEAR_(0, actual, expected, tolerance)
#define NODU_ASSERT_NEAR(actual, expected, tolerance) NODU_CHECK_NEAR_(1, actual, expected, tolerance)
#define NODU_EXPECT_EQ_STR(actual, expected) nodu_test_check_string(__FILE__, __LINE__, 0, #actual, actual, expected)
#define NODU_ASSERT_EQ_STR(actual, expected) nodu_test_check_string(__FILE__, __LINE__, 1, #actual, actual, expected)
#define NODU_EXPECT_EQ_MEM(actual, expected, size) nodu_test_check_memory(__FILE__, __LINE__, 0, #actual, actual, expected, size)
#define NODU_ASSERT_EQ_MEM(actual, expected, size) nodu_test_check_memory(__FILE__, __LINE__, 1, #actual, actual, expected, size)
#define NODU_FAIL(message) nodu_test_fail(__FILE__, __LINE__, 1, "%s", message)

#ifdef __cplusplus
}
#endif

#endif /* NODU_TEST_H */
