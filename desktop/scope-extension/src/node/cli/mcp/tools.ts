// SPDX-License-Identifier: MIT
import type { BuildResult, ProjectStatus } from '../../../common/nodu-embedded-protocol';
import { FRAMEBUFFER_FORMATS, FramebufferFormat, TestResult } from '../../../common/nodu-observe';
import { Session } from '../backend';
import { CliError } from '../errors';
import {
    BAUD_RATES, buildProject, debugSnapshot, ENCODINGS, flashProject, identifyChip, LINE_ENDINGS, LineEnding, listPorts, listProbes, listSymbols,
    MAX_EXPRESSIONS, MAX_MEMORY_READ, MonitorEncoding, MonitorSession, parseUnsigned, PRESETS, readFramebuffer, readMemory, readSymbols, resetChip,
    RTT_CHANNEL_MAX, runTests, sizeReport, watchExpressions, writeSymbol,
} from '../operations';
import { decodePng, encodePng, previewLines, scaleImage } from '../png';
import { hex32 } from '../render';
import { ObjectSchema, PropertySchema } from './schema';
import { markBuild, MarkedBuildResult, markIdentity, markMonitorRead, markReadSymbols, markTest, UNTRUSTED_NOTE, untrustedEnvelope } from './untrusted';

export { UNTRUSTED_NOTE } from './untrusted';

export interface MonitorRequest { source?: 'serial' | 'rtt'; port?: string; baud?: number; encoding?: string; channel?: number; probe?: string }

/** Keeps one serial and one RTT subscription for the lifetime of the MCP server. */
export interface MonitorHost {
    ensure(project: ProjectStatus | undefined, requested: MonitorRequest, waitMs?: number): Promise<{ monitor: MonitorSession; opened: boolean }>;
}

export interface ImageBlock { type: 'image'; data: string; mimeType: string }

/** A tool result with extra content blocks after the JSON text block (e.g. an image). */
export class ToolOutput {
    constructor(readonly value: Record<string, unknown>, readonly blocks: readonly ImageBlock[] = []) { }
}

export interface ToolContext extends Session {
    /** Allow-listed and trusted; present when the tool declares a project. */
    project?: ProjectStatus;
    monitors: MonitorHost;
    /** Set only when `nodu mcp` was started with both `--allow-device-write` and `--confirm-compatible`. */
    readonly confirmCompatible: boolean;
}

export interface ToolSpec {
    name: string;
    title: string;
    description: string;
    /** `required`: allow-listed and trusted project; `optional`: checked the same way when given or defaulted. */
    project: 'required' | 'optional' | 'none';
    /** Registered only with `--allow-device-write`. */
    deviceWrite?: boolean;
    properties?: Record<string, PropertySchema>;
    required?: readonly string[];
    annotations?: { readOnlyHint?: boolean; destructiveHint?: boolean; idempotentHint?: boolean; openWorldHint?: boolean };
    run(context: ToolContext, args: Record<string, unknown>): Promise<unknown>;
}

export const PROJECT_PROPERTY: PropertySchema = { type: 'string', description: '工程目录，须是 nodu mcp 允许的工程；只有一个允许工程时可省略。' };

export function inputSchema(tool: ToolSpec): ObjectSchema {
    const properties: Record<string, PropertySchema> = { ...(tool.project === 'none' ? {} : { project: PROJECT_PROPERTY }), ...tool.properties };
    return { type: 'object', properties, ...(tool.required?.length ? { required: tool.required } : {}), additionalProperties: false };
}

