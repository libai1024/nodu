# font lane 报告

## 做了什么

新建 Rust crate `desktop/native/crates/nodu-font`，提供库和 `nodu-font` 命令行入口。它扫描源码中的中文，生成点阵字模 C 文件，不依赖 CoreText 或系统字体。另外内置 12 px 和 16 px 两套开源点阵字体。

- **扫描**：先按 glob 展开文件。glob 支持 `*`、`?`、`[...]`、`**` 和 `exclude`，结果按路径排序，不跟随指向工程外的链接。文件按 UTF-8 读取；非 UTF-8 文件（如 GBK）给出 `nonUtf8Source` 警告并跳过。
  - 先做续行拼接，再去掉 `//` 和 `/* */` 注释，`#include` 的头文件名不计入。
  - 字符串和字符字面量都会解码转义：`\" \\ \n`、八进制、`\x`、`\u`、`\U`。支持 `L/u/U/u8` 前缀和 `R"d(...)d"` 原始字符串。
  - 相邻的窄字符串先拼接、再按 UTF-8 解读，所以 `"\xe4\xb8" "\xad"` 得到 `中`。
  - `1'000` 这类数字分隔符不会被当作字符字面量。
  - 最后加上 `extra` 和可选的 ASCII，去重并按码点排序。缺字警告里会写出每个字首次出现的 `文件:行`。
  - 在用户毕设工程副本上，它能找到用户脚本的正则漏掉的字，例如 `cloud_sync.c:301` 转义引号里的“错”。
- **字体输入**：
  - BDF 2.1/2.2：读取逐字形的 `DWIDTH` 和 `BBX` 宽高偏移，以及字体级 DWIDTH、`DEFAULT_CHAR`、`COPYRIGHT/NOTICE/LICENSE`。非 Unicode 编码的字体以 `fontUnsupported` 拒绝。
  - GNU Unifont HEX：宽度 8/16/24/32。
  - 字形按基线放进“字体高度”的单元，宽度取 max(前进宽度, 偏移+宽度)，越界部分裁掉并给出 `glyphClipped` 警告。
  - 缺字时用字体自带的缺字字形；字体没有时画空心方框。同时给出 `missingGlyphs` 警告，`chars` 字段列出全部缺字。
- **输出**：一个 `.c`，默认另带同名 `.h`（`header:false` 时把类型写进 `.c`）。
  - 内容：升序的码点、偏移、宽度数组（前进宽度与宽度不同时另加一个数组），带 `/* U+4E2D 中 */` 注释的位图，二分查找函数 `<symbol>_find`，以及 `const nodu_font_t <symbol>`。
  - 位图布局 4 种：`rows-msb`（缺省）、`rows-lsb`、`columns-lsb`（别名 `ssd1306`，按页、最低位在上）、`columns-msb`。
  - 代码兼容 C90，固定 `\n` 换行，没有时间戳和绝对路径。
  - 文件头写明“由 Nodu 生成”、配置和输入摘要。glob 里的 `*` 写成 `\u002a`，避免注释里出现 `/*`（否则 GCC `-Wcomment` 会报警告）。
  - 内容没变时不写文件，返回 `changed:false`。已存在但不是 Nodu 生成的文件拒绝覆盖（`outputConflict`），两个文件都不写。
  - 输入摘要和输出只取决于字符集、配置和字体内容；新增一个不含新字的源文件不会改动输出。
- **内置字体**：
  - `builtin:12`：Fusion Pixel Font 2026.11.10 12px 等宽 zh_hans 的子集，21,824 字形（含 U+4E00–9FFF 中的 19,546 个），文件 199,961 B。
  - `builtin:16`：GNU Unifont 18.0.01 的子集，24,928 字形，完整覆盖 U+4E00–9FFF，文件 375,026 B。
  - 两者只收录同一组区块，范围记录在 `fonts.json`。
  - 数据格式 `.nfnt` 是本 crate 自己的紧凑容器：JSON 头加一段自适应二进制区间编码，以 12 个相邻像素为上下文，只用整数运算。压缩率与 xz 相当，不引入任何新依赖。
  - 转换用 `nodu-font convert` 完成，可复现：`fonts.json` 记录了上游 URL、版本、压缩包与成员文件 SHA-256、区块范围、完整转换命令和结果 SHA-256。
  - 加载时校验摘要。release 构建下解码一个内置字体约 60–130 ms。
