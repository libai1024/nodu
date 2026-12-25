# Spec Delta

## Purpose

提供编译期强类型、加载期全量校验的多芯片目标描述与擦除规划内核（`nodu-target`），统一表达 STM32 全系列（F1/F4/G0/G4/H7）、国产兼容 MCU（GD32）及异构目标（K210）的指令集、FPU ABI、多域内存、双 Bank Flash 几何与身份识别证据。

## ADDED Requirements

### Requirement: Strongly-Typed Target Specification Validation at Load Time
`nodu-target` MUST 将芯片与板卡元数据解析为强类型 `TargetSpec`，在加载阶段验证非空且不重叠的内存域、合法的编译标志组合（内核/FPU/FloatABI）、正整数 Flash 容量与连续无空洞的页/扇区/双 Bank 几何，任何缺失或冲突字段立即拒绝加载。

#### Scenario: Overlapping memory regions or mismatched FPU ABI fail at load
- **WHEN** 加载包含重叠 RAM 区间或无 FPU 内核却声明 `FloatAbi::Hard` 的芯片描述
- **THEN** `TargetCatalog` 返回类型化 `TargetError` 且不会构造非法 `TargetSpec`

### Requirement: Multi-Family Flash Geometry and Reserve-Aware Erase Planning
`ErasePlanner` MUST 支持统一页（`UniformPages`）、单 Bank 变长扇区（`VariableSectors`）与双 Bank 页/扇区（`Banks`）三类 Flash 几何，并精确计算扣除末尾保留区后的可用字节数及覆盖镜像所需的最小擦除单元集合。

#### Scenario: Dual-bank STM32H7 and STM32G4 compute bank-aware erase plans
- **WHEN** 对配置双 Bank 扇区的 `STM32H743VITx` 或双 Bank 页的 `STM32G474RETx` 计算跨 Bank 固件镜像与末尾保留区计划
- **THEN** 规划器返回准确的可用容量上限、涉及的 Bank 编号与擦除扇区/页计数，且与既有 F1/F4 输出保持字节级兼容

### Requirement: Built-In Verified Target Matrix for STM32, GD32, and K210
目标目录 MUST 提供经模式校验的 STM32F1（`STM32F103C8Tx`）、STM32F4（`STM32F407ZGTx`）、STM32G0（`STM32G070RBTx`、`STM32G0B1RETx`）、STM32G4（`STM32G431CBTx`、`STM32G474RETx`）、STM32H7（`STM32H743VITx`、`STM32H750VBTx`）、GD32（`GD32F103C8Tx`、`GD32F303CCTx`）及 `K210` 目标定义，并明确区分原生厂商与需显式证据确认的兼容型号。

#### Scenario: Querying expanded MCU families returns complete compile, memory, and debug facts
- **WHEN** 上层工具链或 AI 总线按 `TargetId` 查询 G0、G4、H7、GD32 或 K210 目标规格
- **THEN** 返回包含准确 CPU/FPU 编译参数、DTCM/CCM/AXI-SRAM DMA 属性、OpenOCD 目标脚本及寄存器身份规则的 `TargetSpec`