const probeProperty: PropertySchema = { type: 'string', description: 'ST-LINK 序列号（多个下载器时）' };
const serialProperties: Record<string, PropertySchema> = {
    source: { type: 'string', enum: ['serial', 'rtt'], description: 'serial：串口（缺省）；rtt：经 ST-LINK 的 SEGGER RTT 通道（不停核，固件需包含 RTT 组件，需要工程）' },
    port: { type: 'string', description: '串口路径（有工程时只允许工程设置的串口或 rtt:<通道>，没有工程时只允许唯一检测到的串口；其他串口需在启动 nodu mcp 时传 --port）' },
    baud: { type: 'integer', description: `波特率：${BAUD_RATES.join(' / ')}（仅 serial）`, minimum: Math.min(...BAUD_RATES), maximum: Math.max(...BAUD_RATES) },
    channel: { type: 'integer', minimum: 0, maximum: RTT_CHANNEL_MAX, description: 'RTT 通道，缺省 0（仅 rtt）' },
    probe: { type: 'string', description: 'RTT 使用的 ST-LINK 序列号（仅 rtt，多个下载器时）' },
    encoding: { type: 'string', enum: ENCODINGS, description: '文本编码' },
};

function monitorRequest(context: ToolContext, args: Record<string, unknown>): MonitorRequest {
    let source: 'serial' | 'rtt' = args.source === 'rtt' ? 'rtt' : 'serial';
    let port = args.port as string | undefined;
    let channel = args.channel as number | undefined;
    if (args.source === undefined && typeof port === 'string' && port.startsWith('rtt:')) {
        const match = /^rtt:(\d+)$/.exec(port);
        const parsed = match ? Number(match[1]) : NaN;
        if (!Number.isInteger(parsed) || parsed < 0 || parsed > RTT_CHANNEL_MAX) {
            throw new CliError('badArguments', `RTT 端口须为 rtt:0 至 rtt:${RTT_CHANNEL_MAX}。`);
        }
        if (args.baud !== undefined) throw new CliError('badArguments', 'RTT 不使用 baud。');
        if (channel !== undefined && channel !== parsed) throw new CliError('badArguments', 'port 中的 RTT 通道与 channel 不一致。');
        source = 'rtt';
        channel = parsed;
        port = undefined;
    }
    if (source === 'rtt') {
        if (port !== undefined || args.baud !== undefined) throw new CliError('badArguments', 'source 为 rtt 时不使用 port 与 baud。');
        if (!context.project) throw new CliError('projectRequired', 'RTT 需要工程：控制块地址取自当前构建的程序。');
    } else if (channel !== undefined || args.probe !== undefined) throw new CliError('badArguments', 'channel 与 probe 只用于 source: rtt。');
    return { source, port, baud: args.baud as number | undefined, encoding: args.encoding as string | undefined,
        channel, probe: args.probe as string | undefined };
}

const EXPRESSION_SYNTAX = '表达式语法：g_count、g_scale.raw、g_buf[3]、p->x（指针最多解引用一层，目标须在 RAM 内）、main.c::s_state（文件内 static）、loop::s_ticks（函数内 static）；不支持函数调用与算术。';
const NON_HALTING = '经 ST-LINK 不停机访问：OpenOCD 只做内存读写，CPU 不暂停、程序照常运行；烧写或停核调试进行时返回 deviceBusy / debugBusy。';

/** Bounded test result for model context: case output and tool output are capped and marked untrusted. */
export function compactTest(result: TestResult): TestResult & { untrusted: true; note: string } {
    return markTest(result);
}

/** Address as a number or a decimal / `0x` string. */
function addressArgument(value: unknown): number {
    const address = typeof value === 'number' ? (Number.isInteger(value) && value >= 0 && value <= 0xffff_ffff ? value : undefined) : parseUnsigned(String(value));
    if (address === undefined) throw new CliError('badArguments', 'address 须是 32 位无符号整数，或 "0x20000000" 这样的十六进制字符串。');
    return address;
}

function requireProject(context: ToolContext): ProjectStatus {
    if (!context.project) throw new CliError('projectRequired', '需要工程。');
    return context.project;
}

/** Bounded build result for model context: diagnostics capped and raw tool/hook outputs marked untrusted. */
export function compactBuild(result: BuildResult): MarkedBuildResult {
    return markBuild(result);
}

function decode(bytes: Buffer, encoding: MonitorEncoding): string { return new TextDecoder(encoding).decode(bytes); }

