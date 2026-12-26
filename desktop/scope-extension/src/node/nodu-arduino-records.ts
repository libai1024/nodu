// SPDX-License-Identifier: MIT
import { createHash, randomUUID } from 'node:crypto';
import { promises as fs } from 'node:fs';
import { basename, join } from 'node:path';
import type { BuildReceipt } from '../common/nodu-records';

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
    const parent = join(home, 'builds'), directory = join(parent, buildId);
    const index = projectRecord(home, project.path);
    await fs.mkdir(parent, { recursive: true });
    await fs.mkdir(index, { recursive: true });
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

export async function buildsForProject(home: string, project: string): Promise<BuildReceipt[]> {
    const dir = projectRecord(home, project), records: BuildReceipt[] = [];
    for (const name of await fs.readdir(dir).catch(() => [] as string[])) {
        if (!/^[a-f0-9-]{36}\.json$/.test(name)) continue;
        const item = await fs.readFile(join(dir, name), 'utf8').then(s => JSON.parse(s) as BuildReceipt).catch(() => undefined);
        if (item?.schema === 1 && item.project === project && name === item.buildId + '.json') records.push(item);
    }
    return records.sort((a, b) => b.createdAt.localeCompare(a.createdAt));
}


/** Publish only once the cache and source have been rechecked. Retain the last upload
 * and eight builds per sketch. A grace period protects concurrent desktop processes. */
export async function publishBuild(home: string, receipt: BuildReceipt): Promise<void> {
    const index = projectRecord(home, receipt.project);
    await atomicRecord(join(index, receipt.buildId + '.json'), receipt);
    const last = await fs.readFile(join(index, 'last-upload.json'), 'utf8').then(text => JSON.parse(text)?.buildId).catch(() => undefined);
    const builds = await buildsForProject(home, receipt.project);
    for (const old of builds.slice(8)) {
        if (old.buildId === last || old.buildId === receipt.buildId || !(Date.parse(old.createdAt) < Date.now() - 86400000)) continue;
        const dir = join(home, 'builds', old.buildId);
        const saved = await fs.readFile(join(dir, 'receipt.json'), 'utf8').then(JSON.parse).catch(() => undefined);
        if (saved?.project !== receipt.project || saved.buildId !== old.buildId || saved.bundle !== old.bundle) continue;
        try {
            await fs.rm(dir, { recursive: true, force: true });
            await fs.rm(join(index, old.buildId + '.json'), { force: true });
        } catch { /* A busy build can be pruned on the next successful compile. */ }
    }
}
