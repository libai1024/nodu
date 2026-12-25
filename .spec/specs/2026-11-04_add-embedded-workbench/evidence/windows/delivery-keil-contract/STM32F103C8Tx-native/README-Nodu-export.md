# 独立 STM32 工程

此目录不依赖 Nodu。保留原工程 README，本文为导出说明。

安装 Arm GNU Toolchain（原工具包版本 2026.10.24）、CMake >= 3.25 和 Ninja，将 arm-none-eabi-gcc、cmake、ninja 放入 PATH。

```sh
cmake --preset debug
cmake --build --preset debug
```

HAL/CMSIS 已复制到 Drivers，相关许可保留在各组件目录。build 和本机配置未导出。
