// SPDX-License-Identifier: MIT
import { promises as fs } from 'fs';
import { createHash, randomUUID } from 'crypto';
import { dirname, isAbsolute, join, relative, sep } from 'path';
import { spawn } from 'child_process';
import { StringDecoder } from 'string_decoder';
import { AsyncLocalStorage } from 'async_hooks';
import { WorkbenchHost } from '../common/nodu-workbench';

export function workbenchError(code: string, message: string): Error {
    return Object.assign(new Error(message), { code });
}

export async function readJson<T>(file: string, fallback?: T): Promise<T> {
    try { return JSON.parse(await fs.readFile(file, 'utf8')) as T; }
    catch (error) {
        if ((error as NodeJS.ErrnoException).code === 'ENOENT' && fallback !== undefined) return fallback;
        throw error;
    }
}

export function jsonText(value: unknown): string { return JSON.stringify(value, null, 2) + '\n'; }
export function digest(value: string | Buffer): string { return createHash('sha256').update(value).digest('hex'); }

/** Resolve existing ancestors too, so a generated path cannot escape through a symlink. */
export async function projectFile(root: string, name: string): Promise<string> {
    if (!name || isAbsolute(name) || /[\x00-\x1f:]/.test(name) || name.includes('\\') || name.split('/').includes('..')) {
        throw workbenchError('invalidPath', '请使用工程内的相对路径。');
    }
    const base = await fs.realpath(root);
    const file = join(base, name);
    let ancestor = file;
    while (!(await fs.lstat(ancestor).catch(() => undefined))) ancestor = dirname(ancestor);
    const real = await fs.realpath(ancestor), rel = relative(base, real);
    if (isAbsolute(rel) || rel === '..' || rel.startsWith('..' + sep)) throw workbenchError('invalidPath', '工程路径指向工程外部。');
    return file;
}

export async function atomicWrite(file: string, text: string | Buffer, mode = 0o600): Promise<void> {
    await fs.mkdir(dirname(file), { recursive: true });
    const temp = `${file}.${randomUUID()}.tmp`;
    try { await fs.writeFile(temp, text, { mode, flag: 'wx' }); await fs.rename(temp, file); }
    finally { await fs.rm(temp, { force: true }); }
}

/** Keep the shared coordinator's build exclusion active throughout a project edit. */
const mutationContext = new AsyncLocalStorage<{ assert: () => Promise<void>; journal?: { root: string; file: string } }>();
export async function mutateProject<T>(host: WorkbenchHost, run: () => Promise<T>): Promise<T> {
    if (host.signal?.aborted) throw workbenchError('cancelled', '操作已停止。');
    const path = host.project.path, leaseId = randomUUID();
    const acquire = () => host.request('reserveEditors', { path, leaseId, expiresAt: Date.now() + 8000 });
    const acquisitionDeadline = Date.now() + 6500;
    for (;;) {
        if (host.signal?.aborted) throw workbenchError('cancelled', '操作已停止。');
        try { await acquire(); break; }
        catch (error) {
            if ((error as { code?: string }).code !== 'editorBusy' || Date.now() >= acquisitionDeadline) throw error;
            await new Promise(resolve => setTimeout(resolve, 100));
        }
    }
    let leaseError: unknown;
    let renewal: Promise<void> | undefined;
    const timer = setInterval(() => {
        if (!renewal) renewal = acquire().then(() => undefined).catch(error => { leaseError = error; }).finally(() => { renewal = undefined; });
    }, 3000);
    timer.unref();
    const guard = async (): Promise<void> => {
        await renewal;
        if (leaseError) throw leaseError;
        if (host.signal?.aborted) throw workbenchError('cancelled', '操作已停止。');
        await host.request('assertEditorLease', { path, leaseId });
    };
    const context = { assert: guard } as { assert: () => Promise<void>; journal?: { root: string; file: string } };
    try {
        const deadline = Date.now() + 6500;
        for (;;) {
            if (leaseError) throw leaseError;
            if (host.signal?.aborted) throw workbenchError('cancelled', '操作已停止。');
            const protection = await host.request('editorProtection', { path, leaseId }) as { ready?: boolean; dirty?: boolean };
            if (protection.ready) break;
            if (protection.dirty) throw workbenchError('unsavedEditors', '请先保存工程中的未保存文件，再更新配置。');
            if (Date.now() >= deadline) throw workbenchError('editorLeaseExpired', '编辑器未确认保护状态，请保持工程打开并重试。');
            await new Promise(resolve => setTimeout(resolve, 100));
        }
        await guard();
        await recoverWorkbenchTransaction(path);
        const result = await mutationContext.run(context, run);
        await guard();
        if (context.journal) await fs.rm(context.journal.file, { force: true });
        return result;
    } catch (error) {
        if (context.journal) await recoverWorkbenchTransaction(context.journal.root);
        throw error;
    } finally { clearInterval(timer); await renewal; await host.request('releaseEditors', { path, leaseId }).catch(() => undefined); }
}

