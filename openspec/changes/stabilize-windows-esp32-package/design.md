# Design

## Context

两份 Windows 验收报告中 ALS 可执行文件和归档字节数一致，启动器与 ZIP 摘要不同。用相同的 C 输入在两个时刻交叉链接到 Windows PE，默认链接结果只在时间戳处不同。固定时间戳后两份完全一致。Mac 三轮同版可选包的摘要已经一致。

## Goals / Non-Goals

保证同一 Windows 作业中，独立编译启动器和重新打包不会仅因时间或输出位置变化导致旧可选包无法使用。不同工具链、版本、签名或输入的兼容性不在本次范围。没有新下载源，不覆盖历史文件，不访问硬件。

## Decisions

1. desktop/scripts/windows-arduino-launcher.cjs 与 build-arduino-language-tools.cjs 管理编译及缓存。CI 的 clang 显式选择 lld 并将 PE 时间戳置零，沿用配置的其他编译器入口。缓存比较源文件、编译方式、程序摘要。工具目录路径不写入可选包。
2. desktop/scripts/windows-esp32-pack.py 在启用复验时使用独立暂存目录，只复制已验证的编辑器文件，单独创建启动器，检查时戳及摘要。原始文件和两份打包索引逐项比较。沿用此前 swe-2-1-max 发现的临时文件碰撞防护，所有复验文件只在本次的临时目录内产生，失败时保留旧文件。验证成功后仅留摘要报告。
3. .github/workflows/nodu-windows.yml 负责调用和收集报告。desktop/scripts/windows-esp32-pack.test.cjs、esp32-pack.test.py 与 arduino-release.md 负责回归与边界说明。保持 BeautifulRust 中 C-GOOD-ERR、C-CUSTOM-TYPE、C-DTOR-BLOCK、rust-port 的适用范围，未修改 Rust 或迁移运行逻辑。

## Risks / Trade-offs

复验时临时增加约 1 GB 磁盘需求，完成后立即回收。仅 Windows 构建主机需要 lld。若工具缺失则构建失败，不允许回退到带当前时间的输出。运行 Nodu 无需额外安装链接器。
