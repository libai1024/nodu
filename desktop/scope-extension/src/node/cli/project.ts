// SPDX-License-Identifier: MIT
import { promises as fs } from 'fs';
import { dirname, join, resolve } from 'path';
import { CliError } from './errors';

/** Nearest directory at or above `start` that holds a `nodu.json`. */
export async function findProjectRoot(start: string): Promise<string | undefined> {
    let current = resolve(start);
    for (;;) {
        const stat = await fs.stat(join(current, 'nodu.json')).catch(() => undefined);
        if (stat?.isFile()) return current;
        const parent = dirname(current);
        if (parent === current) return undefined;
        current = parent;
    }
}

/** `--project` or the working directory, resolved to a canonical project root. */
export async function resolveProjectRoot(requested: readonly string[], cwd: string): Promise<string> {
    if (requested.length > 1) throw new CliError('usage', '此命令只能指定一个 --project。');
    const start = resolve(cwd, requested[0] ?? '.');
    const exists = await fs.stat(start).catch(() => undefined);
    if (requested.length && !exists?.isDirectory()) throw new CliError('noProject', `工程目录不存在：${start}`);
    const root = await findProjectRoot(start);
    if (!root) {
        throw new CliError('noProject', requested.length
            ? `${start} 及其上级目录中没有 nodu.json。`
            : '当前目录及其上级目录中没有 nodu.json。进入工程目录，或使用 --project <目录>。');
    }
    return fs.realpath(root);
}
