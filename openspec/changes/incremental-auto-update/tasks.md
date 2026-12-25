# Tasks

## 1. Crate Scaffolding & License Lock Baseline
<!-- Owned files: desktop/native/Cargo.toml, desktop/native/Cargo.lock, desktop/native/crates/nodu-updater/Cargo.toml, desktop/native/crates/nodu-updater/src/{lib.rs,main.rs}, desktop/scope-extension/resources/licenses/native-dependencies/manifest.json -->

- [x] 1.1 在 `desktop/native/Cargo.toml` 注册工作区成员 `nodu-updater`（仅复用 `Cargo.lock` 既有 `ring`、`sha2`、`flate2`、`reqwest`、`tokio`、`serde`、`serde_json`、`tempfile`、`fs2`、`base64`、`thiserror` 依赖），初始化 `desktop/native/crates/nodu-updater/{Cargo.toml,src/lib.rs,src/main.rs}` 空骨架并同步更新原生许可证清单，运行 `cargo check --manifest-path desktop/native/Cargo.toml --workspace` 与 `cd desktop && npm run check:licenses` 验证通过。

## 2. Wave 1 Parallel Core Implementation (`agy --model gemini-4-carbon-high`)
<!-- Disjoint file boundaries across Lanes A, B, and C -->

- [x] 2.1 **Lane A (`rust-updater-engine`，独占 `desktop/native/crates/nodu-updater/src/**` 与 `desktop/native/crates/nodu-updater/tests/**`)**：实现 `UpdateError` 结构化错误链、无裸 `bool` 强类型策略枚举、`ring` `Ed25519` 密钥生成与分离签名验签、`ReleaseManifest` 与降级拦截、路径逃逸/解压上限防护（保护 Windows `Data/**`）、`NoduPatch v1` 纯安全 Rust 锚点滚动哈希二进制差分编解码器、本地未变文件零下载 CAS/Delta/Blob 多级暂存器、双路径事务替换器（`FrontendReload` 与 `OutOfProcessRestart` 新 inode 原子 `rename`、macOS `ad-hoc` 重签与失败自动回滚）及 `nodu-updater` CLI 子命令；运行 `cargo test --manifest-path desktop/native/Cargo.toml -p nodu-updater`（含属性测试、篡改签名拒绝、UI 文案微改差分 < 10 KB 合成测试、中途注入故障回滚测试）与 `cargo clippy --manifest-path desktop/native/Cargo.toml -p nodu-updater --all-targets -- -D warnings` 验证通过。
- [x] 2.2 **Lane B (`coordinator-idle-gate`，独占 `desktop/native/crates/nodu-coordinator/{src,tests}/**` 与 `desktop/native/crates/nodu-embedded/src/**`)**：在原生协调服务与嵌入侧车中新增无副作用的 `updateReadiness` 自省查询（检测活动烧写、停核调试 `debugAcquire`、未决幂等设备写操作）及仅在空闲态执行的 `shutdownIfIdle` 优雅排空退出协议，确保已有 `hello` 与设备协议 100% 向后兼容；运行 `cargo test --manifest-path desktop/native/Cargo.toml -p nodu-coordinator -p nodu-embedded --features nodu-embedded/test-doubles` 验证忙碌拒绝与空闲排空场景全部通过。
- [x] 2.3 **Lane C (`release-builder-and-site-contract`，独占 `desktop/scripts/build-update-release.cjs`、`desktop/scripts/build-update-release.test.cjs` 与 `docs/auto-update.md`)**：编写增量发布打包与离线签名脚本 `build-update-release.cjs`（扫描新旧版本载荷树、分层标注 `PayloadLayer`、调用 `nodu-updater` 产出 `manifests/`、`patches/<from>-to-<to>.pak`、`blobs/` 与 `latest-<platform>.json{.sig}`）及 `https://nodu.top/dl/nodu/` 静态托管运维文档；运行 `node --test desktop/scripts/build-update-release.test.cjs` 验证单文件 UI 修改增量包构建、跨版本回退块生成与私钥不落库约束通过。

