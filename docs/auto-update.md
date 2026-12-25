<!-- SPDX-License-Identifier: MIT -->
# Nodu 增量自动更新与静态发版指南

Nodu 桌面与命令行工具采用**纯安全 Rust（`nodu-updater`）+ 分层内容寻址（CAS）+ `NoduPatch v1` 二进制差分 + `Ed25519` 离线分离签名**的增量更新架构。在无需商业代码签名证书、不引入后台动态发版服务器、完整保留 Windows 便携用户数据目录（`Data/`）的前提下，将常规版本更新从 `~1.58 GB` 全量重下压缩至 **数 KB 至数 MB** 的秒级增量合成。

相关文档：[文档导航](README.md) · [`nodu` 命令行与 MCP](cli.md) · [嵌入式开发工作台](embedded-workbench.md)

---

## 1. 架构概览：分层 CAS、`NoduPatch v1` 与 `Ed25519` 信任根

### 1.1 应用载荷分层与受保护排除域

Nodu 已安装目录中，`resources/toolkits`（约 `626 MB`）、`resources/bin`（约 `320 MB`）、Electron 运行时（约 `272 MB`）与 `resources/wasi`（约 `167 MB`）在日常小版本迭代中保持不变；高频变更集中在确定性命名的前端/后端 bundle 与少量原生侧车。

`ReleaseManifest`（`schema: 1`）以受管应用载荷根为基准（macOS 为 `<Nodu.app>/Contents/Resources/app`，Windows 便携包为 `<InstallRoot>/resources/app`），为每个文件标注 `sha256`、`size`、可执行位 `ExecutableMode` 与 `PayloadLayer`：

| 分层 (`PayloadLayer`) | 典型路径范围 | 变更时的默认应用策略 |
| --- | --- | --- |
| `Frontend` | `lib/frontend/**` 及顶层展示版本元数据（`build-info.json`、`package.json`） | `FrontendReload`（免重启热刷新） |
| `Backend` | `lib/backend/**`、`main.cjs`、`scripts/**`、`resources/cli/**`、`node_modules/**` | `OutOfProcessRestart` |
| `NativeSidecar` | `resources/bin/**`、`lib/backend/native/**`、`lib/prebuilds/**`、`.node/.exe/.dll/.dylib` | `OutOfProcessRestart` |
| `Toolkit` | `resources/toolkits/**`、`resources/wasi/**`、`resources/arduino/**`、`plugins/**` | `OutOfProcessRestart` |
| `Runtime` | Electron 主框架（通过 `minRuntimeVersion` 做 ABI 门禁） | 高于当前壳版本时提示 `RequiresFullInstaller` |

**受保护排除域（`ProtectedPath`）**：
- Windows 便携包同级 `Data/**`（存放用户工程、配置、工具链缓存）与更新事务区 `.nodu-update/**` 显式排除在增量清单与清理范围之外，升级绝不触碰或删除用户工程文件。
- 解包与暂存阶段强制拒绝任何包含绝对路径、`..` 上级目录跳转或逃逸出载荷根目录的符号链接条目。

### 1.2 三级零冗余获取与 `NoduPatch v1` 差分格式

客户端暂存目标版本时按以下优先级合成新载荷树：

1. **未变文件零字节跳过**：本地文件 `SHA-256` 与目标清单一致时，直接硬链接或本地复制进暂存验证表，**网络下载 `0` 字节**。
2. **直达 `NoduPatch v1` 差分包（`.pak`）**：若目标清单 `patches[current_version]` 提供直达补丁归档（`patches/patch-<from>-to-<to>-<platform>.pak`），单次 HTTP 请求拉取补丁并基于本地旧文件离线合成：
   - **编码端**：纯安全 Rust 以 `16` 字节步长索引旧文件 `32` 字节块指纹，扫描目标文件并双向扩展贪心最长匹配区间，输出紧凑 `Copy { offset, len }` / `Insert { data }` 指令流，外层经 Zlib 压缩并写入魔数 `NDP1`、`base_sha256`、`target_sha256` 与 `target_size`。
   - **解码端安全门禁**：前置核验本地基底 `SHA-256 == base_sha256`；流式解码强制校验 `target_size <= MAX_SINGLE_FILE_BYTES` 且输出超出 `target_size` `1` 字节立即中止（防止解压炸弹）；合成完毕后立即核验输出 `SHA-256 == target_sha256`。
