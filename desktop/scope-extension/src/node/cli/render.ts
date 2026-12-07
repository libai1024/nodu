// SPDX-License-Identifier: MIT
// People-facing rendering of observation, size, upgrade, component, font and
// host-test results. JSON mode prints the raw results instead.
import type {
    AddComponentResult, ComponentInfo, FontOutcome, ListSymbolsResult, SizeReport, TestResult, UpgradeResult,
    ValueRow, Verified, WatchValue, WriteSymbolResult,
} from '../../common/nodu-observe';
import { displayWidth, padDisplay } from './args';
import { formatBytes, formatMs } from './output';

export const hex32 = (value: number): string => `0x${(value >>> 0).toString(16).toUpperCase().padStart(8, '0')}`;

/** Terminal emphasis; plain text when colour is off. */
export function emphasis(text: string, color: boolean, tone: 'warn' | 'bad' | 'good' = 'warn'): string {
    if (!color) return text;
    const code = tone === 'warn' ? '1;33' : tone === 'bad' ? '1;31' : '32';
    return `\x1b[${code}m${text}\x1b[0m`;
}

/* ---------- Values ---------- */

type EnumValue = { enum: string | null; value: number | string };
type Fields = { [member: string]: WatchValue };

const isEnum = (value: WatchValue): value is EnumValue =>
    !!value && typeof value === 'object' && !Array.isArray(value) && Object.keys(value).length === 2 && 'enum' in value && 'value' in value;
const isFields = (value: WatchValue): value is Fields => !!value && typeof value === 'object' && !Array.isArray(value) && !isEnum(value);

function scalarText(value: WatchValue): string | undefined {
    if (value === null) return '—';
    if (typeof value === 'number') return String(value);
    if (typeof value === 'string') return value;
    if (typeof value === 'boolean') return value ? 'true' : 'false';
    if (isEnum(value)) return value.enum === null ? `${value.value}（未定义的枚举值）` : `${value.enum} (${value.value})`;
    return undefined;
}

/** One-line form for logs and non-terminal watch output. */
export function inlineValue(value: WatchValue, text?: string): string {
    if (text !== undefined) return JSON.stringify(text);
    const scalar = scalarText(value);
    if (scalar !== undefined) return scalar;
    if (Array.isArray(value)) return `[${value.map(item => inlineValue(item)).join(', ')}]`;
    return `{${Object.entries(value as Fields).map(([key, item]) => `${key}: ${inlineValue(item)}`).join(', ')}}`;
}

const INLINE_LIMIT = 72;
const ARRAY_ROW = 8;

function shortValue(value: WatchValue, text?: string): string | undefined {
    if (text !== undefined) return JSON.stringify(text);
    const scalar = scalarText(value);
    if (scalar !== undefined) return scalar;
    if (Array.isArray(value)) {
        if (!value.length) return '[]';
        if (!value.every(item => scalarText(item) !== undefined)) return undefined;
        const line = `[${value.map(item => scalarText(item)).join(', ')}]`;
        return line.length <= INLINE_LIMIT ? line : undefined;
    }
    return Object.keys(value as Fields).length ? undefined : '{}';
}

function blockLines(value: WatchValue, indent: string): string[] {
    const lines: string[] = [];
    if (Array.isArray(value) && value.every(item => scalarText(item) !== undefined)) {
        const width = String(value.length - 1).length;
        for (let start = 0; start < value.length; start += ARRAY_ROW) {
            lines.push(`${indent}[${String(start).padStart(width)}] ${value.slice(start, start + ARRAY_ROW).map(item => scalarText(item)).join(', ')}`);
        }
        return lines;
    }
    const entries: [string, WatchValue][] = Array.isArray(value) ? value.map((item, index) => [`[${index}]`, item]) : Object.entries(value as Fields);
    const keyWidth = Math.max(0, ...entries.filter(([, item]) => shortValue(item) !== undefined).map(([key]) => displayWidth(key))) + 1;
    for (const [key, item] of entries) {
        const short = shortValue(item);
        if (short !== undefined) lines.push(`${indent}${padDisplay(key, keyWidth)}= ${short}`);
        else lines.push(`${indent}${key}`, ...blockLines(item, indent + '  '));
    }
    return lines;
}

