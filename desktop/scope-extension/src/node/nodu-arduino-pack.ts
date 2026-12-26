// SPDX-License-Identifier: MIT
import { createHash, randomUUID } from 'node:crypto';
import { promises as fs } from 'node:fs';
import { createRequire } from 'node:module';
import { isAbsolute, join } from 'node:path';
import { checkedArduinoFile, digest, repair } from './nodu-arduino-files';
import type { ArduinoOfflineFile, ArduinoOfflineManifest } from './nodu-arduino-offline';

export class MissingArduinoPack extends Error {
    constructor(readonly filename: string) {
        super('请在设置的 Arduino 存储中导入 ' + filename + '，再准备 ESP32 工具。');
    }
}

interface PackIndex {
    schema: 1; version: string; host: string; name: string; size: number; sha256: string; manifestSha256: string;
    entries: { path: string; start: number }[];
}
export interface ArduinoPack {
    name: string; size: number; sha256: string;
    entries: { file: ArduinoOfflineFile; start: number }[];
}
export interface PackSource { home: string; prefix: string }
const missing = (error: NodeJS.ErrnoException): undefined => { if (error.code !== 'ENOENT') { throw error; } };
const invalid = (): never => { throw repair('ESP32 离线包描述'); };
const previous = (home: string, pack: ArduinoPack): PackSource => ({ home, prefix: 'offline-packs/' + pack.sha256 });

/** The trusted base installation fixes the version, host, complete ZIP digest and the
 * ranges of the original, uncompressed tool archives. No path comes from a user ZIP. */
export async function optionalArduinoPack(root: string, manifest: ArduinoOfflineManifest, contents: string): Promise<ArduinoPack | undefined> {
    const path = join(root, 'required.json'), stat = await fs.lstat(path).catch(missing);
    if (!stat) { return; }
    if (!stat.isFile() || stat.size > 256 * 1024) { return invalid(); }
    const record = JSON.parse(await fs.readFile(path, 'utf8')) as { optionalPack?: PackIndex };
    const pack = record.optionalPack;
    if (pack === undefined) { return; }
    const version = createRequire(__filename)('@scope/studio-extension/package.json').version;
    const files = new Map(manifest.files.filter(f => f.kind === 'package' || f.kind === 'cli').map(f => [f.path, f]));
    if (!pack || pack.schema !== 1 || pack.version !== version || pack.host !== manifest.host
        || pack.name !== 'Nodu-' + version + '-esp32-' + manifest.host + '.zip'
        || !/^[a-f0-9]{64}$/.test(pack.sha256) || createHash('sha256').update(contents).digest('hex') !== pack.manifestSha256
        || !Number.isSafeInteger(pack.size) || pack.size <= 0 || pack.size > 4 * 1024 ** 3
        || !Array.isArray(pack.entries) || !files.size || pack.entries.length !== files.size) { return invalid(); }
    let end = 0;
    const entries = pack.entries.map(entry => {
        const file = files.get(entry?.path);
        if (!file || !/^(?:cli|downloads\/packages)\/[\w.+-]+\.zip$/.test(file.path)
            || !Number.isSafeInteger(entry.start) || entry.start < end || !file.size
            || entry.start + file.size > pack.size) { return invalid(); }
        files.delete(entry.path);
        end = entry.start + file.size;
        return { file, start: entry.start };
    });
    return { name: pack.name, size: pack.size, sha256: pack.sha256, entries };
}

async function stamp(source: PackSource, pack: ArduinoPack): Promise<string> {
    const hash = createHash('sha256').update(pack.sha256);
    for (const { file } of pack.entries) {
        const path = await checkedArduinoFile(source.home, source.prefix + '/' + file.path, false);
        const stat = await fs.lstat(path);
        if (stat.size !== file.size || stat.nlink !== 1) { return ''; }
        hash.update(JSON.stringify([file.path, stat.size, stat.mtimeMs, stat.ctimeMs, stat.ino]));
    }
    return hash.digest('hex');
}

/** A readiness hint only. Each consumer still verifies the file's actual digest. */
export async function installedArduinoPack(home: string, pack: ArduinoPack): Promise<PackSource | undefined> {
    const source = previous(home, pack);
    try {
        const receipt = await checkedArduinoFile(home, source.prefix + '/.verified', false);
        if ((await fs.lstat(receipt)).size !== 64) { return; }
        if ((await fs.readFile(receipt, 'utf8')) === await stamp(source, pack)) { return source; }
    } catch { /* Missing, redirected or incomplete. The settings page can offer a retry. */ }
    return undefined;
}