3. **跨版本单文件块回退（`blobs/`）**：当客户端跨多个版本升级而无直达 `.pak`，或个别本地文件被改动时，自动按 `blobs/<sha256[0..2]>/<sha256>.*` 仅拉取摘要变化的压缩文件块，未变更工具链与语言服务依旧 `0` 字节下载。

### 1.3 `Ed25519` 离线信任根与防降级门禁

- **先验签、后解析**：`nodu-updater` 编译期固化 `32` 字节 `ring` `Ed25519` 正式发版公钥常量。客户端在解析任何 `latest-<platform>.json` 或 `manifest-<version>-<platform>.json` 前，必须先使用内置公钥校验同名 `.sig` 分离签名；签名缺失或字节篡改立即中止并清理临时文件。
- **防重放与防降级**：默认检查与自动暂存强制采用 `VersionPolicy::UpgradeOnly`，拒绝任何版本号低于或等于当前运行版本的清单重放。

---

## 2. 双路径更新机制（`FrontendReload` vs `OutOfProcessRestart`）

暂存与全量 `SHA-256` 复核在 `.nodu-update/tx-<id>/` 内完成后，`nodu-updater` 按变更集自动分流：

### 2.1 路径 A：`FrontendReload`（纯前端秒级免重启热刷新）

当新增、修改、删除条目**全部属于 `Frontend` 层**，且后端、原生侧车与工具链摘要零变化时：

1. 将即将替换的旧前端文件移入 `.nodu-update/rollback/tx-<id>/`；
2. 将暂存区新文件通过 `fs::rename`（新文件 inode）原子替换到位（任一步失败立即逆序移回旧文件）；
3. Electron 主进程对已打开的启动器与工作台窗口调用 `webContents.reloadIgnoringCache()`。

由于 `nodu-coordinator` 的 `hello` 握手仅校验 `coreDigest`、原生侧车与资源树摘要，纯前端热刷新期间**后台 Node 服务、`nodu-coordinator`、串口监视器、ST-LINK 实时观测与 RTT 连接全程不断开**。

### 2.2 路径 B：`OutOfProcessRestart`（进程外原子替换与自动回滚）

当变更涉及 `Backend`、`NativeSidecar` 或 `Toolkit` 层时，必须通过进程外独立执行器完成替换，避免 Windows `.exe`/`.dll` 内核文件锁冲突及协调器摘要失步：

1. **协调器空闲门禁（`updateReadiness`）**：发起切换前先向 `nodu-coordinator` 查询空闲状态；若当前存在活动烧写（`flash`）、停核在线调试（`debugAcquire`）或未决设备写操作，返回 `CoordinatorBusy` 并推迟生效，绝不中断硬件烧录。
2. **外部执行器自举隔离**：主进程将 `nodu-updater` 复制到系统临时目录独立路径（`<TempDir>/nodu-updater-runner-<tx-id>[.exe]`），写入经校验的 `.nodu-update/tx-<id>/apply-plan.json`。
3. **优雅排空与退出**：主进程以 `detached` 模式启动临时执行器 `apply-plan`，随后请求 `nodu-coordinator` 执行 `shutdownIfIdle` 并退出 Electron 主进程。
4. **新 inode 事务替换与 macOS `ad-hoc` 重签**：
   - 外部执行器等待旧主进程 PID 与锁释放（上限 `20` 秒，超时则安全放弃且不改动原目录）；
   - 获取 `.nodu-update/apply.lock` 后按事务日志依次将旧文件移入 `.nodu-update/rollback/tx-<id>/`、将暂存新文件 `rename` 就位（**严禁原地 `write()` 覆盖旧 Mach-O inode**）；
   - 在 macOS 上若外层 `.app` 处于 `ad-hoc` 签名模式，执行 `/usr/bin/codesign --force --deep --sign - <AppBundle>` 刷新签名缓存，避免 ARM64 内核触发 `SIGKILL (Code Signature Invalid)`。
