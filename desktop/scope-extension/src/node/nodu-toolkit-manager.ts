// SPDX-License-Identifier: MIT
import { createReadStream, createWriteStream, promises as fs } from 'fs';
import { createHash, randomUUID } from 'crypto';
import { homedir } from 'os';
import { dirname, isAbsolute, join } from 'path';
import { Readable } from 'stream';
import { pipeline } from 'stream/promises';
import { WorkbenchHost } from '../common/nodu-workbench';
import { digest, jsonText, mutateProject, projectFile, readJson, workbenchError, writeTransaction } from './nodu-workbench-files';

interface ToolkitFile { path: string; size: number; sha256: string }
interface ToolkitManifest {
    schema: number; id: string; version: string; platform: string; hostArch?: string;
    profile?: string; sourceDelivery?: string; builtinStorage?: string;
    files: ToolkitFile[]; components?: Record<string, { path?: string; version?: string }>;
}
interface Selection { schema: 1; digest: string; history: string[] }
const selectionFile = '.nodu/toolkit-selection.json';
export function toolkitCache(): string { return join(process.env.NODU_DACIR_HOME || join(homedir(), '.nodu-dacir'), 'toolkits'); }

export function validateToolkitManifest(value: unknown): ToolkitManifest {
    const m = value as ToolkitManifest;
    if (!m || m.schema !== 1 || m.id !== 'nodu-stm32-toolkit' || typeof m.version !== 'string' || !m.version.trim() || m.version.length > 100 || !Array.isArray(m.files) || !m.files.length || m.files.length > 100000) {
        throw workbenchError('invalidToolkit', '工具包清单格式无效。');
    }
    const universal = m.hostArch === 'universal' && process.platform === 'darwin' && ['arm64', 'x64'].includes(process.arch);
    const packaged = m.profile === 'release' && m.sourceDelivery === 'external-offer' && m.builtinStorage === 'in-place';
    if (m.platform !== process.platform && m.platform !== `${process.platform}-${process.arch}`
        || (packaged || m.hostArch) && m.hostArch !== process.arch && !universal) {
        throw workbenchError('toolkitPlatform', '工具包平台或处理器架构与本机不匹配。');
    }
    const paths = new Set<string>();
    let total = 0;
    for (const file of m.files) {
        if (!file || typeof file.path !== 'string' || !file.path || file.path.length > 2048 || /[\\\x00-\x1f:]/.test(file.path) || isAbsolute(file.path)
            || file.path.split('/').some(part => !part || part === '.' || part === '..' || /[ .]$/.test(part) || /^(con|prn|aux|nul|com[1-9]|lpt[1-9])(?:\.|$)/i.test(part))
            || file.path.toLowerCase() === 'toolkit.json') throw workbenchError('invalidToolkit', '工具包包含无效文件路径。');
        const key = file.path.toLowerCase();
        if (paths.has(key) || !Number.isSafeInteger(file.size) || file.size < 0 || !/^[a-f0-9]{64}$/.test(file.sha256)) throw workbenchError('invalidToolkit', '工具包文件摘要、大小或路径重复。');
        paths.add(key); total += file.size;
    }
    for (const name of paths) {
        const parts = name.split('/');
        while (parts.length > 1) { parts.pop(); if (paths.has(parts.join('/'))) throw workbenchError('invalidToolkit', '工具包文件路径与目录冲突。'); }
    }
    if (total > 16 * 1024 ** 3) throw workbenchError('toolkitSize', '工具包超过 16 GiB。');
    return m;
}

async function hashFile(file: string, signal?: AbortSignal): Promise<string> {
    const hash = createHash('sha256');
    for await (const chunk of createReadStream(file, { signal })) hash.update(chunk);
    return hash.digest('hex');
}

interface ToolkitLocation { root: string; digest: string; manifest: ToolkitManifest }

async function toolkitAt(root: string, expected?: string): Promise<ToolkitLocation> {
    const manifestPath = join(root, 'toolkit.json');
    if (!(await fs.lstat(root)).isDirectory()) throw workbenchError('toolkitPath', '工具包路径必须是实际目录。');
    const info = await fs.lstat(manifestPath);
    if (!info.isFile()) throw workbenchError('toolkitPath', '工具包清单不能是链接。');
    if (info.size > 16 * 1024 * 1024) throw workbenchError('invalidToolkit', '工具包清单过大。');
    const bytes = await fs.readFile(manifestPath);
    const actual = digest(bytes);
    if (expected && actual !== expected) throw workbenchError('toolkitChanged', '工具包清单摘要不匹配，请修复工具包。');
    return { root, digest: actual, manifest: validateToolkitManifest(JSON.parse(bytes.toString('utf8'))) };
}

