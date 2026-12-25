// SPDX-License-Identifier: MIT
import { injectable } from '@theia/core/shared/inversify';
import { spawn, ChildProcessWithoutNullStreams } from 'child_process';
import { existsSync, promises as fs } from 'fs';
import { homedir } from 'os';
import { openBuildLocation } from './nodu-build-location';
import { delimiter, dirname, isAbsolute, join } from 'path';
import { createInterface } from 'readline';
import { createRequire } from 'module';
import { randomUUID } from 'crypto';
import { BackendApplicationContribution } from '@theia/core/lib/node/backend-application';
import { CallOutcome, ConfigureResult, EMBEDDED_METHODS, EmbeddedClient, EmbeddedMethod, NoduEmbeddedService, PortInfo } from '../common/nodu-embedded-protocol';
import { encodeMonitorText } from './nodu-monitor-encoding';
import { createSourceProject, parseProjectRequest } from './nodu-project-generator';
import { TutorRuntimeEvidence } from './tutor/tutor-runtime-evidence';
import { createDaxinProject } from './nodu-daxin-project';
import { readProjectCatalog } from './nodu-stm32-catalog';
import { selectProjectChip } from './nodu-project-discovery';
import { generateKeil, keilStatus, openKeil } from './nodu-keil-project';
import { ProjectStatus } from '../common/nodu-embedded-protocol';
import { supportsKeil } from '../common/nodu-keil';
import { buildWithKeil } from './nodu-keil-build';
import { superviseDesktopParent } from './nodu-desktop-lifecycle';
import { NoduWorkbench } from './nodu-workbench';
import { cliShimStatus, installCliShim, loginShellPath } from './cli/install';

let cachedLoginShellPath: string | null | undefined;
const DEFAULT_DARWIN_DIRS = new Set(['/usr/bin', '/bin', '/usr/sbin', '/sbin']);

function resolveHostPath(): string | undefined {
    const raw = process.env.PATH ?? process.env.Path;
    if (process.platform !== 'darwin') return raw;
    if (cachedLoginShellPath === undefined) {
        cachedLoginShellPath = loginShellPath() ?? null;
    }
    if (!cachedLoginShellPath) return raw;
    const darwinDelimiter = ':';
    const envParts = (raw ?? '').split(darwinDelimiter).filter(Boolean);
    const shellParts = cachedLoginShellPath.split(darwinDelimiter).filter(Boolean);
    const seen = new Set<string>();
    const merged: string[] = [];
    const push = (item: string): void => { if (item && !seen.has(item)) { seen.add(item); merged.push(item); } };
    for (const item of envParts) if (!DEFAULT_DARWIN_DIRS.has(item)) push(item);
    for (const item of shellParts) push(item);
    for (const item of envParts) push(item);
    return merged.join(darwinDelimiter) || undefined;
}

const MAX_REQUEST = 1024 * 1024;
/** Node-side backstops; the sidecar enforces the real per-step limits. */
const TIMEOUTS: Partial<Record<EmbeddedMethod, number>> = {
    configure: 180_000, build: 660_000, identify: 40_000, reset: 40_000,
    flash: 900_000, restore: 900_000, checkToolkit: 400_000, createProject: 60_000,
    upgradeProject: 60_000, sizeReport: 60_000, listSymbols: 60_000,
    // Probe selection plus OpenOCD start (15 s connect) and a Flash comparison.
    readMemory: 45_000, readSymbols: 90_000, writeSymbol: 90_000, readFramebuffer: 60_000, observeOpen: 90_000, rttOpen: 60_000,
    observeClose: 20_000, rttClose: 20_000, addComponent: 30_000, generateFonts: 120_000,
    aiListTools: 30_000, aiCallTool: 30_000, aiDebugSnapshot: 30_000, aiCheckProvider: 30_000,
    // Host tests: configure (180 s) + build (300 s) + run (at most 600 s).
    test: 1_200_000,
};
/** Requests the sidecar runs on its build queue: an abort becomes `cancel {queue: 'build'}`. */
const BUILD_QUEUE = ['build', 'configure', 'checkToolkit', 'test', 'generateFonts'];
/** Probe access on the device queue: an abort becomes `cancel {queue: 'device'}`. */
const OBSERVE_QUEUE = ['readMemory', 'readSymbols', 'writeSymbol', 'readFramebuffer', 'observeOpen', 'rttOpen'];