function rowMeta(row: ValueRow): string {
    return [row.type, row.address !== null && row.address !== undefined ? `@${hex32(row.address)}` : undefined,
        row.size !== null && row.size !== undefined ? `${row.size} B` : undefined].filter(Boolean).join('  ');
}

/**
 * Expressions as an aligned list: scalars on one line, structures as
 * indented field lists (`.member = value`), long arrays in rows of eight.
 */
export function valueLines(rows: readonly ValueRow[], options: { meta?: boolean } = {}): string[] {
    const meta = options.meta !== false;
    const width = Math.max(0, ...rows.filter(row => !row.error && shortValue(row.value, row.text) !== undefined).map(row => displayWidth(row.expression))) + 1;
    const lines: string[] = [];
    for (const row of rows) {
        if (row.error) { lines.push(`${row.expression}  错误：${row.error.message}（${row.error.code}）`); continue; }
        const short = shortValue(row.value, row.text);
        const info = meta ? rowMeta(row) : '';
        if (short !== undefined) lines.push(`${padDisplay(row.expression, width)}= ${short}${info ? `    ${info}` : ''}`);
        else lines.push(`${row.expression}${info ? `    ${info}` : ''}`, ...blockLines(row.value, '  '));
    }
    return lines;
}

/** `verified:false` is loud: values are decoded with symbols of a different build. */
export function verifiedLines(verified: Verified | undefined, warning?: string): string[] {
    if (verified === false) return [`警告：板内固件与当前构建不一致，下面的数值按当前构建的符号解析，可能不对应真实变量。${warning ? ` ${warning}` : ''}先烧写当前构建（nodu flash）再观测。`];
    return warning ? [`注意：${warning}`] : [];
}

export function writeLines(result: WriteSymbolResult): string[] {
    return [`${result.expression}：${inlineValue(result.previous)} → ${inlineValue(result.written)}（${hex32(result.address)}，已读回）`];
}

/* ---------- Memory and symbols ---------- */

export function hexDump(address: number, bytes: Uint8Array): string[] {
    const lines: string[] = [];
    for (let offset = 0; offset < bytes.length; offset += 16) {
        const row = bytes.subarray(offset, offset + 16);
        const hex = Array.from(row, byte => byte.toString(16).padStart(2, '0'));
        const left = hex.slice(0, 8).join(' '), right = hex.slice(8).join(' ');
        const ascii = Array.from(row, byte => byte >= 0x20 && byte < 0x7f ? String.fromCharCode(byte) : '.').join('');
        lines.push(`${hex32(address + offset)}  ${left.padEnd(23)}  ${right.padEnd(23)}  |${ascii}|`);
    }
    return lines;
}

function table(header: readonly string[], rows: readonly (readonly string[])[], right: readonly number[] = []): string[] {
    const widths = header.map((title, column) => Math.max(displayWidth(title), ...rows.map(row => displayWidth(row[column] ?? ''))));
    const cell = (text: string, column: number): string => {
        const pad = ' '.repeat(Math.max(0, widths[column] - displayWidth(text)));
        return right.includes(column) ? pad + text : text + pad;
    };
    const line = (row: readonly string[]): string => row.map((text, column) => cell(text ?? '', column)).join('  ').trimEnd();
    return [line(header), ...rows.map(line)];
}