/** Caller owns the Arduino home lock. First verify the selected file using one open
 * handle, then hash every pinned range as it is streamed into private staging. */
export async function importArduinoPack(home: string, selected: string, pack: ArduinoPack, signal: AbortSignal,
    progress: (line: string) => void): Promise<void> {
    const wrong = (): Error => new Error('离线包不匹配或已损坏，请选择 ' + pack.name + '。');
    if (typeof selected !== 'string' || !isAbsolute(selected) || !/\.zip$/i.test(selected)
        || /^(?:\\\\|\/\/)|[\r\n\0]/.test(selected)) { throw wrong(); }
    signal.throwIfAborted();
    const stat = await fs.lstat(selected).catch(missing);
    if (!stat?.isFile() || stat.size !== pack.size) { throw wrong(); }
    const source = await fs.open(selected, 'r');
    let staging: string | undefined;
    try {
        const opened = await source.stat();
        if (opened.dev !== stat.dev || opened.ino !== stat.ino || opened.size !== pack.size) { throw wrong(); }
        const buffer = Buffer.allocUnsafe(1024 * 1024);
        const read = async (start: number, size: number, expected: string, target?: string): Promise<void> => {
            const output = target ? await fs.open(target, 'wx', 0o600) : undefined;
            try {
                const hash = createHash('sha256');
                for (let offset = 0; offset < size;) {
                    signal.throwIfAborted();
                    const { bytesRead } = await source.read(buffer, 0, Math.min(buffer.length, size - offset), start + offset);
                    if (!bytesRead) { throw wrong(); }
                    const chunk = buffer.subarray(0, bytesRead);
                    hash.update(chunk);
                    if (output) { await output.writeFile(chunk); }
                    offset += bytesRead;
                }
                if (hash.digest('hex') !== expected) { throw wrong(); }
            } finally { await output?.close(); }
        };
        progress('正在校验 ESP32 离线包');
        await read(0, pack.size, pack.sha256);
        signal.throwIfAborted();
        staging = await fs.mkdtemp(join(home, '.esp32-install-'));
        let index = 0;
        for (const { file, start } of pack.entries) {
            progress('正在导入 ESP32 离线资源 ' + (++index) + ' / ' + pack.entries.length);
            await read(start, file.size, file.sha256, await checkedArduinoFile(staging, file.path, true));
        }
        const destination = previous(home, pack);
        await checkedArduinoFile(home, 'offline-packs/.probe', true);
        const directory = join(home, destination.prefix);
        const existing = await fs.lstat(directory).catch(missing);
        signal.throwIfAborted();
        if (existing) {
            if (!existing.isDirectory()) { throw repair('离线包目录'); }
            // Only repair known files. Preflight all destinations before changing any.
            const replacements = [];
            for (const { file } of pack.entries) {
                const target = await checkedArduinoFile(home, destination.prefix + '/' + file.path, true);
                replacements.push({ target, file });
            }
            if (await installedArduinoPack(home, pack)) {
                let matches = true;
                for (const { file, target } of replacements) {
                    if (await digest(target, signal) !== file.sha256) { matches = false; break; }
                }
                if (matches) { return; }
            }
            const receipt = await checkedArduinoFile(home, destination.prefix + '/.verified', false);
            signal.throwIfAborted();
            await fs.rm(receipt, { force: true });
            for (const { file, target } of replacements) {
                await checkedArduinoFile(home, destination.prefix + '/' + file.path, false);
                await fs.rename(join(staging, file.path), target);
            }
        } else {
            await fs.rename(staging, directory);
            staging = undefined;
        }
        const proof = await stamp(destination, pack);
        if (!proof) { throw wrong(); }
        const receipt = await checkedArduinoFile(home, destination.prefix + '/.verified', false);
        const temp = receipt + '.' + randomUUID();
        try { await fs.writeFile(temp, proof, { flag: 'wx' }); await fs.rename(temp, receipt); }
        finally { await fs.rm(temp, { force: true }); }
    } finally {
        await source.close();
        if (staging) { await fs.rm(staging, { recursive: true, force: true }); }
    }
}