interface Pending { resolve(value: unknown): void; reject(error: Error): void; timer?: ReturnType<typeof setTimeout> }

/**
 * One `nodu-embedded` sidecar per backend, started on first use so K210-only
 * sessions never start it (K3). The bundled vscode-clangd plugin owns the language server lifecycle.
 */
@injectable()
export class NoduEmbeddedServer implements NoduEmbeddedService, BackendApplicationContribution {
    readonly teachingEvidence = new TutorRuntimeEvidence();
    private readonly workbench = new NoduWorkbench();
    private readonly workbenchPreflights = new Map<string, Set<AbortController>>();
    private sidecar?: ChildProcessWithoutNullStreams;
    private sidecarReady = false;
    private sequence = 0;
    private readonly keilJobs = new Set<string>();
    private readonly checkedBuilds = new Map<string, AbortController>();
    private readonly pending = new Map<number, Pending>();
    private readonly clients = new Set<EmbeddedClient>();
    private stopParentWatch?: () => void;
    /** Terminal hosts keep the service transport out of the shell's Ctrl-C process group. */
    detachTransport = false;

    onStart(): void { this.stopParentWatch = superviseDesktopParent(); }

    private arduinoLease?: { token: string; port: string; restore: boolean; lost: boolean; onLost?: () => void };

    addClient(client: EmbeddedClient): () => void {
        this.clients.add(client);
        return () => { this.clients.delete(client); };
    }

    private publish(event: string, data: unknown): void {
        this.workbench.observe(event, data);
        // Readiness can follow flash.started when the first request is a flash.
        // Only losing the service invalidates its current execution evidence.
        if (event !== 'service.state' || (data as { running?: boolean } | undefined)?.running !== true) {
            this.teachingEvidence.event(event, data);
        }
        for (const client of this.clients) {
            try { Promise.resolve(client.onEvent(event, data)).catch(() => this.clients.delete(client)); } catch { this.clients.delete(client); }
        }
    }

    private extensionDir(): string {
        const candidates = [join(__dirname, '../..'), join(__dirname, '../../../scope-extension'), join(__dirname, '../../scope-extension')];
        try { candidates.push(dirname(createRequire(__filename).resolve('@scope/studio-extension/package.json'))); } catch { /* Standalone CLI bundle. */ }
        return candidates.find(path => existsSync(join(path, 'resources/stm32')) && existsSync(join(path, 'resources/bin'))) ?? candidates[candidates.length - 1];
    }

    private platformDir(): string {
        return process.platform === 'win32' ? `win32-${process.arch}` : process.platform;
    }

    private binary(): string {
        if (process.env.NODU_EMBEDDED_BIN) { return process.env.NODU_EMBEDDED_BIN; }
        const exe = process.platform === 'win32' ? 'nodu-embedded.exe' : 'nodu-embedded';
        const packaged = join(this.extensionDir(), 'resources', 'bin', `${process.platform}-${process.arch}`, exe);
        return existsSync(packaged) ? packaged : join(this.extensionDir(), '..', 'native', 'target', 'release', exe);
    }

    /** Env override → toolkit inside the installer → development `.tools` (TOOLKIT-DISTRIBUTION §4). */
    private toolkitRoot(): string {
        if (process.env.NODU_STM32_TOOLKIT) { return process.env.NODU_STM32_TOOLKIT; }
        const packaged = join(this.extensionDir(), 'resources', 'toolkits', 'stm32', this.platformDir());
        return existsSync(join(packaged, 'toolkit.json')) ? packaged : join(this.extensionDir(), '..', '.tools', 'stm32', this.platformDir());
    }

    private dataDir(): string {
        if (process.env.NODU_EMBEDDED_HOME) { return process.env.NODU_EMBEDDED_HOME; }
        return process.platform === 'win32' && process.env.LOCALAPPDATA ? join(process.env.LOCALAPPDATA, 'Nodu') : join(homedir(), '.nodu');
    }

