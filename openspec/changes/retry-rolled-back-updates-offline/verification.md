# 回滚后的离线重试

本项对应 `888bfb19364dd64ec398a8457316b53315382d79`，同时验证 [带空格的 STM32 路径](../verify-stm32-linker-paths-with-spaces/verification.md)。后续构建补充搭芯内存报告，见 [模板验收](../show-memory-usage-for-dacir-templates/verification.md)。

## 故障前后

1. [原始故障](before.json) 在第二次替换后发生。旧应用文件和签名恢复了，但两个已移动文件仍从暂存区缺失，CLI 再次应用返回 io_error。
2. [修复后](macos-arm64-rollback.json) 对真实基础版副本注入同一故障。核对主程序、签名和四个业务文件，撤销替换后直接通过随包 CLI 应用同一份补丁，在阻断网络的情况下成功。再次检查深度签名、原权限和事务清理。全程未安装 ESP32。
3. [跨设备复验](macos-arm64-cross-volume.json) 把暂存区放到单独挂载的 exFAT 测试盘。校验四份文件在回滚后均与原计划匹配。应用盘复制文件后按签名清单重新设定并验证属性与内容。原生程序重试成功，再次核对主程序签名。
4. [文件系统与回归](macos-arm64-volume-tests.json) 另在不支持硬链接的 exFAT 镜像内跑同盘测试。HTTP 和 CLI 用例连续运行五轮，每轮七项通过。重试前修改文件内容或同盘可执行属性均被拦截。模拟改换目录、已有同名文件和签名失败时，保留原应用和无关文件。保留不了完整补丁时提示重新暂存，不自动再试。

在临时副本上使用测试公钥与本机生成的签名源模拟 2.1.0 更新到 2.1.10。此版本未发布。[基础版和完整离线版](after.json) 各请求一份小补丁，分别为 4,873 和 374 字节，均未请求资源数据块。此处只测元数据变化。升级后再按 [C3、S3、重开 C3](macos-arm64-post-update.json) 顺序构建，原有资源只读。另测 [重新导入](macos-arm64-reimport.json)、[基础工具](macos-arm64-base-post-core.json) 与 [离线版工具](macos-arm64-full-post-core.json)。

## Windows x64

[验证任务](https://github.com/libai1024/nodu/actions/runs/52000006054) 在编译出的原生更新器和桌面 CLI 上执行离线重试，通过后分别打包安装。[步骤与归档](actions-run.json) 记录验证提交、跳过发布和七份 JSON 的摘要。安装时使用 /NO_DRIVERS，未连接设备。详见 [基础版](windows-x64-base.json)、[完整离线版](windows-x64-offline.json)、[编辑服务](windows-x64-language.json) 和 [独立重建](windows-x64-rebuild.json)。

| 项目 | 基础版 | 完整离线版 |
| --- | ---: | ---: |
| 单文件 EXE | 484.8 MB | 1,314.4 MB |
| 初装 | 1.400 GB | 2.374 GB |
| 单独编译两个 STM32 示例后 | 1.485 GB | 2.459 GB |
| ESP32 可选 ZIP | 826.5 MB | 已包含 |
| 添加资源后，尚未编译 | 2.278 GB | 2.374 GB |
| 仅编译 C3 | 3.620 GB | 3.716 GB |
| 仅编译 S3 | 3.483 GB | 3.578 GB |
| 先 C3 后 S3 | 4.565 GB | 4.661 GB |
| 先 S3 后 C3 | 4.565 GB | 4.661 GB |

## Apple Silicon

| 项目 | 基础版 | 完整离线版 |
| --- | ---: | ---: |
| 应用 ZIP | 406.9 MB | 1,164.3 MB |
| DMG | 479.1 MB | 1,264.6 MB |
| 初装 | 1.147 GB | 2.146 GB |
| 单独编译两个 STM32 示例后 | 1.252 GB | 2.252 GB |
| ESP32 可选 ZIP | 753.5 MB | 已包含 |
| 添加资源后，尚未编译 | 2.034 GB | 2.146 GB |
| 仅编译 C3 | 3.371 GB | 3.483 GB |
| 仅编译 S3 | 3.124 GB | 3.236 GB |
| 先 C3 后 S3 | 4.204 GB | 4.316 GB |
| 先 S3 后 C3 | 4.213 GB | 4.325 GB |

[基础版](macos-arm64-offline.json) 和 [完整离线版](macos-arm64-offline-full.json) 各做两次独立测试。先 C3 与先 S3 从各自新环境开始。空间按十进制逻辑文件长度，另存的安装文件、原始 ZIP、临时文件和历史缓存另计，不能把不同测试的占用直接相加。

[六模板基础版](macos-arm64-base-templates.json) 和 [完整离线版](macos-arm64-full-templates.json) 首次发现三个搭芯模板容量为空，后续单独跟进。[回归日志](regression.json) 的四个跳过项包含两个另行执行的 [仿真集成](macos-arm64-simulation.json)，另两个需要上游搭芯源码。全程使用测试工作区和应用副本，未经 Apple 公证，未使用实板或串口。公开发行未改变。
