# gui 报告（第三波）

## 结论
八个入口和主会话补充里的事项都已完成。lane 的三条验证命令（编译、品牌检查、`test:workbench`）都真实通过，新增的 56 项界面测试也全部通过。integration 结束后，用它最终产出的侧车（`native/target/debug/nodu-embedded`，01:02 构建），在浏览器目标上做了一次真实渲染检查：21 项检查全部通过，截图 18 张，涵盖深色和浅色主题、800 px 窄窗口和键盘操作。

全程没有执行 git 写操作，没有运行任何连接下载器或实板的命令。渲染检查里，开始观测、打开 RTT、读取显存、烧写、识别这几个按钮都没有点。“安装到 PATH”也没有点，原因是在临时 HOME 下，后端给出的目标是系统目录 `/usr/local/bin`。

## 做了什么
1. **容量与体积**
   - 新文件 `nodu-size-view.tsx`。容量条把 Flash 分成三段显示：已用、可用、末尾保留区，保留区用斜纹表示。旁边写“保留 4.0 KB”，读屏文字写“末尾 4.0 KB 保留”。
   - “体积明细”在 Flash 占用达到 80% 时自动展开，数据用构建结果里的 `size`。占用不到 80% 时，用户点开才调用 `sizeReport {top:10}`，失败时显示 `sizeError` 或调用的报错。
   - 列表分“最大符号”和“最大文件”两栏。工程文件和库文件可以点击，打开对应源文件。HAL、SDK、库归档成员和链接脚本填充不能点击，依据是 `libraries[].kind`。
   - 底部面板的“问题”页是另一个组件，原来的容量条在宿主模式下其实看不到。现在容量条和体积明细放在“构建与下载”页，紧接在日志下面。状态栏的 Flash 项改为打开这一页，提示里也写上保留区。
2. **档位**：工程设置的构建配置加入 `size-debug`，显示为“体积优先调试”，附注 `-Os -g3`。
3. **工程设置**：改为参照设计稿 16、17 的三页结构：常规、构建、下载与调试，页签可以用方向键切换。
   - **常规页**新增“开发板”一节，显示板卡说明（IR-21）：时钟来源和 `clock.note`、BOOT 说明，以及“已核对 / 未核对”（取自 `verified`）。`sources[]` 有 URL 的条目可以点击，在外部浏览器打开。
   - **构建页**
     - 档位选择。
     - 第三方库：开关“自动识别 ThirdParty/、Lib/ 下的库”；扫描到的库逐个设置编译警告（关闭/开启）和优化（跟随工程 / -Os / -O2 / -Og）。
     - 构建前钩子：只读显示名称、命令和超时，旁边有“在 nodu.json 中编辑”。
     - 构建文件可升级时显示“升级构建文件…”。
   - **下载与调试页**
     - Flash 末尾保留区：按芯片擦除单元给出可选值，和侧车的 `reserve.rs::options_kib` 一致。F103 是 1–63 KB，F407 是 128…896、960、976、992、1008 KB。每个选项带起始地址，选中后显示地址范围和程序可用容量。
     - 原有的 DTR/RTS 自动下载。
   - **保存规则**：`reserveTailKiB` 和 `libraries` 只在有变化时才发送，避免 v1 构建文件的工程只是保存一下设置就被 `buildFilesOutdated` 拒绝。清单有误时，对话框底部显示错误。
4. **升级构建文件**
   - **提示入口**：工程可升级时，状态栏出现“构建文件可升级”，设备弹层、项目菜单和工程设置里也有入口，打开工程时不弹窗。
   - **预览**：对话框列出“将更新”“保留你的修改，新版本另存”“已是最新”三组文件，`notes` 用醒目的样式放在“升级”按钮之前。
   - **应用后**：可以对比新旧版本（Theia 差异编辑器），也可以直接打开新版本。
   - **`manifestError`**：状态栏显示“nodu.json”错误项。设备弹层（简洁和专业两种布局）和开发工作台顶部给出可读的错误，并提供“打开 nodu.json”；打开时会尽量跳到出错字段所在的行。如果错误是 `buildFilesOutdated`，同时给出升级入口。