    /** Resource repair remains reachable when the compiler cache cannot start. */
    private async toolkitProject(path: string, error: Error): Promise<ProjectStatus> {
        const root = await fs.realpath(path);
        const bytes = await fs.readFile(join(root, 'nodu.json'), 'utf8');
        if (bytes.length > MAX_REQUEST) throw error;
        const manifest = JSON.parse(bytes);
        if (manifest.kind !== 'stm32-hal' || !/^[A-Za-z0-9_-]+$/.test(manifest.target?.mcu || '')) throw error;
        const boardMatch = /^([A-Za-z0-9_-]+)@(\d+)$/.exec(manifest.target?.board || '');
        if (!boardMatch) throw error;
        const resources = join(this.extensionDir(), 'resources/stm32');
        const chip = JSON.parse(await fs.readFile(join(resources, 'chips', manifest.target.mcu + '.json'), 'utf8'));
        const board = JSON.parse(await fs.readFile(join(resources, 'boards', boardMatch[1], boardMatch[2], 'board.json'), 'utf8'));
        if (board.mcu !== chip.id) throw error;
        return { path: root, name: manifest.name || chip.name, manifest, chip, board,
            preset: ['release', 'size-debug'].includes(manifest.build?.preset) ? manifest.build.preset : 'debug', flashMethod: manifest.flash?.method === 'uart' ? 'uart' : 'stlink',
            trusted: false, currentBuild: null, buildStale: true,
            toolkit: { ok: false, root: this.toolkitRoot(), code: 'toolkitUnavailable', message: error.message } };
    }

    private ensureSidecar(): ChildProcessWithoutNullStreams {
        if (this.sidecar) { return this.sidecar; }
        const core = process.env.STUDIO_EMBEDDED_CORE_ROOT || join(this.extensionDir(), 'resources', 'embedded-core');
        const child = spawn(process.execPath, [join(core, 'transport.cjs'), '--binary', this.binary(), '--app', 'nodu', '--resources', join(this.extensionDir(), 'resources', 'stm32'),
            '--toolkit', this.toolkitRoot(), '--data-dir', this.dataDir()], { stdio: ['pipe', 'pipe', 'pipe'], windowsHide: true, detached: this.detachTransport, env: { ...process.env, ELECTRON_RUN_AS_NODE: '1' } });
        this.sidecar = child;
        this.sidecarReady = false;
        let ready = false;
        const reader = createInterface({ input: child.stdout });
        reader.on('line', line => {
            // A failed process can still drain stdout after its replacement starts.
            if (this.sidecar !== child) { return; }
            let message: { id?: unknown; result?: unknown; error?: unknown; code?: string; detail?: unknown; event?: string; data?: unknown };
            try { message = JSON.parse(line); } catch { return; }
            if (!message || typeof message !== 'object' || Array.isArray(message)) { return; }
            if (typeof message.id === 'number') {
                const item = this.pending.get(message.id);
                if (!item) { return; }
                const hasResult = Object.prototype.hasOwnProperty.call(message, 'result');
                const hasError = Object.prototype.hasOwnProperty.call(message, 'error');
                if (hasResult === hasError || (hasError && typeof message.error !== 'string')) { return; }
                clearTimeout(item.timer); this.pending.delete(message.id);
                // A correlated business refusal also proves that the RPC service is
                // alive. Spawn/logs/unsolicited events alone do not prove readiness.
                if (!ready) { ready = true; this.sidecarReady = true; this.publish('service.state', { running: true }); }
                if (typeof message.error === 'string') {
                    // Keep the stable code and tool output for the diagnosis card.
                    item.reject(Object.assign(new Error(message.error), { code: message.code, detail: message.detail }));
                } else { item.resolve(message.result); }
            } else if (typeof message.event === 'string' && message.event !== 'service.state') {
                // Lifecycle state belongs to this adapter, not unsolicited output.
                this.publish(message.event, message.data);
            }
        });
        child.stderr.on('data', data => {
            if (this.sidecar === child) { this.publish('service.log', { text: String(data).slice(0, 8000) }); }
        });
        child.on('error', error => this.failSidecar(child, `STM32 服务启动失败：${error.message}。开发者请运行 npm run build:native。`));
        child.on('exit', code => { reader.close(); this.failSidecar(child, `STM32 服务已退出（${code}）。`); });
        return child;
    }

    private failSidecar(child: ChildProcessWithoutNullStreams, message: string): void {
        if (this.sidecar !== child) { return; }
        this.sidecar = undefined;
        this.sidecarReady = false;
        if (this.arduinoLease) { this.arduinoLease.lost = true; this.arduinoLease.restore = false; this.arduinoLease.onLost?.(); }
        for (const item of this.pending.values()) { clearTimeout(item.timer); item.reject(Object.assign(new Error(message), { code: 'service' })); }
        this.pending.clear();
        this.publish('service.state', { running: false, message });
    }

