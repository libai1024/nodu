// SPDX-License-Identifier: MIT
import { injectable } from '@theia/core/shared/inversify';
import { createHash, randomUUID } from 'node:crypto';
import { existsSync, promises as fs } from 'node:fs';
import { homedir } from 'node:os';
import { dirname, isAbsolute, join } from 'node:path';
import { ArduinoLanguageSpec, NoduArduinoLanguageService } from '../common/nodu-arduino-language-protocol';
import { readArduinoProject } from './nodu-arduino-project';
import { arduinoResources } from './nodu-arduino-paths';
import { arduinoOfflineRoot, readArduinoOfflineManifest } from './nodu-arduino-offline';
import { MissingArduinoPack, verifiedPackEditor } from './nodu-arduino-pack';
import { arduinoReady, bundledEnvironmentIdentity } from './nodu-arduino-environment-cache';
import { isArduinoTarget } from './nodu-arduino-target';

export interface ArduinoLanguageEnvironment { home: string; cli: string; als: string; clangd: string; launcher?: string; managedRoot?: string }
const quote = (value: string): string => `'${value.replace(/'/g, `'"'"'`)}'`;

/** ALS owns .ino preprocessing and source mapping; this only locates the same prepared environment. */
export async function arduinoLanguageSpec(path: string, environment: ArduinoLanguageEnvironment): Promise<ArduinoLanguageSpec> {
    try {
        const project = await readArduinoProject(path), home = await fs.realpath(environment.home);
        let environmentId = '';
        if (environment.managedRoot && isArduinoTarget(project.chip)) {
            const identity = await bundledEnvironmentIdentity(home, environment.managedRoot);
            const ready = identity && await arduinoReady(home, identity);
            if (!ready || ready.targets.length && !ready.targets.includes(project.chip)) {
                return { ok: false, error: '请先准备 ' + project.chip.toUpperCase() + ' 离线工具链。' };
            }
            environmentId = identity + ':' + ready.targets.join(',');
        }
        const config = join(home, 'arduino-cli.yaml'); await fs.access(config);
        const cli = await fs.realpath(environment.cli), als = await fs.realpath(environment.als), clangd = await fs.realpath(environment.clangd);
        for (const tool of [cli, als, clangd]) { if (!isAbsolute(tool) || !(await fs.stat(tool)).isFile()) { throw new Error('Arduino 编辑器工具不可用。'); } }
        let incrementalSync = false;
        try {
            const manifest = JSON.parse(await fs.readFile(join(dirname(als), 'ARDUINO-LANGUAGE-TOOLS.json'), 'utf8'));
            const pinned = JSON.parse(await fs.readFile(join(arduinoResources(), 'language/tools.json'), 'utf8'));
            incrementalSync = manifest.alsVersion === '0.7.7-nodu.2' && manifest.alsVersion === pinned.alsVersion
                && manifest.als.sha256 === pinned.alsSource.sha256 && manifest.als.patchSha256 === pinned.alsSource.patchSha256
                && manifest.als.binarySha256 === createHash('sha256').update(await fs.readFile(als)).digest('hex');
        } catch { /* Unknown/custom ALS retains conservative document synchronization. */ }
        const data = await fs.realpath(join(home, 'data'));
        if (/[\r\n,]/.test(data)) { throw new Error('Arduino 工具路径包含不支持的字符。'); }
        const libraryProfile = await fs.readFile(join(project.path, 'sketch.yaml'), 'utf8');
        const fingerprint = createHash('sha256').update([project.path, home, libraryProfile, cli, als, clangd, environmentId,
            await fs.readFile(config, 'utf8'), ...await Promise.all([cli, als, clangd].map(async tool => `${(await fs.stat(tool)).mtimeMs}`)),
        ].join('\0')).digest('hex');
        const runtime = join(home, 'language'); await fs.mkdir(runtime, { recursive: true });
        let launcher: string;
        const variables: Record<string, string> = {};
        if (process.platform === 'win32') {
            if (!environment.launcher) { throw new Error('Arduino 编辑器缺少 Windows clangd 启动器。'); }
            launcher = await fs.realpath(environment.launcher);
            variables.NODU_ARDUINO_CLANGD_REAL = clangd; variables.NODU_ARDUINO_DATA = data;
        } else {
            // Upstream ALS only allows data/packages/**. Profiles install their compiler in data/internal/**.
            // Restrict GCC query execution to these two Nodu-owned roots, never a workspace-wide glob.
            launcher = join(runtime, `clangd-${createHash('sha256').update(clangd + '\0' + data).digest('hex').slice(0, 20)}.sh`);
            // An explicit SDKROOT prevents macOS clangd from injecting the host SDK into Xtensa compilation.
            const source = `#!/bin/sh\n${process.platform === 'darwin' ? "SDKROOT=''; export SDKROOT\n" : ''}exec ${quote(clangd)} "$@" ${quote(`--query-driver=${data}/packages/**,${data}/internal/**`)}\n`;
            const temporary = `${launcher}.${randomUUID()}.tmp`;
            try { await fs.writeFile(temporary, source, { mode: 0o700, flag: 'wx' }); await fs.rename(temporary, launcher); }
            finally { await fs.rm(temporary, { force: true }); }
        }
        return { ok: true, command: als, args: ['-clangd', launcher, '-cli', cli, '-cli-config', config, '-fqbn', project.fqbn, '-jobs', '1'],
            project: project.path, fingerprint, incrementalSync, environment: variables };
    } catch (error) { return { ok: false, error: (error as NodeJS.ErrnoException).code === 'ENOENT'
        ? 'Arduino 编辑器环境尚未准备完成。' : error instanceof Error ? error.message : String(error) }; }
}

@injectable()
export class NoduArduinoLanguageServer implements NoduArduinoLanguageService {
    async spec(request: { path: string }): Promise<ArduinoLanguageSpec> {
        if (!request || typeof request.path !== 'string') { return { ok: false, error: '无效的 Arduino 工程。' }; }
        const resources = arduinoResources(), home = process.env.NODU_ARDUINO_HOME || join(homedir(), '.nodu/arduino');
        const host = `${process.platform}-${process.arch}`, exe = process.platform === 'win32' ? '.exe' : '';
        const bin = join(resources, '../bin', host);
        const first = (paths: (string | undefined)[]): string => paths.find(path => !!path && existsSync(path)) ?? paths.find(Boolean) ?? '';
        const arduinoIDE = '/Applications/Arduino IDE.app/Contents/Resources/app/lib/backend/resources';
        const offline = arduinoOfflineRoot(), released = !!process.env.NODU_ARDUINO_OFFLINE_BUNDLES || existsSync(join(offline, 'required.json'))
            || existsSync(join(offline, `${process.platform}-${process.arch}`, 'manifest.json'));
        let editor = bin, externalLauncher: string | undefined;
        const external = process.env.NODU_ARDUINO_CLI;
        const language = process.env.NODU_ARDUINO_LANGUAGE_SERVER, clang = process.env.NODU_ARDUINO_CLANGD;
        const launcher = process.platform === 'win32' ? process.env.NODU_ARDUINO_CLANGD_LAUNCHER : undefined;
        const hint = '外部 Arduino 编辑工具不可用。请指定语言服务器和 clangd 的绝对路径'
            + (process.platform === 'win32' ? '，以及 Nodu 的 Windows clangd 启动器' : '')
            + '，或取消外部 CLI 配置后在 Arduino 存储中安装 ESP32。';
        if (released && existsSync(join(offline, 'required.json'))) {
            try {
                const pack = (await readArduinoOfflineManifest(offline, host))?.pack;
                if (pack && external) {
                    // A fully external environment has no dependency on a downloaded pack.
                    // Partial overrides can still use verified, already installed programs.
                    for (const tool of [external, language, clang, launcher]) {
                        if (tool !== undefined && (!isAbsolute(tool) || !(await fs.stat(tool).catch(() => undefined))?.isFile())) {
                            return { ok: false, error: hint };
                        }
                    }
                    externalLauncher = launcher;
                    if (language && clang && (process.platform !== 'win32' || launcher)) {
                        return arduinoLanguageSpec(request.path, { home, cli: external, als: language, clangd: clang, launcher });
                    }
                }
                if (pack?.data) { editor = await verifiedPackEditor(home, pack); }
            } catch (error) {
                if (external && error instanceof MissingArduinoPack) { return { ok: false, error: hint }; }
                return { ok: false, error: error instanceof Error ? error.message : '请检查 ESP32 离线包。' };
            }
        }
        return arduinoLanguageSpec(request.path, {
            home,
            managedRoot: released && !process.env.NODU_ARDUINO_CLI ? offline : undefined,
            cli: first([process.env.NODU_ARDUINO_CLI, join(home, 'bin/1.5.1', `${process.platform}-${process.arch}`, `arduino-cli${exe}`), join(bin, `arduino-cli${exe}`), ...released ? [] : ['/opt/homebrew/bin/arduino-cli', '/usr/local/bin/arduino-cli']]),
            als: first([process.env.NODU_ARDUINO_LANGUAGE_SERVER, join(editor, `arduino-language-server${exe}`), !released && process.platform === 'darwin' ? join(arduinoIDE, 'arduino-language-server') : undefined]),
            clangd: first([process.env.NODU_ARDUINO_CLANGD, join(editor, 'arduino-clangd/bin', `clangd${exe}`), ...released ? [] : ['/usr/bin/clangd']]),
            launcher: externalLauncher ?? join(editor, `arduino-clangd-launcher${exe}`),
        });
    }
}
