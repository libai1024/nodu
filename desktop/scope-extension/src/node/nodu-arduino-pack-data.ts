// SPDX-License-Identifier: MIT
import { createHash } from 'node:crypto';
import { createWriteStream, promises as fs } from 'node:fs';
import type { FileHandle } from 'node:fs/promises';
import { pipeline } from 'node:stream/promises';
import { promisify } from 'node:util';
import { createInflateRaw, inflateRaw } from 'node:zlib';
import { checkedArduinoFile, relative, repair } from './nodu-arduino-files';
import type { ArduinoOfflineFile, ArduinoOfflineManifest } from './nodu-arduino-offline';

const inflate = promisify(inflateRaw);
const invalid = (): never => { throw repair('ESP32 离线包描述'); };
const MiB = 1024 * 1024;
interface FileInfo { path: string; sha256: string; size: number }
interface Member extends FileInfo { start: number }
export interface CompressedPackIndex {
    data: Member & { ranges: [number, number][] };
    editor: (Member & { executable: boolean; packed: number })[];
}
export interface PackEntry { file: FileInfo; start: number; packed?: number; executable?: boolean }
export interface PackData { size: number; ranges: Map<string, [number, number]> }

function bounds(start: number, length: number, previous: number, limit: number): number {
    if (!Number.isSafeInteger(start) || start < previous || !Number.isSafeInteger(length)
        || length <= 0 || start + length > limit) { return invalid(); }
    return start + length;
}

function validFile(file: Member): boolean {
    return !!file && relative(file.path) && /^[a-f0-9]{64}$/.test(file.sha256)
        && Number.isSafeInteger(file.size) && file.size > 0 && file.size <= 256 * MiB;
}

/** Only use the signed application's ranges. ZIP member names supplied by a user never become paths. */
export function addPackData(manifest: ArduinoOfflineManifest, pack: CompressedPackIndex & { size: number },
    entries: PackEntry[], end: number): PackData {
    const { data, editor } = pack;
    const files = manifest.files.filter(f => ['native', 'profile', 'index'].includes(f.kind));
    if (!validFile(data) || data.path !== 'Arduino-Data.zip' || !Array.isArray(data.ranges)
        || !files.length || data.ranges.length !== files.length || !Array.isArray(editor) || editor.length > 2048) { return invalid(); }
    end = bounds(data.start, data.size, end, pack.size);
    const ranges = new Map<string, [number, number]>();
    let cursor = 0;
    files.forEach((f, i) => {
        const range = data.ranges[i];
        if (!Array.isArray(range) || range.length !== 2 || f.size > 128 * MiB || range[1] > 128 * MiB) { return invalid(); }
        cursor = bounds(range[0], range[1], cursor, data.size);
        ranges.set(f.path, range);
    });
    entries.push({ file: data, start: data.start });
    const win = manifest.host === 'win32-x64';
    if (!win && manifest.host !== 'darwin-arm64') { return invalid(); }
    const exe = win ? '.exe' : '';
    const required = new Set(['arduino-language-server' + exe, 'arduino-clangd/bin/clangd' + exe,
        ...(win ? ['arduino-clangd-launcher.exe'] : [])]);
    const paths = new Set<string>();
    let total = 0;
    for (const item of editor) {
        if (!validFile(item)) { return invalid(); }
        const name = item.path;
        if (paths.has(name.toLowerCase()) || item.executable !== required.has(name)
            || !item.executable && name !== 'ARDUINO-LANGUAGE-TOOLS.json' && name !== 'arduino-clangd/LICENSE.TXT'
                && !/^arduino-clangd\/lib\/clang\/\d+\/include\/[\w./+-]+$/.test(name)) { return invalid(); }
        paths.add(name.toLowerCase());
        required.delete(name);
        total += item.size;
        if (total > 512 * MiB) { return invalid(); }
        end = bounds(item.start, item.packed, end, pack.size);
        entries.push({ file: { path: 'editor/' + name, size: item.size, sha256: item.sha256 },
            start: item.start, packed: item.packed, executable: item.executable });
    }
    if (required.size || !paths.has('arduino-language-tools.json')) { return invalid(); }
    return { size: data.size, ranges };
}

/** Inflate one requested Core/index file. The working profile is the only uncompressed copy. */
export async function readPackData(source: { home: string; prefix: string; data?: PackData }, file: ArduinoOfflineFile,
    signal?: AbortSignal): Promise<Buffer> {
    const range = source.data?.ranges.get(file.path);
    if (!range || file.size > 128 * MiB) { return invalid(); }
    signal?.throwIfAborted();
    const [start, size] = range;
    const name = await checkedArduinoFile(source.home, source.prefix + '/Arduino-Data.zip', false);
    const handle = await fs.open(name, 'r');
    try {
        const stat = await handle.stat();
        if (!stat.isFile() || stat.nlink !== 1 || stat.size !== source.data!.size) { return invalid(); }
        const input = Buffer.allocUnsafe(size);
        for (let offset = 0; offset < size;) {
            signal?.throwIfAborted();
            const { bytesRead } = await handle.read(input, offset, size - offset, start + offset);
            if (!bytesRead) { return invalid(); }
            offset += bytesRead;
        }
        const bytes = await inflate(input, { maxOutputLength: Math.max(1, file.size) }).catch(() => undefined);
        signal?.throwIfAborted();
        if (!bytes || bytes.length !== file.size || createHash('sha256').update(bytes).digest('hex') !== file.sha256) {
            throw Error('ESP32 平台文件已损坏，请重新下载或导入离线包。');
        }
        return bytes;
    } finally { await handle.close(); }
}

export async function extractEditorFile(source: FileHandle, entry: PackEntry, target: string, signal: AbortSignal): Promise<void> {
    const hash = createHash('sha256');
    let count = 0;
    const fail = (): never => { throw Error('ESP32 编辑工具校验失败，请重新下载或导入离线包。'); };
    // All entries share the selected file handle. Creating a ReadStream per
    // entry would retain a close listener for every header until import ends.
    async function* compressed(): AsyncGenerator<Buffer> {
        for (let offset = 0; offset < entry.packed!;) {
            signal.throwIfAborted();
            const bytes = Buffer.allocUnsafe(Math.min(MiB, entry.packed! - offset));
            const { bytesRead } = await source.read(bytes, 0, bytes.length, entry.start + offset);
            if (!bytesRead) { fail(); }
            yield bytes.subarray(0, bytesRead);
            offset += bytesRead;
        }
    }
    try {
        await pipeline(compressed(),
            createInflateRaw(), async function* (chunks: AsyncIterable<Buffer>) {
                for await (const chunk of chunks) {
                    count += chunk.length;
                    if (count > entry.file.size) { fail(); }
                    hash.update(chunk);
                    yield chunk;
                }
            }, createWriteStream(target, { flags: 'wx', mode: entry.executable ? 0o700 : 0o600 }), { signal });
    } catch (error) {
        signal.throwIfAborted();
        if ((error as NodeJS.ErrnoException).code?.startsWith('Z_')) { fail(); }
        throw error;
    }
    if (count !== entry.file.size || hash.digest('hex') !== entry.file.sha256) { fail(); }
}
