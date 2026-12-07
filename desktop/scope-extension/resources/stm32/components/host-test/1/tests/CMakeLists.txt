# SPDX-License-Identifier: MIT
# 主机单元测试（Nodu 组件 host-test）：用电脑上的 C 编译器（cc、clang 或 gcc）编译并运行
# tests/ 下的 .c 文件，以及 tests/sources.cmake 列出的 App/ 源文件。与固件工程互相独立。
# 在 Nodu 中运行“主机测试”（nodu test），或在工程根目录执行：
#   cmake -S tests -B build/host-test
#   cmake --build build/host-test
#   build/host-test/nodu_tests
cmake_minimum_required(VERSION 3.20)
project(nodu_host_tests LANGUAGES C)

if(NOT CMAKE_C_COMPILER_ID MATCHES "GNU|Clang")
  message(FATAL_ERROR "NODU_TEST_NOTICE 主机测试需要 GCC 或 Clang，当前编译器是 ${CMAKE_C_COMPILER_ID}。")
endif()

option(NODU_TEST_SANITIZE "使用 AddressSanitizer 与 UndefinedBehaviorSanitizer" ON)
get_filename_component(NODU_PROJECT_ROOT "${CMAKE_CURRENT_SOURCE_DIR}/.." ABSOLUTE)

set(CMAKE_C_STANDARD 99)
set(CMAKE_C_STANDARD_REQUIRED ON)
set(CMAKE_C_EXTENSIONS OFF)

set(NODU_TEST_SOURCES "")
set(NODU_TEST_INCLUDE_DIRS "")
set(NODU_TEST_DEFINES "")
include("${CMAKE_CURRENT_SOURCE_DIR}/sources.cmake")
set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${CMAKE_CURRENT_SOURCE_DIR}/sources.cmake")

set(NODU_TEST_PROJECT_SOURCES "")
foreach(SOURCE IN LISTS NODU_TEST_SOURCES)
  get_filename_component(FULL "${SOURCE}" ABSOLUTE BASE_DIR "${NODU_PROJECT_ROOT}")
  if(NOT EXISTS "${FULL}")
    message(FATAL_ERROR "NODU_TEST_NOTICE tests/sources.cmake 中的 ${SOURCE} 不存在。")
  endif()
  list(APPEND NODU_TEST_PROJECT_SOURCES "${FULL}")
endforeach()
set(NODU_TEST_EXTRA_INCLUDES "")
foreach(DIR IN LISTS NODU_TEST_INCLUDE_DIRS)
  get_filename_component(FULL "${DIR}" ABSOLUTE BASE_DIR "${NODU_PROJECT_ROOT}")
  list(APPEND NODU_TEST_EXTRA_INCLUDES "${FULL}")
endforeach()

file(GLOB NODU_TEST_FILES CONFIGURE_DEPENDS "${CMAKE_CURRENT_SOURCE_DIR}/*.c")
add_executable(nodu_tests ${NODU_TEST_FILES} ${NODU_TEST_PROJECT_SOURCES})
target_include_directories(nodu_tests PRIVATE "${CMAKE_CURRENT_SOURCE_DIR}" "${NODU_PROJECT_ROOT}/App" ${NODU_TEST_EXTRA_INCLUDES})
target_compile_definitions(nodu_tests PRIVATE NODU_HOST_TEST=1 ${NODU_TEST_DEFINES})
target_compile_options(nodu_tests PRIVATE -Wall -Wextra -g -O1)

# 失败位置写成相对工程根目录的路径。
include(CheckCCompilerFlag)
check_c_compiler_flag("-fmacro-prefix-map=${NODU_PROJECT_ROOT}/=" NODU_HAS_MACRO_PREFIX_MAP)
if(NODU_HAS_MACRO_PREFIX_MAP)
  target_compile_options(nodu_tests PRIVATE "-fmacro-prefix-map=${NODU_PROJECT_ROOT}/=")
endif()

# 依次尝试 address,undefined → undefined → address，用第一个能编译并链接的组合；都不行时不带检查运行。
set(NODU_TEST_SANITIZERS "none")
if(NODU_TEST_SANITIZE)
  include(CheckCSourceCompiles)
  foreach(CANDIDATE "address,undefined" "undefined" "address")
    string(MAKE_C_IDENTIFIER "NODU_HAS_SANITIZE_${CANDIDATE}" RESULT)
    set(CMAKE_REQUIRED_FLAGS "-fsanitize=${CANDIDATE}")
    set(CMAKE_REQUIRED_LINK_OPTIONS "-fsanitize=${CANDIDATE}")
    check_c_source_compiles("int main(void) { return 0; }" ${RESULT})
    unset(CMAKE_REQUIRED_FLAGS)
    unset(CMAKE_REQUIRED_LINK_OPTIONS)
    if(${RESULT})
      set(NODU_TEST_SANITIZERS "${CANDIDATE}")
      break()
    endif()
  endforeach()
  if(NOT NODU_TEST_SANITIZERS STREQUAL "address,undefined")
    message(STATUS "NODU_TEST_NOTICE 编译器不支持完整的 AddressSanitizer + UndefinedBehaviorSanitizer，本次使用：${NODU_TEST_SANITIZERS}")
  endif()
else()
  message(STATUS "NODU_TEST_NOTICE 已关闭内存与未定义行为检查（NODU_TEST_SANITIZE=OFF）")
endif()
message(STATUS "NODU_TEST_SANITIZERS=${NODU_TEST_SANITIZERS}")
target_compile_definitions(nodu_tests PRIVATE "NODU_TEST_SANITIZERS=\"${NODU_TEST_SANITIZERS}\"")
if(NOT NODU_TEST_SANITIZERS STREQUAL "none")
  target_compile_options(nodu_tests PRIVATE "-fsanitize=${NODU_TEST_SANITIZERS}" -fno-omit-frame-pointer)
  if(NODU_TEST_SANITIZERS MATCHES "undefined")
    target_compile_options(nodu_tests PRIVATE -fno-sanitize-recover=undefined)
  endif()
  target_link_options(nodu_tests PRIVATE "-fsanitize=${NODU_TEST_SANITIZERS}")
endif()

enable_testing()
add_test(NAME nodu_tests COMMAND nodu_tests)