- **API**：
  - 主入口：`generate_fonts(root, fonts_dir, &[FontConfig]) -> Result<Vec<FontOutcome>, FontError>`。`FontOutcome` 序列化为 `{name, glyphs, bytes, output, changed, warnings}`。
  - 其他入口：`parse_manifest`、`parse_value`、`validate_all`、`generate`、`generate_project`、`collect`、`builtin_fonts`、`load_builtin`、`load_file`。
  - 路径校验按 contracts §1，另外拒绝 `.` 段、Windows 设备名（`con`、`COM1` 等）和以点或空格结尾的路径段。
  - 命令行：`generate`、`scan`、`render`（终端预览）、`info`、`convert`、`unpack`。
- **文档**：crate `README.md` 写明字节序、扫描方向、索引表、查找函数原型，以及 SSD1306 绘制示例。示例就是 `tests/fixtures/oled_draw.c`：测试会编译运行它并核对显存内容，另有测试保证 README 中的副本与它一致。

### 许可核对与保留字体名（RFN）

| 项目 | Fusion Pixel 12px（builtin:12） | GNU Unifont（builtin:16） |
| --- | --- | --- |
| 版本 / 发布 | 2026.11.10，GitHub 发布于 2026-11-09（距今 27 天） | 18.0.01，2026-09-16（81 天）。18.0.02 的文件日期为 2026-11-30，只有 6 天，没有采用 |
| 下载与摘要 | `fusion-pixel-font-12px-monospaced-bdf-v2026.11.10.zip` sha256 `bbf8efa3…c0a5`，与 GitHub API 公布的 digest 一致；成员 `fusion-pixel-12px-monospaced-zh_hans.bdf` sha256 `fce62486…8f08` | `unifont-18.0.01.hex.gz` sha256 `e66385c7…791d`；解压后 `2ab7801c…55ee`，与发布 tarball（sha256 `eab60847…0bc3`）中的 precompiled hex 相同 |
| 许可 | OFL-1.1。合并的 Ark Pixel、Cubic 11（附 JF Dot M+H 12 / M+ BITMAP FONTS 宽松声明）、Galmuri 都是 OFL-1.1 | OFL-1.1 与 GPLv2+（带字体嵌入例外）双许可（见 COPYING），Nodu 选用 OFL-1.1 |
| 随应用再分发 | 允许（OFL 条件 2：附版权声明和许可） | 同左 |
| 嵌入用户固件 | 允许。OFL FAQ 1.21 专门讨论固件：修改版本仍须按 OFL，转换格式时要遵守 RFN | 同左 |
| 保留字体名 | 4 份许可文件都没有声明 | OFL-1.1.txt 和 COPYING 都没有声明 |

结论：两套都通过，已内置。`.nfnt` 是转换格式并取子集后的数据，属于 OFL 所称的修改版本（FAQ 2.x：转换格式即修改）。两套字体都没有保留字体名，所以条件 3 不限制命名；即便如此，我仍把它们命名为 “(Nodu subset)” 以表明是修改版本，并按条件 4 只做来源致谢、不用于宣传。

为满足条件 2：许可原文放在 `resources/fonts/licenses/`；各上游的版权声明保存在 `.nfnt` 头中；每个从内置字体生成的 `.c` 文件头都写入这些声明和 OFL 全文。用户自带的 BDF 会把其 `COPYRIGHT/NOTICE/LICENSE` 属性写进文件头。

## 新增与修改的文件

新增：
- `desktop/native/crates/nodu-font/`：
  - `Cargo.toml`
  - `README.md`
  - `src/`：`lib.rs`、`main.rs`、`bdf.rs`、`hex.rs`、`font.rs`、`pack.rs`、`scan.rs`、`paths.rs`、`config.rs`、`emit.rs`、`error.rs`、`OFL-1.1.txt`
  - `tests/`：`scan.rs`、`fonts.rs`、`generate.rs`、`builtin.rs`、`common/mod.rs`
  - `tests/fixtures/`：`test.bdf`、`ui.c`、`oled_draw.c`
  - `tests/snapshots/`：`basic.c`、`basic.h`、`columns-lsb-no-header.c`
