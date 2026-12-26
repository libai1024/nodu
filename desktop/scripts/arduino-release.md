# Arduino 离线发行资源

Windows x64 和 Apple Silicon 基础版随主程序安装 K210、STM32 开发工具。K210 的板端需已装兼容的 MaixPy v1 固件。使用 ESP32 时，可以在设置中下载同一构建的可选包，或离线导入匹配的 ZIP。完整离线版已携带 ESP32 环境。两种安装都无需另装 Arduino IDE。当前固定组合为 Arduino CLI **1.5.1**、Arduino-ESP32 **3.3.12**，目标为 ESP32-C3 和 ESP32-S3。调整固定版本需要重新制作并验收 Nodu 发行资源。

## 构建期输入

`prepare-arduino-release.cjs` 只在制作 Nodu 时运行，接收官方索引快照与已下载归档。`--download` 仅允许构建者补齐清单中锁定的官方运行归档。下列命令在 `desktop` 下执行。请准备独立的输出位置，避免覆盖上游归档、原缓存或已验收的发行包。

Apple Silicon 构建使用 Python 3、Go（支持 `go version -m -json`）、Node 和 Xcode 命令行工具。`CACHE` 应指向保留全部 25 个官方输入的目录，含 `cli/`、`data/`、`downloads/packages/`。按目标过滤后的应用目录缺少部分输入，不能用于初次审查。

```sh
CACHE=/path/to/official/arduino-cache
SOURCES=.tools/arduino-release-sources
python3 -I scripts/collect-arduino-release-sources.py --out "$SOURCES" --require-complete
python3 -I scripts/verify-arduino-sources.py --bundle "$CACHE" --sources "$SOURCES" --require-complete
node scripts/build-arduino-native-ctags.cjs
npm run prepare:arduino-release -- \
  --host darwin-arm64 \
  --cache-home "$CACHE" \
  --sources-dir "$SOURCES" \
  --native-dir .tools/arduino-release-native/darwin-arm64
```

源码收集器默认从固定 URL 补齐缺项。可重复指定 `--cache-dir <已有材料目录>`，只按目标锁的文件名、大小和 SHA-256 复用普通文件。加 `--verify-only` 可禁用下载，仍会在输出目录生成清单和许可文件。原缓存须与输出目录分开。另一主机的审核标记不会随文件复用。原生 ctags 脚本默认使用上例的源码和输出目录，自定义位置时可调用其 `build({sources, out})` 接口。

Mac 的核验脚本会读取 Mach-O 中的 Go 构建信息，核对提交、标准库和模块校验和，并检查两平台相同的九个 SDK。编译器、GDB 和 esptool 的人工核对范围见 `openspec/changes/verify-arduino-source-inputs/`。任何运行输入变化都需要重新审查。

允许重复 `--cache-home` 复用多个只读下载缓存；`--index-home` 指定索引快照来源。CLI、Core、每项 Core 依赖和 CLI 自带的发现工具均校验固定大小与 SHA-256。`arduino-release.lock.json` 锁住全部支持主机的官方归档 URL、文件名、大小、SHA-256，索引里同版本的内容发生变化时构建直接失败。构建不会复制生产者的 Arduino 配置、已安装工具树、编译缓存、项目或用户路径。

默认产物位于 `.tools/arduino-release/<host>`，不进入 Git。可使用 `--output` 改变单主机产物位置。正式打包从该目录读取；`NODU_ARDUINO_RELEASE_BUNDLES` 可覆盖其父目录。macOS universal 包要求 arm64 与 x64 的全部发行材料分别通过校验。

## 随包布局

```text
resources/arduino/offline/
  required.json
  <host>/
    manifest.json
    cli/                         # 原始官方 CLI 归档
    data/                        # 索引快照、可迁移的 profile Core 源文件
    downloads/packages/          # 官方 Core、所选工具及按主机校验的编译器归档
    native/                      # Apple Silicon 原生 Arduino ctags 与重建资料
    sources/                     # 许可、源码交付清单，构建目录还含源码归档
```

