// SPDX-License-Identifier: MIT
import { createHash, randomUUID } from 'node:crypto';
import { constants, promises as fs, type Stats } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { debuglog } from 'node:util';
import { checkedArduinoFile, digest, relative, repair } from './nodu-arduino-files';
import { readPackData } from './nodu-arduino-pack-data';
import { ArduinoPack, installedArduinoPack, MissingArduinoPack, optionalArduinoPack, PackSource } from './nodu-arduino-pack';
import { arduinoResources } from './nodu-arduino-paths';

export interface ArduinoOfflineFile {
    path: string; target?: string; kind: 'index' | 'package' | 'cli' | 'profile' | 'native' | 'source' | 'license';
    sha256: string; size: number; mode?: number;
}
export interface ArduinoOfflineManifest {
    schemaVersion: 1; id: string; host: string; cliVersion: string; coreVersion: string; files: ArduinoOfflineFile[];
    components?: { id: string; archive?: string }[];
    slimmedPackages?: Record<string, { slimmedSize: number; slimmedSha256: string }>;
}
export interface ArduinoOfflineBundle { root: string; manifest: ArduinoOfflineManifest; packSource?: PackSource }
interface Receipt { sha256: string; size: number; mtimeMs: number; ctimeMs: number; ino: number }
export interface ArduinoStaging {
    archives: ReadonlySet<string>;
    profile: { record: ArduinoOfflineFile; bytes: Buffer };
}
type Staging = 'stage' | 'reuse' | ArduinoStaging;
type ArchivePolicy = 'stage' | 'reuse' | ((bundle: ArduinoOfflineBundle) => Promise<Staging>);
const isArchive = (file: ArduinoOfflineFile): boolean => file.kind === 'package' || file.kind === 'cli';
const pending = new Map<string, { policy: ArchivePolicy; work: Promise<ArduinoOfflineManifest | undefined> }>();
/** Publishing validates licenses/source too. Runtime only reads the explicitly allowed application payload. */
export function validateArduinoOfflineManifest(value: unknown, host: string): ArduinoOfflineManifest {
    const manifest = value as ArduinoOfflineManifest;
    if (!/^(?:darwin|linux|win32)-(?:arm64|x64)$/.test(host) || !manifest || manifest.schemaVersion !== 1 || manifest.host !== host || manifest.cliVersion !== '1.5.1'
        || manifest.coreVersion !== '3.3.12' || typeof manifest.id !== 'string' || !/^[\w.-]{1,160}$/.test(manifest.id)
        || !Array.isArray(manifest.files) || !manifest.files.length || manifest.files.length > 50_000) { throw repair('资源清单'); }
    const paths = new Set<string>(), targets = new Set<string>();
    for (const file of manifest.files) {
        if (!file || !relative(file.path) || paths.has(file.path) || !/^[a-f0-9]{64}$/.test(file.sha256)
            || !Number.isSafeInteger(file.size) || file.size < 0 || file.size > 16 * 1024 ** 3
            || (file.mode !== undefined && ![0o644, 0o755].includes(file.mode))) { throw repair('资源条目'); }
        paths.add(file.path);
        if (file.kind === 'source' || file.kind === 'license') {
            if (file.target !== undefined) { throw repair('源码与许可位置'); }
            continue;
        }
        if (!relative(file.target) || targets.has(file.target)) { throw repair('资源目标'); }
        targets.add(file.target);
        const valid = file.kind === 'index' ? /^data\/(?:package_index\.json(?:\.sig)?|package_esp32_index\.json|library_index\.json(?:\.sig)?)$/.test(file.target)
            : file.kind === 'package' ? /^downloads\/packages\/[^/]+$/.test(file.target)
            : file.kind === 'cli' ? /^downloads\/arduino-cli_1\.5\.1_[^/]+\.(?:tar\.gz|zip)$/.test(file.target)
            : file.kind === 'native' ? file.target === `tools/ctags/${host}/ctags` && file.mode === 0o755
            : file.kind === 'profile' && /^data\/internal\/esp32_esp32_3\.3\.12_feadd113249efafd\/.+/.test(file.target);
        if (!valid) { throw repair('资源目标范围'); }
    }
    if (!manifest.files.some(file => file.kind === 'cli') || !manifest.files.some(file => file.kind === 'profile' && file.target?.endsWith('/boards.txt'))
        || !manifest.files.some(file => file.target === 'data/package_index.json')) { throw repair('基础资源'); }
    return manifest;
}

