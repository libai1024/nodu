// SPDX-License-Identifier: MIT
import { createHash } from 'node:crypto';
import { promises as fs } from 'node:fs';
import { basename, isAbsolute, join } from 'node:path';
import { parseDocument } from 'yaml';
import { Diagnostic } from '../common/nodu-embedded-protocol';
import { ESP32_ARDUINO_INDEX_URL } from '../common/nodu-project-catalog';

/** Read the standard Arduino profile. Never infer a board from the chip name. */
export async function readArduinoProject(path: string): Promise<{ path: string; profile: string; fqbn: string; chip: string; coreVersion: string }> {
    if (typeof path !== 'string' || !isAbsolute(path) || path.includes('\0')) { throw new Error('请选择有效的 Arduino 工程。'); }
    const root = await fs.realpath(path);
    const read = async (name: string): Promise<string> => {
        const file = join(root, name), stat = await fs.lstat(file);
        if (!stat.isFile() || stat.size > 256 * 1024) { throw new Error(`无效的 ${name}。`); }
        return fs.readFile(file, 'utf8');
    };
    const metadata = JSON.parse(await read('nodu.json')) as { kind?: string; target?: { mcu?: string } };
    if (metadata.kind !== 'esp32-arduino') { throw new Error('当前工程不是 ESP32 Arduino 工程。'); }
    const doc = parseDocument(await read('sketch.yaml'), { uniqueKeys: true });
    if (doc.errors.length) { throw new Error('sketch.yaml 格式错误。'); }
    const data = doc.toJS({ maxAliasCount: 20 }) as { default_profile?: string; profiles?: Record<string, { fqbn?: string; platforms?: { platform?: string; platform_index_url?: string }[] }> };
    const profile = data?.default_profile;
    const selected = typeof profile === 'string' ? data?.profiles?.[profile] : undefined;
    if (!profile || !/^[\w-]{1,64}$/.test(profile) || !selected || typeof selected.fqbn !== 'string'
        || !/^esp32:esp32:[a-z0-9_]+(?::[A-Za-z0-9_=,.-]+)?$/.test(selected.fqbn)
        || !Array.isArray(selected.platforms) || selected.platforms.length !== 1
        || !/^esp32:esp32 \(\d+\.\d+\.\d+\)$/.test(selected.platforms[0]?.platform ?? '')
        || selected.platforms[0]?.platform_index_url !== ESP32_ARDUINO_INDEX_URL) {
        throw new Error('sketch.yaml 需要有效的默认配置、ESP32 开发板和固定 Core 版本。');
    }
    if (!(await fs.lstat(join(root, `${basename(root)}.ino`))).isFile()) { throw new Error('工程缺少同名 .ino 文件。'); }
    const chip = metadata.target?.mcu;
    if (!chip || !/^esp32(?:s2|s3|c2|c3|c6|h2|p4)?$/.test(chip)) { throw new Error('工程芯片配置无效。'); }
    return { path: root, profile, fqbn: selected.fqbn, chip, coreVersion: /\(([^)]+)\)/.exec(selected.platforms[0].platform!)![1] };
}

/** Detect source/profile changes during a build. Output and IDE state are not inputs. */
export async function arduinoInputDigest(root: string): Promise<string> {
    const hash = createHash('sha256'); let total = 0;
    const walk = async (dir: string, depth: number): Promise<void> => {
        if (depth > 32) { throw new Error('工程目录层级过深。'); }
        for (const entry of (await fs.readdir(dir, { withFileTypes: true })).sort((a, b) => a.name.localeCompare(b.name))) {
            if (/^(?:\.git|\.nodu|\.theia|\.vscode|build|node_modules)$/.test(entry.name)) { continue; }
            const path = join(dir, entry.name);
            if (entry.isSymbolicLink()) { throw new Error('Arduino 编译输入不能包含符号链接。'); }
            if (entry.isDirectory()) { await walk(path, depth + 1); }
            else if (entry.isFile()) {
                if (++total > 10_000 || (await fs.stat(path)).size > 32 * 1024 * 1024) { throw new Error('工程文件超过编译检查范围。'); }
                hash.update(path.slice(root.length)); hash.update('\0'); hash.update(await fs.readFile(path)); hash.update('\0');
            }
        }
    };
    await walk(root, 0); return hash.digest('hex');
}

/** Pinned CLI 1.5.1 Sketch.Hash(): uppercase MD5 of its canonical absolute path.
 * Use its default sketch directory: passing --build-path disables the shared core cache.
 * This MD5 is only a cache directory key, never an artifact integrity check.
 */
export function arduinoBuildPath(home: string, project: string): string {
    return join(home, 'cache', 'sketches', createHash('md5').update(project).digest('hex').toUpperCase());
}

function explanation(rule: string, title: string, explain: string, fix: string): Diagnostic['explanation'] {
    return { rule, title, explain, fix };
}