    private request(method: string, args: Record<string, unknown>, timeout = 30_000): Promise<unknown> {
        if ((method === 'build' || method === 'configure') && args.hostPath === undefined) {
            const hostPath = resolveHostPath();
            if (hostPath !== undefined) { args = { ...args, hostPath }; }
        }
        const child = this.ensureSidecar();
        // First use copies and verifies the bundled toolkit in the shared service.
        // Keep ordinary port/monitor deadlines short once that startup has completed.
        if (!this.sidecarReady) { timeout = Math.max(timeout, 180_000); }
        const id = ++this.sequence;
        return new Promise((resolve, reject) => {
            const timer = setTimeout(() => {
                this.pending.delete(id);
                reject(Object.assign(new Error(`STM32 服务没有在 ${Math.round(timeout / 1000)} 秒内完成 ${method}。`), { code: 'timeout' }));
            }, timeout);
            this.pending.set(id, { resolve, reject, timer });
            child.stdin.write(JSON.stringify({ id, method, args }) + '\n', error => {
                if (error) { this.failSidecar(child, `STM32 服务写入失败：${error.message}`); }
            });
        });
    }

    async call(method: EmbeddedMethod, args: Record<string, unknown>, signal?: AbortSignal): Promise<CallOutcome> {
        const refuse = (message: string): CallOutcome => ({ ok: false, error: { message, code: 'badRequest' } });
        if (signal !== undefined && !(signal instanceof AbortSignal)) return refuse('取消信号只能由本机工作台创建。');
        if (!EMBEDDED_METHODS.includes(method)) { return refuse(`不支持的方法 ${String(method)}`); }
        if (!args || typeof args !== 'object' || Array.isArray(args)) { return refuse('参数必须是对象。'); }
        if (JSON.stringify(args).length > MAX_REQUEST) { return refuse('请求太大。'); }
        if (this.arduinoLease && ['openMonitor', 'closeMonitor', 'writeMonitor'].includes(method)) {
            if (method === 'closeMonitor') { this.arduinoLease.restore = false; }
            return { ok: false, error: { code: 'portBusy', message: '串口正在用于 Arduino 上传。' } };
        }
        for (const key of ['path', 'parent', 'destination']) {
            const value = args[key];
            if (value !== undefined && (typeof value !== 'string' || !isAbsolute(value) || value.includes('\0'))) { return refuse(`${key} 必须是绝对路径。`); }
        }
        try {
            if (method === 'workbench') {
                if (typeof args.path !== 'string' || typeof args.action !== 'string') return refuse('缺少工程路径或工作台操作。');
                if (args.action === 'workbench.cancel') {
                    for (const controller of this.workbenchPreflights.get(args.path) || []) controller.abort();
                    this.workbench.cancel(args.path);
                    return { ok: true, result: { cancelled: true } };
                }
                const preflight = new AbortController();
                const pending = this.workbenchPreflights.get(args.path) || new Set<AbortController>();
                pending.add(preflight); this.workbenchPreflights.set(args.path, pending);
                try {
                    let project: ProjectStatus;
                    try { project = await this.request('openProject', { path: args.path }) as ProjectStatus; }
                    catch (error) {
                        if (!args.action.startsWith('toolkits.')) throw error;
                        project = await this.toolkitProject(args.path, error as Error);
                    }
                    if (preflight.signal.aborted) throw Object.assign(new Error('工作台操作已停止。'), { code: 'cancelled' });
                    return { ok: true, result: await this.workbench.handle(args.action, args, {
                        project, resources: join(this.extensionDir(), 'resources/stm32'),
                        toolkit: project.toolkit.root || this.toolkitRoot(), builtinToolkit: this.toolkitRoot(), dataDir: this.dataDir(),
                        signal: preflight.signal,
                        emit: (event, data) => this.publish(event, data),
                        request: async (operation, body, signal) => {
                            // Builds and exports retain the existing Keil/trust policy.
                            // Internal leases remain backend-only coordinator calls.
                            if (operation !== 'workbench' && EMBEDDED_METHODS.includes(operation as EmbeddedMethod)) {
                                const outcome = await this.call(operation as EmbeddedMethod, body, signal);
                                if (!outcome.ok) throw Object.assign(new Error(outcome.error.message), outcome.error);
                                return outcome.result;
                            }
                            const internalTimeout = operation === 'debugAcquire' ? 45_000
                                : ['debugHeartbeat', 'debugRelease'].includes(operation) ? 10_000 : 180_000;
                            return this.request(operation, body, TIMEOUTS[operation as EmbeddedMethod] || internalTimeout);
                        },
                    }) };
                } finally {
                    pending.delete(preflight);
                    if (!pending.size) this.workbenchPreflights.delete(args.path);
                }
            }
            if (method === 'cancel' && args.queue === 'build') {
                if (typeof args.path === 'string') this.checkedBuilds.get(await fs.realpath(args.path))?.abort();
                else for (const job of this.checkedBuilds.values()) job.abort();
            }
            if (method === 'build' && typeof args.path === 'string') {
                const project = await this.request('openProject', { path: args.path }) as ProjectStatus;
                if (signal?.aborted) throw Object.assign(new Error('编译已停止。'), { code: 'cancelled' });
                if (supportsKeil(project)) {
                    if (!project.trusted) throw Object.assign(new Error('请先信任当前工程，再编译。'), { code: 'untrusted' });
                    if (this.checkedBuilds.has(project.path) || this.keilJobs.has(project.path)) throw Object.assign(new Error('这个工程正在编译或维护 Keil 配置。'), { code: 'buildBusy' });
                    const controller = new AbortController(); this.checkedBuilds.set(project.path, controller); this.keilJobs.add(project.path);
                    const abortNative = () => { controller.abort(); void this.request('cancel', { queue: 'build', path: project.path }).catch(() => undefined); };
                    signal?.addEventListener('abort', abortNative, { once: true });
                    try {
                        const { path: _path, clean: _clean, ...buildArgs } = args;
                        const result = await buildWithKeil(project, args.clean === true, {
                            resources: join(this.extensionDir(), 'resources/stm32'), signal: controller.signal,
                            request: (m, body) => this.request(
                                m as EmbeddedMethod,
                                (m === 'build' || m === 'configure') && body.hostPath === undefined && typeof args.hostPath === 'string'
                                    ? { ...body, hostPath: args.hostPath }
                                    : body,
                                TIMEOUTS[m as EmbeddedMethod],
                            ),
                            progress: text => this.publish('keil.validation', { path: project.path, text }),
                        }, buildArgs);
                        this.teachingEvidence.result(method, args, result);
                        return { ok: true, result };
                    } finally { signal?.removeEventListener('abort', abortNative); this.checkedBuilds.delete(project.path); this.keilJobs.delete(project.path); }
                }
            }
            if (method === 'catalog') return { ok: true, result: await readProjectCatalog(join(this.extensionDir(), 'resources/stm32')) };
            // `nodu` on PATH: macOS desktop processes start with a minimal PATH, so ask the login shell.
            if (method === 'cliStatus') return { ok: true, result: await cliShimStatus({ loginShell: process.platform === 'darwin' }) };
            if (method === 'cliInstall') return { ok: true, result: await installCliShim({ loginShell: process.platform === 'darwin' }) };
            if (method === 'selectProjectChip') {
                if (typeof args.path !== 'string' || typeof args.chip !== 'string') return refuse('缺少工程路径或芯片型号。');
                const catalog = await readProjectCatalog(join(this.extensionDir(), 'resources/stm32'));
                await selectProjectChip(args.path, args.chip, catalog.boards);
                return { ok: true, result: await this.request('openProject', { path: args.path }) };
            }
            if (method === 'keilStatus' || method === 'generateKeil' || method === 'openKeil') {
                if (typeof args.path !== 'string') { return refuse('缺少工程路径。'); }
                const project = await this.request('openProject', { path: args.path }) as ProjectStatus;
                if (method === 'keilStatus') return { ok: true, result: await keilStatus(project) };
                if (method === 'openKeil') return { ok: true, result: await openKeil(project) };
                if (!supportsKeil(project)) throw Object.assign(new Error('支持 Nodu 原生 STM32F103C8T6 / STM32F407ZGT6 工程。'), { code: 'keilUnsupported' });
                if (this.keilJobs.has(project.path)) throw Object.assign(new Error('Keil 工程正在更新。'), { code: 'keilBusy' });
                this.keilJobs.add(project.path);
                try {
                    if (!project.trusted) throw Object.assign(new Error('请先信任当前工程，再生成 Keil 配置。'), { code: 'untrusted' });
                    const configured = await this.request(
                        'configure',
                        {
                            ...(typeof args.hostPath === 'string' ? { hostPath: args.hostPath } : {}),
                            path: project.path,
                            force: true,
                            prepare: true,
                        },
                        TIMEOUTS.configure,
                    ) as ConfigureResult;
                    if (!configured.ok) {
                        if (configured.phase === 'hook' || configured.phase === 'font') {
                            throw Object.assign(
                                new Error(configured.message || '工程编译前准备未通过，无法生成 Keil 配置。'),
                                { code: configured.code || 'keilConfiguration', detail: { phase: configured.phase, hooks: configured.hooks, diagnostics: configured.diagnostics } },
                            );
                        }
                        throw Object.assign(new Error('工程配置未通过，请先修复 Nodu 构建配置。'), { code: 'keilConfiguration', detail: { diagnostics: configured.diagnostics } });
                    }
                    return { ok: true, result: await generateKeil(project, configured.compileCommands!, join(this.extensionDir(), 'resources/stm32')) };
                } finally { this.keilJobs.delete(project.path); }
            }
            if (method === 'openMonitor' && args.arduino === true) {
                const ports = await this.request('listPorts', {}) as PortInfo[];
                const port = ports.find(item => item.path === args.port);
                // Native Espressif CDC needs DTR for Arduino's while (!Serial) readiness.
                args = { port: args.port, baud: args.baud, arduinoCdc: port?.vid === 0x303a };
            }
            if (method === 'openBuildLocation') {
                if (typeof args.path !== 'string') { return refuse('缺少工程路径。'); }
                return { ok: true, result: await openBuildLocation(args.path) };
            }
            if (method === 'createWorkspace') {
                const request = parseProjectRequest(args);
                if (request.template.startsWith('dacir-')) {
                    const project = await createDaxinProject(request, join(this.extensionDir(), 'resources/daxin'));
                    // Same trust policy as built-in projects. Failure leaves the complete
                    // project usable; its first build will use the existing trust prompt.
                    try { await this.request('trustProject', { path: project.path }); } catch { /* optional trust registration */ }
                    return { ok: true, result: project };
                }
                if (request.template === 'linked-hal72' && request.chip.id === 'STM32F103C8Tx') {
                    const project = await this.request('createProject', { parent: request.parent, name: request.name, board: 'dacir-f103-72mhz@1', template: 'uart-hello', method: 'stlink' }, TIMEOUTS.createProject) as { path: string };
                    const file = join(project.path, 'nodu.json'), manifest = JSON.parse(await fs.readFile(file, 'utf8'));
                    manifest.build.adapter = 'nodu-hal-f103-72mhz-v1'; manifest.build.clockHz = 72000000;
                    await fs.writeFile(file, JSON.stringify(manifest, null, 2) + '\n');
                    await fs.writeFile(join(project.path, 'studio.project.json'), JSON.stringify({ schemaVersion: 1, projectId: randomUUID(), name: request.name, mcu: 'STM32F103C8T6', clockHz: 72000000, build: { sourceDirectories: ['Core/Src', 'Board', 'App'], includeDirectories: ['Core/Inc'] } }, null, 2) + '\n');
                    return { ok: true, result: project };
                }
                if (request.chip.pack) {
                    return { ok: true, result: await this.request('createProject', { parent: request.parent, name: request.name,
                        board: request.chip.pack, template: request.template === 'hello' ? 'uart-hello' : 'empty', method: 'stlink' }, TIMEOUTS.createProject) };
                }
                return { ok: true, result: await createSourceProject(request) };
            }
            if (method === 'writeMonitor' && args.text !== undefined) {
                args = { data: encodeMonitorText(args.text, args.encoding) };
            }
            if (method === 'rttWrite' && args.text !== undefined) {
                args = { session: args.session, data: encodeMonitorText(args.text, args.encoding ?? 'utf-8') };
            }
            const cancellable = signal && (BUILD_QUEUE.includes(method) || OBSERVE_QUEUE.includes(method));
            if (cancellable && signal.aborted) throw Object.assign(new Error('操作已停止。'), { code: 'cancelled' });
            const queue = OBSERVE_QUEUE.includes(method) ? 'device' : 'build';
            const abortNative = () => { void this.request('cancel', { queue, path: args.path }).catch(() => undefined); };
            if (cancellable) signal.addEventListener('abort', abortNative, { once: true });
            let result: unknown;
            try { result = await this.request(method, args, TIMEOUTS[method]); }
            finally { if (cancellable) signal.removeEventListener('abort', abortNative); }
            this.teachingEvidence.result(method, args, result);
            if (method === 'writeMonitor' && typeof args.data === 'string') {
                return { ok: true, result: { ...(result as { sent: number }), data: args.data } };
            }
            return { ok: true, result };
        } catch (error) {
            const e = error as Error & { code?: string; detail?: unknown };
            if (method === 'openProject' && typeof args.path === 'string' && /toolkit|工具包|共同服务/i.test(e.message)) {
                try { return { ok: true, result: await this.toolkitProject(args.path, e) }; } catch { /* Preserve the original service failure. */ }
            }
            return { ok: false, error: { message: e.message, code: e.code || 'service', detail: e.detail } };
        }
    }

