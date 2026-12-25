# Design

## Context

实测已安装包的目录分布表明，Nodu 解压后约 `1.58 GB`，其中 `resources/toolkits`（`626 MB`）、`resources/bin`（`320 MB`）、`Contents/Frameworks` / Electron 运行时（`272 MB`）与 `resources/wasi`（`167 MB`）在常规小版本发布中完全不变；高频变化的产物主要是确定性固定命名的 esbuild bundle（如 `lib/frontend/bundle.js` `17.5 MB`、`lib/frontend/bundle.css` `2.7 MB`、`lib/backend/main.js` `20 MB`、`resources/cli/nodu-cli.cjs`）及数 MB 的原生 Rust 侧车二进制。

与此同时，架构设计必须同时满足四项硬约束：
1. **无商业证书下的防篡改与 macOS ARM64 内核签名缓存**：当前 macOS 构建使用 `ad-hoc` 签名（`codesign --sign -`），Windows 构建无 Authenticode 签名；既不能依赖强制要求 Apple Developer ID 的 `Squirrel.Mac`，也必须在 macOS ARM64 替换任何二进制时遵循 `build-native.cjs` 既有的「新 inode `rename` + `codesign --force --deep --sign -`」规则，严禁原地 `write()` 覆盖旧 inode 触发 `SIGKILL (Code Signature Invalid)`。
2. **Windows 非 C 盘便携目录与文件锁**：Windows 安装器默认落盘于 `D:\Nodu`，用户工程、配置与缓存位于同级/内部受保护 `Data` 目录；运行中的 `Nodu.exe`、`nodu-embedded.exe` 及 `.dll` 被内核锁定，不能在原进程内原地覆盖。
3. **协调守护进程摘要握手与硬件安全互斥**：`nodu-coordinator` 的 `hello` 握手会严格校验 `coreDigest`、原生二进制摘要与资源树摘要；任何涉及后端或侧车的升级都必须在无活动烧写（`flash`）或停核调试（`debugAcquire`）的前提下排空旧守护进程，而仅涉及 `lib/frontend/**` 的纯前端更新则完全不影响协调器握手摘要。
4. **BeautifulRust 与零许可证膨胀门禁**：`desktop/native/Cargo.lock` 已锁定并通过许可证审计的依赖中已包含 `ring 0.17.14`（内置 `Ed25519`）、`sha2 0.10`、`flate2 1.1`、`reqwest 0.13`（`rustls` + `http2` + `stream`）、`tokio 1`、`tempfile 3`、`fs2 0.4` 与 `thiserror 2`。复用既有锁内依赖构建 `nodu-updater` 可彻底避免引入新的 C FFI 依赖或第三方许可证风险。

## Goals / Non-Goals

**Goals:**
- 实现纯安全 Rust（`#![forbid(unsafe_code)]`）增量更新内核与独立侧车二进制 `nodu-updater`，遵循 `BeautifulRust` 规则（`C-GOOD-ERR` 结构化错误链、`C-CUSTOM-TYPE` 无裸 `bool` 公共参数、`C-DTOR-BLOCK` 非阻塞 `Drop`）。
- 对仅修改前端界面（如按钮文案、样式、React 视图）的小版本，将下载体积压缩至数 KB 至数十 KB，并支持不断开串口/ST-LINK 的渲染层免重启热刷新（`ApplyStrategy::FrontendReload`）。
- 对涉及后端、原生侧车或工具链的版本，实现进程外事务替换与自动回滚（`ApplyStrategy::OutOfProcessRestart`），完整保留 Windows `Data` 目录并自动处理 macOS `ad-hoc` 重签。
- 提供一键生成签名清单、二进制差分包与内容块索引的离线发布工具 `build-update-release.cjs`，可直接静态部署至 `https://nodu.top/dl/nodu/`。

**Non-Goals:**
- 不引入 `electron-updater`、`Squirrel.Mac` 或 `electron-builder` NSIS 安装器改造。
- 不向 `nodu mcp` 暴露任何可由外部 AI Agent 触发的应用自更新写工具。
- 不在测试或开发阶段触碰本机 `/Applications/Nodu.app`、`~/.nodu` 或物理 ST-LINK 硬件。

## Decisions