`required.json` 由正式打包步骤产生。缺包、错版本或资源损坏时停止准备。应用保留许可证与 `sources/CORRESPONDING-SOURCES.json`，对应源码按 `externalSources` 单独交付。使用正式包前须逐项核对附件字节、版本和主机。运行时只把清单允许的目标复制到 Nodu 自己的环境目录，保留用户 Arduino IDE 环境。

### 基础版与 ESP32 可选包

主程序保留开发板目录、模板、语法支持、版本、许可说明和来源清单。使用 K210 和 STM32 时，无需访问 GitHub，也无需初始化 Arduino CLI。读到 ESP32 工程时若缺少可选包，保留工程和板卡配置，并显示“打开 Arduino 存储”。

在“设置 → Arduino 存储”选择以下任一入口。

- “下载并安装…”显示文件名、下载量、导入所需空间和导入后的保留量。确认后才从 `https://github.com/libai1024/nodu/releases/download/v<版本>/Nodu-<版本>-esp32-<主机>.zip` 请求附件，允许跳转至 GitHub 的 HTTPS 发行资源域名。若对应版本尚未发布该附件，使用配套的本地文件。
- “选择文件…”接受本地 ZIP，无需解压。Windows x64 的主机名为 `win32-x64`，Apple Silicon 为 `darwin-arm64`。使用相同版本号重新构建时，文件名相同也可能无法配对，以基础版内置的摘要为准。

两种入口共享工作目录锁。下载期间会校验长度与 SHA-256，取消或失败会清理临时文件。导入时先核对整个文件，再按应用内 `required.json` 固定的范围、相对路径、长度和摘要处理各项内容。安装后可以自行移走从外部下载的 ZIP。首次准备或打开工程时还需为所选目标的编译器、SDK、库和编译缓存留空间。

第二版清单将 14 个工具归档、压缩的 `Arduino-Data.zip` 和原生编辑工具一并交付。Core 与索引按需解压到工作目录，许可和来源说明保留在可读的 ZIP 中。语言服务在启动前重新验证受管程序的摘要。旧版只含 14 个归档的可选包仍可由与其配对的基础安装从本地导入。

新生成的第二版描述含 `storageKey`。当两个版本的主机、离线清单、压缩数据和编辑工具都相同时，升级应用会沿用同一份已验证的安装。版本号或外部 ZIP 的变化不会单独触发重新安装。工具有变化时需要选择新包。旧描述仍按原 ZIP 摘要查找安装，软件不会自动搬移或删除旧目录。手动导入和下载始终核验当前应用要求的整包摘要。

### 让应用更新保留安装类型

运行 `build-update-release.cjs` 时，两种安装都传入实际的主机平台，例如 `--platform win32-x64`。分别从基础版和完整离线版生成更新。`--prev-input` 必须与本次输入的安装类型一致。脚本依据应用内的 `build-info.json` 确定更新目标，原生更新器还会核对可选包描述。

基础版只读取 `latest-win32-x64-base.json` 或 `latest-darwin-arm64-base.json`，对应清单、签名和补丁也会分开命名。完整离线版和早期版本继续使用无 `-base` 后缀的索引。两套更新可共用一个静态目录和按内容去重的文件。基础版更新暂缺时不会转去取完整版。升级后需要更换 ESP32 资源时，按新版本提示下载或离线导入。

Mac 临时签名应用将计划、回滚文件及回执放在应用包同级的 `.nodu-update/<应用文件名>.state/`。从可写目录运行，改名或移动后需要重新暂存。安装目录与签名在替换前复核，更新时仅刷新外层临时签名，保留 Electron 执行权限。更新后再次执行 `codesign --verify --deep --strict`，失败时回滚。Developer ID 版本、签名已损坏的旧安装及只读卷请使用完整安装包。Windows 与普通目录仍在应用内容根目录使用 `.nodu-update/`。

### 使用已准备的外部 Arduino 环境

普通安装无需设置环境变量。已独立准备开发环境的用户可设置 `NODU_ARDUINO_HOME` 和 `NODU_ARDUINO_CLI`。在基础版使用这个模式时，应自行提供与工程相符的 Core、索引、编译器及依赖。仅打开工程时不会自动运行外部 CLI，执行构建会检查其版本为 1.5.1。受管的下载、导入和工具修复入口会停用。完整离线版仍保留原有归档准备方式。

