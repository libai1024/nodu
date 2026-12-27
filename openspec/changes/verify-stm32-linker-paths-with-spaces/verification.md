# 带空格的 STM32 工程验收

## 复现与修复

[修复前记录](before.json) 显示旧基础版在升级前后都能链接 F103C8，保存构建记录时返回 `unverifiedInputs`。目录名为“验证 工程”。实际链接脚本存在，CMake 为完整的 `-T` 参数加了引号，原先的解析器误截断路径。

- 仅在隔离副本中切换原生构建程序，分别运行 [基础版](repaired-base.json) 和 [完整离线版](repaired-full.json)。两版的 F103C8 和 F407ZG 均重新构建成功，固件与原有参考结果逐字节相同。
- [构建记录检查](dependency-check.json) 确认四个工程都包含完整的链接脚本指纹。F103C8 各记录 95 项，F407ZG 各记录 100 项。Rust 用例还覆盖链接脚本修改后的失效判断、Windows 路径、引号、转义和链接器间接参数。
- [中间构建](macos-arm64-base.json) 使用 `7c1ac1ebeb0046a458d647054b95789b6f598080`。仅用于对照，未作为独立版本发布。[本阶段测试](regression.json) 与 [离线仿真用例](macos-arm64-simulation.json) 独立保存。

## 成品验证

本项与回滚修复在 `888bfb19364dd64ec398a8457316b53315382d79` 的同一次成品构建中共同验证。安装包直接使用内置程序，未覆盖原生程序路径。

- Apple Silicon 的 [基础版](../retry-rolled-back-updates-offline/macos-arm64-base.json) 和 [完整离线版](../retry-rolled-back-updates-offline/macos-arm64-full.json) 均在含空格的目录完成两款芯片的实际编译。
- [Windows 运行记录](https://github.com/libai1024/nodu/actions/runs/52000006054) 及 [基础版](../retry-rolled-back-updates-offline/windows-x64-base.json)、[完整离线版](../retry-rolled-back-updates-offline/windows-x64-offline.json) 分别记录含空格目录标志、目标型号、固件摘要、内存用量以及是否复用安装目录中的工具链。
- [联合验收与边界](../retry-rolled-back-updates-offline/verification.md) 汇总离线安装、更新和回归。实测未连接实板，未安装驱动或写入设备。