### 1. 零新增外部 C 依赖的 `nodu-updater` Crate 与双形态产物
- 在 `desktop/native/crates/nodu-updater` 新增同时包含 `lib.rs` 与 `main.rs`（`[[bin]] name = "nodu-updater"`）的成员 crate，完全复用 `Cargo.lock` 既有依赖（`ring`、`sha2`、`flate2`、`reqwest`、`tokio`、`serde`、`serde_json`、`tempfile`、`fs2`、`base64`、`thiserror`）。
- `desktop/scripts/build-native.cjs` 将 `nodu-updater` 加入 `names` 构建列表：macOS 产出 `arm64 + x86_64` 通用架构（`lipo`）二进制，Windows 产出静态链接 CRT（`+crt-static`）的 `nodu-updater.exe`，统一植入 `scope-extension/resources/bin/<platform>-<arch>/`。
- **错误与类型契约（`BeautifulRust`）**：
  - 定义 `UpdateError`（实现 `Error + Display + Send + Sync + 'static` 并保留底层 `#[source]`），细分 `SignatureInvalid`、`DowngradeRejected`、`PathEscape`、`DigestMismatch`、`SizeLimitExceeded`、`CoordinatorBusy`、`SwapRollbackSucceeded`、`SwapRollbackFailed` 等可机读错误码。
  - 所有公共 API 严禁使用裸 `bool` 标志，统一采用强类型枚举：`VersionPolicy::{UpgradeOnly, AllowExplicitTarget}`、`ExecutableMode::{Regular, Executable}`、`BundleSignatureKind::{AdHoc, CommercialOrUnsigned}`、`ApplyStrategy::{FrontendReload, OutOfProcessRestart}`。
  - 锁文件句柄与临时暂存目录守卫在 `Drop` 中仅做非阻塞轻量状态标记/文件句柄释放，绝不在 `Drop` 中阻塞等待子进程或网络请求（`C-DTOR-BLOCK`）。

### 2. 分层 CAS 清单与纯安全 Rust 锚点滚动差分编解码（`NoduPatch v1`）
- **清单结构（`ReleaseManifest`）**：
  - 顶层记录 `schema: 1`、`version`（严格 SemVer）、`platform`（`darwin-arm64`、`darwin-x64`、`win32-x64`）、`publishedAt`、`files: Vec<ManifestEntry>` 与 `patches: BTreeMap<String, PatchDescriptor>`。
  - 每个 `ManifestEntry` 包含规范化相对路径 `path`（以应用内容根为基准：macOS 为 `Contents` 或 `Contents/Resources/app`，详见下方分层范围）、`size: u64`、`sha256: Sha256Hex`、`exec: ExecutableMode` 与 `layer: PayloadLayer`（`Frontend`、`Backend`、`NativeSidecar`、`Toolkit`、`Runtime`）。
  - 受管范围界定：默认增量清单聚焦应用载荷根（macOS `<Nodu.app>/Contents/Resources/app`，Windows `<InstallRoot>/resources/app` 及顶层 `nodu` 启动垫片），显式将 Windows `<InstallRoot>/Data/**` 与更新事务目录 `.nodu-update/**` 列为受保护排除域（`ProtectedPath`）；当 `minRuntimeVersion` 高于当前 Electron 主运行时版本时，清单显式返回 `RequiresFullInstaller` 引导下载全量安装包，避免在未升级的旧 Electron 壳上混跑不兼容的新 JS 载荷。
- **二进制差分格式（`NoduPatch v1`）**：
  - 采用纯安全 Rust 实现的 **32 字节锚点 + 滚动指纹贪心最长匹配差分器** + `flate2`（Zlib）压缩封装：
    - 编码端（发版工具调用 `nodu-updater pack-delta`）：以 `16` 字节步长索引旧文件 `base` 的 32 字节块哈希表，扫描新文件 `target` 寻找匹配锚点并双向扩展最长相等区间，输出紧凑指令流 `Op::Copy { offset: u64, len: u64 }` 与 `Op::Insert { data: &[u8] }`，外层经 `ZlibEncoder` 高压缩比封装并写入魔数 `NDP1`、`base_sha256`、`target_sha256` 与 `target_size`。
    - 解码端（客户端暂存调用）：汲取 `swe-2-1-max` 对 `nodu-kflash` 解压炸弹审计的经验，强制校验 `target_size <= MAX_SINGLE_FILE_BYTES`（如 `512 MiB`）且流式输出精确不超过 `target_size`（超出 1 字节立即报错中止），合成完毕立即校验输出 `SHA-256 == target_sha256` 且前置校验本地基底 `SHA-256 == base_sha256`。
  - **多级获取策略**：
    1. 本地文件 `SHA-256 == target.sha256`：直接硬链接或复制进暂存验证表，**网络下载 `0` 字节**。
    2. 存在匹配的 `patches[current_version]` `.pak` 归档（单次 HTTP 请求拉取打包了所有变更文件差分的 `patch-<from>-to-<to>.pak`）：基于本地旧文件离线流式合成。
    3. 跨多版本无直达 `.pak` 或个别本地文件被改动：仅按 `blobs/<sha256[0..2]>/<sha256>.zst` 下载哈希变化的单个压缩文件块，未变工具链依旧 `0` 字节下载。

