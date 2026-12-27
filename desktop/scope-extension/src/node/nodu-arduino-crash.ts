// SPDX-License-Identifier: MIT
import { execFile } from 'node:child_process';
import { createHash } from 'node:crypto';
import { promises as fs } from 'node:fs';
import { basename, isAbsolute, join, relative } from 'node:path';
import { promisify } from 'node:util';
import type { CrashReport, SourceLocation } from '../common/nodu-records';
import { arduinoInputDigest } from './nodu-arduino-project';
import { slimCompilerVersion } from './nodu-arduino-target';
import { artifactFile, buildsForProject } from './nodu-arduino-records';

export function crashAddresses(chip: string, log: string) {
    if (typeof log !== 'string' || log.length > 128 * 1024) throw new Error('日志过长，请只保留一次崩溃信息。');
    const ids = new Set([...log.matchAll(/ELF file SHA256:\s*([a-f0-9]{8,64})\b/gi)].map(m => m[1].toLowerCase()));
    if (ids.size !== 1) throw new Error('需要一次崩溃对应的 ELF file SHA256，无法用最近编译的固件代替。');
    const frames: { address: string; role: string }[] = [];
    if (chip === 'esp32c3') {
        for (const m of log.matchAll(/\b(MEPC|RA)\s*:\s*(0x[0-9a-f]{8})\b/gi)) {
            frames.push({ address: m[2], role: m[1].toUpperCase() === 'MEPC' ? '异常位置' : '返回地址' });
        }
    } else if (chip === 'esp32s3') {
        const core = log.match(/Core\s+(\d+)\s+(?:panic|register)/i)?.[1];
        for (const m of log.matchAll(/\b(0x[0-9a-f]{8}):0x[0-9a-f]{8}\b/gi)) {
            frames.push({ address: m[1], role: (core ? '核 ' + core + ' · ' : '') + '栈帧 ' + frames.length });
        }
    }
    if (!frames.length) throw new Error('未找到当前芯片的 MEPC / RA 或 Backtrace 地址。');
    return { id: [...ids][0], frames: frames.slice(0, 64) };
}

export async function resolveCrash(home: string, project: { path: string; chip: string }, log: string): Promise<CrashReport> {
    const { id, frames } = crashAddresses(project.chip, log);
    const matches = (await buildsForProject(home, project.path)).filter(r => r.target === project.chip && r.elfSha256?.startsWith(id));
    if (!matches.length || new Set(matches.map(r => r.elfSha256)).size !== 1) throw new Error('没有唯一匹配的 ELF。请确认工程、芯片及日志中的固件摘要。');
    const receipt = matches[0], base = join(home, 'builds', receipt.buildId, basename(project.path) + '.ino');
    const elf = await artifactFile(base + '.elf'), app = await artifactFile(base + '.bin');
    const sha = (b: Buffer): string => createHash('sha256').update(b).digest('hex');
    if (sha(elf) !== receipt.elfSha256 || sha(app) !== receipt.binarySha256 ||
        app.readUInt32LE(32) !== 0xabcd5432 || app.subarray(176,208).toString('hex') !== receipt.elfSha256 ||
        elf.readUInt16LE(18) !== (project.chip === 'esp32c3' ? 243 : 94)) throw new Error('应用、ELF 或架构不匹配，已拒绝定位。');
    const c3 = project.chip === 'esp32c3', prefix = c3 ? 'riscv32-esp-elf-' : 'xtensa-esp-elf-';
    const folder = join(home, 'data/internal');
    const folders = await fs.readdir(folder), name = c3 ? 'esp32_esp-rv32_' : 'esp32_esp-x32_';
    const tool = [slimCompilerVersion, '2601'].map(v => folders.find(dir => dir.startsWith(name + v + '_'))).find(Boolean);
    if (!tool) throw new Error('缺少对应的 ESP32 编译工具链，请先准备工具。');
    const exe = join(folder, tool, 'bin', prefix + 'addr2line' + (process.platform === 'win32' ? '.exe' : ''));
    const { stdout } = await promisify(execFile)(exe, ['-Cfe', base + '.elf', ...frames.map(f => f.address)], { timeout: 8000, windowsHide: true });
    const lines = stdout.split(/\r?\n/), locations: SourceLocation[] = [];
    for (const [i, frame] of frames.entries()) {
        const match = /^(.*):(\d+)(?: \(discriminator \d+\))?$/.exec(lines[2 * i + 1] || '');
        if (!match || !Number(match[2]) || !isAbsolute(match[1])) continue;
        const file = await fs.realpath(match[1]).catch(() => '');
        const rel = relative(project.path, file);
        if (!file || rel.startsWith('..') || isAbsolute(rel)) continue;
        locations.push({ ...frame, file, line: Number(match[2]), func: lines[2 * i] });
    }
    if (!locations.length) throw new Error('已匹配固件，但栈中没有可定位的工程源码。');
    return { receipt, locations, sourceChanged: receipt.inputDigest !== await arduinoInputDigest(project.path) };
}