5. **实时观测**：新文件 `nodu-observe-pane.tsx`，作为开发工作台的新标签页“实时观测”，排在“在线调试”之后。设计稿规定，需要长时间停留的内容放独立页面，所以没有并入停核调试页。
   - **表达式**：默认取 `debug.watch`，可以增删，最多 32 个，重复的会被拒绝。输入时从 ELF 符号给出候选（`listSymbols`，离线读取）。“设为工程默认”会写回 `watch`。
   - **数值树**：结构体和数组可以展开，最多显示 128 项，超出部分显示数量。值变化时高亮，可以切换十六进制。
   - **会话**：可选采样间隔，有开始和停止。会显示 `verified`：与构建一致、不一致（警告）、未核对。烧写挂起时显示“已暂停 · 原因”，侧车关闭会话时显示“已停止 · 原因”。
   - **显存**：按 `debug.framebuffers` 显示，像素放大 ×1–×6，可以保存为 PNG。没有会话时可以“读取一次”，读取失败时显示原因。
   - **修改变量**：默认收起。必须二次确认，确认框写出旧值和新值。未信任的工程不能写入。
   - **生命周期**：离开这个页面时关闭会话，并处理了“连接中就点了停止”的情况。如果另一个客户端已经在观测（`observeBusy`），可以“加入这次观测”，即带 `attach:true` 重新打开。打开页面时，如果本工程已有会话，自动加入。
   - **停核调试页**：遇到 `observeBusy` 时提供“关闭观测后连接”，先关闭本客户端的观测和 RTT，再重新连接（integration 的请求 4）。
6. **RTT**
   - **选择与开关**：串口监视器的来源列表在串口之后加了“RTT（ST-LINK）”。选它不需要选串口，波特率选择会隐藏，发送框沿用原来的编码设置。打开和关闭调用 `rttOpen` / `rttClose`，发送调用 `rttWrite`。
   - **事件**：按 `isRttPort(port)` 和 `session` 筛选，RTT 的状态不会覆盖串口的状态。下载时侧车挂起 RTT，界面显示“下载中”。
   - **下载流程**：显示 RTT 时，用 ST-LINK 下载不再自动打开串口；串口 ISP 下载照旧。
   - **切换来源**：会关闭原来那个来源，保证收发都在同一条连接上。切换工程时会关闭 RTT。
7. **组件**
   - **入口与列表**：项目菜单“添加固件组件…”，用 `listComponents` 列出组件，标出版本，以及“已添加 / 有修改 / 不适用”。
   - **预览与添加**：选项按类型生成整数、开关或枚举控件。“预览变更”列出将写入的文件及其动作，“添加”之后显示组件给出的下一步说明，文件可以直接打开。未信任的工程只能预览。
8. **命令行工具**：工具菜单“安装 nodu 命令到 PATH…”。
   - **对话框内容**：显示 `cliStatus` 的结果：已安装 / 未安装 / PATH 中已有其他 nodu，链接位置，后端给的说明。
   - **安装**：调用 `cliInstall`，结果按 `created` / `replaced` / `unchanged` / `conflict` / `manual` 显示。
   - **手动处理**：Windows 返回 `manual` 时列出步骤，并可以复制目录。冲突或安装失败时给出可复制的一条 `ln -sf …` 命令。
   - **后端未接通时**：如果后端还没有这些方法，显示报错，不会出现空白对话框。
9. **主会话补充的其他事项**
   - IR-1：`keilFilesChanged` 改为传入工程清单。
   - 构建钩子：`build.hook` 事件和构建结果里的 `hooks` 写进“构建与下载”。经过 Keil 门禁时，钩子在 `configure {prepare}` 阶段、`build.started` 之前执行，这种情况也能写进去。
   - 模型新增 `onDidEvent`，把侧车事件转发给自己管理会话的视图。

