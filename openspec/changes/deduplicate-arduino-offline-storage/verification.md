# Verification

2026-12-26 在 macOS arm64、Node.js 24.21.0 下验证，基线为 `f753083b`。使用临时工作目录、Arduino CLI 1.5.1 和 ESP32 Core 3.3.12。全程未操作实板。

## Storage

| 资源样本 | 工具及 Core 归档 | CLI 归档 | 可回收副本合计 |
| --- | ---: | ---: | ---: |
| Windows x64 正式包 2.1.0 | 13 份，710,870,442 B | 17,965,819 B | 728,836,261 B，约 695.1 MiB |
| macOS arm64 本地完整开发包 | 24 份，1,798,725,880 B | 17,370,016 B | 1,816,095,896 B，约 1.69 GiB |

Windows 样本来自 `Nodu-2.1.0-win32-x64-setup.exe`。提取随包资源后在 macOS 断网沙箱显式选择 `win32-x64` 清单，执行暂存、摘要校验、回收、复用、重新暂存和再次回收。两次均回收 728,836,261 B，复用时 14 个目标文件均未出现。此项只验证资源和文件逻辑大小。未在 Windows 上运行新版安装器，安装后总量及两次编译后的总量由下次 Windows 安装测试的 `installedBytes`、`stages` 和 `offlineArchives` 共同确认。

macOS 样本为本地 `releaseReady=false` 资源。分别用空目录直接编译相同的 Hello 工程，递归统计 Arduino 工作目录中普通文件的逻辑大小，包含解压内容、库、缓存和构建结果。

| 测量时点 | 基线 | 本次变更 |
| --- | ---: | ---: |
| 首次 C3 编译后 | 8,651,010,969 B | 6,835,189,235 B |
| 接着编译 S3 后 | 8,693,755,779 B | 6,878,177,958 B |

缓存和记录大小也会变化，目录差额与归档字节数略有差异。两组数据均不含安装器和应用目录。写时复制、压缩和分配单元会影响实际释放的磁盘块。本次未降低首次准备所需的临时空间，未测安装峰值。

## Offline checks

- 用 `sandbox-exec` 拒绝所有网络连接。回环和外部地址探测均返回 `EPERM`。从空目录打开未完成的 C3 草稿，首次 CLI 调用前检测到 25 份压缩包，打开成功后为 0 B。此后 C3 编译、重建服务切换 S3、再重建服务编译 C3，调用 CLI 前及完成后的样本均为 0 B。两个工程均使用默认 11 个库，草稿未被改写。
- 在基线工作目录执行一次环境准备，归档自动回收，库归档仍为 1,229,699 B，原有工程均能重新编译。在另一临时目录移走 `esp32_esp-rv32_2601_*`，C3 再编译时自动从本地材料恢复工具，成功后下载副本再次归零。
- 在已回收的工作目录通过真实服务用 C3、S3 仿真配置分别编译并导出，两个压缩包均生成成功。单元测试还验证了篡改归档或 Arduino 工具索引会被拒绝。未运行依赖外部 Studio 的消费端验证。

## Checks

| 检查 | 结果 |
| --- | --- |
| `npm --prefix desktop/scope-extension run test:arduino` | TypeScript 编译通过，160 项通过，2 项须外部 Studio 环境的集成测试跳过 |
| `npm --prefix desktop run test:arduino-package` | 13 项通过 |
| `node desktop/scripts/arduino-offline.e2e.cjs --bundles desktop/.tools/arduino-release` | 断网打开、编译、语言服务配置、重启和归档检查通过 |
| `node --check` 检查 Windows 安装验收和共用归档检查脚本 | 通过 |
| `openspec validate --all --strict` | 全部 7 项通过 |
| `desktop/native` 下的 `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets --features nodu-embedded/test-doubles,nodu-device/mock -- -D warnings`、`cargo doc --workspace --no-deps` | 全部通过，文档无警告 |