async function checkMembers(location: ToolkitLocation, signal?: AbortSignal): Promise<string[]> {
    const { root, manifest } = location;
    const damaged: string[] = [];
    const directories = new Set<string>();
    for (const file of manifest.files) {
        if (signal?.aborted) throw workbenchError('cancelled', '工具包检查已停止。');
        const path = await projectFile(root, file.path);
        let directory = root;
        for (const part of file.path.split('/').slice(0, -1)) {
            directory = join(directory, part);
            if (directories.has(directory)) continue;
            const dir = await fs.lstat(directory).catch(() => undefined);
            if (dir?.isSymbolicLink()) throw workbenchError('toolkitPath', '工具包目录不能是链接。');
            if (dir?.isDirectory()) directories.add(directory);
        }
        const stat = await fs.lstat(path).catch(() => undefined);
        if (stat?.isSymbolicLink()) throw workbenchError('toolkitPath', '工具包成员不能是链接。');
        if (!stat?.isFile() || stat.size !== file.size || await hashFile(path, signal) !== file.sha256) damaged.push(file.path);
    }
    return damaged;
}

export async function checkToolkitDirectory(root: string, signal?: AbortSignal): Promise<{ digest: string; manifest: ToolkitManifest; damaged: string[] }> {
    const location = await toolkitAt(root);
    return { digest: location.digest, manifest: location.manifest, damaged: await checkMembers(location, signal) };
}

async function selectedToolkit(id: unknown, host: WorkbenchHost): Promise<ToolkitLocation> {
    if (id === 'builtin') {
        const source = host.builtinToolkit || host.toolkit;
        const builtin = await toolkitAt(source).catch(error => {
            if (error.code === 'ENOENT' && host.toolkit !== source) return toolkitAt(host.toolkit);
            throw error;
        });
        const cached = join(toolkitCache(), builtin.digest);
        const exists = await fs.lstat(cached).catch(error => {
            if (error.code === 'ENOENT') return undefined;
            throw error;
        });
        // Never hide a mismatched or partially repaired copy behind the original.
        return exists ? toolkitAt(cached, builtin.digest) : builtin;
    }
    if (typeof id !== 'string' || !/^[a-f0-9]{64}$/.test(id)) throw workbenchError('invalidToolkit', '工具包摘要无效。');
    return toolkitAt(join(toolkitCache(), id), id);
}

/** Sources are an unpacked local toolkit or an HTTPS toolkit.json with adjacent files. */
async function sourceManifest(source: string, expected?: string, signal?: AbortSignal): Promise<{ bytes: Buffer; manifest: ToolkitManifest; base: string; remote: boolean }> {
    let bytes: Buffer, base: string;
    const remote = source.startsWith('https://');
    if (remote) {
        if (!expected || !/^[a-f0-9]{64}$/.test(expected)) throw workbenchError('toolkitDigest', '下载工具包需要发布方提供的清单 SHA-256。');
        const url = new URL(source);
        if (url.username || url.password || url.search || url.hash || !url.pathname.endsWith('/toolkit.json')) throw workbenchError('toolkitSource', '请输入 HTTPS toolkit.json 地址。');
        const response = await fetch(url, { signal: signal ? AbortSignal.any([signal, AbortSignal.timeout(30_000)]) : AbortSignal.timeout(30_000), redirect: 'error' });
        if (!response.ok) throw workbenchError('toolkitDownload', `清单下载失败 HTTP ${response.status}`);
        if (!response.body) throw workbenchError('toolkitDownload', '清单响应为空。');
        const chunks: Buffer[] = [];
        let length = 0;
        for await (const chunk of Readable.fromWeb(response.body as import('stream/web').ReadableStream)) {
            length += chunk.length;
            if (length > 16 * 1024 * 1024) throw workbenchError('toolkitDigest', '工具包清单过大。');
            chunks.push(Buffer.from(chunk));
        }
        bytes = Buffer.concat(chunks);
        base = new URL('.', url).href;
    } else {
        if (!isAbsolute(source)) throw workbenchError('toolkitSource', '本地工具包使用绝对目录路径。');
        base = await fs.realpath(source);
        const file = await projectFile(base, 'toolkit.json');
        if ((await fs.stat(file)).size > 16 * 1024 * 1024) throw workbenchError('toolkitDigest', '工具包清单过大。');
        bytes = await fs.readFile(file);
    }
    if (bytes.length > 16 * 1024 * 1024 || expected && digest(bytes) !== expected) throw workbenchError('toolkitDigest', '清单大小或 SHA-256 校验失败。');
    return { bytes, manifest: validateToolkitManifest(JSON.parse(bytes.toString('utf8'))), base, remote };
}