- `desktop/scope-extension/resources/fonts/`：
  - `fonts.json`、`builtin-12.nfnt`、`builtin-16.nfnt`
  - `licenses/fusion-pixel-font/`：`OFL.txt` 和 `LICENSES/{ark-pixel/OFL.txt, cubic-11/OFL.txt, galmuri/LICENSE.txt}`，均为上游原样副本
  - `licenses/unifont/`：`OFL-1.1.txt`、`COPYING`（上游原样），`NOTICE.txt`（版权行取自上游 BDF 的 COPYRIGHT 属性，加上 Nodu 选用 OFL 的说明）

修改：
- `desktop/THIRD-PARTY-NOTICES.md`：只在末尾追加 “Bundled bitmap fonts for generated glyph tables” 一节。
- `desktop/scripts/check-licenses.cjs`：新增第 3 项检查。`resources/fonts` 下的 `.nfnt` 必须登记在 `fonts.json`，许可必须为 OFL-1.1，SHA-256 必须一致，列出的许可文件必须存在。
- `desktop/native/Cargo.lock`：cargo 自动添加了本地 `nodu-font` 条目，没有新增任何 registry crate。依赖只有工作区已有的 serde、serde_json、sha2，开发依赖 tempfile。

## 验证（均为真实运行）

- `export NODU_DACIR_HOME=$(mktemp -d) NODU_EMBEDDED_HOME=$(mktemp -d); cd desktop/native && cargo test -p nodu-font`：39 项全部通过（scan 11、fonts 9、generate 15、builtin 4）。覆盖：
  - 扫描器边界：注释、续行、转义、相邻字面量拼接、宽字符与原始字符串、字符字面量与数字分隔符、include、未闭合字面量、BOM/CRLF 与行号。
  - BDF/HEX 解析：比例宽度、偏移、重复编码、缺字字形、带行号的错误、非 Unicode 编码拒绝。
  - 单元格渲染与裁剪；`.nfnt` 往返、确定性与损坏检测。
  - 生成文件逐字节快照；`changed:false`（修改时间不变）；24 类非法路径与名称被拒绝；外来文件不覆盖；指向工程外的链接被拒绝（unix）；GBK 文件告警；glob 行为。
  - CRLF 源文件和 CRLF 字体与 LF 版本输出逐字节相同。
  - 主机 `cc`：4 种布局分别以 `-std=c89` 和 `-std=c99`、`-pedantic -Wall -Wextra -Werror` 编译运行，核对查找结果、度量和逐像素位图；无头文件版本与空表也能编译；README 绘制示例在 4 种布局下核对显存。
  - 内置字体：摘要、重新编码与原文件逐字节一致、常用字覆盖、许可文本写入、损坏拒绝。
  - CLI 退出码。
- `NODU_FONT_UPSTREAM_DIR=<上游成员文件目录> cargo test -p nodu-font --test builtin`：从上游 BDF/HEX 重建两个 `.nfnt`，SHA-256 与 `fonts.json` 一致。同一转换在命令行另跑一遍，`cmp` 也一致。
- `cargo clippy -p nodu-font --all-targets`（本机，以及 `--target x86_64-pc-windows-msvc`）：无警告。`cargo check -p nodu-font --all-targets --target x86_64-pc-windows-msvc` 通过。
- `cd desktop && npm run check:licenses`：clean（1810 files）。负向验证：放入一个未登记的 `.nfnt` 时报错退出 1，删除后恢复 clean。
- 跨架构：arm64 和 x86_64（Rosetta）两个 release 构建对同一工程生成的 4 个文件逐字节相同。
- 用户毕设工程 `App/*.c` 的临时副本（原目录只读）：builtin:12 生成 187 字形、5,423 字节，无缺字；builtin:16 加 ascii 生成 281 字形。用工具包 `arm-none-eabi-gcc -mcpu=cortex-m3 -mthumb` 以 `-std=c99` 和 `-std=c89 -pedantic`、`-Wall -Wextra -Werror` 编译生成文件和绘制示例，均通过。
- 相邻测试：`cargo test -p nodu-embedded --lib` 76/76；`node --test scripts/package-licenses.test.cjs` 10/10。

## 未完成或未验证

