// SPDX-License-Identifier: MIT
import { createHash, randomUUID } from 'node:crypto';
import { promises as fs } from 'node:fs';
import { basename, join } from 'node:path';
import { isDeepStrictEqual } from 'node:util';
import type { BuildReceipt } from '../common/nodu-records';
import { checkedArduinoFile } from './nodu-arduino-files';

const sha = (data: string | Buffer): string => createHash('sha256').update(data).digest('hex');
export const projectRecord = (home: string, project: string): string => join(home, 'projects', sha(project));
export const artifactFiles = async (dir: string): Promise<string[]> => (await fs.readdir(dir))
    .filter(name => /\.(?:bin|elf)$/.test(name) || ['flash_args', 'build.options.json'].includes(name)).sort();

export async function artifactFile(path: string): Promise<Buffer> {
    const stat = await fs.lstat(path);
    if (!stat.isFile() || stat.size > 128 * 1024 * 1024) throw new Error('构建产物无效。');
    return fs.readFile(path);
}
export async function atomicRecord(path: string, data: unknown): Promise<void> {
    const tmp = path + '.' + randomUUID() + '.tmp';
    try {
        await fs.writeFile(tmp, JSON.stringify(data) + '\n', { flag: 'wx', mode: 0o600 });
        await fs.rename(tmp, path);
    } finally { await fs.rm(tmp, { force: true }); }
}

/** CLI sketch caches are mutable. Publish files together before issuing a build token. */
export async function captureBuild(home: string, project: { path: string; chip: string; fqbn: string; coreVersion: string },
    buildId: string, cache: string, inputDigest: string, dependencyDigest?: string) {
    if (!buildIdPattern.test(buildId)) throw new Error('无效的构建编号。');
    await fs.mkdir(home, { recursive: true });
    const parent = join(home, 'builds');
    const directory = await checkedArduinoFile(home, 'builds/' + buildId, true);
    await checkedArduinoFile(home, indexName(project.path, buildId + '.json'), true);
    const temp = await fs.mkdtemp(join(parent, '.prepare-'));
    const files: Record<string, string> = Object.create(null);
    const hash = createHash('sha256'), name = basename(project.path);
    try {
        for (const file of await artifactFiles(cache)) {
            const data = await artifactFile(join(cache, file));
            files[file] = sha(data);
            hash.update(file).update(data);
            await fs.writeFile(join(temp, file), data, { flag: 'wx' });
        }
        const binary = files[name + '.ino.bin'] || files[Object.keys(files).find(f => f.endsWith('.ino.bin')) || ''];
        if (!binary) throw new Error('编译未生成固件文件。');
        const receipt: BuildReceipt = { schema: 1, buildId, project: project.path, target: project.chip, configuration: project.fqbn,
            toolchain: 'Arduino CLI 1.5.1 / esp32 ' + project.coreVersion, inputDigest, dependencyDigest,
            binarySha256: binary, elfSha256: files[name + '.ino.elf'], bundle: hash.digest('hex'), createdAt: new Date().toISOString() };
        await fs.writeFile(join(temp, 'receipt.json'), JSON.stringify(receipt));
        await fs.rename(temp, directory);
        return { receipt, files, directory, artifacts: receipt.bundle };
    } finally { await fs.rm(temp, { recursive: true, force: true }); }
}

const buildIdPattern = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/;
const coordinatorId = /^[A-Za-z0-9_-]{1,100}$/;
const validHash = (value: unknown): value is string => typeof value === 'string' && /^[a-f0-9]{64}$/.test(value);
const indexName = (project: string, file: string): string => 'projects/' + sha(project) + '/' + file;

async function readRecord(path: string): Promise<unknown> {
    const stat = await fs.lstat(path);
    if (!stat.isFile() || stat.nlink !== 1 || stat.size > 512 * 1024) throw new Error('无效的 Arduino 记录。');
    return JSON.parse(await fs.readFile(path, 'utf8'));
}

function validReceipt(value: unknown, project: string, id: string): value is BuildReceipt {
    const r = value as Partial<BuildReceipt> | null;
    if (r?.schema !== 1 || r.project !== project || r.buildId !== id || typeof r.createdAt !== 'string') return false;
    const timestamp = Date.parse(r.createdAt);
    return Number.isFinite(timestamp) && new Date(timestamp).toISOString() === r.createdAt
        && typeof r.target === 'string' && typeof r.configuration === 'string' && typeof r.toolchain === 'string'
        && typeof r.inputDigest === 'string' && (r.dependencyDigest === undefined || typeof r.dependencyDigest === 'string')
        && validHash(r.bundle) && validHash(r.binarySha256) && (r.elfSha256 === undefined || validHash(r.elfSha256));
}

interface UploadRecord { operationId: string; buildId: string }

