// SPDX-License-Identifier: MIT
import { inject, injectable } from '@theia/core/shared/inversify';
import { ChildProcess, spawn } from 'node:child_process';
import { createHash, randomUUID } from 'node:crypto';
import { existsSync, promises as fs } from 'node:fs';
import { homedir } from 'node:os';
import { dirname, join, isAbsolute, relative, sep } from 'node:path';
import { createRequire } from 'node:module';
import { StringDecoder } from 'node:string_decoder';
import { ArduinoBuildRequest, ArduinoBuildResult, ArduinoClient, NoduArduinoService, ArduinoProjectInfo, ArduinoBoard, ArduinoBoardOption,
    ArduinoConfigureRequest, ArduinoPort, ArduinoUploadRequest, ArduinoUploadResult, ArduinoPhase,
    ArduinoSimulationExportRequest, ArduinoSimulationExportResult } from '../common/nodu-arduino-protocol';
import { arduinoSimulationConfigurationError } from '../common/nodu-arduino-simulation-profiles';
import { ArduinoLibraryChange, ArduinoLibraryChangeResult, ArduinoLibraryQuery, ArduinoLibraryList } from '../common/nodu-arduino-libraries-protocol';
import { ArduinoLibraryContext, listArduinoLibraries, changeArduinoLibrary, prepareBundledArduinoLibraries } from './nodu-arduino-libraries';
import { boardCatalog, catalogBoards, catalogOptions, configureArduinoProject, inspectArduinoProject } from './nodu-arduino-boards';
import { arduinoResources } from './nodu-arduino-paths';
import { bundledEnvironmentIdentity, arduinoEnvironmentScope, arduinoReady, ArduinoEnvironmentScope, rememberArduinoEnvironment } from './nodu-arduino-environment-cache';
import { ArduinoTarget, isArduinoTarget, planArduinoTarget } from './nodu-arduino-target';
import type { ArduinoMaintenance, ArduinoMaintenanceResult, ArduinoStorage } from '../common/nodu-arduino-storage-protocol';
import { downloadArduinoPack } from './nodu-arduino-download';
import { importArduinoPack, MissingArduinoPack } from './nodu-arduino-pack';
import { arduinoStorage, clearArduinoCache } from './nodu-arduino-storage';
import { changedArduinoTools, damagedArduinoTools, restoreArduinoTools } from './nodu-arduino-repair';
import { lockArduinoHome } from './nodu-arduino-lock';
import { NoduEmbeddedServer } from './nodu-embedded-server';
import { PortInfo } from '../common/nodu-embedded-protocol';
import { executeArduinoUpload, readArduinoFlashPlan, ArduinoUploadTarget } from './nodu-arduino-upload';
import { installArduinoCli } from './nodu-arduino-toolchain';
import { arduinoInitializationErrors, ArduinoOfflineBundle, arduinoOfflineRoot, readArduinoOfflineManifest, reclaimArduinoArchives, seedArduinoOfflineBundle } from './nodu-arduino-offline';
import { createSourceProject, parseProjectRequest } from './nodu-project-generator';
import { arduinoBuildPath, arduinoCapacity, arduinoDiagnostics, arduinoInputDigest, readArduinoProject } from './nodu-arduino-project';
import { ArduinoSimulationSnapshot, captureArduinoSimulationInputs, createArduinoSimulationPackage,
    discoverArduinoSimulationDependencies, publishArduinoSimulationPackage } from './nodu-arduino-simulation-package';

import { exportSketch } from './nodu-arduino-import';
import { captureBuild, projectRecord, publishBuild, artifactFile, artifactFiles } from './nodu-arduino-records';
import { resolveCrash } from './nodu-arduino-crash';
import type { DeviceOperation } from '../common/nodu-records';

interface Operation { writing?: string; id: string; cancelled: boolean; child?: ChildProcess; abort?: AbortController; finished?: Promise<void> }
interface Environment {
    home: string; config: string; env: NodeJS.ProcessEnv;
    offline?: ArduinoOfflineBundle & { identity: string; scope?: ArduinoEnvironmentScope; target?: ArduinoTarget; targets: ArduinoTarget[] };
}
interface Built { files: Record<string, string>; path: string; directory: string; digest: string; artifacts: string; fqbn: string;
    simulation?: { snapshot: ArduinoSimulationSnapshot; log: Buffer }; simulationError?: string }