/** CLI can return zero for --only-compilation-database even when a profile dependency failed. */
export function arduinoInitializationErrors(output: string): string[] {
    return output.split(/\r?\n/).filter(line => /^(?:Error (?:initializing|downloading|installing)|Library .+ not found)|Download failed:/.test(line));
}

export function arduinoOfflineRoot(): string { return process.env.NODU_ARDUINO_OFFLINE_BUNDLES || join(arduinoResources(), 'offline'); }

/** A stable, read-only path for consumers that verify archive bytes independently. */
export async function bundledArduinoArchive(root: string, host: string, file: ArduinoOfflineFile, packSource?: PackSource): Promise<string> {
    if (!isArchive(file)) { throw repair('归档类型'); }
    const path = packSource ? await checkedArduinoFile(packSource.home, packSource.prefix + '/' + file.path, false)
        : await checkedArduinoFile(root, `${host}/${file.path}`, false);
    if ((await fs.lstat(path)).size !== file.size) { throw repair(file.path); }
    return path;
}

/** Read the pinned profile itself, independently of any mutable CLI cache. */
export async function readBundledProfile({ root, manifest, packSource }: ArduinoOfflineBundle, record: ArduinoOfflineFile): Promise<Buffer> {
    if (record.kind !== 'profile' || record.size > 16 * 1024 ** 2) { throw repair('平台元数据'); }
    if (packSource?.data) { return readPackData(packSource, record); }
    const name = await checkedArduinoFile(root, `${manifest.host}/${record.path}`, false).catch(() => { throw repair(record.path); });
    if ((await fs.lstat(name).catch(() => undefined))?.size !== record.size) { throw repair(record.path); }
    const bytes = await fs.readFile(name);
    if (createHash('sha256').update(bytes).digest('hex') !== record.sha256) { throw repair(record.path); }
    return bytes;
}

const unchanged = (before: Stats, after: Stats): boolean => after.isFile() && before.dev === after.dev && before.ino === after.ino
    && before.size === after.size && before.mtimeMs === after.mtimeMs && before.ctimeMs === after.ctimeMs && before.nlink === after.nlink;
const trace = debuglog('nodu-arduino');
const busyFile = (code?: string): boolean => code === 'EBUSY' || code === 'EPERM' || code === 'EACCES';

/** Reclaim only byte-identical, recoverable downloads after a successful profile install.
 * Neither seed receipts nor an installed-tool stamp authorize deleting an arbitrary file. */
export async function reclaimArduinoArchives(home: string, manifest: ArduinoOfflineManifest, signal: AbortSignal,
    root = arduinoOfflineRoot(), packSource?: PackSource): Promise<number> {
    validateArduinoOfflineManifest(manifest, manifest.host);
    let bytes = 0;
    for (const file of manifest.files) {
        if (signal.aborted) { break; }
        if (!isArchive(file) || !file.target) { continue; }
        let verified: { original: Stats; copy: Stats } | undefined;
        // A Windows reader may release a large archive shortly after the CLI exits.
        // Every retry must resolve both paths again, without cached directory checks.
        for (const wait of [0, 75, 200, 500, 1000]) {
            let step = 'copy';
            try {
                if (wait) { await delay(wait, undefined, { signal }); }
                const target = await checkedArduinoFile(home, file.target, false), copy = await fs.lstat(target);
                if (!copy.isFile() || copy.size !== file.size || copy.nlink !== 1) {
                    trace('keeping %s (size %s, expected %s, links %s)', file.path, copy.size, file.size, copy.nlink); break;
                }
                step = 'source';
                const source = await bundledArduinoArchive(root, manifest.host, file, packSource), original = await fs.lstat(source);
                if (!original.isFile() || (original.dev === copy.dev && original.ino === copy.ino)) { trace('keeping %s (same file)', file.path); break; }
                if (!verified) {
                    step = 'digest';
                    if (await digest(source, signal) !== file.sha256 || await digest(target, signal) !== file.sha256) {
                        trace('keeping %s (digest mismatch)', file.path); break;
                    }
                    verified = { original, copy };
                }
                step = 'recheck';
                if (!unchanged(verified.original, await fs.lstat(await bundledArduinoArchive(root, manifest.host, file, packSource)))
                    || !unchanged(verified.copy, await fs.lstat(await checkedArduinoFile(home, file.target, false))) || signal.aborted) {
                    trace('keeping %s (identity changed or cancelled)', file.path); break;
                }
                step = 'unlink';
                await fs.unlink(target);
                bytes += copy.size;
                trace('reclaimed %s', file.path);
                break;
            } catch (error) {
                const code = (error as NodeJS.ErrnoException).code;
                if (code !== 'ENOENT') { trace('archive %s at %s (%s)', file.path, step, code ?? 'unverified'); }
                if (!busyFile(code) || signal.aborted) { break; }
            }
        }
    }
    return bytes;
}

