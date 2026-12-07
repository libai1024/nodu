// SPDX-License-Identifier: MIT
/* 示例用例。测试 App/ 中的函数时：把源文件加入 tests/sources.cmake，在这里包含它的头文件。 */
#include <stdio.h>

#include "nodu_test.h"

static int clamp(int value, int low, int high)
{
    return value < low ? low : value > high ? high : value;
}

NODU_TEST(example_clamp)
{
    NODU_EXPECT_EQ_INT(clamp(5, 0, 10), 5);
    NODU_EXPECT_EQ_INT(clamp(-3, 0, 10), 0);
    NODU_EXPECT_EQ_INT(clamp(42, 0, 10), 10);
}

NODU_TEST(example_text)
{
    char text[16];
    int length = snprintf(text, sizeof text, "%d%%", 87);
    NODU_ASSERT_EQ_INT(length, 3);
    NODU_EXPECT_EQ_STR(text, "87%");
}