export const TOOLS: ToolSpec[] = [
    {
        name: 'nodu_status', title: '工程状态', project: 'required',
        description: '读取工程状态：芯片、板卡、构建档位、信任、当前产物与容量、工具包。',
        annotations: { readOnlyHint: true, openWorldHint: false },
        run: async context => requireProject(context),
    },
    {
        name: 'nodu_debug_context', title: '硬件调试上下文快照', project: 'required',
        description: '读取统一硬件调试上下文快照：目标芯片与内存域摘要、构建产物新鲜度（fresh / stale / no_build）、当前探针模式（idle / non_halting_observe / halting_exclusive）、监视会话状态及 C99 源码语法树健康度（tree-sitter-c 离线扫描）。不写设备、不停核；返回内容标注 untrusted。',
        properties: {
            sourceSubdir: { type: 'string', maxLength: 200, description: '可选：只扫描工程内指定相对子目录的 C 源码（缺省扫描整个工程源码树）' },
        },
        annotations: { readOnlyHint: true, openWorldHint: false },
        run: async (context, args) => {
            const snapshot = await debugSnapshot(context, requireProject(context), {
                sourceSubdir: args.sourceSubdir as string | undefined,
            });
            return { ...untrustedEnvelope(snapshot), untrusted: true as const };
        },
    },
    {
        name: 'nodu_build', title: '编译工程', project: 'required',
        description: '编译工程，与 Nodu 界面同一入口（Keil 兼容检查、钩子、字模），返回错误与警告、诊断、容量占用。注意：编译会运行工程中的 CMake 脚本与构建钩子；工具与钩子原始输出标注 untrusted。',
        properties: {
            clean: { type: 'boolean', description: '清除后完整编译' },
            preset: { type: 'string', enum: PRESETS, description: '切换并保存构建档位后编译' },
            size: { type: 'boolean', description: '附带体积报告' },
        },
        annotations: { readOnlyHint: false, destructiveHint: false, openWorldHint: false },
        run: async (context, args) => compactBuild(await buildProject(context, requireProject(context), {
            clean: args.clean === true, preset: args.preset as string | undefined, size: args.size === true })),
    },
    {
        name: 'nodu_probes', title: '下载器列表', project: 'none',
        description: '列出已连接的 ST-LINK 等下载器（只读 USB 枚举；设备字符串标注 untrusted）。',
        annotations: { readOnlyHint: true, openWorldHint: false },
        run: async context => untrustedEnvelope({ probes: await listProbes(context) }),
    },
    {
        name: 'nodu_ports', title: '串口列表', project: 'none',
        description: '列出串口（设备描述标注 untrusted）。',
        annotations: { readOnlyHint: true, openWorldHint: false },
        run: async context => untrustedEnvelope({ ports: await listPorts(context) }),
    },
    {
        name: 'nodu_identify', title: '识别芯片', project: 'required',
        description: '通过 ST-LINK 读取芯片 ID、Flash 容量、UID，并与工程芯片比对；来自设备的下载器文本标注 untrusted。',
        properties: { probe: probeProperty },
        annotations: { readOnlyHint: true, openWorldHint: false },
        run: async (context, args) => untrustedEnvelope(markIdentity(await identifyChip(context, requireProject(context), args.probe as string | undefined))),
    },
    {
        name: 'nodu_size', title: '体积报告', project: 'required',
        description: '读取最近一次成功编译的体积报告：Flash/RAM 占用（含 Flash 末尾保留区）、各段、最大符号（所在文件）、按文件与按库汇总。'
            + '离线读取 ELF 与 map，不编译、不访问设备；没有成功编译时返回 noBuild（先调用 nodu_build）。源码改过后报告对应上一次成功编译（nodu_status 的 buildStale）。返回 JSON 对象。',
        properties: {
            top: { type: 'integer', minimum: 1, maximum: 200, description: '最大符号与文件各列出多少项，缺省 20' },
            bundle: { type: 'string', minLength: 64, maxLength: 64, description: '产物编号（SHA-256）；缺省为当前产物' },
        },
        annotations: { readOnlyHint: true, openWorldHint: false },
        run: async (context, args) => sizeReport(context, requireProject(context), { top: args.top as number | undefined, bundle: args.bundle as string | undefined }),
    },
    {
        name: 'nodu_list_symbols', title: '变量列表', project: 'required',
        description: '离线列出当前构建 ELF 中的静态存储变量（全局、文件内 static、函数内 static）：地址、大小、类型、所在文件与段。'
            + '每行的 expression 是 nodu_read_symbols / nodu_write_symbol 可直接使用的无歧义写法。用于在读取前确认变量名。不访问设备；返回 {bundle, symbols:[…]}。',
        properties: {
            query: { type: 'string', maxLength: 200, description: '名称片段（不区分大小写）；省略时列出全部' },
            limit: { type: 'integer', minimum: 1, maximum: 1000, description: '最多返回的行数，缺省 100' },
        },
        annotations: { readOnlyHint: true, openWorldHint: false },
        run: async (context, args) => listSymbols(context, requireProject(context), args.query as string | undefined, (args.limit as number | undefined) ?? 100),
    },
    {
        name: 'nodu_read_symbols', title: '读取变量', project: 'required',
        description: `按 ELF 调试信息读取变量当前值。${NON_HALTING}`
            + '值的形态：整数与浮点为数字（超出 ±2^53 的 64 位整数为十进制字符串），布尔为 true/false，枚举为 {enum, value}，指针为 "0x…" 字符串，数组为数组（char[] 另附 text: {untrusted: true, text}），结构体为按成员的对象。'
            + `${EXPRESSION_SYNTAX} expressions 省略时读取 nodu.json 的 debug.watch。单个表达式失败只在该项带 error。`
            + 'verified=false 表示板内固件与当前构建不一致（数值可能不对应真实变量，应先让用户烧写当前构建）。返回 {bundle, verified, values:[…]}，标注 untrusted。',
        properties: {
            expressions: { type: 'array', items: { type: 'string', minLength: 1, maxLength: 256 }, minItems: 1, maxItems: MAX_EXPRESSIONS, description: `要读取的表达式，最多 ${MAX_EXPRESSIONS} 个` },
            verify: { type: 'boolean', description: 'false 跳过板内固件与当前构建的比对' },
            probe: probeProperty,
        },
        annotations: { readOnlyHint: true, openWorldHint: false },
        run: async (context, args) => {
            const project = requireProject(context);
            const result = await readSymbols(context, project, watchExpressions(project, (args.expressions as string[] | undefined) ?? [], '在 expressions 中给出变量'),
                { probe: args.probe as string | undefined, verify: args.verify as boolean | undefined });
            const warning = result.verified === false && !result.warning ? '板内固件与当前构建不一致，数值可能不对应真实变量。' : result.warning;
            return markReadSymbols(result, warning);
        },
    },
    {
        name: 'nodu_read_memory', title: '读取内存', project: 'required',
        description: `读取一段内存原始字节（只允许芯片 RAM 与 Flash；外设寄存器不读，因为读取可能清掉状态位）。${NON_HALTING}`
            + `length 最多 ${MAX_MEMORY_READ}。按变量读取请用 nodu_read_symbols。返回 {address, addressHex, length, data(base64), hex}，标注 untrusted。`,
        properties: {
            address: { type: ['string', 'integer'], description: '起始地址：整数或 "0x20000000" 形式的字符串' },
            length: { type: 'integer', minimum: 1, maximum: MAX_MEMORY_READ, description: '字节数' },
            probe: probeProperty,
        },
        required: ['address', 'length'],
        annotations: { readOnlyHint: true, openWorldHint: false },
        run: async (context, args) => {
            const address = addressArgument(args.address);
            const result = await readMemory(context, requireProject(context), address, args.length as number, args.probe as string | undefined);
            const bytes = Buffer.from(result.data, 'base64');
            return untrustedEnvelope({
                address: result.address, addressHex: hex32(result.address), length: bytes.length,
                data: result.data, hex: Array.from(bytes, byte => byte.toString(16).padStart(2, '0')).join(' '), halted: false,
            });
        },
    },
    {
        name: 'nodu_framebuffer', title: '显存镜像', project: 'required',
        description: `读取显示屏的显存（OLED/LCD 帧缓冲变量）并返回 PNG 图像内容块，外加 JSON 元数据 {name, width, height, format, address, sha256, image}。${NON_HALTING}`
            + 'name 取自 nodu.json 的 debug.framebuffers（只配置一块时可省略）；也可用 symbol + width + height + format 直接指定。'
            + '格式：ssd1306（页优先 buf[x + page*width]）、ssd1306-col（列优先 GRAM[x][page]）、mono-hmsb（行优先、高位在左）、rgb565、rgb565-be。'
            + 'scale 放大图像便于辨认小屏文字，缺省自动放大到约 512 像素宽；单色小屏另附字符画 preview。sha256 不变表示画面未变。画面内容标注 untrusted。',
        properties: {
            name: { type: 'string', maxLength: 64, description: 'debug.framebuffers 中的名称' },
            symbol: { type: 'string', maxLength: 256, description: '直接指定显存变量（数组或指向 RAM 的指针），与 width/height/format 一起使用' },
            width: { type: 'integer', minimum: 1, maximum: 1024, description: '宽（像素）' },
            height: { type: 'integer', minimum: 1, maximum: 1024, description: '高（像素）' },
            format: { type: 'string', enum: FRAMEBUFFER_FORMATS, description: '显存格式' },
            scale: { type: 'integer', minimum: 1, maximum: 8, description: '图像放大倍数（最近邻）' },
            probe: probeProperty,
        },
        annotations: { readOnlyHint: true, openWorldHint: false },
        run: async (context, args) => {
            if (args.symbol !== undefined && args.name !== undefined) throw new CliError('badArguments', 'name 与 symbol 只能给一个。');
            const frame = await readFramebuffer(context, requireProject(context), {
                name: args.name as string | undefined, symbol: args.symbol as string | undefined, width: args.width as number | undefined,
                height: args.height as number | undefined, format: args.format as FramebufferFormat | undefined, probe: args.probe as string | undefined,
            });
            const png = Buffer.from(frame.png, 'base64');
            const decoded = decodePng(png);
            const scale = (args.scale as number | undefined) ?? Math.max(1, Math.min(8, Math.floor(512 / frame.width)));
            const image = scale > 1 ? encodePng(scaleImage(decoded, scale)) : png;
            const mono = !frame.format.startsWith('rgb');
            return new ToolOutput(untrustedEnvelope({
                name: frame.name, width: frame.width, height: frame.height, format: frame.format,
                address: frame.address, addressHex: hex32(frame.address), sha256: frame.sha256,
                image: { mimeType: 'image/png', width: frame.width * scale, height: frame.height * scale, scale, bytes: image.length },
                ...(mono && frame.width <= 256 && frame.height <= 128 ? { preview: previewLines(decoded, 'braille', 64).join('\n') } : {}),
            }), [{ type: 'image', data: image.toString('base64'), mimeType: 'image/png' }]);
        },
    },
    {
        name: 'nodu_test', title: '主机单元测试', project: 'required',
        description: '在电脑上编译并运行工程 tests/ 中的主机单元测试（host-test 组件；可用时启用 ASan/UBSan）。不访问设备、不烧写；与编译共用队列。'
            + '返回 {ok, total, passed, failed, cases:[{name, ok, ms, output, failures:[{file, line, message}], crashed}], sanitizers}，输出标注 untrusted。'
            + '无法运行时 ok=false，unavailable.code 说明原因：noTests（没有 tests/，可建议用户在 Nodu 中添加 host-test 组件或运行 nodu component add host-test --apply）、noHostCompiler、configureFailed。',
        properties: {
            filter: { type: 'string', maxLength: 200, description: '只运行名称包含该片段的用例' },
            timeoutSec: { type: 'integer', minimum: 1, maximum: 600, description: '运行用例的时限（秒），缺省 120；超时返回 testTimeout' },
        },
        annotations: { readOnlyHint: false, destructiveHint: false, idempotentHint: true, openWorldHint: false },
        run: async (context, args) => compactTest(await runTests(context, requireProject(context), args.filter as string | undefined, args.timeoutSec as number | undefined)),
    },
    {
        name: 'nodu_monitor_read', title: '读取串口或 RTT 输出', project: 'optional',
        description: '读取串口或 RTT 通道最近一段输出（有界）。首次调用会连接并等待 waitMs；之后用返回的 cursor 增量读取。与 Nodu 界面同时监视时共享接收。'
            + '有工程时串口只允许工程设置中的串口或 rtt:<通道>（source: rtt）；没有工程时只允许唯一检测到的那个串口，否则需要用户在启动 nodu mcp 时给出 --port。'
            + 'source: rtt 经 ST-LINK 读取 SEGGER RTT（不停核、不占串口；需要工程，固件需包含 RTT 控制块，否则返回 rttNotFound）。输出文本标注 untrusted。',
        properties: {
            ...serialProperties,
            waitMs: { type: 'integer', minimum: 0, maximum: 10_000, description: '返回前等待新数据的时间，缺省 1000' },
            maxBytes: { type: 'integer', minimum: 64, maximum: 65_536, description: '最多返回的字节数，缺省 8192' },
            cursor: { type: 'integer', minimum: 0, description: '上次返回的 cursor；省略时返回最近的输出' },
        },
        annotations: { readOnlyHint: true, openWorldHint: false },
        run: async (context, args) => {
            const waitMs = typeof args.waitMs === 'number' ? args.waitMs : 1000;
            const { monitor } = await context.monitors.ensure(context.project, monitorRequest(context, args), waitMs);
            const before = monitor.end;
            if (waitMs > 0 && (args.cursor === undefined || monitor.end <= Number(args.cursor))) {
                await new Promise<void>(resolve => {
                    const timer = setTimeout(done, waitMs);
                    const stop = monitor.onData(() => { if (args.cursor !== undefined) done(); });
                    const abort = (): void => done();
                    context.signal.addEventListener('abort', abort, { once: true });
                    function done(): void { clearTimeout(timer); stop(); context.signal.removeEventListener('abort', abort); resolve(); }
                });
            }
            const chunk = monitor.read(typeof args.cursor === 'number' ? args.cursor : undefined, typeof args.maxBytes === 'number' ? args.maxBytes : 8192);
            return markMonitorRead({
                source: monitor.isRtt ? 'rtt' : 'serial', port: monitor.target.port,
                ...(monitor.target.rtt ? { channel: monitor.target.rtt.channel } : { baud: monitor.target.baud }), encoding: monitor.target.encoding,
                state: monitor.state, canWrite: monitor.canWrite, text: decode(chunk.bytes, monitor.target.encoding), bytes: chunk.bytes.length,
                from: chunk.from, cursor: chunk.next, gap: chunk.gap, truncated: chunk.truncated, receivedDuringWait: monitor.end - before,
            });
        },
    },
    {
        name: 'nodu_flash', title: '烧写', project: 'required', deviceWrite: true,
        description: '烧写工程产物到芯片（缺省在产物缺失或过期时先编译；编译会运行工程中的 CMake 脚本与构建钩子）。首次烧写某块芯片前自动备份整片 Flash。'
            + '兼容芯片不接受模型确认：工程标记为兼容芯片时，须由用户在启动参数中以 nodu mcp --allow-device-write --confirm-compatible 启动才可烧写。',
        properties: {
            build: { type: 'string', enum: ['auto', 'always', 'never'], description: 'auto：需要时编译；always：先编译；never：只烧写现有产物' },
            probe: probeProperty,
            method: { type: 'string', enum: ['stlink', 'uart'], description: '下载方式；缺省用工程设置' },
            port: { type: 'string', description: '串口下载使用的 USB 转串口' },
        },
        annotations: { readOnlyHint: false, destructiveHint: true, idempotentHint: false, openWorldHint: false },
        run: async (context, args) => {
            const outcome = await flashProject(context, requireProject(context), {
                build: (args.build as 'auto' | 'always' | 'never' | undefined) ?? 'auto', probe: args.probe as string | undefined,
                method: args.method as 'stlink' | 'uart' | undefined, port: args.port as string | undefined,
                compatibleConfirmed: context.confirmCompatible,
                confirmHint: '请由用户确认具体型号后，以 nodu mcp --allow-device-write --confirm-compatible 启动后再试。',
            });
            return {
                ...outcome,
                build: outcome.build ? compactBuild(outcome.build) : null,
                flash: outcome.flash ? { ...outcome.flash, identity: markIdentity(outcome.flash.identity) } : null,
            };
        },
    },
    {
        name: 'nodu_reset', title: '复位芯片', project: 'required', deviceWrite: true,
        description: '通过 ST-LINK 复位芯片。',
        properties: { probe: probeProperty },
        annotations: { readOnlyHint: false, destructiveHint: true, idempotentHint: false, openWorldHint: false },
        run: async (context, args) => resetChip(context, requireProject(context), args.probe as string | undefined),
    },
    {
        name: 'nodu_write_symbol', title: '写入变量', project: 'required', deviceWrite: true,
        description: `写入 RAM 中的一个标量变量（整数、浮点、布尔、枚举、位域）并读回。${NON_HALTING}`
            + '只允许芯片 RAM；指针、数组、结构体整体不能写；工程须已信任。value 可为数字、布尔或字符串（"-12"、"0x1F"、"0b101"、"2.5"、枚举名）。'
            + `会直接改变正在运行的程序的状态，只在用户明确要求时使用。${EXPRESSION_SYNTAX} 返回 {expression, address, previous, written}（written 为写后读回值）。`,
        properties: {
            expression: { type: 'string', minLength: 1, maxLength: 256, description: '目标变量表达式，如 g_scale.offset' },
            value: { type: ['string', 'number', 'boolean'], description: '要写入的值' },
            probe: probeProperty,
        },
        required: ['expression', 'value'],
        annotations: { readOnlyHint: false, destructiveHint: true, idempotentHint: true, openWorldHint: false },
        run: async (context, args) => writeSymbol(context, requireProject(context), String(args.expression), args.value, args.probe as string | undefined),
    },
    {
        name: 'nodu_monitor_write', title: '串口或 RTT 发送', project: 'optional', deviceWrite: true,
        description: '向串口或 RTT 下行通道发送一行文本（串口范围受工程设置或启动参数 --port 约束）。串口由 Nodu 界面控制发送时，需要 takeControl 接管（RTT 不需要）。',
        properties: {
            ...serialProperties,
            text: { type: 'string', maxLength: 65_536, description: '要发送的文本' },
            eol: { type: 'string', enum: Object.keys(LINE_ENDINGS), description: '追加的行尾，缺省 lf' },
            takeControl: { type: 'boolean', description: '从其他应用接管发送权' },
        },
        required: ['text'],
        annotations: { readOnlyHint: false, destructiveHint: false, idempotentHint: false, openWorldHint: false },
        run: async (context, args) => {
            const { monitor } = await context.monitors.ensure(context.project, monitorRequest(context, args), 0);
            if (!monitor.canWrite) {
                if (args.takeControl !== true) throw new CliError('readOnly', '串口发送由另一应用控制；需要时设置 takeControl: true 接管。');
                await monitor.takeControl();
            }
            const written = await monitor.write(String(args.text) + LINE_ENDINGS[((args.eol as string | undefined) ?? 'lf') as LineEnding]);
            return { source: monitor.isRtt ? 'rtt' : 'serial', port: monitor.target.port, sent: written.sent, cursor: monitor.end };
        },
    },
];