Windows 基础版默认使用安装目录内的 `Data/arduino`。若需沿用独立环境，请在启动前同时提供两个绝对路径。将 `NODU_ARDUINO_CLI` 指向可执行文件，将 `NODU_ARDUINO_HOME` 指向为 Nodu 准备的独立工作目录。运行时会在其中写入配置和缓存，请勿指向其他软件的配置目录。只设置工作目录时保持默认便携位置。其他工程、K210 和 STM32 数据仍放在安装目录下的 `Data`。

若没有安装可选包，外部补全需同时指定 `NODU_ARDUINO_LANGUAGE_SERVER` 和 `NODU_ARDUINO_CLANGD`，Windows 还需指定同版本 Nodu 的 `NODU_ARDUINO_CLANGD_LAUNCHER`。请使用自己信任的程序的绝对路径。已有可选包时，未另行指定的编辑工具沿用经过校验的受管版本。切回默认流程时清除外部程序设置并重启应用。

重新导入时会先验证所选 ZIP，逐项比对已安装内容。正常文件不会因其他文件损坏而被替换，新增的用户内容保留。若需要替换的程序本身仍在运行，请关闭使用该程序的窗口后重试。

### 运行时归档与空间统计

首次打开、准备或直接编译时，Nodu 按工程芯片从已校验的发行清单派生受管目录中的平台依赖。首次准备只暂存 11 个必要归档，切换芯片只补充对应编译器和 SDK 两个归档，已验证的目标重启后无需再次暂存。成功后依据编译数据库、编译器、Core 和内置工具生成 `.environment-ready.json`。工具安装与默认工程引导分别记录。重启和 C3、S3 切换会核对已有安装，记录失效时从随包材料重新准备。旧版工作目录在下次成功准备后自动迁移，无需手工删除缓存。

Windows 和 Apple Silicon 裁剪版编译器的上游版本为 `2601`。CLI 1.5.1 合并清单时会优先使用默认索引中的同名同版本工具，导致首次准备尝试重新下载未裁剪的归档。现在只对发行清单中已核对摘要和大小的裁剪包，在派生的 `installed.json` 使用 `2601.0.0-nodu.1`。原始索引、签名、Core 版本和用户工程保持不变。旧版解压目录继续保留，升级后的实际用量可能高于全新安装。

只回收当前主机清单中 `kind` 为 `cli` 或 `package` 的下载副本。回收前逐份核对随包原件和副本的大小、SHA-256 及文件身份。失败、取消、遇到链接或被占用时保留未回收的文件。保留库归档、用户索引、解压工具、工程、构建记录和其他下载。仿真导出从随包原件校验声明依赖，实际参与构建的工具仍校验安装内容。

验收统计安装器、安装完成和各次成功编译后的字节数。安装峰值需另行测量。清单归档大小之和是可减少的重复文件逻辑大小。安装器仍包含完整修复材料，首次准备和失效修复仍需临时空间。支持写时复制的卷上，逻辑大小与实际释放的磁盘块可能不同。

Arduino CLI 的 profile 冷安装会另建临时索引目录并尝试联网。因此包内直接包含从已验证官方 Core ZIP 提取的源文件，以及根据同一官方索引生成的 `installed.json`，写入固定、与用户路径无关的 profile ID。其余工具归档由官方 CLI 解压安装。对于含有组件信息的发行包，派生的 installed.json 只包含本次所需和已验证的目标依赖。原始平台描述保持不变，未分组的老包使用完整依赖。其他芯片和额外调试工具不在本次验收范围。

### 设置中的 Arduino 存储

简洁模式点齿轮后打开“Arduino 存储”。专业模式在设置中选择同名分类。查询无需打开工程，不启动 CLI。工作目录按 C3、S3、公共资源、可重建缓存与其他保留文件分类，显示逻辑大小。菜单中的“准备”使用隔离的示例工程。“校验与修复”会临时展开本机随包工具，比较文件内容并逐个还原损坏的受管文件，可能需要数 GB 的额外工作空间。外部 CLI 需自行维护。