export function symbolLines(result: ListSymbolsResult, limit?: number): string[] {
    if (!result.symbols.length) return ['没有匹配的变量。'];
    const rows = result.symbols.map(item => [hex32(item.address), item.size === null ? '-' : String(item.size), item.expression || item.name, item.type ?? '-', item.file ?? '-', item.section ?? '-']);
    const lines = table(['地址', '字节', '表达式', '类型', '文件', '段'], rows, [1]);
    lines.push(`共 ${result.symbols.length} 个（产物 ${result.bundle.slice(0, 12)}）${limit && result.symbols.length >= limit ? `；可能还有更多，用 --limit 放宽或给出查询词` : ''}`);
    return lines;
}

/* ---------- Size ---------- */

const bytes = (value: number): string => String(value);

function usageLine(name: string, used: number, size: number, percent: number, reserved?: number): string {
    return `  ${name.padEnd(6)} ${formatBytes(used)} / ${formatBytes(size)}（${percent.toFixed(1)}%${reserved ? `，末尾保留 ${formatBytes(reserved)}` : ''}）`;
}

export function sizeLines(report: SizeReport & { bundle?: string; buildId?: string }, options: { stale?: boolean; color?: boolean } = {}): string[] {
    const lines = [`体积报告${report.bundle ? `（产物 ${report.bundle.slice(0, 12)}）` : ''}`];
    lines.push(usageLine('FLASH', report.flash.used, report.flash.size, report.flash.percent, report.flash.reserved), usageLine('RAM', report.ram.used, report.ram.size, report.ram.percent));
    if (report.flash.percent >= 80) lines.push(emphasis(`注意：Flash 已用 ${report.flash.percent.toFixed(1)}%，可考虑 size-debug 档位（nodu build --preset size-debug）或精简最大的符号与文件。`, !!options.color));
    if (options.stale) lines.push(emphasis('注意：源码在这次编译之后有修改，报告对应上一次成功编译。', !!options.color));
    if (report.sections?.length) {
        lines.push('', '段：', ...table(['名称', '区域', '字节', '地址'], report.sections.map(item => [item.name, item.region, bytes(item.bytes), item.address ?? '']), [2]).map(line => `  ${line}`));
    }
    if (report.topSymbols?.length) {
        lines.push('', '最大符号：', ...table(['字节', '区域', '符号', '文件'], report.topSymbols.map(item => [bytes(item.bytes), item.region ?? item.section, item.name, item.file ?? '-']), [0]).map(line => `  ${line}`));
    }
    if (report.topFiles?.length) {
        lines.push('', '文件：', ...table(['Flash', 'RAM', '文件', '归属'], report.topFiles.map(item => [bytes(item.flash), bytes(item.ram), item.file, item.library ?? '']), [0, 1]).map(line => `  ${line}`));
    }
    if (report.libraries?.length) {
        lines.push('', '按归属汇总：', ...table(['Flash', 'RAM', '名称', '类别'], report.libraries.map(item => [bytes(item.flash), bytes(item.ram), item.name, item.kind]), [0, 1]).map(line => `  ${line}`));
    }
    if (report.padding && (report.padding.flash || report.padding.ram)) lines.push(`  段间对齐：Flash ${report.padding.flash} B，RAM ${report.padding.ram} B`);
    return lines;
}

/** `build --size` / ≥ 80 % attachment: usage is already printed, so only the largest items. */
export function buildSizeLines(report: SizeReport): string[] {
    const lines: string[] = [];
    if (report.topSymbols?.length) lines.push('最大符号：', ...report.topSymbols.map(item => `  ${String(item.bytes).padStart(8)} B  ${item.name}${item.file ? `（${item.file}）` : ''}`));
    if (report.topFiles?.length) lines.push('最大文件：', ...report.topFiles.map(item => `  ${String(item.flash).padStart(8)} B  ${item.file}${item.ram ? `（RAM ${item.ram} B）` : ''}`));
    return lines;
}

/* ---------- Upgrade ---------- */

const UPGRADE_ACTIONS: Record<string, [string, string]> = {
    replace: ['将替换', '已替换'], create: ['将新建', '已新建'], current: ['已是最新', '已是最新'], keepModified: ['保留（已修改）', '保留（已修改）'],
};

