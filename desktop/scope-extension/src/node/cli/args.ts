// SPDX-License-Identifier: MIT
import { CliError } from './errors';

export type OptionValue = string | number | boolean | string[];

export interface OptionSpec {
    /** Long name without the leading `--`. */
    name: string;
    type: 'boolean' | 'string' | 'integer';
    short?: string;
    /** Placeholder shown in help, e.g. `毫秒`. */
    value?: string;
    description: string;
    choices?: readonly string[];
    multiple?: boolean;
    min?: number;
    max?: number;
}

export interface PositionalSpec { name: string; description?: string; required?: boolean; variadic?: boolean }

export interface ParsedArgs {
    command?: string;
    options: Record<string, OptionValue | undefined>;
    positionals: string[];
}

export const GLOBAL_OPTIONS: readonly OptionSpec[] = [
    { name: 'project', type: 'string', value: '目录', multiple: true, description: '工程目录；缺省为从当前目录向上查找 nodu.json' },
    { name: 'json', type: 'boolean', description: '标准输出只写 NDJSON（过程事件与最终结果）' },
    { name: 'verbose', type: 'boolean', description: '在标准错误显示编译器与下载工具的原始输出' },
    { name: 'help', short: 'h', type: 'boolean', description: '显示帮助' },
];

const usage = (message: string): CliError => new CliError('usage', message);

function convert(spec: OptionSpec, raw: string): string | number {
    if (spec.type === 'integer') {
        if (!/^-?\d+$/.test(raw)) throw usage(`--${spec.name} 需要整数，收到 ${JSON.stringify(raw)}。`);
        const value = Number(raw);
        if ((spec.min !== undefined && value < spec.min) || (spec.max !== undefined && value > spec.max)) {
            throw usage(`--${spec.name} 超出范围（${spec.min ?? '-∞'}–${spec.max ?? '∞'}）。`);
        }
        return value;
    }
    if (spec.choices && !spec.choices.includes(raw)) throw usage(`--${spec.name} 只能是 ${spec.choices.join(' / ')}。`);
    return raw;
}

/**
 * Global options are accepted before and after the command name; command
 * options only after it. `--` ends option parsing. Negative numbers (`-12`,
 * `-0.5`) are values, never short options.
 */
export function parseArgs(argv: readonly string[], commandOptions: (command: string) => readonly OptionSpec[] | undefined): ParsedArgs {
    const parsed: ParsedArgs = { options: {}, positionals: [] };
    let specs: readonly OptionSpec[] = GLOBAL_OPTIONS;
    let literal = false;
    const assign = (spec: OptionSpec, value: string | number | boolean): void => {
        const current = parsed.options[spec.name];
        if (spec.multiple) { parsed.options[spec.name] = [...(Array.isArray(current) ? current : []), String(value)]; return; }
        if (current !== undefined) throw usage(`参数 --${spec.name} 重复。`);
        parsed.options[spec.name] = value;
    };
    for (let index = 0; index < argv.length; index++) {
        const token = argv[index];
        if (literal || token === '-' || !token.startsWith('-') || /^-[\d.]/.test(token)) {
            if (parsed.command === undefined && !literal) {
                parsed.command = token;
                const extra = commandOptions(token);
                if (extra) specs = [...GLOBAL_OPTIONS, ...extra];
            } else parsed.positionals.push(token);
            continue;
        }
        if (token === '--') { literal = true; continue; }
        let name: string, inline: string | undefined;
        let spec: OptionSpec | undefined;
        if (token.startsWith('--')) {
            const equals = token.indexOf('=');
            name = equals < 0 ? token.slice(2) : token.slice(2, equals);
            inline = equals < 0 ? undefined : token.slice(equals + 1);
            spec = specs.find(item => item.name === name);
        } else {
            name = token.slice(1);
            if (name.length !== 1) throw usage(`无法识别的参数 ${token}。短参数一次只能写一个。`);
            spec = specs.find(item => item.short === name);
        }
        if (!spec) {
            const where = parsed.command ? `命令 ${parsed.command} ` : '';
            throw usage(`${where}不支持参数 ${token}。运行 nodu ${parsed.command ? parsed.command + ' ' : ''}--help 查看用法。`);
        }
        if (spec.type === 'boolean') {
            if (inline !== undefined) throw usage(`--${spec.name} 是开关，不接受取值。`);
            assign(spec, true);
            continue;
        }
        const raw = inline ?? argv[++index];
        if (raw === undefined || (inline === undefined && raw.startsWith('--'))) throw usage(`--${spec.name} 缺少取值。`);
        assign(spec, convert(spec, raw));
    }
    return parsed;
}

export function checkPositionals(command: string, specs: readonly PositionalSpec[] | undefined, values: readonly string[]): void {
    const list = specs ?? [];
    const required = list.filter(item => item.required).length;
    const variadic = list.some(item => item.variadic);
    if (values.length < required) throw usage(`命令 ${command} 缺少参数 <${list[values.length]?.name ?? '参数'}>。`);
    if (!variadic && values.length > list.length) throw usage(`命令 ${command} 不接受多余的参数 ${JSON.stringify(values[list.length])}。`);
}

export function optionString(options: ParsedArgs['options'], name: string): string | undefined {
    const value = options[name];
    return typeof value === 'string' ? value : undefined;
}
export function optionNumber(options: ParsedArgs['options'], name: string): number | undefined {
    const value = options[name];
    return typeof value === 'number' ? value : undefined;
}
export function optionFlag(options: ParsedArgs['options'], name: string): boolean {
    return options[name] === true;
}
export function optionList(options: ParsedArgs['options'], name: string): string[] {
    const value = options[name];
    return Array.isArray(value) ? value : typeof value === 'string' ? [value] : [];
}

/** Terminal columns: CJK and full-width characters take two. */
export function displayWidth(text: string): number {
    let width = 0;
    for (const char of text) width += /[\u1100-\u115f\u2e80-\ua4cf\uac00-\ud7a3\uf900-\ufaff\ufe30-\ufe4f\uff00-\uff60\uffe0-\uffe6]/.test(char) ? 2 : 1;
    return width;
}

export function padDisplay(text: string, width: number): string {
    return text + ' '.repeat(Math.max(1, width - displayWidth(text)));
}

function describe(spec: OptionSpec): string {
    const head = `${spec.short ? `-${spec.short}, ` : ''}--${spec.name}${spec.type === 'boolean' ? '' : ` <${spec.value ?? (spec.choices ? spec.choices.join('|') : '值')}>`}`;
    return `  ${padDisplay(head, 30)}${spec.description}`;
}

export function formatOptions(specs: readonly OptionSpec[]): string[] {
    return specs.map(describe);
}