“构建历史”显示工作目录中 `builds/` 和 `projects/` 的合计占用，包含保存的固件、ELF、构建索引和上次上传记录。即使输出相同，独立编译也会留下各自的快照，便于定位崩溃和核对已上传的固件。每个工程在发布新构建时整理旧记录，保留最近八次、最近 24 小时内的构建和上次上传的固件。无法确认上次上传记录时，该工程暂停自动整理。清单不符、含额外文件或已被修改的旧构建也会保留。

“清理编译缓存”只移除经过路径、工程缓存键及生成规则确认的可重建文件。确认后会复核文件身份，跳过链接和未知内容，保留已发布的固件、构建记录、工程、用户库和下载。正在编译或其他窗口正在操作时请等待结束。取消或失败后可刷新再试。清理后首次编译会重建缓存，固件内编译时间可能更新。

Apple Silicon 上在仓库根目录编译扩展后运行下列命令，验证双向断网安装、重启、编译、丢失编译器恢复、无工程准备、同尺寸损坏修复、清理和再次编译。

```sh
npm --prefix desktop/scope-extension run compile
node desktop/scripts/arduino-offline.e2e.cjs --bundles desktop/.tools/arduino-release
node desktop/scripts/arduino-offline.e2e.cjs --bundles desktop/.tools/arduino-release --first esp32s3
```

给上述两条验收命令加上 `--simulation`，会在临时工程中显式启用各自的仿真预设，编译两个目标后分别导出原构建并比对 ELF 和包摘要。单芯片切换到双芯片时，仅接受同一已验证发行清单逐字节推导出的 `installed.json` 扩展。导出沿用构建时的内容摘要，其他元数据、工具、Core 和工程文件仍参与校验。

该模式额外用系统 Python 3 的标准库读取 ZIP，核对实际源码、依赖锁定记录和固件，按四个分段重建整个 Flash 并与合并镜像逐字节比对。在保留了原测试目录时可独立运行 `python3 -I desktop/scripts/verify-arduino-simulation.py <验收根目录>/evidence`。这一步检查导出物，外部 Studio 接收和实际仿真需单独验证。

### Windows 完整版、基础版和 ESP32 离线包

使用 GitHub 的 `Nodu Windows x64 offline release` 手动工作流。版本应等于仓库 `VERSION`。工作流提供以下选项。

- `verify-only` 在全新的 Windows 环境安装并验证两种版本，只保留七天的 JSON 验收报告。以 `ci/nodu-verify-` 开头的验证分支始终走此流程。
- `full` 在主分支生成完整安装器、对应源码和校验信息，供同一提交的草稿使用。
- `full-and-base` 为默认值。在主分支生成完整安装器、基础安装器、同版 ESP32 可选 ZIP 和对应源码。仅当两个安装验收都通过，文件摘要、版本、配置和提交一致，并且已有匹配提交的草稿时才附加文件。不会发布草稿或替换同名附件。

两种发行方式都要求 Arduino 和 STM32 的源码 ZIP、相应的安装器、清单、校验文件与空间报告。草稿步骤只提交已列出的文件，核对每份成品的大小、摘要、文件名及其报告所属提交。可选 ZIP 的校验文件固定使用 ASCII 和 LF。可在具备 Bash、jq 和 sha256sum 的 macOS 或 Linux 构建主机运行 `node --test scripts/windows-draft.test.cjs`，用临时样本和模拟命令离线演练，无需登录或创建草稿。

生成 Windows 基础版时，工作流使用 clang 和 lld 构建编辑器启动器，固定 PE 时间戳。然后在独立目录重新编译启动器，重新生成可选 ZIP，并对照两份程序、整包 SHA-256 和全部索引。验证模式保留 `*-win32-x64-rebuild.json`。本地向 `windows-esp32-pack.py` 传入 `--verify-rebuild` 可执行相同检查，需使用相同的 clang 与 lld，临时多预留约 1 GB。不同工具链、版本或签名仍可能产生不同的包，请始终分发配套的基础版和可选 ZIP。