5. **失败 100% 自动回滚**：若文件移动或 `codesign` 任一步返回非零，立即按事务日志逆序将 `.nodu-update/rollback/tx-<id>/` 完整还原至原路径，将诊断信息写入 `.nodu-update/last-result.json`，最后重新拉起应用主程序。

### 2.3 桌面交互、CLI 与 MCP 安全隔离

- **桌面端极简零打扰**：后台静默完成检查与增量暂存，编码期间绝不弹出模态弹窗遮挡编辑区；仅在启动器版本区与偏好设置面板展示当前版本、补丁体积与一键生效按钮。
- **命令行接口**：提供 `nodu update check`、`nodu update stage`、`nodu update apply` 子命令，支持 `--json` 单行确定性 JSON 输出。
- **MCP 物理隔离**：`nodu mcp`（无论默认只读模式还是 `--allow-device-write` 模式）**均不注册、不暴露任何应用自更新或改写更新公钥的工具**，防止提示词注入篡改宿主 IDE 可执行文件。

---

## 3. 离线密钥管理红线与发版打包流程

### 3.1 离线密钥生成与保管红线

使用 `nodu-updater` 在离线发版环境生成 `Ed25519` 密钥对：

```sh
# 在仓库目录外的受保护目录生成离线签名密钥对
mkdir -p ~/.config/nodu-release && chmod 700 ~/.config/nodu-release
./desktop/native/target/release/nodu-updater keygen \
  --secret-key-out ~/.config/nodu-release/nodu-ed25519.key \
  --public-key-out ~/.config/nodu-release/nodu-ed25519.pub
chmod 600 ~/.config/nodu-release/nodu-ed25519.key
```

> **安全红线（严格执行）**：
> 1. **私钥严禁入库**：`nodu-ed25519.key` 必须保存在离线加密介质或 Git 仓库目录树以外的受限目录（权限 `0600`），绝不允许提交任何 `.key` 文件或私钥常量至仓库；只有 `32` 字节公钥可写入 `nodu-updater` 源码常量。
> 2. **构建器仓库围栏**：`desktop/scripts/build-update-release.cjs` 会对 `--secret-key-file` 与 `NODU_UPDATE_SIGNING_KEY_FILE` 执行词法路径与 `realpath` 双重边界校验——只要路径或软链接目标落在仓库根目录内，脚本立即以 `KEY_INSIDE_REPO` 报错中止。
> 3. **零 `argv` 泄露**：`build-update-release.cjs` 不接受命令行明文私钥参数，读取外部密钥文件后仅通过子进程环境变量 `NODU_UPDATE_SIGNING_KEY_HEX` 传入 `nodu-updater`，防止本机 `ps` 进程列表暴露私钥，并在所有错误日志中自动脱敏。

### 3.2 使用 `build-update-release.cjs` 生成静态发布产物

发版脚本支持三种输入目录形态，自动解析受管载荷根与运行时版本：
- **macOS `.app` 应用包**（如 `desktop/dist/Nodu.app`，自动定位 `Contents/Resources/app` 并读取 `Electron Framework` 版本）；
- **Windows 便携安装根目录**（如 `desktop/dist/Nodu-win32-x64`，自动定位 `resources/app` 并排除同级 `Data/`）；
- **直接应用载荷目录**（包含 `package.json` 与 `lib/frontend/`）。

#### 首发或跨大版本基线发布（无 `--prev-input`）

```sh
node desktop/scripts/build-update-release.cjs \
  --input /path/to/dist/2.0.0/Nodu.app \
  --version 2.0.0 \
  --platform darwin-arm64 \
  --out-dir /path/to/release-stage/dl/nodu \
  --secret-key-file ~/.config/nodu-release/nodu-ed25519.key \
  --notes "见微 Nodu 2.0.0 正式版"
```

#### 常规增量差分发布（携带 `--prev-input` 与 `--prev-version`）

