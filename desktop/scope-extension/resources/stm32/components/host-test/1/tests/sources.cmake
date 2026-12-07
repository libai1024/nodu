# SPDX-License-Identifier: MIT
# 主机测试要一起编译的工程源文件，路径相对工程根目录，每行一个。
# 只列与硬件无关的文件：不包含 main.h 与 HAL 头文件、不直接访问寄存器。
# 被测代码需要的硬件函数，可以在 tests/ 里写一个假的实现（tests/ 下的 .c 文件都会参与编译）。
# 主机构建定义了宏 NODU_HOST_TEST，源文件可以用 #ifdef NODU_HOST_TEST 区分。
set(NODU_TEST_SOURCES
  # App/filter.c
)

# 额外的头文件目录（相对工程根目录；App/ 与 tests/ 已经包含）。
set(NODU_TEST_INCLUDE_DIRS
)

# 额外的宏，例如 FILTER_SIZE=8。
set(NODU_TEST_DEFINES
)
