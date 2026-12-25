# Proposal

## Why

Nodu 离线安装包解压后约 `1.58 GB`，其中 `90%` 以上（`626 MB` 交叉工具链、`320 MB` `clangd`、`272 MB` Electron 运行时与 `167 MB` WASI）跨小版本几乎不变，日常迭代真正变化的仅是固定命名的前后端产物（如 `17.5 MB` `lib/frontend/bundle.js`）与几 MB 的原生侧车。与此同时，现成 `electron-updater` 在 macOS `ad-hoc` 签名下会被 `Squirrel.Mac` 硬性拒绝，且与 Windows 非 C 盘便携目录（如 `D:\Nodu` 及同级 `Data` 目录）结构冲突。因此亟需一套由 Rust 原生接管的分层内容寻址与二进制差分增量更新体系，把常规更新体积压缩至数 KB 至数 MB，并在无商业代码签名证书前提下确保防篡改与断电/锁文件安全回滚。

## What Changes

- **新增 Rust 原生增量更新核心与独立替换侧车 `nodu-updater`（`desktop/native/crates/nodu-updater`）**：
  - 完全复用 `Cargo.lock` 既有已审计依赖（`ring` `Ed25519`、`sha2`、`flate2`、`reqwest`、`tokio`、`tempfile`、`fs2`），遵守 `#![forbid(unsafe_code)]`，零新增第三方许可证风险。
  - 实现**分层内容寻址清单（CAS Manifest）**与**安全纯 Rust 锚点滚动哈希二进制差分编解码器（Delta Codec）**：工具链等未变文件 `0` 字节下载；诸如修改 UI 按钮文案等前端小改仅需下载数 KB 至数十 KB 差分补丁；跨多版本跳升无直达补丁时自动回退至「仅按清单拉取哈希变更文件块」。
  - 内置编译期固化的 **`Ed25519` 公钥验签**：对远端 `latest.json`、版本清单与补丁包执行离线签名与逐文件 `SHA-256` 双重校验，拒绝任何篡改、路径穿越、符号链接逃逸或降级重放。
  - 实现**双路径原子应用策略（`ApplyStrategy`）**：
    - `FrontendReload`（仅 `lib/frontend/**` 及纯静态元数据变更，后端与原生侧车摘要未变）：以新 inode 原子替换前端 bundle 后支持免退出直接刷新渲染层（`< 1s`），不断开正在连接的串口与 ST-LINK 会话。
    - `OutOfProcessRestart`（涉及 `lib/backend/**`、原生侧车或运行时变更）：拉起拷入独立临时目录的 `nodu-updater apply` 进程，等待主程序与空闲协调器退出后，将旧文件移入 `.rollback/`、以新 inode 原子 `rename` 就位（Windows 严格保留 `Data` 目录，macOS `ad-hoc` 模式下自动调用 `/usr/bin/codesign --force --deep --sign -` 刷新签名缓存），任一步失败立即从 `.rollback/` 自动回滚。
- **协调器硬件忙碌门禁与 CLI 集成**：
  - 在 `nodu-coordinator` / `nodu-embedded` 新增空闲就绪查询与空闲排空接口：当存在活动烧写、停核调试或设备写操作时，拒绝自动触发重启式更新。
  - 在 `nodu` CLI 新增 `nodu update check | stage | apply` 子命令（完整支持 `--json`），并在 `nodu mcp` 侧明确禁止向外部 Agent 暴露自更新执行工具。
- **桌面端非侵入更新交互与 `nodu.top` 发布流水线**：
  - 在启动工作台（Launcher 侧栏底部版本区）与极简/专业工作台偏好设置中接入后台静默检查、下载合成进度及「刷新界面生效 / 重启完成更新」入口，极简编码区零弹窗打扰。
  - 新增离线签名密钥管理与增量补丁构建发布脚本 `desktop/scripts/build-update-release.cjs`，一键产出 `latest.json`、`latest.json.sig`、`manifests/<ver>.json` 与 `patches/<from>-to-<to>.pak` 以静态托管于 `https://nodu.top/dl/nodu/`。
- **明确不在本次范围内**：不访问未授权物理 ST-LINK 烧写实板，不修改本机 `/Applications/Nodu.app`、`~/.nodu` 或 `/Users/wangwei/Project/**` 生产目录（所有更新与回滚演练均在临时沙盒副本中验收），未经用户明确要求不向生产服务器或 Git 远端推送发布产物。

## Capabilities

### New Capabilities
- `incremental-updater`: 基于 Rust 的分层 CAS 清单、纯安全 Rust 二进制差分编解码、`Ed25519` 离线签名校验、纯前端免重启热刷新、跨平台进程外原子替换与失败自动回滚，以及桌面端非侵入更新交互与增量发布打包工具。

### Modified Capabilities
- `shared-coordinator`: 新增更新就绪度自省与空闲优雅排空协议（`updateReadiness` / `shutdownIfIdle`），确保重启式增量更新与活动硬件烧写、停核调试严格互斥，且在后端或侧车摘要变更后平滑切换新守护进程。
- `cli-and-mcp`: 新增支持人类可读与 `--json` 模式的 `nodu update` 命令行生命周期子命令，并强制要求 `nodu mcp` 在所有权限模式下均不向 AI 模型暴露客户端二进制自更新写操作。

## Impact

- **Rust 工作区 (`desktop/native/`)**：新增 `crates/nodu-updater`（库 + `nodu-updater` 独立二进制），在 `crates/nodu-coordinator` 与 `crates/nodu-embedded` 增加更新空闲探针与排空支持；更新 `desktop/scripts/build-native.cjs` 将通用架构 `nodu-updater` 植入 `scope-extension/resources/bin/<platform>-<arch>/`，并同步刷新 `native-dependencies/manifest.json` 的 `Cargo.lock` 摘要。
- **桌面与 CLI (`desktop/scope-extension/`, `desktop/electron-app/`)**：在 Electron 主进程与前端启动器/极简设置面板新增更新状态桥接与 `FrontendReload` / `OutOfProcessRestart` 触发逻辑；在 `src/node/cli/` 新增 `update` 命令族。
- **发版与站点分发 (`desktop/scripts/`, `nodu.top`)**：新增 `desktop/scripts/build-update-release.cjs` 与配套集成测试，定义静态更新目录契约 `/dl/nodu/{latest.json,latest.json.sig,manifests/*,patches/*,blobs/*}`。