async function copyVerifiedFile(source: Awaited<ReturnType<typeof sourceManifest>>, file: ToolkitFile, destination: string, signal?: AbortSignal): Promise<void> {
    if (signal?.aborted) throw workbenchError('cancelled', '工具包安装已停止。');
    await fs.mkdir(dirname(destination), { recursive: true });
    if (source.remote) {
        const url = new URL(file.path.split('/').map(encodeURIComponent).join('/'), source.base);
        const response = await fetch(url, { redirect: 'error', signal: signal ? AbortSignal.any([signal, AbortSignal.timeout(180_000)]) : AbortSignal.timeout(180_000) });
        if (!response.ok || !response.body) throw workbenchError('toolkitDownload', `文件下载失败 ${file.path} HTTP ${response.status}`);
        let length = 0;
        const stream = Readable.fromWeb(response.body as import('stream/web').ReadableStream);
        stream.on('data', (data: Buffer) => { length += data.length; if (length > file.size) stream.destroy(workbenchError('toolkitSize', '下载文件超过清单大小。')); });
        await pipeline(stream, createWriteStream(destination, { flags: 'wx', mode: 0o644 }), { signal });
    } else {
        const filePath = await projectFile(source.base, file.path);
        await fs.copyFile(filePath, destination, fs.constants.COPYFILE_EXCL);
    }
    if ((await fs.stat(destination)).size !== file.size || await hashFile(destination, signal) !== file.sha256) throw workbenchError('toolkitDigest', `文件校验失败 ${file.path}`);
    if (process.platform !== 'win32' && /(^|\/)(bin|libexec)\//.test(file.path)) await fs.chmod(destination, 0o755);
}

export async function handleToolkits(action: string, args: Record<string, unknown>, host: WorkbenchHost): Promise<unknown> {
    const parent = await fs.lstat(toolkitCache()).catch(error => {
        if (error.code === 'ENOENT') return undefined;
        throw error;
    });
    if (parent && !parent.isDirectory()) throw workbenchError('toolkitPath', '工具包存储路径必须是实际目录。');
    if (action === 'toolkits.list') {
        const selection = await readJson<Selection | null>(await projectFile(host.project.path, selectionFile), null);
        const cached = (await fs.readdir(toolkitCache()).catch(() => [])).filter(id => /^[a-f0-9]{64}$/.test(id));
        const entries = [];
        for (const id of ['builtin', ...cached]) {
            const sourceRoot = id === 'builtin' ? host.builtinToolkit || host.toolkit : undefined;
            try {
                const { root, manifest, digest: actual } = await selectedToolkit(id, host);
                entries.push({ id, root, sourceRoot, digest: actual, version: manifest.version,
                    bytes: manifest.files.reduce((sum, f) => sum + f.size, 0), components: manifest.components });
            } catch (error) {
                entries.push({ id, root: sourceRoot || join(toolkitCache(), id), sourceRoot, error: (error as Error).message });
            }
        }
        return { entries, selection };
    }
    if (action === 'toolkits.check') {
        const checked = await selectedToolkit(args.id, host);
        const damaged = await checkMembers(checked, host.signal);
        return { digest: checked.digest, version: checked.manifest.version, platform: checked.manifest.platform,
            fileCount: checked.manifest.files.length, bytes: checked.manifest.files.reduce((total, file) => total + file.size, 0),
            damagedCount: damaged.length, damaged: damaged.slice(0, 200), truncated: damaged.length > 200 };
    }
    if (action === 'toolkits.install' || action === 'toolkits.repair') {
        const source = await sourceManifest(String(args.source || ''), typeof args.sha256 === 'string' ? args.sha256 : undefined, host.signal);
        const id = digest(source.bytes), cache = toolkitCache(), target = join(cache, id);
        const staging = join(cache, '.' + id + '.' + randomUUID());
        await fs.mkdir(staging, { recursive: true });
        try {
            const checkedPrevious = await checkToolkitDirectory(target, host.signal).catch(error => {
                if (host.signal?.aborted) throw error;
                return undefined;
            });
            const previous = checkedPrevious?.digest === id ? checkedPrevious : undefined;
            const builtinManifest = args.id === 'builtin' ? await fs.readFile(join(host.builtinToolkit || host.toolkit, 'toolkit.json')).catch(error => {
                if (error.code === 'ENOENT') return undefined;
                throw error;
            }) : undefined;
            const repairId = args.id === 'builtin' ? builtinManifest ? digest(builtinManifest) : id : args.id;
            if (action === 'toolkits.repair' && repairId !== id) throw workbenchError('toolkitRepair', '修复来源必须与所选工具包清单一致。');
            let done = 0;
            for (const file of source.manifest.files) {
                if (host.signal?.aborted) throw workbenchError('cancelled', '工具包安装已停止。');
                const destination = join(staging, file.path);
                const intact = previous && !previous.damaged.includes(file.path);
                if (intact) {
                    await fs.mkdir(dirname(destination), { recursive: true });
                    await fs.copyFile(await projectFile(target, file.path), destination);
                } else await copyVerifiedFile(source, file, destination, host.signal);
                host.emit('workbench.progress', { path: host.project.path, action, text: `已校验 ${++done}/${source.manifest.files.length} ${file.path}` });
            }
            await fs.writeFile(join(staging, 'toolkit.json'), source.bytes);
            const checked = await checkToolkitDirectory(staging, host.signal);
            if (checked.damaged.length) throw workbenchError('toolkitDigest', '工具包完整性检查失败。');
            if (previous && !previous.damaged.length) return { id, root: target, version: source.manifest.version, reused: true, selectionRequired: args.id === 'builtin' };
            const backup = target + '.replaced-' + randomUUID();
            const maintenance = await host.request('toolkitMaintenance', { digest: id }) as { token: string };
            if (typeof maintenance?.token !== 'string' || !maintenance.token) throw workbenchError('toolkitBusy', '未获得工具包维护权限。');
            try {
                const existed = !!(await fs.lstat(target).catch(() => undefined));
                if (existed) await fs.rename(target, backup);
                try { await fs.rename(staging, target); }
                catch (error) { if (existed) await fs.rename(backup, target); throw error; }
                await fs.rm(backup, { recursive: true, force: true });
            } finally { await host.request('toolkitMaintenanceRelease', { token: maintenance.token }); }
            return { id, root: target, version: source.manifest.version, reused: false, selectionRequired: args.id === 'builtin' };
        } finally { await fs.rm(staging, { recursive: true, force: true }); }
    }
    if (action === 'toolkits.select' || action === 'toolkits.rollback') {
        let originalSelection: string | null = null, originalLock: string | null = null;
        let committed: Selection | undefined;
        const result = await mutateProject(host, async () => {
            const file = await projectFile(host.project.path, selectionFile);
            originalSelection = await fs.readFile(file, 'utf8').catch(error => { if (error.code === 'ENOENT') return null; throw error; });
            originalLock = await fs.readFile(await projectFile(host.project.path, 'nodu.lock.json'), 'utf8').catch(error => { if (error.code === 'ENOENT') return null; throw error; });
            const current = originalSelection ? validateSelection(JSON.parse(originalSelection)) : null;
            const id = action === 'toolkits.rollback' ? current?.history.at(-1) : args.id;
            if (!id) throw workbenchError('toolkitHistory', '没有可回退的工具包版本。');
            const checked = await selectedToolkit(id, host);
            const { root } = checked;
            if ((await checkMembers(checked, host.signal)).length) throw workbenchError('toolkitDamaged', '请先修复工具包再切换。');
            const history = action === 'toolkits.rollback' ? current!.history.slice(0, -1)
                : id === (current?.digest ?? 'builtin') ? current?.history ?? [] : [...(current?.history || []), current?.digest || 'builtin'].slice(-10);
            const next: Selection = { schema: 1, digest: id as string, history };
            await writeTransaction(host.project.path, { [selectionFile]: jsonText(next) });
            committed = next;
            return { ...next, version: checked.manifest.version, root };
        });
        try {
            if (host.signal?.aborted) throw workbenchError('cancelled', '工具包切换已停止。');
            await host.request('acceptToolkit', { path: host.project.path });
            return result;
        } catch (error) {
            await mutateProject({ ...host, signal: undefined }, async () => {
                const current = await readJson<Selection | null>(await projectFile(host.project.path, selectionFile), null);
                if (jsonText(current) !== jsonText(committed)) throw workbenchError('toolkitConflict', '工具包选择已被另一窗口修改，已保留最新选择。');
                await writeTransaction(host.project.path, { [selectionFile]: originalSelection, 'nodu.lock.json': originalLock });
            });
            await host.request('acceptToolkit', { path: host.project.path }).catch(() => undefined);
            throw error;
        }
    }
    throw workbenchError('badRequest', '不支持的工具包操作。');
}

function validateSelection(value: unknown): Selection {
    const selection = value as Selection;
    const validId = (id: unknown): boolean => typeof id === 'string' && (id === 'builtin' || /^[a-f0-9]{64}$/.test(id));
    if (!selection || selection.schema !== 1 || !validId(selection.digest) || !Array.isArray(selection.history)
        || selection.history.length > 10 || selection.history.some(id => !validId(id))) throw workbenchError('invalidToolkit', '工程工具包选择记录无效。');
    return selection;
}
