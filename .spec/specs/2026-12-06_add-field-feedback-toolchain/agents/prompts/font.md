# 你的 lane：font

新建 Rust crate `desktop/native/crates/nodu-font`（库加命令行入口），把“扫描源码里的中文 → 生成点阵字模 C 文件”做成跨平台的内置能力，替代用户现在依赖 macOS CoreText 的脚本。第二波会把它接入侧车的构建流程（contracts §1 的 `fonts` 字段与 §3.3 的 `generateFonts`）。

## 参考
- 用户现有脚本（只读，不要修改该目录下任何文件）：`/Users/wangwei/Project/BYSJ/2026/202613008N-基于STM32与颜色传感器的果实成熟度分级系统设计/stm32_firmware/tools/generate_font12.py`，以及它生成的 `App/oled_font.c` 与使用它的 `App/oled.c`。了解真实的使用方式：扫描 `App/*.c` 的字符串字面量、12 px 字模、供 SSD1306 绘制。你的输出格式不必与它相同，但要能满足同样的用途，并在文档里给出绘制示例代码。

## 能力
1. **扫描**：按 glob 读取源文件（UTF-8；遇到 GBK 等非 UTF-8 文件给出明确诊断并跳过该文件），提取字符串字面量与字符字面量中的非 ASCII 字符（正确处理转义、相邻字面量、注释中的内容不计入），加上配置里的 `extra` 字符，去重并按码点排序。
2. **字体输入**：BDF 与 GNU Unifont HEX。等宽全角字形与比例字形都要处理（记录每个字形的宽度）。缺字时报告缺失列表，生成结果里用占位字形并让调用方能拿到警告。
3. **输出**：一个 `.c`（可选同名 `.h`），包含按码点升序的索引表、位图数据、度量信息和二分查找函数；位图扫描方向（行优先横向、或适合 SSD1306 的列优先纵向）可选，字节内位序写明。输出确定：同一输入在任何平台得到逐字节相同的文件（固定 `\n` 换行、固定排序、不写时间戳与绝对路径）。文件头标明“由 Nodu 生成”与输入摘要，内容没变化时不重写文件（返回 `changed:false`）。可选是否包含 ASCII 可打印字符。
4. **内置字体**：目标是内置 12 px 与 16 px 两套覆盖常用汉字的开源点阵字体，对应 `"font": "builtin:12"` 与 `"builtin:16"`。候选：Fusion Pixel Font 12 px（OFL-1.1）、Ark Pixel Font（OFL-1.1）、GNU Unifont 16 px（OFL-1.1 / GPLv2+ 带字体嵌入例外）。你需要联网核对：许可证是否允许随应用再分发以及把字形嵌入用户固件；选取发布超过 7 天的固定版本；记录下载 URL、版本、SHA-256；许可文本随包放置。本仓库的许可材料约定见 `desktop/THIRD-PARTY-NOTICES.md`、`docs/build/package-licenses.md`、`desktop/scripts/check-licenses.cjs`、`desktop/scope-extension/resources/licenses/`。字体数据放 `desktop/scope-extension/resources/fonts/`，体积要克制（例如转成紧凑的自定义二进制并压缩，转换过程用本 crate 的子命令完成并可复现）。OFL 的保留字体名（Reserved Font Name）条款对“转换格式后再分发”的影响要核对清楚并在报告中说明你的处理。任何一项核对不通过，就不内置该字体，保留“用户自带 BDF/HEX”路径，并在报告里说明原因。
5. **API**：供侧车调用的库函数，输入为工程根、字体资源目录和 contracts §1 的 `fonts` 配置项，输出为 contracts §3.3 `generateFonts` 的结果项（`name, glyphs, bytes, output, changed`）加警告列表。路径校验同 contracts §1（输出必须在工程内）。命令行入口用于独立调试与字体转换。

## 测试
- 扫描器的边界用例；BDF 与 HEX 解析（含比例宽度、偏移）；生成文件逐字节快照；用主机 C 编译器（`cc`）把生成的 `.c` 与一个小测试程序一起编译运行，验证查找函数与位图内容；`changed:false` 路径；非法路径拒绝。
- 许可证检查：`cd desktop && npm run check:licenses` 通过。

## 注意
- 依赖写在本 crate 的 `Cargo.toml`，沿用工作区 lint，不改根 `Cargo.toml`。`Cargo.lock` 由 cargo 更新；另一个 lane（probe）也会更新它，遇到冲突重跑即可。
- `desktop/THIRD-PARTY-NOTICES.md` 只追加字体小节，不改动其他内容。