### 3. 内置 `Ed25519` 离线信任根与静态分发协议（`https://nodu.top/dl/nodu/`）
- 使用 `ring::signature::Ed25519KeyPair` 在 `nodu-updater keygen` / `sign` 子命令中提供离线密钥生成与分离签名能力；将 `32` 字节正式发版公钥常量编译进 `nodu-updater`（测试环境仅允许通过 Rust 显式依赖注入或仅在临时沙盒测试命令传入 `--trust-public-key-hex` 覆写，生产默认配置不可被远端响应降级）。
- 静态目录布局（完全兼容 Caddy `file_server`，无需任何后端动态服务）：
  - `latest-<platform>.json` 与 `latest-<platform>.json.sig`（`Cache-Control: no-cache`）：仅含最新版本号、清单相对 URL、清单 `SHA-256`、清单字节大小与简短发版说明。
  - `manifests/manifest-<version>-<platform>.json` 与 `.sig`（`Cache-Control: public, max-age=31536000, immutable`）。
  - `patches/patch-<from>-to-<to>-<platform>.pak`（内容本身已在已签名的目标 `manifest` 中记录精确 `sha256` 与 `size`）。
  - `blobs/<prefix>/<sha256>.zst`（每个 `sha256` 由已签名 `manifest` 背书）。

### 4. 双路径事务应用（`FrontendReload` vs `OutOfProcessRestart`）与回滚状态机
- **路径判定器（`classify_apply_strategy`）**：
  - 若所有新增、修改、删除条目均满足 `entry.layer == PayloadLayer::Frontend`（例如 `lib/frontend/**` 及纯展示版本元数据），且 `Backend`、`NativeSidecar`、`Toolkit`、`Runtime` 层零变更，则判定为 `ApplyStrategy::FrontendReload`，否则判定为 `ApplyStrategy::OutOfProcessRestart`。
- **路径 A：`FrontendReload`（秒级免重启热刷新）**：
  - 在应用载荷根同级事务区 `.nodu-update/tx-<id>/` 完成新文件合成与全量 `SHA-256` 复核。
  - 将待覆盖的旧 `lib/frontend/*` 移入 `.nodu-update/rollback/tx-<id>/`，将新文件通过 `fs::rename`（新 inode）原子替换到位；任一步失败立即逆序移回旧文件。
  - Electron 主进程向所有已打开的启动器/工作台窗口调用 `webContents.reloadIgnoringCache()`，后台 Node 服务、`nodu-coordinator` 及所有活动串口/SWD 观测连接不断连。
- **路径 B：`OutOfProcessRestart`（进程外原子交换 + macOS 重签 + 自动回滚）**：
  1. **协调器空闲门禁**：更新发起前先向 `nodu-coordinator` 发送 `updateReadiness` 查询；若存在活动 `debugAcquire`、`flash` 或未决设备写操作，返回 `CoordinatorBusy` 并在 UI 提示等待烧录/调试结束。
  2. **外部执行器自举隔离**：主进程将 `nodu-updater` 可执行文件复制到系统临时目录独立路径（如 `<TempDir>/nodu-updater-runner-<tx-id>[.exe]`），写入经校验的原子执行计划 `.nodu-update/tx-<id>/apply-plan.json`。
  3. **优雅退出与等待**：主进程以 `detached` 模式拉起临时目录中的 `nodu-updater apply-plan`，随后请求 `nodu-coordinator` 执行 `shutdownIfIdle` 并退出 Electron 主进程。
  4. **事务替换与平台后置处理**：外部 `nodu-updater` 等待指定主进程 PID 与协调器锁释放（上限 20 秒，超时则放弃且不破坏原目录），获取 `.nodu-update/apply.lock` 后按事务日志依次把旧文件移至 `.nodu-update/rollback/tx-<id>/`、把暂存新文件 `rename` 就位；若在 macOS 上且检测到外层 `.app` 处于 `ad-hoc` 签名模式，调用 `/usr/bin/codesign --force --deep --sign - <AppBundle>` 刷新签名。
  5. **失败自动回滚与重拉起**：若步骤 4 中任何文件移动或 `codesign` 返回非零，立即按事务日志逆序将 `.nodu-update/rollback/tx-<id>/` 完整恢复至原位，把错误详情写入 `.nodu-update/last-result.json`，最后重新拉起应用主程序，确保用户环境永不损坏。

