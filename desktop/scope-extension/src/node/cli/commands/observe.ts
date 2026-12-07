// SPDX-License-Identifier: MIT
import { promises as fs } from 'fs';
import { dirname, isAbsolute, relative, resolve, sep } from 'path';
import { FRAMEBUFFER_FORMATS, FramebufferFormat, ObserveDataEvent, ValueRow } from '../../../common/nodu-observe';
import { OptionSpec, optionFlag, optionNumber, optionString } from '../args';
import { CommandContext, CommandSpec } from '../command';
import { CliError, EXIT } from '../errors';
import { ObserveWatch } from '../observe';
import {
    listSymbols, MAX_MEMORY_READ, parseUnsigned, readFramebuffer, readMemory, readSymbols, watchExpressions, writeSymbol,
} from '../operations';
import { decodePng, encodePng, PreviewStyle, previewLines, scaleImage } from '../png';
import { emphasis, hex32, hexDump, inlineValue, symbolLines, valueLines, verifiedLines, writeLines } from '../render';

const probeOption: OptionSpec = { name: 'probe', type: 'string', value: '序列号', description: '指定 ST-LINK（多个下载器时）' };
const noVerifyOption: OptionSpec = { name: 'no-verify', type: 'boolean', description: '跳过“板内固件与当前构建是否一致”的比对' };
export const EXPRESSION_NOTES = [
    '表达式：g_count、g_scale.raw、g_buf[3]、p->x（指针最多解引用一层，目标须在 RAM 内）、main.c::s_state（文件内 static）、loop::s_ticks（函数内 static）。',
    '全程不停核：只通过 SWD 读取内存，程序照常运行。',
];

/** Build inputs are every project file outside these directories (an image saved there makes the build stale). */
const OUTSIDE_INPUTS = ['build', '.nodu', '.cache', '.git', '.theia', '.vscode'];

export function insideInputs(projectRoot: string, file: string): boolean {
    const rel = relative(projectRoot, file);
    if (!rel || rel.startsWith('..') || isAbsolute(rel)) return false;
    return !OUTSIDE_INPUTS.includes(rel.split(sep)[0]);
}

function warnUnverified(context: CommandContext, lines: string[]): void {
    if (!lines.length) return;
    if (context.out.json) for (const line of lines) context.out.log(line);
    else context.out.human(lines.map(line => emphasis(line, context.color)));
}

const read: CommandSpec = {
    name: 'read',
    summary: '不停机读取变量；结构体按字段列出',
    usage: '[--probe <序列号>] [--no-verify]',
    positionals: [{ name: '表达式', variadic: true }],
    options: [probeOption, noVerifyOption],
    notes: [...EXPRESSION_NOTES, '未给表达式时读取 nodu.json 的 debug.watch。', '例：nodu read g_scale g_cs.state'],
    async run(context) {
        const project = await context.project();
        const expressions = watchExpressions(project, context.positionals);
        const result = await readSymbols(context, project, expressions, { probe: optionString(context.options, 'probe'), verify: !optionFlag(context.options, 'no-verify') });
        warnUnverified(context, verifiedLines(result.verified, result.warning));
        context.out.human(valueLines(result.values));
        return { result, exitCode: result.values.some(row => row.error) ? EXIT.failure : EXIT.ok };
    },
};

function sampleLine(sample: ObserveDataEvent): string {
    return `t=${(sample.t / 1000).toFixed(2)}s  ${sample.values.map(row => `${row.expression}=${row.error ? `错误(${row.error.code})` : inlineValue(row.value, row.text)}`).join('  ')}`;
}

function clock(): string {
    return new Date().toTimeString().slice(0, 8);
}

