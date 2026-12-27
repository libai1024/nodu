// SPDX-License-Identifier: MIT
import { createHash } from 'node:crypto';
import { createReadStream, promises as fs } from 'node:fs';
import { join } from 'node:path';

export const repair = (detail: string): Error => new Error(`Arduino 内置环境不完整，请修复 Nodu 安装（${detail}）。`);
export const relative = (value: unknown): value is string => typeof value === 'string' && value.length > 0 && value.length < 2048
    && !/[\\\0\r\n:]/.test(value) && value.split('/').every(part => part && part !== '.' && part !== '..');

export async function digest(file: string, signal: AbortSignal): Promise<string> {
    const hash = createHash('sha256');
    for await (const chunk of createReadStream(file, { signal })) { hash.update(chunk); }
    return hash.digest('hex');
}

/** The chosen root may be canonicalized; no child directory/file may redirect a bundled write. */
export async function checkedArduinoFile(root: string, name: string, create: boolean, directories = new Map<string, Promise<void>>()): Promise<string> {
    if (!relative(name)) { throw repair('资源路径'); }
    const parts = name.split('/'); let directory = root;
    for (const part of parts.slice(0, -1)) {
        directory = join(directory, part);
        let checked = directories.get(directory);
        if (!checked) {
            const current = directory;
            checked = (async () => {
                let stat = await fs.lstat(current).catch(error => { if (error.code === 'ENOENT' && create) { return undefined; } throw error; });
                if (!stat) {
                    await fs.mkdir(current).catch(error => { if (error.code !== 'EEXIST') { throw error; } });
                    stat = await fs.lstat(current);
                }
                if (!stat.isDirectory() || stat.isSymbolicLink()) { throw repair('资源目录'); }
            })();
            directories.set(current, checked);
        }
        await checked;
    }
    const file = join(directory, parts.at(-1)!);
    const stat = await fs.lstat(file).catch(error => { if (error.code === 'ENOENT') { return undefined; } throw error; });
    if (stat && (!stat.isFile() || stat.isSymbolicLink())) { throw repair('资源文件'); }
    return file;
}
