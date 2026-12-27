# Design

## Context

同一套测试材料分别为 2.1.0 和 2.1.10 发包，两套主机上的外层 ZIP 摘要发生改变。应用只需要复用解出的内容。新 ZIP 的完整性仍需严格绑定当前版本。

## Goals / Non-Goals

仅新生成的第二版资源描述带有 storageKey。未标注的新旧格式均保留原有目录约定。只按确定的路径读取，不遍历其他已下载版本，不迁移或删除现有目录。独立 Arduino 环境、SDK 提取策略、固件和设备权限保持不变。

## Decisions

1. desktop/scripts/esp32-pack.py 计算版本化内容标识。对紧凑 JSON 数组做 SHA-256，依次绑定格式域、主机、完整资源清单摘要、内层数据的大小、摘要、解压区间和有序编辑文件的名称、大小、摘要与执行位。忽略外层 ZIP 的版本号、压缩偏移和总长度。交付的 ZIP 本身无变化。
2. desktop/scope-extension/src/node/nodu-arduino-pack.ts 先核验所有描述及边界，再独立计算标识并校对，只将合法摘要用于目录和就绪记录。nodu-arduino-storage.ts 按同一路径统计。就绪记录仍只作为状态提示，导入校验、按需的内容校验及编辑器启动校验保持生效。
3. desktop/scripts 中各平台验收、语言检查与防火墙隔离规则使用相同的受控路径。复测 swe-2-1-max 既有的路径重定向和临时目录碰撞风险。不移植代码，不修改 Rust 接口，C-GOOD-ERR、C-CUSTOM-TYPE、C-DTOR-BLOCK 及 rust-port 不变。

## Risks / Trade-offs

采用保守复用。清单字节或内层数据重新压缩发生变化时，要求新的资源。保留旧目录供老版本使用。跨语言实现的序列化差异会导致拒绝使用，验证时同时覆盖 Python 产物、TypeScript 读取与实际安装。
