// SPDX-License-Identifier: MIT
import { createHash } from 'node:crypto';
import { promises as fs } from 'node:fs';
import { join } from 'node:path';
import { ArduinoPack, importArduinoPack, installedPackSize } from './nodu-arduino-pack';

const assetHosts = new Set(['release-assets.githubusercontent.com', 'objects.githubusercontent.com']);
const redirects = new Set([301, 302, 303, 307, 308]);
const mismatch = (): Error => new Error('ESP32 下载内容与当前版本不匹配，请重试或导入匹配的 ZIP。');

function releaseAsset(pack: ArduinoPack): string {
    const match = /^Nodu-(\d+\.\d+\.\d+)-esp32-(darwin-arm64|win32-x64)\.zip$/.exec(pack.name);
    if (!match || !pack.data || match[2] !== process.platform + '-' + process.arch) {
        throw new Error('当前版本仅支持本地导入 ESP32 离线包。');
    }
    return 'https://github.com/libai1024/nodu/releases/download/v' + match[1] + '/' + pack.name;
}

// Only the signed application's descriptor can select an asset. Never expose
// a signed redirect URL (or an underlying network exception containing it).
async function receive(file: string, pack: ArduinoPack, signal: AbortSignal, progress: (line: string) => void,
    request: typeof fetch): Promise<void> {
    let url = releaseAsset(pack);
    const timeout = new AbortController();
    const transfer = AbortSignal.any([signal, timeout.signal]);
    const timer = setTimeout(() => timeout.abort(), 60_000);
    let response: Response | undefined;
    const connection = (): Error => {
        signal.throwIfAborted();
        return new Error(timeout.signal.aborted ? '下载 ESP32 超时，请重试或选择本地 ZIP。' : '无法从 GitHub 下载 ESP32，请检查网络或选择本地 ZIP。');
    };
    try {
        progress('正在连接 GitHub…');
        for (let step = 0; ; step++) {
            transfer.throwIfAborted();
            response = await request(url, { signal: transfer, redirect: 'manual', credentials: 'omit',
                headers: { 'Accept-Encoding': 'identity' } }).catch(() => { throw connection(); });
            if (!redirects.has(response.status)) { break; }
            await response.body?.cancel().catch(() => {});
            const location = response.headers.get('location');
            const next = location && URL.canParse(location) ? new URL(location) : undefined;
            if (step >= 3 || !next || next.protocol !== 'https:' || !assetHosts.has(next.hostname)
                || next.username || next.password || next.port) { throw new Error('GitHub 下载地址异常，已停止下载。'); }
            url = next.href;
        }
        if (response.status === 404) { throw new Error('GitHub 尚未提供此版本的 ESP32 资源，请选择本地 ' + pack.name + '。'); }
        if (response.status !== 200 || !response.body) { throw connection(); }
        const length = response.headers.get('content-length');
        if (length !== null && length !== String(pack.size)) { throw mismatch(); }
        const output = await fs.open(file, 'wx', 0o600);
        const reader = response.body.getReader();
        let bytes = 0, percent = -1;
        const hash = createHash('sha256');
        try {
            for (;;) {
                signal.throwIfAborted();
                const { value, done } = await reader.read().catch(() => { throw connection(); });
                if (done) { break; }
                if (!value.byteLength) { continue; }
                timer.refresh();
                bytes += value.byteLength;
                if (bytes > pack.size) { throw mismatch(); }
                hash.update(value);
                await output.writeFile(value);
                const current = Math.floor(bytes * 100 / pack.size);
                if (current !== percent) { progress('正在下载 ESP32 离线包 ' + current + '%'); percent = current; }
            }
        } finally { reader.releaseLock(); await output.close(); }
        if (bytes !== pack.size || hash.digest('hex') !== pack.sha256) { throw mismatch(); }
    } finally {
        clearTimeout(timer);
        await response?.body?.cancel().catch(() => {});
    }
}

/** Exclusive access to home is held by the caller. The ZIP is temporary, even on cancellation. */
export async function downloadArduinoPack(home: string, pack: ArduinoPack, signal: AbortSignal, progress: (line: string) => void,
    request = globalThis.fetch): Promise<void> {
    signal.throwIfAborted();
    const space = await fs.statfs(home);
    if (space.bavail * space.bsize < pack.size + installedPackSize(pack)) {
        throw new Error('磁盘空间不足，请释放空间后重试。');
    }
    const stage = await fs.mkdtemp(join(home, '.esp32-download-'));
    try {
        const file = join(stage, 'download.zip');
        await receive(file, pack, signal, progress, request);
        await importArduinoPack(home, file, pack, signal, progress);
    } catch (error) {
        if (signal.aborted) { throw new Error('已停止下载或安装 ESP32。'); }
        if ((error as NodeJS.ErrnoException).code === 'ENOSPC') { throw new Error('磁盘空间不足，请释放空间后重试。'); }
        throw error;
    } finally { await fs.rm(stage, { force: true, recursive: true }); }
}
