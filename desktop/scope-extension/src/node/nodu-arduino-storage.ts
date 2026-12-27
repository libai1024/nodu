// SPDX-License-Identifier: MIT
import { createHash } from 'node:crypto';
import { promises as fs, type Stats } from 'node:fs';
import { basename, isAbsolute, join } from 'node:path';
import type { ArduinoStorage, ArduinoStorageChip } from '../common/nodu-arduino-storage-protocol';
import { arduinoReady, bundledEnvironmentIdentity } from './nodu-arduino-environment-cache';
import { checkedArduinoFile } from './nodu-arduino-files';
import { installedArduinoPack, installedPackKey, installedPackSize } from './nodu-arduino-pack';
import { arduinoOfflineRoot, readArduinoOfflineManifest } from './nodu-arduino-offline';
import { arduinoBuildPath } from './nodu-arduino-project';

interface Candidate { name: string; size: number; identity: string }
interface Scan { bytes: number; shared: number; historyBytes: number; esp32c3: number; esp32s3: number; files: Candidate[]; packs: Map<string, number> }
const stale = (): Error => new Error('编译缓存已变化，请刷新后重新确认。');
const identity = (s: Stats): string => [s.dev, s.ino, s.size, s.mtimeMs, s.ctimeMs, s.nlink].join('/');
const optional = (error: NodeJS.ErrnoException): undefined => { if (error.code !== 'ENOENT') { throw error; } };
const core = /^cache\/cores\/(?:esp32_esp32_esp32[cs]3_)?[a-f0-9]{32}$/i;
const sketch = /^cache\/sketches\/[a-f0-9]{32}$/i;
const generated = new Set(['boot_app0.bin', 'compile_commands.json', 'libraries.cache', 'includes.cache']);
const firmware = new Set(['bin', 'bootloader.bin', 'merged.bin', 'partitions.bin', 'elf', 'map']);

/** Recognize a CLI-owned cache by its internal metadata as well as its directory name.
 * Never read from or enumerate sketchLocation, which may refer to an unrelated project. */
async function cacheFilter(home: string, relative: string): Promise<((name: string) => boolean) | undefined> {
    if (core.test(relative)) {
        const marker = await fs.lstat(join(home, relative, '.last-used')).catch(optional);
        if (marker?.isFile() && marker.size === 0 && marker.nlink === 1) { return name => name === relative + '/core.a'; }
    }
    if (!sketch.test(relative)) { return; }
    const options = join(home, relative, 'build.options.json'), stat = await fs.lstat(options).catch(optional);
    if (!stat?.isFile() || stat.nlink !== 1 || stat.size > 512 * 1024) { return; }
    let parsed: { fqbn?: unknown; sketchLocation?: unknown };
    try { parsed = JSON.parse(await fs.readFile(options, 'utf8')); } catch { return; }
    const source = parsed?.sketchLocation;
    if (typeof source !== 'string' || !isAbsolute(source) || arduinoBuildPath(home, source) !== join(home, relative)
        || typeof parsed?.fqbn !== 'string' || !/^esp32:esp32:[\w-]+(?::|$)/.test(parsed.fqbn)) { return; }
    const prefix = basename(source) + '.ino.';
    return name => {
        const child = name.slice(relative.length + 1);
        return generated.has(child) || child.startsWith(prefix) && firmware.has(child.slice(prefix.length))
            || /^(?:sketch|libraries|core)\/.+\.(?:o|d|a)$/.test(child);
    };
}