基础版先验证 K210 和 STM32，再分别从两个空目录开始使用 ESP32。首先通过受控下载测试先安装 S3，再添加 C3。下载响应使用同次构建的真实 ZIP，测试发行附件缺失、中途停止、重试、进度和校验。此项不访问 GitHub 发行页，正式提供下载后仍需核对线上附件。随后从本地 ZIP 先安装 C3，再添加 S3。报告中的 `reverse` 记录先用 S3 的测量，`stages` 记录先用 C3 的测量。最后验证在便携入口指定外部工具和独立工作目录的行为。

从同一次干净、已通过发行校验的完整版便携目录生成本地配套文件时，在 Windows 的 `desktop` 目录执行以下命令。需要设置 `NODU_NSIS`，并为生成结果准备空目录。

```powershell
python scripts/windows-esp32-pack.py --portable dist/Nodu-win32-x64 --output dist/split
node scripts/package-windows-installer.cjs --portable dist/split/Nodu-Base-win32-x64
```

完整安装默认位于 `D:\Nodu`，基础安装位于 `D:\Nodu-Base`，各自拥有独立的 Data 和卸载项。基础版安装验收要在导入 ESP32 前创建 K210 示例与空白工程、检查设备程序的帮助入口并编译 STM32F103C8 和 F407。随后导入 ESP32、编译 C3/S3 并验证真实语言服务。以上检查不接触实板。

安装器在写入载荷前检查应用类型、文件冲突及路径重定向。同类型可以升级。两种安装请使用各自的目录。卸载保留 Data 与用户新增文件，无冲突时可直接重装。

安装目录、Data、原始下载和安装过程占用的临时文件应分别计算。体积报告的 `installation` 细分 Arm GNU、STM32 配套工具、离线归档、语言服务和应用等项目。各阶段的 `breakdown` 单独统计 Data。两者均为逻辑字节数，无法据此推断峰值或文件系统实际分配块数。Windows 验收在运行应用和 CLI 时设置出站阻止规则及不可达的代理。额外的语言服务检查在体积测量完成后执行。

## Apple Silicon

为当前 C3、S3 目标制作 Apple Silicon 发行资源时，推荐在上面的准备命令中添加 `--slim-compilers`。保持独立的原始归档位置。Python 3 按 `arduino-compiler-scope.json` 重新打包 2601 两个编译器，保留默认 Newlib、公共文件、工具和许可，去掉 Picolibc 和其他目标的专用库。未指定该选项时使用完整上游编译器。两种配置均保留原始索引、签名和完整来源。重建结果与锁定的主机、目录范围或输出摘要不符时停止。更换上游包或压缩工具需重新核实保留文件、权限和链接，复测两个目标后再更新锁。

制作应用前还应按 `stm32-runtime.md` 准备同一架构的 STM32 工具。先签名内层程序，再将原生编辑工具、Core、索引和归档打入可选包，最后签名外层应用。基础版、完整离线版和可选包使用各自的文件名、SHA-256 和发行清单。源码附件另行交付。以下命令在干净的 `desktop` 构建目录运行。

```sh
node scripts/package-electron.cjs --arch arm64 --profile base
version="$(cat ../VERSION)"
(cd dist && shasum -a 256 -c "Nodu-$version-base-mac-arm64.sha256" "Nodu-$version-esp32-darwin-arm64.sha256")
pack="$PWD/dist/Nodu-$version-esp32-darwin-arm64.zip"
scratch="$(mktemp -d)"
ditto -x -k "dist/Nodu-$version-base-mac-arm64.zip" "$scratch"
codesign --verify --deep --strict "$scratch/Nodu.app"
node scripts/arduino-offline.e2e.cjs --app "$scratch/Nodu.app" --pack "$pack" --first esp32c3 --language
node scripts/arduino-offline.e2e.cjs --app "$scratch/Nodu.app" --pack "$pack" --first esp32s3 --simulation
```