- **侧车接入**：按分工留给第二波，未实现。
- **Windows**：没有实机运行。只做了 Windows 目标的类型检查和 clippy、跨架构比对、CRLF 等价测试，路径一律按正斜线字符串处理。
- **Keil**：AC5/AC6 未编译生成文件，只验证了 clang 与 arm-none-eabi-gcc。生成文件兼容 C90，注释中含 UTF-8 中文和字形字符。
- **签名**：Unifont 的 GPG 签名未验证（本机没有 gpg）。可信度依据是：记录了 SHA-256，且分发的 hex 与发布 tarball 内的文件一致。
- **builtin:12 覆盖缺口**：缺少数学运算符区 U+2200–22FF（如 `≤ ≥ ≈ √ ∞`），会走缺字占位并给出警告；需要时可用 builtin:16 或自带字体。
- **测试数据文件没有 SPDX 头**：`tests/fixtures/*`、`tests/snapshots/*` 是数据或快照，未加，以免改变行号和快照内容。

## 给主会话的集成请求

1. **侧车接入（integration）**：
   - 根 `Cargo.toml` 的 `[workspace.dependencies]` 登记 `nodu-font = { path = "crates/nodu-font" }`，`nodu-embedded` 依赖它。
   - `generateFonts` 和 `build`（钩子之后、configure 之前）调用 `nodu_font::generate_project(root, fonts_dir)`，或 `parse_manifest` 加 `generate_fonts`。`fonts_dir` 指向随包的 `scope-extension/resources/fonts`。
   - `FontError.code` 直接映射为侧车错误码。`missingGlyphs` 等警告不应让构建失败。
2. **contracts.md 登记（主会话）**：
   - §1 `fonts[]` 的可选字段：`exclude`（glob 数组）、`layout`（`rows-msb` 缺省，另有 `rows-lsb`、`columns-lsb`/`ssd1306`、`columns-msb`）、`ascii`（缺省 false）、`header`（缺省 true，生成同名 `.h`）。
   - 错误码：`fontNotFound`、`fontInvalid`、`fontUnsupported`、`fontCorrupt`、`outputConflict`；配置错误仍为 `badManifest`。
   - 警告码：`missingGlyphs`、`glyphClipped`、`nonUtf8Source`、`sourceSkipped`、`noSourceFiles`。
   - 建议 §3.3 `generateFonts` 结果项增加 `warnings`（本库已按此序列化）。
   - `bytes` 定义为生成的常量数组总字节数；`glyphs` 包含占位字形。
3. **`setProjectOptions` 的 `fonts` 校验（core-build / integration）**：请用 `nodu_font::parse_value` 加 `validate_all`，与生成时的规则保持一致。配置使用了 `deny_unknown_fields`。
4. **原生许可材料包需要重新生成（主会话）**：`resources/licenses/native-dependencies/manifest.json` 锁定了 `Cargo.lock` 的 SHA-256。本 lane 只加了本地条目，probe lane 新增了 gimli/object 等 crate，但任何改动都会让打包时的“lock/toolchain mismatch”检查失败。第一波结束后需按 `docs/build/package-licenses.md` 的流程重新采集。
5. **发布许可清单（打包相关 lane）**：建议在 `desktop/scripts/package-licenses.cjs` 里仿照 IBM Plex 登记两套内置点阵字体，材料取自 `resources/fonts/licenses/`，使 `licenses/INDEX.json` 列出它们。这在本 lane 范围外。`resources/fonts/` 本身会被 `package-electron.cjs` 整体复制进应用，许可文件会随包存在。
6. **可选：开发态性能（integration）**：debug 构建解码内置字体约 1 秒。如果开发态侧车或测试频繁生成，可以在根 `Cargo.toml` 加 `[profile.dev.package.nodu-font] opt-level = 3`。
7. **构建与信任门禁**：生成只读源码、写工程内文件，不执行代码。是否沿用构建的信任门禁由集成方决定。生成的 `.c` 要能被工程的编译列表收录（例如放在 `App/` 下）。
8. **docs lane**：`docs/nodu-json.md` 的 fonts 一节可以引用 crate README 中的字段、布局和绘制示例。

## 发现的范围外问题

- 用户脚本 `generate_font12.py` 用正则 `"([^"\n]*)"` 提取字符串，遇到转义引号会错位（如 `cloud_sync.c:301` 的“错”）；字符串里转义出的字节也不会被解码。目前没有造成可见错误（那段字符串不上屏），但它说明了改用本扫描器的价值。
- `package-licenses.cjs` 的发布清单只登记了 IBM Plex 一种字体（见集成请求 5）。
- 用 `git -C <dir> status` 的形式调用时被权限规则拒绝；直接在仓库目录运行 `git status` 可以。