    homeDirectory(): Promise<string> { return Promise.resolve(homedir()); }

    /** Only the Node Arduino service can borrow a port; the methods are absent from the public RPC facade. */
    async acquireArduinoPort(port: string): Promise<{ release(restore: boolean, canRestore?: () => boolean): Promise<{ restored: boolean; port?: string }>; onLost(callback: () => void): void }> {
        if (this.arduinoLease) { throw new Error('另一个 Arduino 上传正在使用串口。'); }
        const lease: NonNullable<NoduEmbeddedServer['arduinoLease']> = { token: randomUUID(), port, restore: true, lost: false }; this.arduinoLease = lease;
        let status: { wasOpen: boolean; baud: number };
        let identity: PortInfo | undefined;
        try {
            const ports = await this.request('listPorts', {}) as PortInfo[];
            identity = ports.find(item => item.path === port);
            if (!identity) { throw new Error('所选串口已断开，请重新选择。'); }
            status = await this.request('acquireExternalPort', { port, token: lease.token }) as typeof status;
        } catch (error) {
            await this.request('releaseExternalPort', { token: lease.token, restore: false }).catch(() => undefined);
            this.arduinoLease = undefined; throw error;
        }
        let released = false;
        return { onLost: callback => { lease.onLost = callback; if (lease.lost) { callback(); } }, release: async (restore: boolean, canRestore = () => true) => {
            if (released) { return { restored: false }; } released = true;
            let target: string | undefined;
            const allowed = (): boolean => restore && lease.restore && !lease.lost && canRestore();
            try {
                if (allowed() && status.wasOpen && identity) {
                    const deadline = Date.now() + 8000;
                    do {
                        const ports = await this.request('listPorts', {}) as PortInfo[];
                        // Some Windows bridge drivers omit serial numbers. For those,
                        // restore only the unchanged path and matching VID/PID; never
                        // infer a new USB path without a unique device serial number.
                        const matches = identity.serial_number
                            ? ports.filter(item => item.serial_number === identity!.serial_number && item.vid === identity!.vid)
                            : identity.vid !== undefined && identity.pid !== undefined
                                ? ports.filter(item => item.path === identity!.path && item.vid === identity!.vid && item.pid === identity!.pid)
                                : [];
                        if (matches.length === 1) { target = matches[0].path; break; }
                        if (matches.length > 1) { break; }
                        await new Promise(resolve => setTimeout(resolve, 250));
                    } while (Date.now() < deadline && allowed());
                }
                await this.request('releaseExternalPort', { token: lease.token, restore: !!target && allowed(), port: target });
                if (target && !allowed()) { await this.request('closeMonitor', {}); }
                return { restored: !!target && allowed(), port: target };
            } finally {
                // Also drop a reservation after failed discovery or a disappearing device.
                await this.request('releaseExternalPort', { token: lease.token, restore: false }).catch(() => undefined);
                if (this.arduinoLease === lease) { this.arduinoLease = undefined; }
            }
        } };
    }

    async onStop(): Promise<void> {
        for (const pending of this.workbenchPreflights.values()) for (const controller of pending) controller.abort();
        for (const job of this.checkedBuilds.values()) job.abort();
        await this.workbench.dispose();
        this.stopParentWatch?.(); this.stopParentWatch = undefined;
        const child = this.sidecar;
        this.sidecar = undefined;
        // Closing stdin makes the sidecar end its tool processes and release locks.
        child?.stdin.end();
        // The shared coordinator owns non-interruptible device work after detach.
    }
}