```sh
# 1. 构建 macOS Apple Silicon 增量包（产出 patch-2.0.0-to-2.0.1-darwin-arm64.pak）
node desktop/scripts/build-update-release.cjs \
  --input /path/to/dist/2.0.1/Nodu-arm64/Nodu.app \
  --version 2.0.1 \
  --prev-input /path/to/dist/2.0.0/Nodu-arm64/Nodu.app \
  --prev-version 2.0.0 \
  --platform darwin-arm64 \
  --out-dir /path/to/release-stage/dl/nodu \
  --secret-key-file ~/.config/nodu-release/nodu-ed25519.key \
  --notes "优化极简界面按钮文案与编译状态提示" \
  --json

# 2. 构建 macOS Intel 增量包
node desktop/scripts/build-update-release.cjs \
  --input /path/to/dist/2.0.1/Nodu-x64/Nodu.app \
  --version 2.0.1 \
  --prev-input /path/to/dist/2.0.0/Nodu-x64/Nodu.app \
  --prev-version 2.0.0 \
  --platform darwin-x64 \
  --out-dir /path/to/release-stage/dl/nodu \
  --secret-key-file ~/.config/nodu-release/nodu-ed25519.key \
  --notes "优化极简界面按钮文案与编译状态提示" \
  --json

# 3. 构建 Windows x64 便携版增量包（自动忽略同级 Data/ 目录）
node desktop/scripts/build-update-release.cjs \
  --input /path/to/dist/2.0.1/Nodu-win32-x64 \
  --version 2.0.1 \
  --prev-input /path/to/dist/2.0.0/Nodu-win32-x64 \
  --prev-version 2.0.0 \
  --platform win32-x64 \
  --out-dir /path/to/release-stage/dl/nodu \
  --secret-key-file ~/.config/nodu-release/nodu-ed25519.key \
  --notes "优化极简界面按钮文案与编译状态提示" \
  --json
```

脚本在 `nodu-updater build-release` 返回成功后会执行 **Fail-Closed 完整性门禁**：强制核验 `latest-<platform>.json{.sig}`、`manifests/manifest-<version>-<platform>.json{.sig}` 及增量 `patches/patch-<from>-to-<to>-<platform>.pak` 均存在且非空，任何缺失或签名遗漏都会以非零退出码阻断发布。

#### 命令行参数一览

| 参数 | 必填 | 说明 |
| --- | --- | --- |
| `--input <dir>` | 是 | 目标版本 `.app`、Windows 便携根目录或直接 `app` 载荷目录 |
| `--platform <id>` | 是 | 目标平台：`darwin-arm64`、`darwin-x64` 或 `win32-x64` |
| `--out-dir <dir>` | 是 | 静态更新源输出根目录（多个平台可共用同一输出目录叠加产物） |
| `--version <semver>` | 否 | 目标版本号（省略时自动从载荷 `build-info.json` / `package.json` 读取） |
| `--prev-input <dir>` | 否 | 上一版本输入目录；提供后额外生成 `patches/patch-<from>-to-<to>-<platform>.pak` |
| `--prev-version <semver>` | 否 | 上一版本号（配合 `--prev-input` 使用，省略时自动从旧载荷读取） |
| `--secret-key-file <path>` | 否 | **仓库目录外**的离线私钥文件路径（亦可通过 `NODU_UPDATE_SIGNING_KEY_HEX` 传入） |
| `--notes <text>` | 否 | 写入 `latest-<platform>.json` 的简短更新说明 |
| `--channel <name>` | 否 | 发布通道名（默认 `stable`） |
| `--min-runtime-version <ver>` | 否 | 最低兼容 Electron 运行时版本（省略时自动从输入包框架元数据检测） |
| `--updater-bin <path>` | 否 | 显式指定 `nodu-updater` 可执行文件路径 |
| `--json` | 否 | 标准输出单行 `{ "ok": true, "result": ... }` 结构化构建摘要 |

---

## 4. `https://nodu.top/dl/nodu/` 静态目录契约与 Caddy 配置