const watch: CommandSpec = {
    name: 'watch',
    summary: '不停机持续观测变量，直到 Ctrl-C',
    usage: '[--interval <毫秒>] [--count <次数>] [--duration <毫秒>] [--probe <序列号>] [--no-verify]',
    positionals: [{ name: '表达式', variadic: true }],
    options: [
        { name: 'interval', type: 'integer', value: '毫秒', min: 100, max: 60_000, description: '采样间隔，缺省 500' },
        { name: 'count', type: 'integer', value: '次数', min: 1, description: '采样到这么多次后结束（脚本使用）' },
        { name: 'duration', type: 'integer', value: '毫秒', min: 1, description: '到时自动结束（脚本使用）' },
        probeOption, noVerifyOption,
    ],
    notes: [...EXPRESSION_NOTES, '--json 时每次采样输出一行 observe.data 事件。烧写、识别或复位期间观测自动暂停，结束后恢复。',
        '另一窗口（如 Nodu 界面）已在观测这块开发板时，改为按间隔读取，不改变那边的观测内容。', '例：nodu watch g_scale.raw g_cs --interval 200'],
    async run(context) {
        const project = await context.project();
        const expressions = watchExpressions(project, context.positionals);
        const intervalMs = optionNumber(context.options, 'interval') ?? 500;
        const count = optionNumber(context.options, 'count'), duration = optionNumber(context.options, 'duration');
        const watcher = new ObserveWatch(context, project);
        const tty = !context.out.json && context.io.tty.stdout;
        let samples = 0, drawn = 0, state = 'running', ended = false;
        let last: ValueRow[] | undefined;
        let failure: CliError | undefined;
        let release!: () => void;
        const finished = new Promise<void>(done => { release = done; });
        const finish = (): void => { ended = true; release(); };
        const note = (text: string): void => { context.out.log(text); drawn = 0; };
        watcher.onData(sample => {
            if (ended) return;
            samples++;
            last = sample.values;
            if (context.out.json) context.out.event('observe.data', sample);
            else if (tty) {
                const lines = [`${clock()}  第 ${sample.seq} 次  t=${(sample.t / 1000).toFixed(1)} s  每 ${intervalMs} ms${state === 'suspended' ? '  （已暂停）' : ''}  Ctrl-C 结束`,
                    ...valueLines(sample.values, { meta: false })];
                context.out.raw(`${drawn ? `\x1b[${drawn}F\x1b[J` : ''}${lines.join('\n')}\n`);
                drawn = lines.length;
            } else context.out.human(sampleLine(sample));
            if (count && samples >= count) finish();
        });
        watcher.onState(change => {
            if (ended) return;
            state = change.state;
            if (context.out.json) context.out.event('observe.state', change);
            if (change.state === 'closed') {
                failure = new CliError(change.code || 'observeClosed', `观测会话已结束${change.reason ? `：${change.reason}` : '。'}`);
                finish();
            } else if (!context.out.json) note(change.state === 'suspended' ? `观测已暂停${change.reason ? `：${change.reason}` : '（下载器被烧写、识别或复位占用）'}` : '观测已恢复。');
        });
        const snapshot = await watcher.open({ expressions, intervalMs, probe: optionString(context.options, 'probe'), verify: !optionFlag(context.options, 'no-verify') });
        const stopInterrupt = context.onInterrupt(finish);
        const timer = duration ? setTimeout(finish, duration) : undefined;
        try {
            warnUnverified(context, verifiedLines(snapshot.verified));
            note(snapshot.polling
                ? `另一窗口正在观测这块开发板：改为每 ${intervalMs} ms 读取一次这 ${expressions.length} 个表达式，不影响它的观测，程序不停止。Ctrl-C 结束。`
                : `正在观测 ${expressions.length} 个表达式，每 ${snapshot.intervalMs || intervalMs} ms 采样一次${snapshot.shared ? '（与其他应用共享观测会话）' : ''}，程序不停止。Ctrl-C 结束。`);
            await finished;
        } finally {
            clearTimeout(timer);
            stopInterrupt();
            await watcher.close();
        }
        if (failure) throw failure;
        if (!context.out.json) context.out.log(`已结束观测：共 ${samples} 次采样。`);
        return { result: { session: snapshot.session, expressions, intervalMs: snapshot.intervalMs || intervalMs, verified: snapshot.verified, samples, last: last ?? null,
            ...(snapshot.polling ? { polling: true } : {}) } };
    },
};

const write: CommandSpec = {
    name: 'write',
    summary: '不停机写入 RAM 中的标量或枚举变量，并读回',
    usage: '[--probe <序列号>]',
    positionals: [{ name: '表达式', required: true }, { name: '值', required: true }],
    options: [probeOption],
    notes: [
        '只能写芯片 RAM 中的整数、浮点、布尔、枚举（含位域）；指针、数组、结构体整体不能写。工程须已信任。',
        '值的写法：12、-3、0x1F、0b101、2.5、true、枚举名。',
        '例：nodu write g_scale.offset -12',
    ],
    async run(context) {
        const project = await context.project();
        const [expression, value] = context.positionals;
        const result = await writeSymbol(context, project, expression, value, optionString(context.options, 'probe'));
        context.out.human(writeLines(result));
        return { result };
    },
};

const mem: CommandSpec = {
    name: 'mem',
    summary: '不停机读取一段内存（十六进制转储）',
    usage: '[--probe <序列号>]',
    positionals: [{ name: '地址', required: true }, { name: '长度', required: true }],
    options: [probeOption],
    notes: [`地址与长度可写十进制或 0x 十六进制；一次最多 ${MAX_MEMORY_READ} 字节。只读芯片 RAM 与 Flash，外设寄存器不读（读取可能清掉状态位）。`, '例：nodu mem 0x20000000 64'],
    async run(context) {
        const [rawAddress, rawLength] = context.positionals;
        const address = parseUnsigned(rawAddress), length = parseUnsigned(rawLength);
        if (address === undefined) throw new CliError('usage', `地址 ${JSON.stringify(rawAddress)} 无效：写成 0x20000000 或十进制。`);
        if (length === undefined || length < 1 || length > MAX_MEMORY_READ) throw new CliError('usage', `长度须在 1–${MAX_MEMORY_READ} 字节之间。`);
        if (address + length > 0x1_0000_0000) throw new CliError('usage', '读取范围超出 32 位地址空间。');
        const project = await context.project();
        const result = await readMemory(context, project, address, length, optionString(context.options, 'probe'));
        context.out.human(hexDump(result.address, Buffer.from(result.data, 'base64')));
        return { result };
    },
};

const symbols: CommandSpec = {
    name: 'symbols',
    summary: '列出当前构建中的变量（离线读取 ELF，不访问设备）',
    usage: '[--limit <数量>]',
    positionals: [{ name: '查询' }],
    options: [{ name: 'limit', type: 'integer', value: '数量', min: 1, max: 10_000, description: '最多列出的变量数' }],
    notes: ['“表达式”一列是 read / watch / write 可直接使用的写法。', '例：nodu symbols scale'],
    async run(context) {
        const project = await context.project();
        const limit = optionNumber(context.options, 'limit');
        const result = await listSymbols(context, project, context.positionals[0], limit);
        context.out.human(symbolLines(result, limit));
        return { result };
    },
};

const fb: CommandSpec = {
    name: 'fb',
    summary: '不停机读取显存并转成图片；未给 -o 时在终端预览',
    usage: '[-o <文件.png>] [--scale <倍数>] [--style braille|blocks|color] [--symbol <变量> --width <宽> --height <高> --format <格式>]',
    positionals: [{ name: '名称' }],
    options: [
        { name: 'output', short: 'o', type: 'string', value: '文件.png', description: '保存为 PNG' },
        { name: 'scale', type: 'integer', value: '倍数', min: 1, max: 16, description: '保存时放大（最近邻），缺省 1' },
        { name: 'style', type: 'string', choices: ['braille', 'blocks', 'color'], description: '终端预览方式；彩色屏缺省 color，单色屏缺省 braille' },
        { name: 'symbol', type: 'string', value: '变量', description: '不用 nodu.json 配置，直接指定显存变量（数组或指向 RAM 的指针）' },
        { name: 'width', type: 'integer', min: 1, max: 1024, description: '宽（像素）' },
        { name: 'height', type: 'integer', min: 1, max: 1024, description: '高（像素）' },
        { name: 'format', type: 'string', choices: FRAMEBUFFER_FORMATS, description: '显存格式' },
        probeOption,
    ],
    notes: [
        '名称取自 nodu.json 的 debug.framebuffers；只配置了一块时可省略。',
        '格式：ssd1306（页优先 buf[x + page*width]）、ssd1306-col（列优先 GRAM[x][page]）、mono-hmsb（行优先、高位在左）、rgb565、rgb565-be。',
        '例：nodu fb oled -o oled.png --scale 4',
    ],
    async run(context) {
        const project = await context.project();
        const output = optionString(context.options, 'output');
        const scale = optionNumber(context.options, 'scale') ?? 1;
        const frame = await readFramebuffer(context, project, {
            name: context.positionals[0], symbol: optionString(context.options, 'symbol'), width: optionNumber(context.options, 'width'),
            height: optionNumber(context.options, 'height'), format: optionString(context.options, 'format') as FramebufferFormat | undefined,
            probe: optionString(context.options, 'probe'),
        });
        const png = Buffer.from(frame.png, 'base64');
        const describe = `${frame.name}  ${frame.width}×${frame.height}  ${frame.format}  @${hex32(frame.address)}  sha256 ${frame.sha256.slice(0, 12)}`;
        if (output) {
            const file = resolve(context.io.cwd, output);
            await fs.mkdir(dirname(file), { recursive: true });
            await fs.writeFile(file, scale > 1 ? encodePng(scaleImage(decodePng(png), scale)) : png);
            context.out.human([`已保存 ${file}（${frame.width * scale}×${frame.height * scale}${scale > 1 ? `，放大 ${scale} 倍` : ''}）`, describe]);
            if (insideInputs(project.path, file)) context.out.log(`提示：图片保存在工程目录中，会被当作源码修改（当前产物随之过期，观测与 flash --no-build 需要重新编译）。可保存到 build/ 下或工程之外。`);
            return { result: { ...frame, file, scale } };
        }
        if (!context.out.json) {
            const colorFormat = frame.format.startsWith('rgb');
            const style = (optionString(context.options, 'style') as PreviewStyle | undefined) ?? (colorFormat && context.color ? 'color' : 'braille');
            context.out.human([...previewLines(decodePng(png), style, Math.max(16, (context.io.columns ?? 80) - 1)), describe]);
        }
        return { result: frame };
    },
};

export const observeCommands: readonly CommandSpec[] = [read, watch, write, mem, symbols, fb];
