// SPDX-License-Identifier: MIT
import { randomUUID } from 'node:crypto';
import { promises as fs } from 'node:fs';
import { join } from 'node:path';

/** Serialize users of the mutable Arduino profile across backend processes.
 * Publish a non-empty directory atomically. Removal is specific to the original
 * owner's marker, so a concurrent stale-lock reaper cannot remove a new owner. */
export async function lockArduinoHome(home: string): Promise<() => Promise<void>> {
    const token = `${process.pid}-${randomUUID()}`;
    const lock = join(home, '.arduino-operation'), staging = lock + '.' + token;
    const busy = (): Error => new Error('其他窗口正在使用 Arduino 环境，请稍后重试。');
    const release = async (dir: string, owner: string): Promise<void> => {
        await fs.unlink(join(dir, owner)).catch(() => undefined);
        await fs.rmdir(dir).catch(() => undefined);
    };
    await fs.mkdir(staging);
    try {
        await fs.writeFile(join(staging, token), '', { flag: 'wx' });
        for (let attempt = 0; attempt < 3; ++attempt) {
            try {
                await fs.rename(staging, lock);
                return () => release(lock, token);
            } catch (error) {
                const stat = await fs.lstat(lock).catch(() => undefined);
                if (!stat) { if (attempt === 2) { throw error; } continue; }
                if (!stat.isDirectory() || stat.isSymbolicLink()) { throw busy(); }
            }
            const names = await fs.readdir(lock);
            if (!names.length) { await fs.rmdir(lock).catch(() => undefined); continue; }
            const match = /^(\d+)-[\da-f-]{36}$/.exec(names[0]);
            if (names.length !== 1 || !match || !Number.isSafeInteger(Number(match[1])) || !Number(match[1])) { throw busy(); }
            try { process.kill(Number(match[1]), 0); }
            catch (error) {
                if ((error as NodeJS.ErrnoException).code === 'ESRCH') { await release(lock, names[0]); continue; }
            }
            throw busy();
        }
        throw busy();
    } finally { await release(staging, token); }
}
