# Tasks

## 1. 库集合与组装

范围为 desktop/scripts 的 stm32-arm-multilib.json、stm32-arm-multilib.cjs、package-stm32.cjs、build-toolkit.cjs、prepare-stm32-release.py 和对应测试。执行 `node --test desktop/scripts/package-stm32.test.cjs desktop/scripts/stm32-arm-multilib.test.cjs` 与 `python3 desktop/scripts/test-stm32-release.py`。

- [x] 1.1 以真实 Windows 全量清单和故障夹具检验目标范围、默认目录、C++、摘要、许可、来源保护及新旧布局。验证复制副本和源文件不变。
- [x] 1.2 修复 macOS 组装，核对已锁定上游摘要、选择逻辑及发布与开发目录。

## 2. 构建与分发验收

范围为 desktop/scripts 的 stm32-arm-smoke.cjs、windows-installed-smoke.cjs、STM32 说明、对应测试、.github/workflows/nodu-windows.yml 与此变更验证记录。执行 `node desktop/scripts/stm32-arm-smoke.cjs <独立的 arm-gnu 目录>`、`node --test desktop/scripts/stm32-debug-offline.test.cjs`、GitHub Actions Windows 的 verify-only 与 `openspec validate --all --strict`。

- [x] 2.1 运行 macOS 真实离线编译、链接与调试检查，复现旧库缺失、验证新库和十个目标声明。覆盖错误选择拒绝。
- [x] 2.2 在 Windows 两种全新安装验证编译与语言工具以及完整离线矩阵，比较实际大小、核对清单与项目门禁，记录限制。

## 3. 原生完整校验缓存

范围为 desktop/native/crates/nodu-embedded/src/toolkit.rs、src/service.rs 和 tests/toolkit_cache.rs。在 desktop/native 执行 `cargo test --locked -p nodu-embedded --test toolkit_cache`、根目录执行 `openspec validate --all --strict`。

- [x] 3.1 先复现同版本换包、目录迁移、文件等长变化和旧格式缓存误复用，再修复并复测。保留显式完整校验、现有工程版本与硬件操作边界。