## 新增与修改的文件
- **新增**（`desktop/scope-extension/`）：
  - 界面：`src/browser/nodu-size-view.tsx`、`nodu-observe-pane.tsx`、`nodu-project-tools.tsx`、`nodu-settings-rules.ts`、`nodu-field-contribution.ts`
  - 样式：`style/field-feedback.css`
  - 测试：`test/gui-observe.cjs`（20 项）、`test/gui-size-settings.cjs`（16 项）、`test/gui-tools-rtt.cjs`（20 项）、`test/fixtures/gui-harness.cjs`
- **修改**（`src/browser/`）：`nodu-embedded-model.ts`、`nodu-embedded-panel.tsx`、`nodu-embedded-device.tsx`、`nodu-embedded-commands.ts`、`nodu-embedded-contribution.ts`、`nodu-project-dialogs.tsx`、`nodu-workbench-widget.tsx`、`nodu-debug-pane.tsx`、`scope-frontend-module.ts`
- **证据**：`evidence/gui/` 下有渲染脚本 `ui-render.cjs`，结果 `ui-render.json`，截图 `01–18-*.png`，以及后端日志。
- **构建产物（已被 gitignore）**：`desktop/browser-app/lib` 已用当前源码重新打包，见“未完成或未验证”第 3 条。

## 运行过的验证
以下命令都设置了临时的 `NODU_DACIR_HOME` / `NODU_EMBEDDED_HOME`，结果为最后一次运行。
- `npm run compile --workspace @scope/studio-extension`：通过。中途一次失败，原因是 integration 改了 `ObserveFrameEvent` 的形态，已按新类型修好。
- `npm run check:brand`：通过。这个脚本只扫描已跟踪的文件，所以我另外用正则检查了新文件，没有任何色值字面量。
- `npm run test:workbench --workspace @scope/studio-extension`：133/133 通过。
- `node --test scope-extension/test/gui-*.cjs`：56/56 通过。
- 与改动相邻的现有测试 19 个文件，236/236 通过：
  - `scripts/`：`download-help`、`functional-gaps`、`handoff-frontend`、`monitor-send`、`serial-panel`、`stm32-device-context`、`stm32-flash-command`
  - `test/`：`arduino-frontend`、`clangd-client`、`compact-device`、`keil-maintenance`、`launcher-view`、`system-diagnostics`、`tutor-task-window`、`workbench-integration-editor`、`professional-workbench`、`problems-panel`、`workbench-debug`、`workbench-debug-shared`
- **真实渲染检查** `evidence/gui/ui-render.cjs`：21/21 通过。环境是真实的 Theia 浏览器后端、共同服务和 integration 的侧车，临时 HOME、数据目录和工程，Chrome 无头模式。
  - **构建**：信任后编译带钩子、保留区和 82.9% Flash 占用的工程。容量条显示保留区，体积列表自动展开，点击列表项能打开 `ThirdParty/minilib/minilib.c`，钩子结果出现在构建输出里。
  - **串口监视器**：可以选 RTT 作为来源，不需要串口和波特率。
  - **工程设置**：三页都能显示，方向键能切换页签。档位里有 `size-debug`。库列表、钩子和保留区的地址范围都正确，800 px 下没有横向溢出。
  - **组件与命令行**：组件的真实预览列出了将写入的文件；PATH 对话框能显示当前状态。
  - **实时观测**：默认表达式和显存占位都在，ELF 符号候选可用，可以用键盘添加表达式，Tab 能依次到达各个控件，800 px 下没有溢出。
  - **主题与老工程**：切到浅色主题后截了图。用 gnu11 时代 `nodu.cmake` 加 v2 字段造了一个老工程：状态栏出现 nodu.json 错误，设备弹层有错误说明和两个入口；升级预览带 C11→C99 的说明，应用后错误消失。
  - 页面没有运行时错误。