/** Copies only verified, relocatable distribution inputs; never borrows Arduino IDE/Homebrew state. */
export async function seedArduinoOfflineBundle(home: string, signal: AbortSignal, progress: (text: string) => void,
    root = arduinoOfflineRoot(), host = `${process.platform}-${process.arch}`, policy: ArchivePolicy = 'stage', packHome = home): Promise<ArduinoOfflineManifest | undefined> {
    const key = `${resolve(home)}\0${resolve(root)}\0${host}\0${resolve(packHome)}`;
    const existing = pending.get(key);
    if (existing) {
        const result = await existing.work; signal.throwIfAborted();
        if (typeof policy !== 'function' && typeof existing.policy !== 'function'
            && (existing.policy === 'stage' || policy === 'reuse')) { return result; }
        // A repair must not inherit a warm scan which deliberately omitted archives.
        return seedArduinoOfflineBundle(home, signal, progress, root, host, policy, packHome);
    }
    const operation = seed(home, signal, progress, root, host, policy, packHome); pending.set(key, { policy, work: operation });
    try { return await operation; } finally { if (pending.get(key)?.work === operation) { pending.delete(key); } }
}

export async function readArduinoOfflineManifest(root: string, host: string): Promise<{
    manifest: ArduinoOfflineManifest; contents: string; directory: string; pack?: ArduinoPack;
} | undefined> {
    if (!/^(?:darwin|linux|win32)-(?:arm64|x64)$/.test(host)) { throw repair('系统类型'); }
    const directory = join(root, host), manifestFile = join(directory, 'manifest.json');
    const stat = await fs.lstat(manifestFile).catch(error => { if (error.code === 'ENOENT') { return undefined; } throw error; });
    if (!stat) {
        if (process.env.NODU_ARDUINO_OFFLINE_BUNDLES || await fs.access(join(root, 'required.json')).then(() => true, () => false)) { throw repair('缺少当前系统工具包'); }
        return undefined; // Source checkouts may intentionally use the existing development/download flow.
    }
    if (!stat.isFile() || stat.isSymbolicLink() || stat.size > 16 * 1024 * 1024) { throw repair('资源清单'); }
    const contents = await fs.readFile(manifestFile, 'utf8');
    const manifest = validateArduinoOfflineManifest(JSON.parse(contents), host);
    return { manifest, contents, directory, pack: await optionalArduinoPack(root, manifest, contents) };
}

