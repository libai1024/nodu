// SPDX-License-Identifier: MIT
import { ChildProcessWithoutNullStreams, spawn } from 'child_process';
import { EventEmitter } from 'events';
import { createInterface } from 'readline';

export type MiValue = string | MiValue[] | { [name: string]: MiValue };
export interface MiRecord { token?: number; kind: string; class: string; results: Record<string, MiValue>; text?: string }

/** GDB/MI values contain nested tuples and C strings, not JSON. */
export function parseMi(line: string): MiRecord | undefined {
    const prefix = /^(\d*)([\^*+=~@&])(.*)$/.exec(line);
    if (!prefix) return undefined;
    let offset = 0;
    const body = prefix[3];
    function string(): string {
        if (body[offset++] !== '"') throw new Error('Expected MI string');
        const bytes: number[] = [];
        while (offset < body.length) {
            let char = body[offset++];
            if (char === '"') return Buffer.from(bytes).toString('utf8');
            if (char === '\\') {
                char = body[offset++];
                const escapes: Record<string, number> = { n: 10, r: 13, t: 9, b: 8, f: 12, v: 11, a: 7, '\\': 92, '"': 34 };
                if (char in escapes) { bytes.push(escapes[char]); continue; }
                if (/[0-7]/.test(char)) {
                    let digits = char;
                    for (let count = 0; count < 2 && /[0-7]/.test(body[offset] || 'x'); count++) digits += body[offset++];
                    bytes.push(parseInt(digits, 8)); continue;
                }
                if (char === 'x') {
                    const digits = /^[0-9a-fA-F]{1,2}/.exec(body.slice(offset));
                    if (!digits) throw new Error('Invalid MI hexadecimal escape');
                    offset += digits[0].length; bytes.push(parseInt(digits[0], 16)); continue;
                }
            }
            const point = char.charCodeAt(0);
            if (point >= 0xd800 && point <= 0xdbff && offset < body.length) char += body[offset++];
            bytes.push(...Buffer.from(char, 'utf8'));
        }
        throw new Error('Unterminated MI string');
    }
    function name(): string {
        const match = /^[A-Za-z0-9_-]+/.exec(body.slice(offset));
        if (!match) throw new Error('Invalid MI result name');
        offset += match[0].length;
        return match[0];
    }
    function value(depth = 0): MiValue {
        if (depth > 50) throw new Error('MI nesting exceeds limit');
        if (body[offset] === '"') return string();
        const open = body[offset++];
        if (open !== '{' && open !== '[') throw new Error('Invalid MI value');
        const end = open === '{' ? '}' : ']';
        const list: MiValue[] = [], object: Record<string, MiValue> = Object.create(null);
        while (body[offset] !== end) {
            if (offset >= body.length) throw new Error('Unterminated MI value');
            if (/^[A-Za-z0-9_-]+=/.test(body.slice(offset))) {
                const key = name(); offset++;
                const item = value(depth + 1);
                if (open === '[') list.push({ [key]: item }); else object[key] = item;
            } else if (open === '[') list.push(value(depth + 1));
            else throw new Error('Expected MI tuple result');
            if (body[offset] === ',') offset++;
            else if (body[offset] !== end) throw new Error('Invalid MI separator');
        }
        offset++;
        return open === '[' ? list : object;
    }
    const record: MiRecord = { token: prefix[1] ? Number(prefix[1]) : undefined, kind: prefix[2], class: '', results: Object.create(null) };
    if ('~@&'.includes(record.kind)) { record.text = string(); return record; }
    record.class = name();
    while (offset < body.length) {
        if (body[offset++] !== ',') throw new Error('Invalid MI result delimiter');
        const key = name();
        if (body[offset++] !== '=') throw new Error('Missing MI assignment');
        record.results[key] = value();
    }
    return record;
}

export function miQuote(value: string): string {
    if (value.includes('\0') || value.length > 16384) throw new Error('调试参数无效。');
    return JSON.stringify(value);
}

export class MiProcess extends EventEmitter {
    private readonly child: ChildProcessWithoutNullStreams;
    private readonly pending = new Map<number, { resolve: (value: MiRecord) => void; reject: (error: Error) => void; timer: NodeJS.Timeout }>();
    private sequence = 0;
    private closed = false;
    private outputBytes = 0;

    constructor(executable: string, cwd: string, args = ['--interpreter=mi2', '--quiet', '--nx', '--nh'], env: NodeJS.ProcessEnv = process.env) {
        super();
        this.child = spawn(executable, args, { cwd, stdio: ['pipe', 'pipe', 'pipe'], windowsHide: true, env });
        createInterface({ input: this.child.stdout }).on('line', line => {
            if (line.length > 4 * 1024 * 1024) return this.fail(new Error('调试响应超过限制。'));
            let record: MiRecord | undefined;
            try { record = parseMi(line); } catch (error) { return this.fail(error as Error); }
            if (!record) return;
            const pending = record.kind === '^' && record.token !== undefined ? this.pending.get(record.token) : undefined;
            if (pending) {
                this.pending.delete(record.token!); clearTimeout(pending.timer);
                if (record.class === 'error') pending.reject(Object.assign(new Error(String(record.results.msg || 'GDB 操作失败。')), { code: 'debugCommand' }));
                else pending.resolve(record);
            }
            this.emit('record', record);
        });
        this.child.stderr.on('data', bytes => {
            this.outputBytes += bytes.length;
            if (this.outputBytes < 65536) this.emit('log', bytes.toString());
        });
        this.child.on('error', error => this.fail(error));
        this.child.on('exit', (code, signal) => this.fail(new Error(`GDB 已退出（${code ?? signal}）。`)));
        this.child.stdin.on('error', error => this.fail(error));
    }

    command(command: string, timeout = 15000): Promise<MiRecord> {
        if (this.closed) return Promise.reject(new Error('调试会话已经关闭。'));
        if (!command.startsWith('-') || /[\r\n\0]/.test(command)) return Promise.reject(new Error('GDB 命令格式无效。'));
        const token = ++this.sequence;
        return new Promise((resolve, reject) => {
            const timer = setTimeout(() => {
                this.pending.delete(token);
                const error = Object.assign(new Error('调试命令等待超时，会话已停止。'), { code: 'debugTimeout' });
                reject(error); this.fail(error);
            }, timeout);
            this.pending.set(token, { resolve, reject, timer });
            this.child.stdin.write(`${token}${command}\n`);
        });
    }

    private fail(error: Error): void {
        if (this.closed) return;
        this.closed = true;
        for (const task of this.pending.values()) { clearTimeout(task.timer); task.reject(error); }
        this.pending.clear();
        this.child.kill();
        this.emit('closed', error);
    }

    async close(): Promise<void> {
        if (this.closed) return;
        try { await this.command('-gdb-exit', 2000); } catch { /* Process is terminated below. */ }
        this.fail(new Error('调试会话已关闭。'));
    }
}