export function upgradeLines(result: UpgradeResult): string[] {
    const files = result.files ?? [];
    const changing = files.some(file => file.action === 'replace' || file.action === 'create' || file.action === 'keepModified');
    if (!changing && result.from === result.to) return [`构建文件已是最新（版本 ${result.to}）。`, ...noteLines(result.notes)];
    const lines = [result.applied ? `已升级构建文件：版本 ${result.from} → ${result.to}` : `升级构建文件预览：版本 ${result.from} → ${result.to}（未修改任何文件）`];
    const order = ['replace', 'create', 'keepModified', 'current'];
    const width = Math.max(...files.map(file => displayWidth((UPGRADE_ACTIONS[file.action] ?? [file.action, file.action])[result.applied ? 1 : 0]))) + 2;
    for (const file of [...files].sort((a, b) => order.indexOf(a.action) - order.indexOf(b.action))) {
        const label = (UPGRADE_ACTIONS[file.action] ?? [file.action, file.action])[result.applied ? 1 : 0];
        const proposal = file.action === 'keepModified' && file.proposal ? `；新版本${result.applied ? '已' : '将'}写到 ${file.proposal}，请手动合并` : '';
        lines.push(`  ${padDisplay(label, width)}${file.path}${proposal}`);
    }
    lines.push(...noteLines(result.notes));
    if (!result.applied) lines.push('', '确认后运行 nodu upgrade --apply 应用；用户改过的文件不会被覆盖。');
    return lines;
}

function noteLines(notes: readonly string[] | undefined): string[] {
    return notes?.length ? ['说明：', ...notes.map(note => `  - ${note}`)] : [];
}

/* ---------- Components ---------- */

function optionText(option: ComponentInfo['options'][number]): string {
    const values = option.type === 'enum' && option.values?.length ? `：${option.values.map(item => item.value).join(' / ')}`
        : option.type === 'integer' && (option.min !== undefined || option.max !== undefined) ? `：${option.min ?? ''}–${option.max ?? ''}` : '';
    return `${option.id}=${String(option.default)}（${option.label}${values}）`;
}

export function componentListLines(result: { components: ComponentInfo[] }): string[] {
    if (!result.components.length) return ['没有可用的组件。'];
    const width = Math.max(...result.components.map(item => displayWidth(item.id))) + 2;
    const lines: string[] = [];
    for (const item of result.components) {
        const state = !item.available ? `不适用${item.reason ? `：${item.reason}` : ''}`
            : item.installed ? `已安装${item.installedVersion !== undefined && item.installedVersion !== item.version ? ` v${item.installedVersion}（可更新）` : ''}${item.modified ? '，文件已修改' : ''}` : '未安装';
        lines.push(`${padDisplay(item.id, width)}v${item.version}  ${item.name} — ${state}`);
        if (item.description) lines.push(`${' '.repeat(width)}${item.description}`);
        if (item.requires?.length) lines.push(`${' '.repeat(width)}依赖：${item.requires.join('、')}`);
        if (item.options?.length) lines.push(`${' '.repeat(width)}选项：${item.options.map(optionText).join('；')}`);
    }
    lines.push('', '添加：nodu component add <id> [--set 选项=值] 预览，确认后加 --apply 写入。');
    return lines;
}

const COMPONENT_ACTIONS: Record<string, [string, string]> = {
    create: ['将新建', '已新建'], replace: ['将替换', '已替换'], current: ['不变', '不变'], keepModified: ['保留（已修改）', '保留（已修改）'],
    edit: ['将修改', '已修改'], manual: ['需手动修改', '需手动修改'],
};