const transactionFile = '.nodu/workbench-transaction.json';
interface TransactionRecord { name: string; before: string | null; after: string | null }
async function optionalBytes(file: string): Promise<Buffer | undefined> {
    return fs.readFile(file).catch(error => {
        if (error.code === 'ENOENT') return undefined;
        throw error;
    });
}
/** Called under the shared project edit reservation after interrupted writes. */
export async function recoverWorkbenchTransaction(root: string): Promise<void> {
    const journal = await projectFile(root, transactionFile);
    const raw = await optionalBytes(journal);
    if (!raw) return;
    const state = JSON.parse(raw.toString('utf8')) as { schema: number; records: TransactionRecord[] };
    if (state.schema !== 1 || !Array.isArray(state.records) || state.records.length > 100) throw workbenchError('transactionRecovery', '工程事务记录损坏。');
    for (const record of [...state.records].reverse()) {
        if (typeof record.name !== 'string' || record.name === transactionFile || record.before !== null && typeof record.before !== 'string'
            || record.after !== null && typeof record.after !== 'string') throw workbenchError('transactionRecovery', '工程事务记录格式无效。');
        const file = await projectFile(root, record.name);
        const current = await optionalBytes(file);
        if ((current?.toString('base64') ?? null) === record.before) continue;
        if ((current?.toString('utf8') ?? null) !== record.after) throw workbenchError('transactionConflict', `${record.name} 在事务中断后已修改，已保留原文件与恢复记录。`);
        if (record.before === null) await fs.rm(file, { force: true });
        else await atomicWrite(file, Buffer.from(record.before, 'base64'));
    }
    await fs.rm(journal, { force: true });
}

/** Persist rollback data before writes. Concurrent edits are preserved on recovery. */
export async function writeTransaction(root: string, changes: Record<string, string | null>): Promise<void> {
    const context = mutationContext.getStore();
    if (context?.journal) throw workbenchError('transactionBusy', '一次工程更新只能提交一组文件事务。');
    await context?.assert();
    await recoverWorkbenchTransaction(root);
    const records: TransactionRecord[] = [];
    for (const [name, after] of Object.entries(changes)) {
        if (name === transactionFile) throw workbenchError('invalidPath', '不能覆盖工程事务记录。');
        const file = await projectFile(root, name);
        records.push({ name, before: (await optionalBytes(file))?.toString('base64') ?? null, after });
    }
    const journal = await projectFile(root, transactionFile);
    await atomicWrite(journal, jsonText({ schema: 1, records }));
    if (context) context.journal = { root, file: journal };
    try {
        for (const record of records) {
            await context?.assert();
            const file = await projectFile(root, record.name);
            if (((await optionalBytes(file))?.toString('base64') ?? null) !== record.before) throw workbenchError('sourceChanged', '工程文件已改变，请重新载入。');
            if (record.after === null) await fs.rm(file, { force: true });
            else await atomicWrite(file, record.after);
        }
        await context?.assert();
        if (!context) await fs.rm(journal, { force: true });
    } catch (error) {
        await recoverWorkbenchTransaction(root);
        throw error;
    }
}