/** Cancels abandoned work on disconnect and keeps request ownership within one window. */
export function arduinoConnection(server: NoduArduinoServer, client: ArduinoClient): { service: NoduArduinoService; dispose(): void } {
    const owned = new Map<string, { id: string; release(): void; abort?: AbortController }>(); let closed = false;
    const service = Object.create(null) as NoduArduinoService;
    for (const method of ['storage', 'boards', 'boardOptions', 'configure', 'ports', 'lastUpload', 'decodeCrash'] as const) {
        (service as unknown as Record<string, unknown>)[method] = (...args: unknown[]) => {
            if (closed) { throw new Error('Arduino 连接已关闭。'); }
            return (server[method] as (...values: unknown[]) => unknown).apply(server, args);
        };
    }
    service.inspect = async path => {
        if (closed) { throw new Error('Arduino 连接已关闭。'); }
        // Opening a project can now install the bundled environment. Track it like other owned work,
        // including while it is waiting for a different operation to release the shared CLI.
        const id = `inspect-${randomUUID()}`, abort = new AbortController();
        owned.set(id, { id, release() {}, abort });
        try { return await server.inspect(path, id, abort.signal); }
        finally { owned.delete(id); }
    };
    for (const method of ['maintain', 'compile', 'prepare', 'upload', 'exportSource', 'exportSimulation', 'changeLibrary', 'listLibraries'] as const) {
        (service as unknown as Record<string, unknown>)[method] = async (request: ArduinoBuildRequest) => {
            if (closed || !request || (request.operationId !== undefined && !/^[\w-]{1,100}$/.test(request.operationId))) {
                throw new Error('编译连接已关闭或请求无效。');
            }
            const externalId = request.operationId || `query-${randomUUID()}`;
            if (owned.has(externalId)) { throw new Error('重复的 Arduino 操作。'); }
            const id = `connection-${randomUUID()}`;
            const release = server.addClient({ onArduinoOutput: event => {
                if (!closed && event.operationId === id) { return client.onArduinoOutput({ ...event, operationId: externalId }); }
            } });
            owned.set(externalId, { id, release });
            try { return await (server[method] as (value: unknown) => Promise<unknown>).call(server, { ...request, operationId: id, journalId: externalId }); }
            finally { if (owned.get(externalId)?.id === id) { owned.delete(externalId); } release(); }
        };
    }
    service.cancel = async requestId => { const operation = owned.get(requestId); if (operation) { await server.cancel(operation.id); } };
    return { service, dispose: () => {
        closed = true;
        for (const operation of owned.values()) { operation.release(); operation.abort?.abort(); void server.cancel(operation.id); }
        owned.clear();
    } };
}