## 未完成或未验证
1. **实板相关的界面没有验证**：观测会话、显存、写变量、RTT 收发、挂起后恢复都要实板，这次只用假服务做了单元测试。渲染检查里这些控件都停在“未开始 / 未连接”。
2. **没有点“安装到 PATH”**：在临时 HOME 下，后端给出的目标是 `/usr/local/bin`，属于系统目录。安装后的 `created` / `manual` / `conflict` 显示只在单元测试里覆盖过。
3. **重新打包方式（请主会话知悉）**：
   - `desktop/.browser_modules` 存在，说明 `node_modules` 当前装的是 Electron 版原生模块，`launch.cjs browser` 会先执行 `theia rebuild:browser` 把它们换掉。为了不改动共享的 `node_modules`，我没有用这条路径，而是在 `browser-app` 里直接运行 `node esbuild.mjs` 重新打包。
   - 打包会把 Electron 版的 `drivelist.node` 复制进来，所以随后用打包前备份的 Node 版 `lib/backend/native/*.node` 和 `lib/prebuilds` 覆盖回去，已用 `cmp` 核对一致。
   - 浏览器后端是在 `browser-app` 下用 `node lib/backend/main.js` 启动的。
4. 显存格式（含 `ssd1306-col`）来自 `nodu.json`，界面只负责显示，没有提供编辑格式的控件。
5. 键盘只抽查了观测页的 Tab 顺序和设置页的方向键，没有做完整的读屏走查。

## 给主会话的集成请求
1. `scope-extension/package.json` 的 `test:workbench` 加入 `test/gui-size-settings.cjs test/gui-observe.cjs test/gui-tools-rtt.cjs`（这个文件不在本 lane 范围内）。
2. 协议类型（integration，`nodu-embedded-protocol.ts`）：
   - `ProjectStatus.chip.flash` 补 `base`、`pageSize`、`sectors`。侧车本来就会原样返回，界面目前通过 `nodu-settings-rules.ts` 的局部类型读取。
   - `ProjectStatus.board` 补 `clock.note/source/verified`、`boot.verified`、`sources[]`。界面目前同样用局部类型读取。
3. 可选：`openProject` 直接返回解析后的库列表（名称、路径、警告、优化）。界面现在是用 FileService 按 `manifest.rs::libraries` 的规则自己扫描一级子目录，两边规则改动时需要同步。
4. 打包前沿用 integration 的请求 1（`build-native` 重新暂存 `resources/bin` 中的侧车）。否则发行包里的侧车没有观测、RTT、组件和 `cliStatus` 这些方法，界面只会显示方法不可用的报错。
5. `cliStatus` 在 `~/.local/bin` 不在 PATH 中时，给出的目标是 `/usr/local/bin`。从 GUI 往系统目录建链接可能没有权限，界面失败时会给出手动执行的命令。建议 cli 一侧确认是否应该优先提示把 `~/.local/bin` 加入 PATH。
6. contracts.md 登记：工作台新增的“实时观测”页会在离开页面时关闭会话；打开页面时，如果本工程已有会话，用 `attach:true` 加入。

## 发现的范围外问题
- 底部面板改为宿主模式后，原来的容量条（问题页里的 `problems()`）已经没有地方显示。本 lane 已把它移到“构建与下载”页，`embedded-panel.css` 里残留的 `.nodu-ep` 样式没有人使用。
- 渲染检查的临时工程里，`main.c` 标签显示 4 个 clangd 错误，`HAL_Init` 等标识符下有红色波浪线。浏览器开发态加临时 HOME 下，clangd 似乎没有用上编译数据库，原因未查。
- `serial-panel.test.cjs` 依赖监视器来源选择器的 `aria-label` 为“串口”，所以加入 RTT 后这个标签没有改名。