/** Group GNU ld's object-only and source lines, retaining the most precise location. */
export function arduinoDiagnostics(output: string, root: string, failed = false): Diagnostic[] {
    const diagnostics = new Map<string, Diagnostic>();
    for (const raw of output.split(/\r?\n/)) {
        const line = raw.replace(/\u001b\[[0-9;]*m/g, '').trim().slice(-16384);
        const match = /^(.+?):(\d+)(?::(\d+))?:\s*(fatal error|error|warning):\s*(.+)$/.exec(line);
        if (match) {
            const [, file, row, col, severity, message] = match;
            const absolute = isAbsolute(file) || /^[A-Z]:[\\/]/i.test(file) ? file : join(root, file);
            const hint = /No such file or directory|file not found/i.test(message)
                ? explanation('missing-header', '找不到头文件', '库未安装或文件名不一致。', '检查 include 的大小写，并从项目库安装对应依赖。') : undefined;
            diagnostics.set([absolute,row,col,severity,message].join(':'), { source: 'compiler', severity: severity === 'warning' ? 'warning' : 'error',
                file, absolute, line: Number(row), column: Number(col || 1), message, explanation: hint });
            continue;
        }
        const symbol = /(undefined reference to|multiple definition of)\s+(.+?)(?:;\s|$)/.exec(line);
        if (symbol) {
            const missing = symbol[1].startsWith('undefined');
            const name = symbol[2].replace(/^[\x60'"]|['"]$/g, '').replace(/^_Z(\d+)([A-Za-z_]\w*)v$/, (whole, n, fn) => Number(n) === fn.length ? fn + '()' : whole);
            const key = symbol[1] + name;
            const pos = /(?:^|:\s+)((?:[a-z]:[\\/]|\/|\.{0,2}\/)?[^:\r\n]+?\.(?:ino|cpp|cxx|cc|c|h|hpp|s)):(\d+):/i.exec(line);
            if (!pos && diagnostics.has(key)) continue;
            const file = pos?.[1];
            diagnostics.set(key, { source: 'linker', severity: 'error', file, absolute: file && (isAbsolute(file) || /^[a-z]:/i.test(file) ? file : join(root,file)),
                line: pos ? Number(pos[2]) : undefined, column: pos ? 1 : undefined, message: symbol[1] + ' ' + name,
                explanation: missing ? explanation('undefined-reference', '找不到函数或变量的定义', '声明已找到，但链接时缺少实现。','检查函数签名、源文件和项目库是否参与编译。')
                    : explanation('multiple-definition','符号重复定义','同一符号被多个文件定义。','头文件只保留声明，将定义移到一个源文件中。') });
        } else if (/region .+ overflowed by|will not fit in region|sketch too big|text section exceeds|app partition is too small|exceeds available space|too large for partition/i.test(line)) {
            const memory = /(?:iram|dram|ram0)/i.test(line);
            diagnostics.set('overflow-' + memory, { source: 'linker', severity: 'error', message: line,
                explanation: explanation('overflow', memory ? '片上内存不足' : '程序超过应用分区', '链接结果超出可用空间。',
                    memory ? '减少全局数组和常驻数据，检查内存分布。' : '检查 Flash 容量与分区方案，或移除未使用的资源。') });
        } else if (/^(?:Error initializing instance:|Error during build:|Library .+ not found|fatal error:)|cannot find -l/i.test(line)) {
            if (line.startsWith('Error during build:') && [...diagnostics.values()].some(d => d.severity === 'error')) continue;
            diagnostics.set(line, { source: 'compiler', severity: 'error', message: line, explanation: explanation('dependencies', '检查项目依赖', '工具链或库解析失败。','检查 Core 和项目库版本，重新准备工具。') });
        }
    }
    if (failed && ![...diagnostics.values()].some(d => d.severity === 'error')) {
        diagnostics.set('build-failed', { source: 'compiler', severity: 'error', message: '编译失败，请查看构建输出。' + output.trim().split(/\r?\n/).at(-1)?.slice(-300) });
    }
    return [...diagnostics.values()];
}

/** Arduino CLI reports the selected application's budget, not total physical flash. */
export function arduinoCapacity(text: string): import('../common/nodu-embedded-protocol').Capacity | undefined {
    const entries: import('../common/nodu-embedded-protocol').Capacity = {};
    for (const [region, pattern] of [['FLASH', /Sketch uses (\d+) bytes.*?Maximum is (\d+) bytes/i],
        ['RAM', /Global variables use (\d+) bytes.*?Maximum is (\d+) bytes/i]] as const) {
        const m = pattern.exec(text);
        if (m && Number(m[2])) entries[region] = { used: Number(m[1]), size: Number(m[2]), percent: Math.round(1000 * Number(m[1]) / Number(m[2])) / 10 };
    }
    return entries.FLASH || entries.RAM ? entries : undefined;
}