/** Only absence means "no upload". Corrupt or unreadable pointers must not unpin old firmware. */
export async function lastUploadRecord(home: string, project: string): Promise<UploadRecord | undefined> {
    try {
        const file = await checkedArduinoFile(home, indexName(project, 'last-upload.json'), false);
        const value = await readRecord(file) as Partial<UploadRecord> | null;
        if (typeof value?.operationId === 'string' && coordinatorId.test(value.operationId)
            && typeof value.buildId === 'string' && coordinatorId.test(value.buildId)) {
            return { operationId: value.operationId, buildId: value.buildId };
        }
    } catch (error) {
        if ((error as NodeJS.ErrnoException).code === 'ENOENT') return undefined;
    }
    throw new Error('无法确认上次上传记录，已保留历史固件。');
}

export async function buildsForProject(home: string, project: string): Promise<BuildReceipt[]> {
    const dir = projectRecord(home, project), records: BuildReceipt[] = [];
    for (const folder of [join(home, 'projects'), dir]) {
        if (!await fs.lstat(folder).then(stat => stat.isDirectory()).catch(() => false)) return [];
    }
    for (const name of await fs.readdir(dir).catch(() => [] as string[])) {
        const id = name.slice(0, -5);
        if (!name.endsWith('.json') || !buildIdPattern.test(id)) continue;
        const item = await readRecord(join(dir, name)).catch(() => undefined);
        if (validReceipt(item, project, id)) records.push(item);
    }
    return records.sort((a, b) => b.createdAt.localeCompare(a.createdAt));
}

async function fileIdentity(path: string): Promise<string> {
    const stat = await fs.lstat(path, { bigint: true });
    if (!stat.isFile() || stat.nlink !== 1n) throw new Error('构建文件已变化。');
    return [stat.dev, stat.ino, stat.size, stat.mtimeNs, stat.ctimeNs].join(':');
}

/** Never recursively remove a published build. The sketch cache and its build history have different owners. */
async function pruneBuild(home: string, old: BuildReceipt, last: UploadRecord | undefined): Promise<void> {
    const record = await checkedArduinoFile(home, indexName(old.project, old.buildId + '.json'), false);
    const manifest = await checkedArduinoFile(home, 'builds/' + old.buildId + '/receipt.json', false);
    const dir = join(home, 'builds', old.buildId);
    const files = await artifactFiles(dir), sketch = basename(old.project) + '.ino';
    const binary = files.includes(sketch + '.bin') ? sketch + '.bin' : files.find(file => file.endsWith('.ino.bin'));
    if (!binary || files.length + 1 !== (await fs.readdir(dir)).length) return;
    if (files.includes(sketch + '.elf') !== !!old.elfSha256) return;
    const paths = [...files.map(file => join(dir, file)), manifest, record];
    const identities = new Map<string, string>();
    for (const path of paths) identities.set(path, await fileIdentity(path));
    if (!isDeepStrictEqual(old, await readRecord(manifest)) || !isDeepStrictEqual(old, await readRecord(record))) return;

    const hash = createHash('sha256');
    for (const file of files) {
        const data = await artifactFile(join(dir, file));
        if (file === binary && sha(data) !== old.binarySha256) return;
        if (file === sketch + '.elf' && sha(data) !== old.elfSha256) return;
        hash.update(file).update(data);
    }
    if (hash.digest('hex') !== old.bundle) return;
    // A different window may have uploaded this build while the files were being checked.
    if (!isDeepStrictEqual(await lastUploadRecord(home, old.project), last)) return;
    for (const path of paths) if (identities.get(path) !== await fileIdentity(path)) return;
    for (const file of files) await fs.unlink(join(dir, file));
    await fs.unlink(manifest);
    await fs.rmdir(dir);
    await fs.unlink(record);
}

/** Publish only once the cache and source have been rechecked. Retain the last upload
 * and eight builds per sketch. A grace period protects concurrent desktop processes. */
export async function publishBuild(home: string, receipt: BuildReceipt): Promise<void> {
    if (!buildIdPattern.test(receipt.buildId)) throw new Error('无效的构建编号。');
    const file = await checkedArduinoFile(home, indexName(receipt.project, receipt.buildId + '.json'), true);
    await atomicRecord(file, receipt);
    const last = await lastUploadRecord(home, receipt.project).catch(() => null);
    if (last === null) return;
    const builds = await buildsForProject(home, receipt.project);
    if (last && !builds.some(build => build.buildId === last.buildId)) return;
    for (const old of builds.slice(8)) {
        if (old.buildId === last?.buildId || old.buildId === receipt.buildId || Date.parse(old.createdAt) >= Date.now() - 86400000) continue;
        try { await pruneBuild(home, old, last); }
        catch { /* A busy or incomplete build must not invalidate the new publication. */ }
    }
}