export function componentAddLines(result: AddComponentResult): string[] {
    const options = Object.entries(result.options ?? {});
    const lines = [`${result.applied ? '已添加' : '预览添加'}组件 ${result.id} v${result.version}${options.length ? `（${options.map(([key, value]) => `${key}=${String(value)}`).join('，')}）` : ''}${result.applied ? '' : '，未修改任何文件'}`];
    const width = Math.max(0, ...result.files.map(file => displayWidth((COMPONENT_ACTIONS[file.action] ?? [file.action])[0]))) + 2;
    for (const file of result.files) {
        const label = (COMPONENT_ACTIONS[file.action] ?? [file.action, file.action])[result.applied ? 1 : 0];
        const extra = [file.component && file.component !== result.id ? `依赖 ${file.component}` : '', file.proposal ? `新版本写到 ${file.proposal}` : '', file.note ?? ''].filter(Boolean).join('；');
        lines.push(`  ${padDisplay(label, width)}${file.path}${extra ? `（${extra}）` : ''}`);
    }
    lines.push(...noteLines(result.notes));
    if (!result.applied) lines.push('', `确认后加 --apply 写入：nodu component add ${result.id}${options.map(([key, value]) => ` --set ${key}=${String(value)}`).join('')} --apply`);
    return lines;
}

/* ---------- Fonts ---------- */

export function fontLines(fonts: readonly FontOutcome[]): string[] {
    if (!fonts.length) return ['工程没有配置字模（nodu.json 的 fonts）。'];
    const lines: string[] = [];
    for (const font of fonts) {
        lines.push(`字模 ${font.name}：${font.glyphs} 个字形，${formatBytes(font.bytes)} → ${font.output}${font.header ? `、${font.header}` : ''}（${font.changed ? '已更新' : '无变化'}）`);
        for (const warning of font.warnings ?? []) {
            const chars = warning.chars?.length ? `：${warning.chars.slice(0, 20).join('')}${warning.chars.length > 20 ? ` 等 ${warning.chars.length} 个` : ''}` : '';
            lines.push(`  警告：${warning.message}${chars}${warning.file ? `（${warning.file}）` : ''}`);
        }
    }
    return lines;
}

/* ---------- Host tests ---------- */

const UNAVAILABLE_HINTS: Record<string, string> = {
    noTests: '运行 nodu component add host-test --apply 添加主机测试脚手架（tests/）。',
    noHostCompiler: '需要电脑上的 C 编译器：macOS 安装 Xcode 命令行工具（xcode-select --install），Windows 安装 MinGW-w64 或 LLVM，Linux 安装 gcc。',
};

export function testLines(result: TestResult, color = false): string[] {
    if (result.unavailable) {
        const hint = UNAVAILABLE_HINTS[result.unavailable.code];
        return [`无法运行主机测试：${result.unavailable.message}`, ...(hint ? [`提示：${hint}`] : []), ...(result.notices ?? []).map(note => `注意：${note}`)];
    }
    const lines: string[] = [];
    for (const item of result.cases) {
        lines.push(`${item.ok ? emphasis('✓', color, 'good') : emphasis('✗', color, 'bad')} ${item.name}（${formatMs(item.ms)}）${item.crashed ? '  崩溃' : ''}`);
        if (item.ok) continue;
        for (const failure of item.failures ?? []) lines.push(`    ${failure.file}:${failure.line}: ${failure.message}`);
        if (!item.failures?.length || item.crashed) {
            const tail = item.output.trimEnd().split(/\r?\n/).filter(Boolean).slice(-15);
            lines.push(...tail.map(line => `    │ ${line}`));
        }
    }
    const sanitizers = result.sanitizers?.length ? result.sanitizers.map(name => name === 'address' ? 'ASan' : name === 'undefined' ? 'UBSan' : name).join('+') : '未启用检查器';
    const summary = `主机测试：${result.total} 个用例，${result.passed} 个通过，${result.failed} 个失败（${sanitizers}，用时 ${formatMs(result.ms)}）`;
    lines.push(result.ok ? summary : emphasis(summary, color, 'bad'));
    for (const note of result.notices ?? []) lines.push(`注意：${note}`);
    if (!result.total) lines.push('没有匹配的用例。');
    return lines;
}