export interface ToolResult { code: number | null; output: string }
export function runWorkbenchTool(executable: string, args: string[], cwd: string, toolkit: string,
    signal?: AbortSignal, progress?: (text: string) => void, timeoutMs = 180_000): Promise<ToolResult> {
    return new Promise((resolve, reject) => {
        if (signal?.aborted) { reject(workbenchError('cancelled', '操作已停止。')); return; }
        const paths = ['cmake', 'ninja', 'arm-gnu', 'openocd', 'stm32flash'].map(name => join(toolkit, name, 'bin'));
        const systemPaths = process.platform === 'win32' ? [join(process.env.SystemRoot || 'C:\\Windows', 'System32'), process.env.SystemRoot || 'C:\\Windows'] : ['/usr/bin', '/bin'];
        const env: NodeJS.ProcessEnv = { PATH: [...paths, ...systemPaths].join(process.platform === 'win32' ? ';' : ':'),
            NODU_STM32_TOOLKIT: toolkit, LC_ALL: 'C', LANG: 'C', SOURCE_DATE_EPOCH: '0', TZ: 'UTC' };
        for (const name of ['HOME', 'TMPDIR', 'TEMP', 'TMP', 'USERPROFILE', 'LOCALAPPDATA', 'SystemRoot']) {
            if (process.env[name]) env[name] = process.env[name];
        }
        const child = spawn(executable, args, { cwd, env, windowsHide: true, detached: process.platform !== 'win32', stdio: ['ignore', 'pipe', 'pipe'] });
        let output = '', stopped: Error | undefined, killTimer: ReturnType<typeof setTimeout> | undefined;
        const killTree = (force: boolean): void => {
            if (!child.pid) return;
            if (process.platform === 'win32') {
                const killer = spawn(join(process.env.SystemRoot || 'C:\\Windows', 'System32/taskkill.exe'), ['/PID', String(child.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' });
                killer.on('error', () => child.kill('SIGKILL'));
            } else {
                try { process.kill(-child.pid, force ? 'SIGKILL' : 'SIGTERM'); } catch (error) {
                    if ((error as NodeJS.ErrnoException).code !== 'ESRCH') child.kill('SIGKILL');
                }
            }
        };
        const stop = (message: string, code = 'cancelled') => {
            if (stopped) return;
            stopped = workbenchError(code, message);
            killTree(false);
            killTimer = setTimeout(() => killTree(true), 500);
            killTimer.unref();
        };
        const abort = () => stop('操作已停止。');
        const timer = setTimeout(() => stop('工具执行超时。', 'toolTimeout'), timeoutMs);
        signal?.addEventListener('abort', abort, { once: true });
        if (signal?.aborted) abort();
        const stdoutDecoder = new StringDecoder('utf8'), stderrDecoder = new StringDecoder('utf8');
        const receive = (decoder: StringDecoder, bytes: Buffer) => {
            const text = decoder.write(bytes);
            output = (output + text).slice(-1024 * 1024);
            progress?.(text);
        };
        child.stdout.on('data', (bytes: Buffer) => receive(stdoutDecoder, bytes));
        child.stderr.on('data', (bytes: Buffer) => receive(stderrDecoder, bytes));
        const cleanup = () => { clearTimeout(timer); if (killTimer) clearTimeout(killTimer); signal?.removeEventListener('abort', abort); };
        child.once('error', error => { cleanup(); reject(error); });
        child.once('close', code => { if (stopped) killTree(true); cleanup(); output += stdoutDecoder.end() + stderrDecoder.end(); stopped ? reject(stopped) : resolve({ code, output }); });
    });
}

export function toolkitExecutable(toolkit: string, component: string, name: string): string {
    return join(toolkit, component, 'bin', name + (process.platform === 'win32' ? '.exe' : ''));
}