async function scan(home: string, area: 'profile' | 'cache', signal?: AbortSignal): Promise<Scan> {
    const result: Scan = { bytes: 0, shared: 0, historyBytes: 0, esp32c3: 0, esp32s3: 0, files: [], packs: new Map() };
    const root = await fs.lstat(home).catch(optional);
    if (!root) { return result; }
    if (!root.isDirectory() || root.isSymbolicLink()) { throw new Error('Arduino 存储目录无效。'); }
    const visit = async (dir: string, filter?: (name: string) => boolean): Promise<void> => {
        if (dir && !filter) { filter = await cacheFilter(home, dir); }
        const entries = await fs.readdir(join(home, dir), { withFileTypes: true });
        const subdirs: string[] = [];
        for (let i = 0; i < entries.length; i += 32) {
            signal?.throwIfAborted();
            await Promise.all(entries.slice(i, i + 32).map(async entry => {
                if (entry.isSymbolicLink() || /[\\:\r\n]/.test(entry.name)) { return; }
                const name = dir ? dir + '/' + entry.name : entry.name;
                if (area === 'cache' && !dir && name !== 'cache') { return; }
                const stat = await fs.lstat(join(home, name)).catch(optional);
                if (stat?.isDirectory()) { subdirs.push(name); return; }
                if (!stat?.isFile()) { return; }
                result.bytes += stat.size;
                if (name.startsWith('offline-packs/')) {
                    const id = name.split('/')[1];
                    result.packs.set(id, (result.packs.get(id) ?? 0) + stat.size);
                }
                if (/^data\/internal\/esp32_(esp-rv32|esp32c3-libs)_/.test(name)) { result.esp32c3 += stat.size; }
                else if (/^data\/internal\/esp32_(esp-x32|esp32s3-libs)_/.test(name)) { result.esp32s3 += stat.size; }
                else if (/^(?:data|tools|bin)\//.test(name)) { result.shared += stat.size; }
                else if (name.startsWith('builds/') || name.startsWith('projects/')) { result.historyBytes += stat.size; }
                if (filter?.(name) && stat.nlink === 1) { result.files.push({ name, size: stat.size, identity: identity(stat) }); }
            }));
        }
        for (const name of subdirs) { await visit(name, filter); }
    };
    await visit('');
    return result;
}

function preview(home: string, files: Candidate[]): ArduinoStorage['cache'] {
    const hash = createHash('sha256').update(home);
    let bytes = 0;
    for (const item of files.sort((a, b) => a.name < b.name ? -1 : a.name > b.name ? 1 : 0)) {
        bytes += item.size; hash.update('\0' + item.name + '\0' + item.identity);
    }
    return { bytes, files: files.length, preview: hash.digest('hex') };
}

export async function arduinoStorage(directory: string): Promise<ArduinoStorage> {
    const root = await fs.lstat(directory).catch(optional);
    if (root && !root.isDirectory()) { throw new Error('Arduino 存储目录无效。'); }
    const home = root ? await fs.realpath(directory) : directory;
    const sizes = await scan(home, 'profile'), cache = preview(home, sizes.files);
    let bundle: ArduinoStorage['bundle'] = 'missing';
    let ready: readonly ArduinoStorageChip[] = [];
    let pack: ArduinoStorage['pack'];
    if (process.env.NODU_ARDUINO_CLI) { bundle = 'external'; }
    else {
        try {
            const resources = arduinoOfflineRoot();
            const offline = await readArduinoOfflineManifest(resources, process.platform + '-' + process.arch);
            if (offline) {
                bundle = 'available';
                if (offline.pack) {
                    const installed = !!root && !!await installedArduinoPack(home, offline.pack);
                    pack = { name: offline.pack.name, size: offline.pack.size, installed,
                        installedSize: installedPackSize(offline.pack), canDownload: !!offline.pack.data,
                        bytes: sizes.packs.get(installedPackKey(offline.pack)) ?? 0 };
                    if (!installed) { bundle = 'import'; }
                }
                const stamp = root && bundle === 'available' && await bundledEnvironmentIdentity(home, resources);
                if (stamp) { ready = (await arduinoReady(home, stamp))?.targets ?? []; }
            }
        } catch { bundle = 'invalid'; }
    }
    const chip = (name: ArduinoStorageChip): ArduinoStorage['chips'][ArduinoStorageChip] => ({
        bytes: sizes[name], state: ready.includes(name) ? 'ready' : sizes[name] ? 'unverified' : 'absent'
    });
    return { bytes: sizes.bytes, shared: sizes.shared, historyBytes: sizes.historyBytes, cache, bundle, pack,
        retained: sizes.bytes - sizes.shared - sizes.esp32c3 - sizes.esp32s3 - cache.bytes - (pack?.bytes ?? 0),
        chips: { esp32c3: chip('esp32c3'), esp32s3: chip('esp32s3') } };
}

/** Caller owns the profile lock. Never recursively remove a directory, or trust client paths. */
export async function clearArduinoCache(home: string, expected: string, signal: AbortSignal): Promise<number> {
    if (typeof expected !== 'string' || !/^[a-f0-9]{64}$/.test(expected)) { throw stale(); }
    const { files } = await scan(home, 'cache', signal);
    if (preview(home, files).preview !== expected) { throw stale(); }
    let removed = 0;
    for (const item of files) {
        signal.throwIfAborted();
        const file = await checkedArduinoFile(home, item.name, false);
        const stat = await fs.lstat(file).catch(optional);
        if (!stat?.isFile() || identity(stat) !== item.identity) { throw stale(); }
        signal.throwIfAborted();
        await fs.unlink(file);
        removed += item.size;
    }
    return removed;
}