### 5. 并行实现文件边界（Disjoint File Ownership for `agy` Lanes）
为保证多 Agent 并行实现零文件冲突，严格划分如下互不重叠的文件所有权：
- **Baseline Scaffolding（主控串行完成）**：
  - `desktop/native/Cargo.toml`、`desktop/native/Cargo.lock`、`desktop/native/crates/nodu-updater/Cargo.toml`（空骨架）与原生许可证清单同步。
- **Wave 1 — Lane A (`rust-updater-engine`)**：
  - 独占 `desktop/native/crates/nodu-updater/src/**` 与 `desktop/native/crates/nodu-updater/tests/**`（实现 `Ed25519` 签名验签、`ReleaseManifest`、路径安全校验、`NoduPatch v1` 二进制差分编解码、HTTP CAS/Delta 暂存器、双路径原子替换与回滚状态机及 `nodu-updater` CLI 入口）。
- **Wave 1 — Lane B (`coordinator-idle-gate`)**：
  - 独占 `desktop/native/crates/nodu-coordinator/src/**`、`desktop/native/crates/nodu-coordinator/tests/**` 与 `desktop/native/crates/nodu-embedded/src/**`（实现 `updateReadiness` 自省查询与 `shutdownIfIdle` 空闲优雅退出，零触碰 `nodu-updater`）。
- **Wave 1 — Lane C (`release-builder-and-site-contract`)**：
  - 独占 `desktop/scripts/build-update-release.cjs`、`desktop/scripts/build-update-release.test.cjs` 与 `docs/auto-update.md`（封装发版扫描、差分包与 `blobs` 构建、离线签名流程及 `nodu.top/dl/nodu/` Caddy 部署说明）。
- **Wave 2 — Lane D (`desktop-and-cli-integration`)**：
  - 独占 `desktop/scripts/build-native.cjs`、`desktop/scope-extension/src/common/nodu-update-protocol.ts`、`desktop/scope-extension/src/electron-main/**`、`desktop/scope-extension/src/electron-browser/**`、`desktop/scope-extension/src/browser/nodu-minimal-preferences.tsx`、`desktop/scope-extension/src/node/cli/**` 及配套 Node/UI 单测（桥接 `nodu-updater` 侧车、`nodu update` CLI 子命令、MCP 排除断言、启动器与极简设置面板的非侵入更新交互）。

## Risks / Trade-offs

- **[Risk] 用户将 macOS `Nodu.app` 安装在无写权限的系统受管目录（如管理员部署的机房只读 `/Applications`）** → **Mitigation**：暂存前先探测目标应用根写权限；若当前用户无写权限，静默跳过自动替换并在设置面板清晰提示「当前安装目录为只读，请由管理员更新或前往下载页升级」，绝不半途卡死。
- **[Risk] Electron 主框架或 Chromium 大版本升级无法仅靠替换 `Resources/app` 完成** → **Mitigation**：`ReleaseManifest` 携带 `electronAbi` / `minRuntimeVersion` 字段；当远端新版本升级了底层 Electron 运行时二进制时，客户端明确识别并提示一键跳转下载离线安装包，日常 95% 仅改 IDE 逻辑、Rust 侧车或模板的版本则走毫秒/秒级增量通路。
- **[Risk] 发版私钥泄露风险** → **Mitigation**：构建脚本强制仅从离线环境变量或外部密钥路径读取私钥，严禁将任何 `.key` / 私钥常量提交进仓库，并在测试套件中仅使用临时随机生成的测试密钥对。