/** Arduino owns preprocessing, dependencies and build recipes. No shell commands are constructed. */
@injectable()
export class NoduArduinoServer implements NoduArduinoService {
    @inject(NoduEmbeddedServer) protected readonly embedded!: NoduEmbeddedServer;
    private readonly clients = new Set<ArduinoClient>();
    private readonly builds = new Map<string, Built>();
    private managedCli?: string;
    private active?: Operation;
    private baseEnvironment?: { chip: string; work: Promise<void> };
    addClient(client: ArduinoClient): () => void { this.clients.add(client); return () => { this.clients.delete(client); }; }
    protected directory(): string { return process.env.NODU_ARDUINO_HOME || join(homedir(), '.nodu', 'arduino'); }
    protected binary(): string {
        if (this.managedCli) { return this.managedCli; }
        if (process.env.NODU_ARDUINO_CLI) { return process.env.NODU_ARDUINO_CLI; }
        const extension = dirname(createRequire(__filename).resolve('@scope/studio-extension/package.json'));
        const exe = process.platform === 'win32' ? 'arduino-cli.exe' : 'arduino-cli';
        const bundled = join(extension, 'resources', 'bin', `${process.platform}-${process.arch}`, exe);
        if (existsSync(bundled)) { return bundled; }
        // GUI applications on macOS may not inherit Homebrew's PATH.
        if (process.platform === 'darwin') {
            for (const path of ['/opt/homebrew/bin/arduino-cli', '/usr/local/bin/arduino-cli']) { if (existsSync(path)) { return path; } }
        }
        return exe;
    }
    private output(request: ArduinoBuildRequest, line: string, phase?: ArduinoPhase): void {
        for (const client of this.clients) {
            try { Promise.resolve(client.onArduinoOutput({ operationId: request.operationId, path: request.path, line, phase })).catch(() => this.clients.delete(client)); }
            catch { this.clients.delete(client); }
        }
    }
    private async environment(directory = this.directory()): Promise<Environment> {
        await fs.mkdir(directory, { recursive: true });
        // Canonical paths are essential: CLI profiles misclassify libraries when /tmp and /private/tmp are mixed.
        const home = await fs.realpath(directory), config = join(home, 'arduino-cli.yaml');
        const contents = JSON.stringify({ directories: { data: join(home, 'data'), downloads: join(home, 'downloads'), user: join(home, 'user') },
            build_cache: { path: join(home, 'cache') }, library: { enable_unsafe_install: false } }) + '\n';
        // The language server also reads this configuration. Never expose a truncated file.
        if (await fs.readFile(config, 'utf8').catch(() => '') !== contents) {
            const temporary = `${config}.${randomUUID()}.tmp`;
            try { await fs.writeFile(temporary, contents, { flag: 'wx' }); await fs.rename(temporary, config); }
            finally { await fs.rm(temporary, { force: true }); }
        }
        return { home, config, env: Object.fromEntries(Object.entries(process.env).filter(([key]) => !key.startsWith('ARDUINO_'))) };
    }
    private libraryContext(environment: Environment, operation?: Operation, request?: ArduinoBuildRequest): ArduinoLibraryContext {
        return { home: environment.home, resources: join(arduinoResources(), 'libraries'), cancelled: () => !!operation?.cancelled,
            run: (args, quiet = true) => {
                if (!operation || !request) { throw new Error('刷新库索引需要独立操作。'); }
                return this.run(operation, request, args, request.path, environment.config, environment.env, quiet);
            } };
    }
    async inspect(path: string, operationId = `base-${randomUUID()}`, signal?: AbortSignal): Promise<ArduinoProjectInfo> {
        signal?.throwIfAborted();
        const project = await readArduinoProject(path);
        signal?.throwIfAborted();
        try { await this.initializeBundledEnvironment(path, operationId, project.chip, signal); }
        catch (error) {
            signal?.throwIfAborted();
            if (!(error instanceof MissingArduinoPack)) { throw error; }
            // Board metadata and the user's settings are available without the optional compilers.
            return { ...await inspectArduinoProject(this.directory(), path), ready: false, missingPack: error.filename };
        }
        signal?.throwIfAborted();
        return inspectArduinoProject(this.directory(), path);
    }
    // Base installations do not own an explicitly configured external profile.
    // Full installations retain the legacy offline seeding contract.
    private async externalBase(root: string): Promise<boolean> {
        return !!process.env.NODU_ARDUINO_CLI && existsSync(join(root, 'required.json'))
            && !!(await readArduinoOfflineManifest(root, process.platform + '-' + process.arch))?.pack;
    }
    /** First open initializes only app-owned resources, without compiling/saving the user's source or taking focus. */
    private async initializeBundledEnvironment(path: string, operationId: string, chip: string, signal?: AbortSignal): Promise<void> {
        signal?.throwIfAborted();
        if (this.baseEnvironment?.chip === chip) { await this.baseEnvironment.work; signal?.throwIfAborted(); return; }
        const root = arduinoOfflineRoot();
        if (!process.env.NODU_ARDUINO_OFFLINE_BUNDLES && !existsSync(join(root, 'required.json'))
            && !existsSync(join(root, `${process.platform}-${process.arch}`, 'manifest.json'))) { return; }
        if (await this.externalBase(root)) { return; }
        // A user operation may already have initialized this shared environment. Do not compete with its CLI.
        if (this.active) {
            if (this.active.finished) {
                await this.active.finished; signal?.throwIfAborted();
                return this.initializeBundledEnvironment(path, operationId, chip, signal);
            }
            throw new Error('正在更新 Arduino 设置，请重试。');
        }
        signal?.throwIfAborted();
        const request = { path, operationId }, abort = (): void => { void this.cancel(operationId); };
        signal?.addEventListener('abort', abort, { once: true });
        const work = this.operation(request, async (operation, environment) => {
            await this.checkCli(operation, request, environment);
            await prepareBundledArduinoLibraries(this.libraryContext(environment, operation, request));
            if (environment.offline?.scope === 'base') {
                await this.finishOfflineInstall(operation, environment, 'base');
                return;
            }
            const database = await this.bootstrap(operation, request, environment, chip);
            await this.finishOfflineInstall(operation, environment, 'base', database);
        });
        this.baseEnvironment = { chip, work };
        try { await work; signal?.throwIfAborted(); }
        finally {
            // Share concurrent opens only. A later open must notice moved or removed tools.
            if (this.baseEnvironment?.work === work) { this.baseEnvironment = undefined; }
            signal?.removeEventListener('abort', abort);
        }
    }
    private async bootstrap(operation: Operation, request: ArduinoBuildRequest, environment: Environment, chip: string): Promise<unknown[]> {
        const parent = join(environment.home, 'bootstrap'); await fs.mkdir(parent, { recursive: true });
        const scratch = await fs.mkdtemp(join(parent, 'environment-'));
        try {
            const project = await createSourceProject(parseProjectRequest({ parent: scratch, name: 'environment', chip, framework: 'arduino', template: 'hello' }));
            // The official profile installer expands the shipped tool archives and all 11 fixed libraries.
            // Do not use the user's (possibly unfinished) sketch for initial preparation.
            const build = join(scratch, 'build');
            const result = await this.run(operation, { ...request, path: project.path }, ['compile', '--profile', 'nodu', '--only-compilation-database',
                '--build-path', build, '--no-color', project.path], project.path, environment.config, { ...environment.env, LC_ALL: 'C', LANG: 'en_US.UTF-8' }, true);
            const errors = arduinoInitializationErrors(result.output);
            const database: unknown = await fs.readFile(join(build, 'compile_commands.json'), 'utf8').then(text => JSON.parse(text)).catch(() => undefined);
            if (operation.cancelled || result.code !== 0 || errors.length || !Array.isArray(database) || !database.length) {
                throw new Error(operation.cancelled ? '已停止' : `Arduino 内置环境初始化失败：${(errors.join('\n') || result.output || '未生成编译环境').slice(-2000)}`);
            }
            return database;
        } finally { await fs.rm(scratch, { recursive: true, force: true }); }
    }
    private async repairTools(operation: Operation, request: ArduinoBuildRequest, environment: Environment, chip: ArduinoTarget, verify: 'full' | 'essential'): Promise<number> {
        const bundle = environment.offline!, signal = operation.abort!.signal;
        const missing = verify === 'essential' ? await damagedArduinoTools(environment.home, bundle.manifest, chip) : undefined;
        if (missing && !missing.length) { return 0; }
        this.output(request, '正在离线修复 ' + chip.toUpperCase() + ' 工具链', 'preparing');
        const scratch = await fs.mkdtemp(join(environment.home, '.repair-'));
        try {
            const clean = await this.environment(scratch);
            await seedArduinoOfflineBundle(clean.home, signal, () => {}, bundle.root, bundle.manifest.host,
                verified => planArduinoTarget(verified, chip, []), environment.home);
            await prepareBundledArduinoLibraries(this.libraryContext(clean, operation, request));
            await this.bootstrap(operation, request, clean, chip);
            const damaged = missing ?? await changedArduinoTools(environment.home, clean.home, signal);
            await restoreArduinoTools(environment.home, clean.home, damaged, signal);
            return damaged.length;
        } finally { await fs.rm(scratch, { recursive: true, force: true }); }
    }
    async storage(): Promise<ArduinoStorage> {
        if (this.active) { throw new Error('Arduino 正在工作，请稍后刷新。'); }
        return arduinoStorage(this.directory());
    }
    async maintain(request: ArduinoMaintenance): Promise<ArduinoMaintenanceResult> {
        if (request?.kind === 'clean') {
            return this.exclusive(request, async (operation, home) => ({
                removed: await clearArduinoCache(home, request.preview, operation.abort!.signal), repaired: 0
            }));
        }
        if (request?.kind === 'import' || request?.kind === 'download') {
            return this.exclusive(request, async (operation, home) => {
                const bundle = await readArduinoOfflineManifest(arduinoOfflineRoot(), process.platform + '-' + process.arch);
                if (!bundle?.pack || process.env.NODU_ARDUINO_CLI) { throw new Error('当前安装无需导入 ESP32 离线包。'); }
                const progress = (line: string): void => this.output({ path: '', operationId: operation.id }, line, 'preparing');
                const signal = operation.abort!.signal;
                if (request.kind === 'download') { await downloadArduinoPack(home, bundle.pack, signal, progress); }
                else { await importArduinoPack(home, request.file, bundle.pack, signal, progress); }
                return { removed: 0, repaired: 0 };
            });
        }
        if (!request || !['prepare', 'repair'].includes(request.kind) || !isArduinoTarget(request.chip)) {
            throw new Error('无效的 Arduino 维护操作。');
        }
        if (process.env.NODU_ARDUINO_CLI) { throw new Error('已指定外部 Arduino CLI，请在外部管理工具链。'); }
        return this.operation({ path: '', operationId: request.operationId }, async (operation, environment) => {
            const scratch = await fs.mkdtemp(join(environment.home, '.maintenance-'));
            try {
                const { path } = await createSourceProject(parseProjectRequest({ parent: scratch, name: 'check', chip: request.chip,
                    framework: 'arduino', template: 'hello' }));
                const build = { path, operationId: operation.id };
                const repaired = await this.checkCli(operation, build, environment, request.kind);
                const offline = environment.offline!;
                await prepareBundledArduinoLibraries(this.libraryContext(environment, operation, build));
                const database = await this.bootstrap(operation, build, environment, request.chip);
                offline.scope = undefined;
                await this.finishOfflineInstall(operation, environment, 'base', database);
                operation.abort!.signal.throwIfAborted();
                const ready = await arduinoReady(environment.home, offline.identity);
                if (ready?.scope !== 'base' || !ready.targets.includes(request.chip)) {
                    throw new Error('工具链未通过验证，请检查离线资源后重试。');
                }
                return { removed: 0, repaired };
            } finally { await fs.rm(scratch, { recursive: true, force: true }); }
        });
    }
    async boards(path: string): Promise<ArduinoBoard[]> {
        const project = await readArduinoProject(path); return catalogBoards(await boardCatalog(this.directory(), project.coreVersion), project.chip);
    }
    async boardOptions(path: string, fqbn?: string): Promise<ArduinoBoardOption[]> {
        const project = await readArduinoProject(path); return catalogOptions(await boardCatalog(this.directory(), project.coreVersion), fqbn ?? project.fqbn, project.chip);
    }
    async configure(request: ArduinoConfigureRequest): Promise<ArduinoProjectInfo> {
        if (this.active) { throw new Error('当前操作结束后再修改工程设置。'); }
        const operation = { id: `configure-${randomUUID()}`, cancelled: false }; this.active = operation;
        try { return await configureArduinoProject(this.directory(), request); }
        finally { if (this.active === operation) { this.active = undefined; } }
    }
    async ports(): Promise<ArduinoPort[]> {
        const response = await this.embedded.call('listPorts', {});
        if (!response.ok) { throw new Error(response.error.message); }
        return (response.result as PortInfo[]).map(port => ({ path: port.path, label: port.description, serialNumber: port.serial_number, vid: port.vid, pid: port.pid }));
    }
    private async operation<T>(request: ArduinoBuildRequest, task: (operation: Operation, environment: Environment) => Promise<T>): Promise<T> {
        return this.exclusive(request, async (operation, home) => task(operation, await this.environment(home)));
    }
    private async exclusive<T>(request: { operationId: string }, task: (operation: Operation, home: string) => Promise<T>): Promise<T> {
        if (!request || typeof request.operationId !== 'string' || !/^[\w-]{1,100}$/.test(request.operationId)) { throw new Error('无效的 Arduino 请求。'); }
        if (this.active) { throw new Error('另一个 Arduino 操作正在进行。'); }
        let finish!: () => void;
        const operation: Operation = { id: request.operationId, cancelled: false, abort: new AbortController(), finished: new Promise<void>(resolve => { finish = resolve; }) }; this.active = operation;
        try {
            const directory = this.directory();
            await fs.mkdir(directory, { recursive: true });
            const home = await fs.realpath(directory), release = await lockArduinoHome(home);
            try { operation.abort!.signal.throwIfAborted(); return await task(operation, home); } finally { await release(); }
        }
        finally { if (this.active === operation) { this.active = undefined; } finish(); }
    }
    private async checkCli(operation: Operation, request: ArduinoBuildRequest, environment: Environment,
        mode: 'use' | 'upload' | 'prepare' | 'repair' = 'use'): Promise<number> {
        const root = arduinoOfflineRoot(), host = `${process.platform}-${process.arch}`;
        const manifest = join(root, host, 'manifest.json');
        const identity = !process.env.NODU_ARDUINO_CLI && existsSync(manifest) ? await bundledEnvironmentIdentity(environment.home, root) : undefined;
        const ready = identity ? await arduinoReady(environment.home, identity) : undefined;
        const external = await this.externalBase(root) ? process.env.NODU_ARDUINO_CLI : undefined;
        if (external && (!isAbsolute(external) || !(await fs.stat(external).catch(() => undefined))?.isFile())) {
            throw new Error('外部 Arduino CLI 不可用，请指定程序的绝对路径。');
        }
        const bundled = external ? undefined : await seedArduinoOfflineBundle(environment.home, operation.abort!.signal,
            text => this.output(request, text, 'preparing'), root, host, async bundle => {
                if (!identity) { return 'stage'; }
                const project = await readArduinoProject(request.path);
                if (bundle.manifest.components && isArduinoTarget(project.chip)) {
                    if (project.coreVersion !== bundle.manifest.coreVersion) { throw new Error('工程 Core 版本与内置离线包不匹配。'); }
                    catalogOptions(await boardCatalog('', project.coreVersion), project.fqbn, project.chip);
                    const plan = await planArduinoTarget(bundle, project.chip, ready?.targets ?? []);
                    const scope = ready?.targets.includes(project.chip) ? ready.scope : undefined;
                    environment.offline = { ...bundle, identity, scope, target: project.chip, targets: plan.targets };
                    if (!scope) { this.output(request, '准备 ' + project.chip.toUpperCase() + ' 离线工具链', 'preparing'); }
                    return plan;
                }
                const scope = ready && !ready.targets.length ? ready.scope : undefined;
                environment.offline = { ...bundle, identity, scope, targets: [] };
                return scope ? 'reuse' : 'stage';
            });
        if ((mode === 'prepare' || mode === 'repair') && !environment.offline?.target) {
            throw new Error('缺少当前系统的 Arduino 离线资源，请修复 Nodu 安装。');
        }
        if (bundled && !process.env.NODU_ARDUINO_CLI) {
            // A release always uses its own verified CLI; PATH/Homebrew cannot silently replace it.
            this.managedCli = await installArduinoCli(environment.home, operation.abort!.signal,
                text => this.output(request, text, 'preparing'), false, environment.offline);
        }
        const check = async (): Promise<boolean> => {
            try { const version = await this.run(operation, request, ['version', '--format', 'json'], request.path, environment.config, environment.env, true);
                return version.code === 0 && JSON.parse(version.output).VersionString === '1.5.1'; } catch { return false; }
        };
        if (mode === 'upload' && !this.managedCli && !process.env.NODU_ARDUINO_CLI) {
            this.managedCli = await installArduinoCli(environment.home, operation.abort!.signal, text => this.output(request, text, 'preparing'));
        }
        if (!await check()) {
            if (operation.cancelled) { throw new Error('已停止'); }
            if (process.env.NODU_ARDUINO_CLI) { throw new Error('指定的 Arduino CLI 无效，需要 1.5.1。'); }
            this.managedCli = await installArduinoCli(environment.home, operation.abort!.signal,
                text => this.output(request, text, 'preparing'), !bundled, environment.offline);
            if (!await check()) { throw new Error('Arduino CLI 安装后未能启动，请重试准备环境。'); }
        }
        const offline = environment.offline;
        if (offline?.target && (mode === 'repair' || !offline.scope)) {
            return this.repairTools(operation, request, environment, offline.target, mode === 'repair' ? 'full' : 'essential');
        }
        return 0;
    }
    /** Only successful CLI operations can authorize reuse. A cache failure must never discard a build. */
    private async finishOfflineInstall(operation: Operation, environment: Environment, scope: ArduinoEnvironmentScope,
        database?: unknown): Promise<void> {
        const offline = environment.offline;
        if (!offline || operation.cancelled) { return; }
        try {
            if (!offline.scope || (scope === 'base' && offline.scope !== 'base')) {
                if (!await rememberArduinoEnvironment(environment.home, offline.identity, database, scope, offline.targets)) { return; }
            } else if (await arduinoEnvironmentScope(environment.home, offline.identity) !== offline.scope) { return; }
            await reclaimArduinoArchives(environment.home, offline.manifest, operation.abort!.signal, offline.root, offline.packSource);
        } catch { /* Retain the downloads and try again on the next successful operation. */ }
    }
    async listLibraries(request: ArduinoLibraryQuery): Promise<ArduinoLibraryList> {
        if (!request.refresh) { return listArduinoLibraries(this.libraryContext({ home: this.directory(), config: '', env: {} }), request); }
        return this.operation({ path: request.path, operationId: request.operationId || `libraries-${randomUUID()}` }, async (operation, environment) => {
            await this.checkCli(operation, { ...request, operationId: operation.id }, environment);
            return listArduinoLibraries(this.libraryContext(environment, operation, { ...request, operationId: operation.id }), request);
        });
    }
    async changeLibrary(request: ArduinoLibraryChange): Promise<ArduinoLibraryChangeResult> {
        try { return await this.operation(request, async (operation, environment) => {
            await this.checkCli(operation, request, environment);
            return changeArduinoLibrary(this.libraryContext(environment, operation, request), request);
        }); }
        catch (error) { return { ok: false, error: error instanceof Error ? error.message : String(error) }; }
    }
    async prepare(request: ArduinoBuildRequest): Promise<ArduinoBuildResult> {
        try { return await this.operation(request, async (operation, environment): Promise<ArduinoBuildResult> => {
            try {
                const project = await readArduinoProject(request.path);
                this.output(request, '准备 Arduino 环境', 'preparing');
                await this.checkCli(operation, request, environment);
                await prepareBundledArduinoLibraries(this.libraryContext(environment, operation, request));
                const output = join(environment.home, 'prepare', createHash('sha256').update(project.path).digest('hex').slice(0, 24));
                await fs.mkdir(output, { recursive: true });
                await fs.rm(join(output, 'compile_commands.json'), { force: true });
                const result = await this.run(operation, request, ['compile', '--profile', project.profile, '--build-path', output,
                    '--only-compilation-database', '--no-color', project.path], project.path, environment.config, environment.env, false);
                const database: unknown = await fs.readFile(join(output, 'compile_commands.json'), 'utf8').then(text => JSON.parse(text)).catch(() => undefined);
                const failed = result.code !== 0 || arduinoInitializationErrors(result.output).length > 0 || !Array.isArray(database) || !database.length;
                if (!failed) { await this.finishOfflineInstall(operation, environment, 'tools', database); }
                return { ok: !failed && !operation.cancelled, cancelled: operation.cancelled,
                    diagnostics: arduinoDiagnostics(result.output, project.path, failed), error: failed && !operation.cancelled ? '环境准备失败，请查看输出。' : undefined };
            } catch (error) { return { ok: false, cancelled: operation.cancelled, diagnostics: [], error: operation.cancelled ? undefined : error instanceof Error ? error.message : String(error) }; }
        }); } catch (error) { return { ok: false, diagnostics: [], error: error instanceof Error ? error.message : String(error) }; }
    }
    private async artifactDigest(path: string): Promise<string> {
        const hash = createHash('sha256');
        const names = await artifactFiles(path);
        if (!names.some(name => name.endsWith('.bin'))) throw new Error('编译未生成固件文件。');
        for (const name of names) hash.update(name).update(await artifactFile(join(path, name)));
        return hash.digest('hex');
    }
    async compile(request: ArduinoBuildRequest): Promise<ArduinoBuildResult> {
        try { return await this.operation(request, async (operation, environment): Promise<ArduinoBuildResult> => {
            try {
                const project = await readArduinoProject(request.path), before = await arduinoInputDigest(project.path);
                catalogOptions(await boardCatalog(environment.home, project.coreVersion), project.fqbn, project.chip);
                for (const [token, built] of this.builds) { if (built.path === project.path) { this.builds.delete(token); } }
                const buildPath = arduinoBuildPath(environment.home, project.path);
                await fs.mkdir(buildPath, { recursive: true });
                this.output(request, '准备 Arduino 环境', 'preparing');
                await this.checkCli(operation, request, environment);
                await prepareBundledArduinoLibraries(this.libraryContext(environment, operation, request));
                let snapshot: ArduinoSimulationSnapshot | undefined;
                let simulationError = arduinoSimulationConfigurationError(project);
                if (request.simulation && simulationError) { throw new Error(simulationError); }
                if (!simulationError) {
                    try {
                        if (request.simulation) {
                            // The CLI must finish resolving/installing the real profile BEFORE we lock its contents.
                            this.output(request, '准备仿真导出所需的项目依赖', 'preparing');
                            const prepared = await this.run(operation, request, ['compile', '--profile', project.profile, '--build-path', buildPath,
                                '--only-compilation-database', '--no-color', project.path], project.path, environment.config, environment.env, false);
                            if (prepared.code !== 0 || arduinoInitializationErrors(prepared.output).length) {
                                return { ok: false, cancelled: operation.cancelled, diagnostics: arduinoDiagnostics(prepared.output, project.path), error: operation.cancelled ? undefined : '仿真导出准备失败，请查看输出。' };
                            }
                        }
                        this.output(request, '核对仿真构建输入与依赖内容', 'preparing');
                        const dependencies = await discoverArduinoSimulationDependencies(environment.home, project.path, this.binary(), environment.offline);
                        snapshot = await captureArduinoSimulationInputs({ projectPath: project.path, dependencies,
                            producerVersion: createRequire(__filename)('@scope/studio-extension/package.json').version,
                            cliVersion: '1.5.1', coreVersion: '3.3.12', idfVersion: '5.5.5', signal: operation.abort!.signal });
                        if (snapshot.inputDigest !== before) { throw new Error('准备期间工程已修改，请重新编译。'); }
                    } catch (error) {
                        if (operation.cancelled || request.simulation) { throw error; }
                        snapshot = undefined;
                        simulationError = error instanceof Error ? error.message : String(error);
                        this.output(request, `仿真导出尚未就绪：${simulationError}`);
                    }
                }
                this.output(request, `Arduino · ${project.fqbn}`, 'compiling');
                const result = await this.run(operation, request, ['compile', '--profile', project.profile, '--warnings', 'default', '--no-color', project.path], project.path, environment.config, environment.env, false);
                if (operation.cancelled) { return { ok: false, cancelled: true, diagnostics: [] }; }
                const failed = result.code !== 0 || arduinoInitializationErrors(result.output).length > 0;
                const stale = before !== await arduinoInputDigest(project.path);
                let buildToken: string | undefined;
                let saved: Awaited<ReturnType<typeof captureBuild>> | undefined;
                if (!failed && !stale) {
                    buildToken = randomUUID();
                    saved = await captureBuild(environment.home, project, buildToken, buildPath, before, snapshot?.dependencyDigest);
                    if (operation.cancelled || before !== await arduinoInputDigest(project.path) || saved.artifacts !== await this.artifactDigest(buildPath)) {
                        await fs.rm(saved.directory, { recursive: true, force: true });
                        return { ok: false, stale: true, cancelled: operation.cancelled, diagnostics: [], error: '保存产物时输入或固件改变，请重新编译。' };
                    }
                    await publishBuild(environment.home, saved.receipt);
                    this.builds.set(buildToken, { path: project.path, ...saved, digest: before, fqbn: project.fqbn,
                        ...(snapshot ? { simulation: { snapshot, log: Buffer.from(result.output) } } : { simulationError }) });
                    if (this.builds.size > 32) { this.builds.delete(this.builds.keys().next().value!); }
                    if (environment.offline) {
                        const database = environment.offline.scope ? undefined : await fs.readFile(join(buildPath, 'compile_commands.json'), 'utf8')
                            .then(text => JSON.parse(text)).catch(() => undefined);
                        await this.finishOfflineInstall(operation, environment, 'tools', database);
                    }
                }
                return { ok: !failed && !stale, stale, diagnostics: arduinoDiagnostics(result.output, project.path, failed), buildToken,
                    simulationReady: !!snapshot && !failed && !stale, ...(!snapshot && simulationError ? { simulationError } : {}),
                    ...(saved ? { buildPath: saved.directory, receipt: saved.receipt, capacity: arduinoCapacity(result.output) } : {}), ...(stale ? { error: '编译期间工程已修改，请重新编译。' } : failed ? { error: '编译失败，请查看构建输出。' } : {}) };
            } catch (error) { return { ok: false, cancelled: operation.cancelled, diagnostics: [], error: operation.cancelled ? undefined : error instanceof Error ? error.message : String(error) }; }
        }); } catch (error) { return { ok: false, diagnostics: [], error: error instanceof Error ? error.message : String(error) }; }
    }
    protected uploadTarget(request: ArduinoUploadRequest): ArduinoUploadTarget {
        return { kind: 'serial', port: request.port, transport: 'uart' };
    }
    async exportSource(request: ArduinoSimulationExportRequest): Promise<string> {
        return this.operation(request, async operation => {
            const built = this.builds.get(request.buildToken);
            if (!built || built.path !== request.path || built.digest !== await arduinoInputDigest(request.path)) throw new Error('请先编译当前工程。');
            return exportSketch(request.path, request.destination, built.digest, () => operation.cancelled);
        });
    }
    async exportSimulation(request: ArduinoSimulationExportRequest): Promise<ArduinoSimulationExportResult> {
        try { return await this.operation(request, async operation => {
            try {
                const project = await readArduinoProject(request.path), built = this.builds.get(request.buildToken);
                const incompatible = arduinoSimulationConfigurationError(project); if (incompatible) { throw new Error(incompatible); }
                if (!built?.simulation) { throw new Error(built?.simulationError || '当前构建没有编译前依赖快照，请重新编译并导出。'); }
                if (typeof request.destination !== 'string' || !isAbsolute(request.destination) || !request.destination.endsWith('.esp-sim.zip') || request.destination.includes('\0')) { throw new Error('请选择新的 .esp-sim.zip 文件。'); }
                const destinationDirectory = await fs.realpath(dirname(request.destination)), local = relative(project.path, destinationDirectory);
                if (local !== '..' && !local.startsWith('..' + sep) && !isAbsolute(local) && !['.nodu', 'build'].includes(local.split(sep)[0])) {
                    throw new Error('请将仿真包保存到工程目录外，或工程的 .nodu / build 目录，避免将导出产物作为源码再次编译。');
                }
                const current = async (): Promise<void> => {
                    if (operation.cancelled) { throw new Error('已停止'); }
                    const live = await readArduinoProject(project.path);
                    if (this.builds.get(request.buildToken) !== built || built.path !== live.path || built.fqbn !== live.fqbn
                        || built.digest !== await arduinoInputDigest(project.path) || built.artifacts !== await this.artifactDigest(built.directory)) {
                        throw new Error('代码、配置或固件已改变，请重新编译并导出。');
                    }
                };
                await current(); this.output(request, '正在校验并导出仿真包', 'packaging');
                const result = await createArduinoSimulationPackage({ snapshot: built.simulation.snapshot, build: { token: request.buildToken, ...built },
                    buildLog: built.simulation.log, verifyCurrent: current, signal: operation.abort!.signal });
                await publishArduinoSimulationPackage(result, request.destination, current, operation.abort!.signal);
                // The atomic link is the commit point. No current pointer or previous export is replaced.
                return { ok: true, path: request.destination, buildId: request.buildToken, packageSha256: result.packageSha256,
                    contentDigest: result.contentDigest, elfSha256: result.elfSha256, fullflashSha256: result.fullflashSha256 };
            } catch (error) { return { ok: false, cancelled: operation.cancelled, error: operation.cancelled ? undefined
                : (error as NodeJS.ErrnoException)?.code === 'EEXIST' ? '目标文件已存在，请选择新的文件名；已有仿真包会保留。'
                : error instanceof Error ? error.message : String(error) }; }
        }); } catch (error) { return { ok: false, error: error instanceof Error ? error.message : String(error) }; }
    }
    async decodeCrash(path: string, log: string) {
        return resolveCrash(this.directory(), await readArduinoProject(path), log);
    }
    async lastUpload(path: string): Promise<DeviceOperation | undefined> {
        const project = await readArduinoProject(path);
        const last = await fs.readFile(join(projectRecord(this.directory(), project.path), 'last-upload.json'), 'utf8').catch(() => undefined);
        if (!last) return undefined;
        const { operationId } = JSON.parse(last);
        return this.embedded.arduinoOperation('arduinoOperation', { operationId });
    }
    async upload(request: ArduinoUploadRequest & { journalId?: string }): Promise<ArduinoUploadResult> {
        const operationId = request.journalId || request.operationId;
        try { return await this.operation(request, async (operation, environment): Promise<ArduinoUploadResult> => {
            const project = await readArduinoProject(request.path), built = this.builds.get(request.buildToken);
            if (!['esp32c3', 'esp32s3'].includes(project.chip)) throw new Error('当前上传仅支持 ESP32-S3 / ESP32-C3。');
            const current = async (): Promise<void> => {
                if (operation.cancelled) throw new Error('写入前已停止。');
                if (!built || built.path !== project.path || built.fqbn !== project.fqbn || built.digest !== await arduinoInputDigest(project.path)
                    || built.artifacts !== await this.artifactDigest(built.directory)) throw new Error('代码、配置或固件已改变，请重新编译。');
            };
            await current();
            const target = this.uploadTarget(request);
            await this.checkCli(operation, request, environment, target.kind === 'serial' ? 'upload' : 'use');
            const chip = project.chip as 'esp32s3' | 'esp32c3';
            await readArduinoFlashPlan(built!.directory, { ...project, chip });
            if (target.kind === 'emulator') {
                return executeArduinoUpload({ project: { ...project, chip }, buildPath: built!.directory, target,
                    isCancelled: () => operation.cancelled,
                    run: (exe, args, cwd) => this.run(operation, request, args, cwd, environment.config, environment.env, false, exe, true) });
            }
            if (target.transport === 'tinyusb' || /(?:[:,])UploadMode=cdc(?:,|$)/.test(project.fqbn)) throw new Error('请进入 ROM 下载模式并选择 UART0 / Hardware CDC。');
            const selected = request.identity;
            if (!selected || selected.path !== request.port) throw new Error('串口已变化，请刷新后重新选择。');
            const profileDigest = createHash('sha256').update(await fs.readFile(join(project.path, 'sketch.yaml'))).digest('hex');
            const args = { operationId, buildId: request.buildToken, project: project.path, target: chip, profile: project.profile,
                configuration: project.fqbn, profileDigest, files: built!.files,
                port: { path: selected.path, vid: selected.vid, pid: selected.pid, serial_number: selected.serialNumber } };
            await current();
            if (operation.cancelled) return { ok: false, cancelled: true };
            operation.writing = operationId;
            this.output(request, '已提交协调器，操作编号 ' + operationId, 'uploading');
            let result: DeviceOperation;
            try {
                result = await this.embedded.arduinoOperation('arduinoUpload', args);
            } catch (cause) {
                const code = (cause as { code?: string }).code;
                if (code && ['cancelled','deviceBusy','invalidUpload','portChanged','operationConflict','forbidden','badRequest','unsupported'].includes(code)) {
                    return { ok: false, cancelled: code === 'cancelled', error: (cause as Error).message };
                }
                result = await this.embedded.arduinoOperation('arduinoOperation', { operationId }).catch(() => ({
                    operationId, buildId: request.buildToken, createdAt: Date.now(), writeOutcome: 'unknown' as const,
                    verification: 'unconfirmed' as const, monitor: 'unavailable' as const }));
            }
            if (result.output) for (const line of result.output.split(/\r?\n/)) if (line) this.output(request, line);
            const ok = result.writeOutcome === 'toolSucceeded';
            const stale = built!.digest !== await arduinoInputDigest(project.path).catch(() => '');
            const error = result.writeOutcome === 'unknown' ? '写入结果未知，请查询记录并核对板上程序，未自动重试。'
                : ok ? undefined : result.error || '上传失败，请查看构建输出。';
            return { ok, stale, operation: result, error, monitorRestored: result.monitor === 'restored' };
        }); } catch (error) { return { ok: false, error: error instanceof Error ? error.message : String(error) }; }
    }
    private run(operation: Operation, request: ArduinoBuildRequest, args: string[], cwd: string, config: string,
        env: NodeJS.ProcessEnv, quiet: boolean, executable = this.binary(), raw = false): Promise<{ code: number; output: string }> {
        if (operation.cancelled) { return Promise.reject(new Error('已停止')); }
        return new Promise((resolve, reject) => {
            const child = spawn(executable, raw ? args : ['--config-file', config, ...args], { cwd, env, shell: false,
                detached: process.platform !== 'win32', windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'] });
            operation.child = child;
            let output = '', finished = false;
            const decoders = [new StringDecoder('utf8'), new StringDecoder('utf8')];
            const parts = ['', ''];
            const consume = (chunk: string, channel: number): void => {
                output = (output + chunk).slice(-8 * 1024 * 1024);
                parts[channel] += chunk;
                const lines = parts[channel].split(/\r\n|\r|\n/); parts[channel] = lines.pop()!.slice(-16_384);
                for (const line of lines) { if (line && !quiet) { this.output(request, line.slice(0, 16_384)); } }
            };
            child.stdout!.on('data', (bytes: Buffer) => consume(decoders[0].write(bytes), 0));
            child.stderr!.on('data', (bytes: Buffer) => consume(decoders[1].write(bytes), 1));
            const timer = setTimeout(() => { operation.cancelled = true; this.kill(child); }, 30 * 60_000);
            const done = (error?: Error, code = -1): void => {
                if (finished) { return; } finished = true; clearTimeout(timer);
                for (let i = 0; i < 2; i++) { consume(decoders[i].end(), i); if (parts[i] && !quiet) { this.output(request, parts[i]); } }
                operation.child = undefined;
                if (error) { reject(error); } else { resolve({ code, output }); }
            };
            child.once('error', error => done(error)); child.once('close', code => done(undefined, code ?? -1));
            if (operation.cancelled) { this.kill(child); }
        });
    }
    private kill(child: ChildProcess): void {
        if (!child.pid) { return; }
        if (process.platform === 'win32') { spawn('taskkill', ['/pid', String(child.pid), '/T', '/F'], { shell: false, windowsHide: true }).on('error', () => child.kill()); }
        else { try { process.kill(-child.pid, 'SIGKILL'); } catch { child.kill('SIGKILL'); } }
    }
    async cancel(operationId: string): Promise<void> {
        if (this.active?.id !== operationId) { return; }
        if (this.active.writing) {
            await this.embedded.arduinoOperation('arduinoStopRestore', { operationId: this.active.writing }).catch(() => undefined);
            return;
        }
        this.active.cancelled = true; if (this.active.child) { this.kill(this.active.child); }
        this.active.abort?.abort();
    }
    onStop(): void { if (this.active) { void this.cancel(this.active.id); } }
}