更新源为纯静态文件树，无需任何后端数据库或动态 API，直接由 Caddy `file_server` 托管于 `https://nodu.top/dl/nodu/`。

### 4.1 静态站点目录结构

```text
/srv/www/nodu.top/dl/nodu/
├── latest-darwin-arm64.json              # Cache-Control: no-cache（最新指针索引）
├── latest-darwin-arm64.json.sig          # Cache-Control: no-cache（索引分离签名）
├── latest-darwin-x64.json
├── latest-darwin-x64.json.sig
├── latest-win32-x64.json
├── latest-win32-x64.json.sig
├── manifests/                            # Cache-Control: public, max-age=31536000, immutable
│   ├── manifest-2.0.0-darwin-arm64.json
│   ├── manifest-2.0.0-darwin-arm64.json.sig
│   ├── manifest-2.0.1-darwin-arm64.json
│   ├── manifest-2.0.1-darwin-arm64.json.sig
│   └── ...
├── patches/                              # Cache-Control: public, max-age=31536000, immutable
│   ├── patch-2.0.0-to-2.0.1-darwin-arm64.pak
│   ├── patch-2.0.0-to-2.0.1-darwin-x64.pak
│   ├── patch-2.0.0-to-2.0.1-win32-x64.pak
│   └── ...
└── blobs/                                # Cache-Control: public, max-age=31536000, immutable
    ├── 0a/
    │   └── 0a9f...c4e1.zst
    ├── 7b/
    │   └── 7b12...89d0.zst
    └── ...
```

### 4.2 零竞态原子上线顺序

向生产静态目录同步新版本时，**必须先上传不可变对象，最后切换 `latest-*.json` 指针**，防止客户端读到新版 `latest` 时目标 `manifest` 或 `.pak` 尚未落盘：

```sh
# 第一步：同步不可变内容层（blobs、patches、manifests，不删除历史版本块以支持跨版本升级）
rsync -av /path/to/release-stage/dl/nodu/blobs/     deploy@nodu.top:/srv/www/nodu.top/dl/nodu/blobs/
rsync -av /path/to/release-stage/dl/nodu/patches/   deploy@nodu.top:/srv/www/nodu.top/dl/nodu/patches/
rsync -av /path/to/release-stage/dl/nodu/manifests/ deploy@nodu.top:/srv/www/nodu.top/dl/nodu/manifests/

# 第二步：最后原子更新 latest-*.json.sig 与 latest-*.json
rsync -av --delay-updates \
  /path/to/release-stage/dl/nodu/latest-*.json* \
  deploy@nodu.top:/srv/www/nodu.top/dl/nodu/
```

### 4.3 Caddyfile 路由与缓存头配置片段

在 `nodu.top` 的 `Caddyfile` 站点块中加入 `/dl/nodu/*` 缓存策略：

- `latest-*.json` 与 `latest-*.json.sig` 设为 `no-cache`，保证客户端与 CDN 每次检查更新都能立即获取最新版本指针（以及紧急撤回时的回退指针）；
- `manifests/`、`patches/`、`blobs/` 文件名均绑定精确版本号或 `SHA-256` 摘要，设为 `public, max-age=31536000, immutable` 永久强缓存，大幅降低源站带宽开销。

```caddyfile
nodu.top {
    root * /srv/www/nodu.top

    @updateLatest path /dl/nodu/latest-*.json /dl/nodu/latest-*.json.sig
    header @updateLatest {
        Cache-Control "no-cache"
        X-Content-Type-Options "nosniff"
    }

    @updateImmutable path /dl/nodu/manifests/* /dl/nodu/patches/* /dl/nodu/blobs/*
    header @updateImmutable {
        Cache-Control "public, max-age=31536000, immutable"
        X-Content-Type-Options "nosniff"
    }

    @updateJson path /dl/nodu/*.json /dl/nodu/manifests/*.json
    header @updateJson Content-Type "application/json; charset=utf-8"

    @updateBinary path /dl/nodu/patches/*.pak /dl/nodu/blobs/*
    header @updateBinary Content-Type "application/octet-stream"

    handle /dl/nodu/* {
        file_server
    }
}
```