完整离线版使用 `--profile full`，解压 `Nodu-<版本>-mac-arm64.zip` 到另一个空目录，使用同样的验收命令并去掉 `--pack` 参数。构建使用本地临时签名。公开分发前应另行确认 Developer ID 签名及公证状态。

官方 Arduino ctags 5.8-arduino11 的 macOS 归档仅含 Intel 程序。Nodu 使用同版本、未修改的公开源代码构建 arm64 ctags，并保留构建脚本、来源哈希、许可证和构建记录。

`platform.local.txt` 只覆盖 `tools.ctags.path`，通过相对的 `{runtime.platform.path}` 定位 Nodu 自带工具。原始 `platform.txt` 不变，路径随应用环境移动。原始官方 ctags 归档也保留，供 CLI 完成自己的资源初始化；实际预处理使用 Nodu 原生版本。验收需要禁止执行官方 Intel ctags，以防本机已有 Rosetta 掩盖外部依赖。

锁定 CLI 的主机匹配规则不识别 `aarch64-apple-darwin`，因此 mklittlefs 依赖必须带其实际选择的 x64 原始归档。当前普通编译、串口烧录不调用 mklittlefs、mkspiffs 或 dfu-util；这些文件存在不等于对应功能已完成无 Rosetta 验收。

原生 ctags 在 macOS 内层代码签名后字节会改变。打包器在外层应用签名前更新清单中的原生文件哈希和大小，同时保留 `buildBinarySha256` 与源码来源；压缩归档与 Core 源文件的原始校验值不变。

## 发行门槛与验证

- 每个主机的完整运行资源必须存在，全部文件经过校验。
- 每个交付组件都有已审核的对应源码/许可覆盖记录。`source-manifest.json` 的 `coverage.complete` 表示该组件的材料闭包已核对，不是“下载到了一个仓库压缩包”。缺失项保持 `releaseReady: false`，正式打包拒绝继续。测试可显式检查尚未完成分发材料的本地运行包，但不得把它当作可发布安装包。
- 空 Nodu 用户目录、禁止网络、禁止读取开发者现有 Arduino 与 Homebrew 环境；新建 C3/S3 工程，以随包 CLI 和编译器完成默认 11 库的实际编译。
- Apple Silicon 同时禁止执行 Intel ctags，验证原生工具和可迁移配置确实参与构建。
- 使用当前固定版本继续运行已有工程，不联网更新开发板索引。额外库的显式安装与基础环境是独立能力。

执行脚本：`npm run test:arduino-package`。冷启动实际编译脚本：`arduino-offline.e2e.cjs`。正式安装包与物理 USB 烧录仍需各自验收，源码包或本地脚本测试不能替代它们。

### 仿真导出的独立验证

受管环境请优先用上述离线验收的 `--simulation`。它覆盖先后补装两种芯片和回收下载归档后的导出。另有两项 Apple Silicon 测试检查外部 CLI 的双目标环境，分别覆盖导出模块和真实 RPC 连接、失败构建、取消和断开。它们使用 APFS 克隆，每次在已存在的父目录下创建全新证据目录。已有目录将被拒绝，包括上次失败的目录。

在 desktop 目录先编译扩展。下列命令假设已设置 `NODU_ARDUINO_CLI` 指向 CLI 1.5.1，`NODU_SIM_SEED_HOME` 指向双目标已安装的只读测试副本，含 data、downloads 及该环境需要的 tools/ctags。外部 CLI 测试要保留 downloads/packages 中匹配平台元数据的原始归档。使用独立临时 HOME，勿对真实用户目录或硬件运行。

```sh
npm --prefix scope-extension run compile
evidence=$(mktemp -d)
NODU_SIM_EVIDENCE_DIR="$evidence/package" node scope-extension/test/arduino-simulation-package.cjs --nodu-only
NODU_SIM_SERVICE_EVIDENCE_DIR="$evidence/service" node scope-extension/test/arduino-simulation-service.e2e.cjs --nodu-only
```

