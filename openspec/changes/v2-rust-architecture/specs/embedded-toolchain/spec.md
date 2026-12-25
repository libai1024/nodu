# Spec Delta

## MODIFIED Requirements

### Requirement: Flash Reserve Tail Protection Across Pipeline
当工程配置 `flash.reserveTailKiB` 时，系统 MUST 通过 `nodu-target` 按工程真实目标芯片（而非硬编码默认型号）在清单校验、CMake 链接脚本容量、Keil 分散加载布局、擦除计划以及全部烧写入口（含 `flash` 与桥接 `flashImage`）拦截越界镜像，仅整片备份恢复 `restore` 例外并显式提示。

#### Scenario: Firmware exceeding usable Flash before reserved tail is rejected
- **WHEN** 工程设置保留末尾页/扇区且待烧写二进制大小超过可用 Flash 上限
- **THEN** 系统拒绝烧写并返回越界错误，开发板末尾保留区数据保持原样

#### Scenario: Bridge flashImage resolves target chip from project manifest instead of F103 fallback
- **WHEN** 调用方通过桥接 `flashImage` 烧写配置了 `reserveTailKiB` 的非 F103 目标工程
- **THEN** 系统读取工程声明的目标芯片几何精确计算可用上限，无法解析目标时显式失败

### Requirement: Keil Synchronization Compatibility Gate
系统在生成或同步 Keil 工程时 MUST 仅对受支持且定义完整的目标芯片生成对应启动文件与分散加载配置，对尚未提供 Keil 设备映射的新芯片家族（如 G0/G4/H7/GD32）必须显式返回不支持错误，严禁隐式回退为 `STM32F103`。

#### Scenario: Supported F103 and F407 projects generate matching Keil targets
- **WHEN** 用户对受支持的 `STM32F103C8Tx` 或 `STM32F407ZGTx` 工程执行 Keil 生成
- **THEN** 系统按库分组与链接脚本可用容量产出与 CMake 输入一致的 `.uvprojx`

#### Scenario: Unsupported chip family fails closed instead of generating F103 Keil project
- **WHEN** 调用方尝试对 `STM32G431CBTx`、`STM32H743VITx` 或 `GD32F303CCTx` 工程生成 Keil 工程
- **THEN** 系统立即拒绝并返回明确的芯片不支持错误，不写入任何错误的 F103 启动或分散加载文件