async function seed(home: string, signal: AbortSignal, progress: (text: string) => void, root: string, host: string,
    policy: ArchivePolicy, packHome: string): Promise<ArduinoOfflineManifest | undefined> {
    signal.throwIfAborted();
    const bundle = await readArduinoOfflineManifest(root, host);
    if (!bundle) { return undefined; }
    const { manifest, contents, directory, pack } = bundle;
    const packSource = pack && await installedArduinoPack(packHome, pack);
    if (pack && !packSource) {
        throw new MissingArduinoPack(pack.name);
    }
    const staging = typeof policy === 'function' ? await policy({ root, manifest, packSource }) : policy;
    const projection = typeof staging === 'object' ? staging.profile : undefined;
    await fs.mkdir(home, { recursive: true }); home = await fs.realpath(home);
    const source = await fs.realpath(directory), manifestHash = createHash('sha256').update(contents).digest('hex');
    // Cache directory checks only for this scan: later calls still detect a replaced symlink.
    const directories = new Map<string, Promise<void>>();
    const receiptFile = await checkedArduinoFile(home, `.offline-receipts/${manifestHash}.json`, true, directories);
    let receipts: Record<string, Receipt> = Object.create(null);
    try { const value = JSON.parse(await fs.readFile(receiptFile, 'utf8')); if (value && typeof value === 'object' && !Array.isArray(value)) { receipts = value; } } catch { /* A receipt is only an optimization. */ }
    const next: Record<string, Receipt> = Object.create(null);
    const files = manifest.files.filter(file => file.target);
    let completed = 0, repaired = 0;
    // Bound IO concurrency for thousands of small Core source files and large compiler archives.
    const stage = async (record: ArduinoOfflineFile): Promise<void> => {
        signal.throwIfAborted();
        const bytes = projection?.record === record ? projection.bytes : undefined;
        const file = bytes ? { ...record, size: bytes.length, sha256: createHash('sha256').update(bytes).digest('hex') } : record;
        const target = await checkedArduinoFile(home, file.target!, true, directories);
        if (isArchive(file) && (staging === 'reuse' || typeof staging === 'object' && !staging.archives.has(file.path))) { ++completed; return; }
        if (file.target === 'data/library_index.json.sig') {
            const paired = files.find(item => item.target === file.target!.slice(0, -4));
            const indexFile = target.slice(0, -4), indexStat = await fs.lstat(indexFile).catch(() => undefined);
            if (indexStat) {
                if (!indexStat.isFile() || indexStat.isSymbolicLink()) { throw repair('索引文件'); }
                // Never attach an old signature to an index merged with bundled or user-requested library records.
                if (!paired || await digest(indexFile, signal) !== paired.sha256) { ++completed; return; }
            }
        }
        let actual = await fs.lstat(target).catch(error => { if (error.code === 'ENOENT') { return undefined; } throw error; });
        if (process.platform !== 'win32' && actual && file.mode !== undefined && (actual.mode & 0o777) !== file.mode) {
            await fs.chmod(target, file.mode); actual = await fs.lstat(target);
        }
        const saved = receipts[file.target!];
        // Libraries may grow through explicit user actions. Board/builtin indexes stay at the release snapshot:
        // CLI chooses its builtin tool versions from package_index, so preserving a newer copy would download.
        const preserveIndex = file.target!.startsWith('data/library_index.json') && actual && (file.target!.endsWith('.sig')
            || await fs.readFile(target, 'utf8').then(text => { try { return !!JSON.parse(text); } catch { return false; } }));
        const known = actual && actual.size === file.size && saved?.sha256 === file.sha256 && saved.size === actual.size
            && saved.mtimeMs === actual.mtimeMs && saved.ctimeMs === actual.ctimeMs && saved.ino === actual.ino;
        if (!preserveIndex && !known && !(actual?.size === file.size && await digest(target, signal) === file.sha256)) {
            if (repaired++ === 0) { progress('正在初始化 Arduino 环境'); }
            const temporary = join(dirname(target), `.nodu-${randomUUID()}.tmp`);
            try {
                if (bytes) { await fs.writeFile(temporary, bytes, { flag: 'wx' }); }
                else if (packSource?.data && !isArchive(file)) {
                    await fs.writeFile(temporary, await readPackData(packSource, file, signal), { flag: 'wx' });
                } else {
                    const input = await (isArchive(file) && packSource
                        ? bundledArduinoArchive(root, host, file, packSource) : checkedArduinoFile(source, file.path, false, directories))
                        .catch(error => { if (error.code === 'ENOENT') { throw repair(file.path); } throw error; });
                    const inputStat = await fs.lstat(input).catch(() => { throw repair(file.path); });
                    if (inputStat.size !== file.size) { throw repair(file.path); }
                    await fs.copyFile(input, temporary, constants.COPYFILE_EXCL | constants.COPYFILE_FICLONE);
                }
                if (await digest(temporary, signal) !== file.sha256) { throw repair(file.path); }
                if (process.platform !== 'win32') { await fs.chmod(temporary, file.mode ?? 0o644); }
                signal.throwIfAborted(); await fs.rename(temporary, target);
            } finally { await fs.rm(temporary, { force: true }); }
            actual = await fs.lstat(target);
        }
        if (!preserveIndex && actual) { next[file.target!] = { sha256: file.sha256, size: actual.size, mtimeMs: actual.mtimeMs, ctimeMs: actual.ctimeMs, ino: actual.ino }; }
        if (++completed % 400 === 0 && repaired) { progress(`初始化 Arduino 环境 ${completed} / ${files.length}`); }
    };
    let cursor = 0;
    const workers = await Promise.allSettled(Array.from({ length: Math.min(4, files.length) }, async () => {
        for (;;) {
            const record = files[cursor++]; if (!record) { return; }
            if (record !== projection?.record) { await stage(record); }
        }
    }));
    const failure = workers.find((worker): worker is PromiseRejectedResult => worker.status === 'rejected');
    if (failure) { throw failure.reason; }
    // A failed switch must leave the previous working platform declaration intact.
    if (projection) { await stage(projection.record); }
    signal.throwIfAborted();
    const temporary = `${receiptFile}.${randomUUID()}.tmp`;
    try { await fs.writeFile(temporary, JSON.stringify(next) + '\n', { flag: 'wx' }); signal.throwIfAborted(); await fs.rename(temporary, receiptFile); }
    finally { await fs.rm(temporary, { force: true }); }
    return manifest;
}