## 3. Wave 2 Desktop, Native Staging & CLI Integration (`agy --model gemini-4-carbon-high`)
<!-- Owned files: desktop/scripts/build-native.cjs, desktop/scope-extension/src/{common,electron-main,electron-browser,browser,node/cli}/**, desktop/scope-extension/style/{launcher.css,minimal-preferences.css}, desktop/scope-extension/test/** -->

- [x] 3.1 **Lane D1 (`native-staging-and-cli`)**：更新 `desktop/scripts/build-native.cjs` 将 `nodu-updater` 构建并植入 `scope-extension/resources/bin/<platform>-<arch>/`（macOS `arm64 + x86_64` 通用二进制、Windows 静态 CRT）；在 `desktop/scope-extension/src/node/cli/` 新增 `nodu update check | stage | apply` 子命令（支持人类可读与 `--json` 输出），并添加测试断言 `nodu mcp`（含 `--allow-device-write` 模式）绝不暴露任何自更新写工具；运行 `cd desktop && npm run build:native && npm run compile --workspace @scope/studio-extension && node scripts/build-cli.cjs` 及配套 CLI/MCP `node --test` 用例验证通过。
- [x] 3.2 **Lane D2 (`desktop-silent-updater-ui`)**：在 `desktop/scope-extension/src/{common,electron-main,electron-browser,browser}/` 实现后台静默更新协调桥接（尊重 `updateReadiness` 烧录/调试忙碌门禁，`FrontendReload` 直接原子替换并调用 `reloadIgnoringCache()` 免重启生效，`OutOfProcessRestart` 复制临时目录独立执行器退出替换并重拉起），并在启动器版本区（`nodu-launcher-view.tsx`）与极简/专业偏好设置面板（`nodu-minimal-preferences.tsx`）提供零弹窗打扰的检查状态、补丁体积展示与一键生效按钮；运行配套前端与主进程 `node --test` 用例验证极简编码区零模态打断及双路径触发逻辑通过。

## 4. Wave 3 Independent `swe-2-1-max` Security & Rust Review
<!-- Review scope: all modified/added Rust crates, scripts, and TypeScript modules -->

- [x] 4.1 使用 `devin` CLI（`--model swe-2-1-max`）按 `rust-review` 与安全更新检查表（签名绕过、降级重放、路径穿越、解压炸弹、macOS inode 签名失效、Windows 文件锁与 `Data` 保护、失败回滚原子性）执行独立审计并输出结构化审查结论。
- [x] 4.2 使用 `agy` CLI（`--model gemini-4-carbon-high`）闭环修复 `swe-2-1-max` 提出的所有 `Must fix` 与 `Should fix` 项并补充回归测试。

## 5. Sandbox End-to-End Verification & Dual-Gate Acceptance
<!-- Verification strictly inside temporary sandbox directories; never touch /Applications/Nodu.app or ~/.nodu -->

- [x] 5.1 在临时沙盒目录中使用本地 HTTP 服务执行端到端双场景演练并固化为自动化集成测试：（a）模拟修改 UI 按钮文字构建 `2.0.0 -> 2.0.1` 增量包，验证补丁体积、签名校验与 `FrontendReload` 免重启热生效；（b）模拟修改原生侧车构建 `2.0.1 -> 2.0.2` 增量包，验证 `OutOfProcessRestart` 进程外原子替换、Windows 风格 `Data` 目录保留及人为注入中途故障时的 `100%` 自动回滚。
- [x] 5.2 执行全工作区双门禁验收：`openspec validate --all --strict`、`cargo fmt --manifest-path desktop/native/Cargo.toml --all -- --check`、`cargo clippy --manifest-path desktop/native/Cargo.toml --workspace --all-targets --features nodu-embedded/test-doubles,nodu-device/mock -- -D warnings`、`cargo doc --manifest-path desktop/native/Cargo.toml --workspace --no-deps`、`cargo test --manifest-path desktop/native/Cargo.toml --workspace`、Node 回归测试套件、`cd desktop && npm run check:licenses` 与 `cd desktop && npm run check:brand` 全部零错误通过。

## Workflow follow-up

- 在全部实现与双门禁验收通过后，按用户指示决定是否在 `nodu.top` 开启 `/dl/nodu/` Caddy 静态分发路由及归档本次 OpenSpec 变更。