`--nodu-only` 在报告中记录 `consumerMode=nodu-only`，使用独立 Python 脚本校验构建身份、未伪造的依赖清单、源码、镜像与 Flash 分段。若需验证真实接收端，设置 `NODU_SIM_STUDIO_ROOT` 为独立的上游源码路径，移除这个选项，在新目录运行。默认模式必须成功调用 Studio 的 `validate_package`。两者都不执行固件。

## Windows 本地 ESP32 验证目录

Windows 的对应材料使用独立锁文件，避免把 macOS 上游构建依赖的审查结果用于 Windows：

```sh
python3 scripts/collect-arduino-release-sources.py \
  --lock scripts/arduino-release-sources.win32-x64.lock.json \
  --out .tools/arduino-release-sources-win32 --require-complete
```

当前固定的 Windows 输入覆盖 25 个组件、372 份源码归档和 4,004 份许可文件。源码与许可有缺失、被替换或主机不匹配时，正式打包失败。自行准备官方输入时使用 `prepare-arduino-release.cjs --host win32-x64 --sources-dir .tools/arduino-release-sources-win32 ...`。完整包还要求 `NODU_WINDOWS_DRIVERS` 和 `NODU_ESP32_WINDOWS_DRIVERS`，分别指向完整的 ST-LINK、CH343 签名驱动目录。

正式完整包的便携目录为 `dist/Nodu-win32-x64`。在 Windows 上通过 `package-windows-installer.cjs --portable <该目录> --nsis <makensis.exe>` 制作安装器。超过 1900 MiB 的 ZIP 会拆成 `.zip.001`、`.zip.002` 等文件，每卷最多 1536 MiB；安装器及全部分卷必须放在同一目录。安装时先逐卷校验并合并，再校验整包摘要，全程不下载文件。上传时同时提供安装器、全部分卷、manifest 与 SHA-256 文件；原始大 ZIP 可用于百度网盘，不能直接作为超过 GitHub 单附件限制的 Release 文件。

`node scripts/package-electron.cjs --profile esp32-validation` 仅供本地硬件验收。它仍校验全部运行文件的大小、哈希、版本和清单闭包，但显式允许对应源码材料尚未齐全的资源。默认 `full` 的发行校验保持严格；本模式不会生成 ZIP 或安装器，不应用于上传正式发行。

在 Windows 构建机准备固定 Arduino bundle、ALS、clangd 和启动器后，可用 `NODU_ARDUINO_RELEASE_BUNDLES` 指定资源根目录。`NODU_ESP32_WINDOWS_DRIVERS` 可指向用 Windows `pnputil /export-driver` 导出的已签名 CH343 驱动目录；只复制文件，需要时由管理员执行随包脚本安装。

产物 `dist/Nodu-ESP32-Validation-win32-x64` 包含 `LOCAL-VALIDATION-ONLY.json` 和 `NoduPortable.json`。标记内明确保留 `arduinoReleaseReady: false`；运行数据、工程、Arduino 环境和共享嵌入式服务均放在同目录 `Data`。目录整体移动后仍从包内读取工具，不依赖构建机安装的 Node 或 Python。

`esp32-s3-hardware-acceptance.cjs` 是需要明确开启的真板测试：设置 `NODU_S3_TEST_ROOT`、`NODU_S3_TEST_PORT` 和 `NODU_S3_ALLOW_FLASH=1`。未打包编译目录可用 `NODU_S3_TEST_EXTENSION` 指定扩展；Electron 成品应设置 `NODU_S3_PACKAGED_APP=<应用目录>/resources/app`，由验收加载器读取未修改的生产后端模块工厂，使用应用自身的 `Nodu.exe`（`ELECTRON_RUN_AS_NODE=1`）运行，无需另外提供 Node 依赖。程序会覆盖所选 S3 的固件。测试先走产品首次打开工程的初始化流程；固件只操作串口，使用 16 KiB UART 接收缓冲并按换行累积消息，验证两份不同固件、Flash/PSRAM、监视器恢复、中文及 4200 字符回显。`NODU_S3_OFFLINE_GUARD` 可指定动态 WFP 验证工具，从空 Arduino home 检查本次运行的 Node/Electron 和 CLI 外网连接被拒绝；它不声称覆盖每个编译器子进程。
