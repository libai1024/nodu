// SPDX-License-Identifier: MIT
// Electron main-process silent incremental updater host bridging `nodu-updater`
// and the active `nodu-coordinator` hardware safety gate without modal dialogs.

import { execFile, execFileSync, spawn } from 'node:child_process';
import * as crypto from 'node:crypto';
import * as fs from 'node:fs';
import { createRequire } from 'node:module';
import * as net from 'node:net';
import * as os from 'node:os';
import * as path from 'node:path';
import { injectable, unmanaged } from '@theia/core/shared/inversify';
import {
    NODU_DEFAULT_UPDATE_FEED_URL,
    NODU_UPDATE_FEED_ENV,
    NODU_UPDATE_TRUST_KEY_ENV,
    type NoduApplyStrategy,
    type NoduUpdateCheckRequest,
    type NoduUpdateMain,
    type NoduUpdateSnapshot,
} from '../common/nodu-update-protocol';

export const READONLY_INSTALL_MESSAGE = '当前安装目录为只读，请联系管理员或前往下载页手动升级。';
export const COORDINATOR_BUSY_MESSAGE = '正在进行编译、烧录或在线调试，请等待硬件操作结束后再重启更新。';
export const FULL_INSTALLER_MESSAGE = '新版本升级了底层运行时，请前往下载页获取完整安装包。';

const CORE_DIGEST_FILES = [
    'client.cjs',
    'service.cjs',
    'hardware.cjs',
    'legacy.cjs',
    'encoding.cjs',
    'transport.cjs',
    'command.cjs',
    'python-transport.cjs',
    'runtime-config.cjs',
    'profiles.json',
    'protocol.json',
    'protocol.d.ts',
] as const;

const MAX_IPC_BUFFER_BYTES = 8 * 1024 * 1024;
const COORDINATOR_CONNECT_TIMEOUT_MS = 1500;
const COORDINATOR_PROBE_TIMEOUT_MS = 4000;
const COORDINATOR_DRAIN_TIMEOUT_MS = 5000;
const MAINTENANCE_SENTINEL_TTL_MS = 60_000;

export interface UpdaterExecResult {
    readonly exitCode: number;
    readonly stdout: string;
    readonly stderr: string;
}

export interface CoordinatorReadinessProbe {
    readonly running: boolean;
    readonly ready: boolean;
    readonly busy: boolean;
    readonly blockers: readonly string[];
    readonly lockPath?: string;
    readonly coordinatorPid?: number;
    readonly message?: string;
}

export interface CoordinatorDrainOutcome {
    readonly drained: boolean;
    readonly busy: boolean;
    readonly blockers: readonly string[];
    readonly lockPath?: string;
    readonly coordinatorPid?: number;
    readonly message?: string;
}

export interface NoduElectronUpdaterDeps {
    readonly appRoot?: string;
    readonly bundleRoot?: string;
    readonly packaged?: boolean;
    readonly currentVersion?: string;
    readonly runtimeVersion?: string;
    readonly platform?: string;
    readonly feedUrl?: string;
    readonly trustPublicKeyHex?: string;
    readonly allowCustomTrustKey?: boolean;
    readonly dacirHome?: string;
    readonly updaterBin?: string;
    readonly env?: NodeJS.ProcessEnv;
    readonly pid?: number;
    readonly execPath?: string;
    readonly tmpDir?: string;
    readonly execUpdater?: (bin: string, args: readonly string[]) => Promise<UpdaterExecResult>;
    readonly detectSignatureMode?: (bundleRoot: string) => Promise<'ad-hoc' | 'preserve'>;
    readonly probeCoordinator?: () => Promise<CoordinatorReadinessProbe>;
    readonly drainCoordinator?: () => Promise<CoordinatorDrainOutcome>;
    readonly reloadWindows?: () => void | Promise<void>;
    readonly quitAndSpawn?: (runnerBin: string, args: readonly string[]) => void | Promise<void>;
    readonly quitApp?: () => void | Promise<void>;
}

interface ElectronRuntimeLike {
    readonly app?: {
        readonly isPackaged?: boolean;
        getAppPath?(): string;
        getVersion?(): string;
        quit?(): void;
    };
    readonly BrowserWindow?: {
        getAllWindows?(): Array<{
            isDestroyed(): boolean;
            readonly webContents: { reloadIgnoringCache(): void };
        }>;
    };
}

interface CheckReportJson {
    readonly ok?: boolean;
    readonly code?: string;
    readonly error?: string;
    readonly updateAvailable?: boolean;
    readonly currentVersion?: string;
    readonly latestVersion?: string;
    readonly strategy?: NoduApplyStrategy;
    readonly estimatedDownloadBytes?: number;
    readonly notes?: string;
}

interface StageReportJson {
    readonly ok?: boolean;
    readonly code?: string;
    readonly error?: string;
    readonly sourceVersion?: string;
    readonly targetVersion?: string;
    readonly strategy?: NoduApplyStrategy;
    readonly downloadedBytes?: number;
    readonly planPath?: string;
}

interface ApplyReportJson {
    readonly ok?: boolean;
    readonly code?: string;
    readonly error?: string;
    readonly appliedVersion?: string;
    readonly previousVersion?: string;
    readonly strategy?: NoduApplyStrategy;
}

const localRequire = createRequire(__filename);
const updaterHelpCache = new Map<string, string>();

function loadElectronRuntime(): ElectronRuntimeLike | undefined {
    try {
        const mod: unknown = localRequire('@theia/core/electron-shared/electron');
        if (typeof mod === 'object' && mod !== null) {
            return mod as ElectronRuntimeLike;
        }
    } catch {
        // Plain Node.js unit-test execution has no active Electron runtime.
    }
    return undefined;
}

function getUpdaterHelpText(updaterBin: string): string {
    let cacheKey = updaterBin;
    try {
        cacheKey = `${updaterBin}::${fs.statSync(updaterBin).mtimeMs}`;
    } catch {
        // Fallback to path-only key.
    }
    const cached = updaterHelpCache.get(cacheKey);
    if (cached !== undefined) {
        return cached;
    }
    let helpText = '';
    try {
        helpText = execFileSync(updaterBin, ['--help'], {
            encoding: 'utf8',
            timeout: 5000,
            windowsHide: true,
            stdio: ['ignore', 'pipe', 'pipe'],
        });
    } catch {
        helpText = '';
    }
    updaterHelpCache.set(cacheKey, helpText);
    return helpText;
}

function extractSubcommandUsage(helpText: string, subcmd: string): string {
    const lines = helpText.split(/\r?\n/);
    const collected: string[] = [];
    let active = false;
    for (const line of lines) {
        const headerMatch = /^\s*nodu-updater\s+([a-z0-9-]+)\b/.exec(line);
        if (headerMatch) {
            if (headerMatch[1] === subcmd) {
                active = true;
                collected.push(line);
            } else if (active) {
                break;
            }
        } else if (active) {
            if (!line.trim()) {
                break;
            }
            collected.push(line);
        }
    }
    return collected.join(' ');
}

function supportsUpdaterSubcommandFlag(updaterBin: string, subcmd: string, flag: string): boolean {
    const helpText = getUpdaterHelpText(updaterBin);
    if (!helpText) {
        return false;
    }
    const section = extractSubcommandUsage(helpText, subcmd);
    if (!section) {
        return false;
    }
    const escaped = flag.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    return new RegExp(`(?:^|[\\s\\[])${escaped}(?:$|[\\s\\]=])`).test(section);
}

function sanitizeSemver(raw: string | undefined): string | undefined {
    if (typeof raw !== 'string') {
        return undefined;
    }
    const cleaned = raw.trim().replace(/^v(?=\d)/i, '').split('+')[0]?.trim();
    return cleaned && /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/.test(cleaned) ? cleaned : undefined;
}

function readJsonVersion(filePath: string): string | undefined {
    try {
        if (!fs.existsSync(filePath) || !fs.statSync(filePath).isFile()) {
            return undefined;
        }
        const parsed = JSON.parse(fs.readFileSync(filePath, 'utf8')) as { version?: unknown };
        return typeof parsed.version === 'string' ? sanitizeSemver(parsed.version) : undefined;
    } catch {
        return undefined;
    }
}

function parseLastJsonLine<T>(stdout: string): T | undefined {
    const lines = stdout
        .split(/\r?\n/)
        .map(line => line.trim())
        .filter(Boolean);
    for (let index = lines.length - 1; index >= 0; index--) {
        const line = lines[index];
        if (line.startsWith('{') && line.endsWith('}')) {
            try {
                return JSON.parse(line) as T;
            } catch {
                // Keep scanning earlier lines if trailing log text appeared.
            }
        }
    }
    return undefined;
}

function inferMacBundleRoot(appRoot: string | undefined, platform: string): string | undefined {
    if (!appRoot || !platform.startsWith('darwin-')) {
        return undefined;
    }
    const resolved = path.resolve(appRoot);
    const resourcesDir = path.dirname(resolved);
    const contentsDir = path.dirname(resourcesDir);
    const outerBundle = path.dirname(contentsDir);
    if (
        path.basename(resolved) === 'app'
        && path.basename(resourcesDir) === 'Resources'
        && path.basename(contentsDir) === 'Contents'
        && outerBundle.endsWith('.app')
    ) {
        return outerBundle;
    }
    return undefined;
}

function checkDirectoryWritable(dirPath: string): { writable: boolean; code?: string } {
    try {
        const stat = fs.statSync(dirPath);
        if (!stat.isDirectory()) {
            return { writable: false, code: 'ENOTDIR' };
        }
        if ((stat.mode & 0o222) === 0) {
            return { writable: false, code: 'EACCES' };
        }
        fs.accessSync(dirPath, fs.constants.W_OK);
        if (process.platform === 'win32') {
            const probe = path.join(
                dirPath,
                `.nodu-write-probe-${process.pid}-${crypto.randomBytes(6).toString('hex')}`,
            );
            const fd = fs.openSync(
                probe,
                fs.constants.O_CREAT | fs.constants.O_EXCL | fs.constants.O_WRONLY,
                0o600,
            );
            try {
                fs.closeSync(fd);
            } finally {
                try {
                    fs.unlinkSync(probe);
                } catch {
                    // Best-effort probe cleanup.
                }
            }
        }
        return { writable: true };
    } catch (error) {
        const code = (error as NodeJS.ErrnoException).code;
        return { writable: false, code };
    }
}

function isReadonlyFsCode(code: string | undefined): boolean {
    return code === 'EACCES' || code === 'EPERM' || code === 'EROFS' || code === 'permission_denied';
}

export function coordinatorEndpointForHome(dacirHome: string): string {
    const hash = crypto.createHash('sha256').update(dacirHome).digest('hex').slice(0, 20);
    if (process.platform === 'win32') {
        return `\\\\.\\pipe\\nodu-dacir-${hash}`;
    }
    const uid = typeof process.getuid === 'function' ? process.getuid() : 0;
    return path.join(os.tmpdir(), `nodu-dacir-${uid}-${hash}.sock`);
}

function isAbsentCoordinatorConnectCode(code: string | undefined): boolean {
    if (code === 'ENOENT' || code === 'ECONNREFUSED') {
        return true;
    }
    if (process.platform !== 'win32' && code === 'ENOTSOCK') {
        return true;
    }
    return false;
}

type CoordinatorConnectResult =
    | { readonly status: 'absent' }
    | { readonly status: 'connected'; readonly socket: net.Socket }
    | { readonly status: 'blocked'; readonly code: string; readonly message: string };

function connectCoordinatorFailClosed(address: string, timeoutMs = COORDINATOR_CONNECT_TIMEOUT_MS): Promise<CoordinatorConnectResult> {
    if (process.platform !== 'win32') {
        try {
            fs.lstatSync(address);
        } catch (error) {
            const errCode = (error as NodeJS.ErrnoException).code;
            if (errCode === 'ENOENT') {
                return Promise.resolve({ status: 'absent' });
            }
            return Promise.resolve({
                status: 'blocked',
                code: errCode || 'coordinator_unreachable',
                message: (error as Error).message,
            });
        }
    }

    return new Promise<CoordinatorConnectResult>(resolve => {
        let settled = false;
        const socket = net.createConnection(address);
        const finish = (outcome: CoordinatorConnectResult): void => {
            if (settled) {
                return;
            }
            settled = true;
            clearTimeout(timer);
            if (outcome.status !== 'connected') {
                try {
                    socket.destroy();
                } catch {
                    // Ignore socket cleanup errors.
                }
            }
            resolve(outcome);
        };
        const timer = setTimeout(
            () => finish({
                status: 'blocked',
                code: 'coordinator_timeout',
                message: '连接协调服务超时。',
            }),
            timeoutMs,
        );
        timer.unref?.();

        socket.once('connect', () => finish({ status: 'connected', socket }));
        socket.once('error', (err: NodeJS.ErrnoException) => {
            if (isAbsentCoordinatorConnectCode(err.code)) {
                finish({ status: 'absent' });
                return;
            }
            finish({
                status: 'blocked',
                code: err.code || 'coordinator_unreachable',
                message: err.message,
            });
        });
    });
}

function defaultExecUpdater(
    bin: string,
    args: readonly string[],
    baseEnv: NodeJS.ProcessEnv = process.env,
): Promise<UpdaterExecResult> {
    const childEnv: NodeJS.ProcessEnv = { ...process.env, ...baseEnv };
    if (args.includes('--trust-public-key-hex')) {
        if (!childEnv.NODU_UPDATER_ALLOW_TEST_KEY) {
            childEnv.NODU_UPDATER_ALLOW_TEST_KEY = '1';
        }
    } else {
        delete childEnv[NODU_UPDATE_TRUST_KEY_ENV];
    }

    return new Promise((resolve, reject) => {
        execFile(
            bin,
            [...args],
            {
                windowsHide: true,
                maxBuffer: 16 * 1024 * 1024,
                env: childEnv,
            },
            (error, stdout, stderr) => {
                if (error && typeof (error as NodeJS.ErrnoException).code === 'string' && !Number.isInteger((error as { code?: unknown }).code)) {
                    const sysCode = (error as NodeJS.ErrnoException).code;
                    if (sysCode === 'ENOENT' || sysCode === 'EACCES') {
                        reject(error);
                        return;
                    }
                }
                const rawCode = (error as { code?: unknown } | null)?.code;
                const exitCode = error ? (typeof rawCode === 'number' ? rawCode : 1) : 0;
                resolve({
                    exitCode,
                    stdout: String(stdout ?? ''),
                    stderr: String(stderr ?? ''),
                });
            },
        );
    });
}

function defaultDetectSignatureMode(bundleRoot: string): Promise<'ad-hoc' | 'preserve'> {
    if (process.platform !== 'darwin') {
        return Promise.resolve('preserve');
    }
    return new Promise(resolve => {
        execFile('/usr/bin/codesign', ['-dv', bundleRoot], { windowsHide: true }, (_error, stdout, stderr) => {
            const combined = `${stdout ?? ''}\n${stderr ?? ''}`;
            if (/Signature=adhoc\b/i.test(combined) || /flags=.*\(adhoc\)/i.test(combined)) {
                resolve('ad-hoc');
            } else {
                resolve('preserve');
            }
        });
    });
}

@injectable()
export class NoduElectronUpdater implements NoduUpdateMain {
    private readonly deps: NoduElectronUpdaterDeps;
    private readonly env: NodeJS.ProcessEnv;
    private readonly electron?: ElectronRuntimeLike;
    private readonly platform: string;
    private readonly isPackaged: boolean;
    private readonly configuredTarget: boolean;
    private readonly appRoot?: string;
    private readonly bundleRoot?: string;
    private readonly runtimeVersion?: string;
    private readonly pid: number;
    private readonly execPath: string;
    private readonly tmpDir: string;
    private currentVersion: string;
    private snapshot: NoduUpdateSnapshot;
    private inFlightCheck?: Promise<NoduUpdateSnapshot>;
    private inFlightApply?: Promise<NoduUpdateSnapshot>;

    constructor(@unmanaged() deps: NoduElectronUpdaterDeps = {}) {
        this.deps = deps;
        this.env = deps.env ?? process.env;
        this.electron = loadElectronRuntime();
        this.platform = deps.platform ?? `${process.platform}-${process.arch}`;
        this.pid = deps.pid ?? process.pid;
        this.execPath = deps.execPath ?? process.execPath;
        this.tmpDir = deps.tmpDir ?? os.tmpdir();
        this.isPackaged = deps.packaged === true || (deps.packaged !== false && this.electron?.app?.isPackaged === true);

        const envAppRoot = this.env.NODU_UPDATE_APP_ROOT?.trim();
        if (deps.appRoot) {
            this.appRoot = path.resolve(deps.appRoot);
            this.configuredTarget = true;
        } else if (envAppRoot) {
            this.appRoot = path.resolve(envAppRoot);
            this.configuredTarget = true;
        } else if (this.isPackaged) {
            const packagedPath = this.electron?.app?.getAppPath?.()
                || (typeof process.resourcesPath === 'string' ? path.join(process.resourcesPath, 'app') : undefined);
            this.appRoot = packagedPath ? path.resolve(packagedPath) : undefined;
            this.configuredTarget = Boolean(this.appRoot);
        } else {
            this.appRoot = undefined;
            this.configuredTarget = false;
        }

        this.bundleRoot = deps.bundleRoot !== undefined
            ? (deps.bundleRoot ? path.resolve(deps.bundleRoot) : undefined)
            : inferMacBundleRoot(this.appRoot, this.platform);

        this.currentVersion = sanitizeSemver(deps.currentVersion)
            || (this.appRoot ? readJsonVersion(path.join(this.appRoot, 'build-info.json')) : undefined)
            || (this.appRoot ? readJsonVersion(path.join(this.appRoot, 'package.json')) : undefined)
            || sanitizeSemver(this.electron?.app?.getVersion?.())
            || readJsonVersion(path.resolve(__dirname, '..', '..', 'package.json'))
            || '2.0.0';

        this.runtimeVersion = deps.runtimeVersion !== undefined
            ? sanitizeSemver(deps.runtimeVersion)
            : sanitizeSemver(process.versions.electron);

        this.snapshot = {
            phase: 'idle',
            currentVersion: this.currentVersion,
        };
    }

    getSnapshot(): Promise<NoduUpdateSnapshot> {
        return Promise.resolve({ ...this.snapshot });
    }

    checkAndStage(options?: NoduUpdateCheckRequest): Promise<NoduUpdateSnapshot> {
        if (this.inFlightCheck) {
            return this.inFlightCheck;
        }
        if (this.snapshot.phase === 'applying') {
            return Promise.resolve({ ...this.snapshot });
        }
        const run = this.doCheckAndStage(options).finally(() => {
            if (this.inFlightCheck === run) {
                this.inFlightCheck = undefined;
            }
        });
        this.inFlightCheck = run;
        return run;
    }

    applyStaged(): Promise<NoduUpdateSnapshot> {
        if (this.inFlightApply) {
            return this.inFlightApply;
        }
        const run = this.doApplyStaged().finally(() => {
            if (this.inFlightApply === run) {
                this.inFlightApply = undefined;
            }
        });
        this.inFlightApply = run;
        return run;
    }

    private resolveEffectiveTrustKey(): string | undefined {
        const explicitDep = this.deps.trustPublicKeyHex?.trim();
        if (explicitDep) {
            return explicitDep;
        }
        const allowEnvTrustKey =
            this.deps.allowCustomTrustKey === true
            || this.env.NODU_UPDATER_ALLOW_TEST_KEY === '1'
            || !this.isPackaged;
        if (!allowEnvTrustKey) {
            return undefined;
        }
        return this.env[NODU_UPDATE_TRUST_KEY_ENV]?.trim() || undefined;
    }

    private execUpdaterCommand(bin: string, args: readonly string[]): Promise<UpdaterExecResult> {
        if (this.deps.execUpdater) {
            return this.deps.execUpdater(bin, args);
        }
        return defaultExecUpdater(bin, args, this.env);
    }

    private async doCheckAndStage(options?: NoduUpdateCheckRequest): Promise<NoduUpdateSnapshot> {
        if (!this.configuredTarget || !this.appRoot) {
            // Unpackaged source dev mode stays quietly idle so `start:electron` sessions are never disturbed.
            if (options?.manual) {
                this.snapshot = {
                    phase: 'up_to_date',
                    currentVersion: this.currentVersion,
                    checkedAt: Date.now(),
                };
            }
            return { ...this.snapshot };
        }

        // Precheck target directory writability before network staging or file writes.
        const initialWriteCheck = this.verifyTargetWritable();
        if (!initialWriteCheck.writable && isReadonlyFsCode(initialWriteCheck.code)) {
            this.snapshot = {
                phase: 'readonly_install',
                currentVersion: this.currentVersion,
                errorCode: initialWriteCheck.code,
                message: READONLY_INSTALL_MESSAGE,
                checkedAt: Date.now(),
            };
            return { ...this.snapshot };
        }

        const feedUrl = this.deps.feedUrl?.trim()
            || this.env[NODU_UPDATE_FEED_ENV]?.trim()
            || NODU_DEFAULT_UPDATE_FEED_URL;
        const trustKey = this.resolveEffectiveTrustKey();

        let updaterBin: string;
        try {
            updaterBin = this.resolveUpdaterBinary();
        } catch (error) {
            this.snapshot = {
                phase: 'error',
                currentVersion: this.currentVersion,
                errorCode: 'updater_not_found',
                message: error instanceof Error ? error.message : String(error),
                checkedAt: Date.now(),
            };
            return { ...this.snapshot };
        }

        this.snapshot = {
            phase: 'checking',
            currentVersion: this.currentVersion,
            checkedAt: Date.now(),
        };

        const sharedArgs = [
            '--app-root', this.appRoot,
            '--current-version', this.currentVersion,
            '--platform', this.platform,
            '--feed-url', feedUrl,
            ...(this.runtimeVersion ? ['--runtime-version', this.runtimeVersion] : []),
            ...(trustKey ? ['--trust-public-key-hex', trustKey] : []),
            '--json',
        ];

        let checkResult: UpdaterExecResult;
        try {
            checkResult = await this.execUpdaterCommand(updaterBin, ['check', ...sharedArgs]);
        } catch (error) {
            const errCode = (error as NodeJS.ErrnoException).code;
            this.snapshot = {
                phase: isReadonlyFsCode(errCode) ? 'readonly_install' : 'error',
                currentVersion: this.currentVersion,
                errorCode: errCode || 'check_exec_failed',
                message: isReadonlyFsCode(errCode)
                    ? READONLY_INSTALL_MESSAGE
                    : (error instanceof Error ? error.message : String(error)),
                checkedAt: Date.now(),
            };
            return { ...this.snapshot };
        }

        const checkReport = parseLastJsonLine<CheckReportJson>(checkResult.stdout);
        if (checkResult.exitCode !== 0 || !checkReport || checkReport.ok === false) {
            const code = checkReport?.code || 'check_failed';
            const readonly = isReadonlyFsCode(code);
            this.snapshot = {
                phase: readonly ? 'readonly_install' : 'error',
                currentVersion: this.currentVersion,
                errorCode: code,
                message: readonly
                    ? READONLY_INSTALL_MESSAGE
                    : (checkReport?.error || checkResult.stderr.trim() || '检查更新失败。'),
                checkedAt: Date.now(),
            };
            return { ...this.snapshot };
        }

        if (!checkReport.updateAvailable) {
            this.snapshot = {
                phase: 'up_to_date',
                currentVersion: this.currentVersion,
                targetVersion: checkReport.latestVersion,
                checkedAt: Date.now(),
            };
            return { ...this.snapshot };
        }

        if (checkReport.strategy === 'requires_full_installer') {
            this.snapshot = {
                phase: 'full_installer_required',
                currentVersion: this.currentVersion,
                targetVersion: checkReport.latestVersion,
                strategy: 'requires_full_installer',
                estimatedDownloadBytes: checkReport.estimatedDownloadBytes,
                notes: checkReport.notes,
                message: FULL_INSTALLER_MESSAGE,
                checkedAt: Date.now(),
            };
            return { ...this.snapshot };
        }

        const preStageWriteCheck = this.verifyTargetWritable();
        if (!preStageWriteCheck.writable) {
            const readonly = isReadonlyFsCode(preStageWriteCheck.code);
            this.snapshot = {
                phase: readonly ? 'readonly_install' : 'error',
                currentVersion: this.currentVersion,
                targetVersion: checkReport.latestVersion,
                strategy: checkReport.strategy,
                estimatedDownloadBytes: checkReport.estimatedDownloadBytes,
                notes: checkReport.notes,
                errorCode: preStageWriteCheck.code || 'not_writable',
                message: readonly ? READONLY_INSTALL_MESSAGE : '无法写入当前安装目录。',
                checkedAt: Date.now(),
            };
            return { ...this.snapshot };
        }

        this.snapshot = {
            phase: 'staging',
            currentVersion: this.currentVersion,
            targetVersion: checkReport.latestVersion,
            strategy: checkReport.strategy,
            estimatedDownloadBytes: checkReport.estimatedDownloadBytes,
            notes: checkReport.notes,
            checkedAt: Date.now(),
        };

        let stageResult: UpdaterExecResult;
        try {
            stageResult = await this.execUpdaterCommand(updaterBin, ['stage', ...sharedArgs]);
        } catch (error) {
            const errCode = (error as NodeJS.ErrnoException).code;
            const readonly = isReadonlyFsCode(errCode);
            this.snapshot = {
                phase: readonly ? 'readonly_install' : 'error',
                currentVersion: this.currentVersion,
                targetVersion: checkReport.latestVersion,
                errorCode: errCode || 'stage_exec_failed',
                message: readonly
                    ? READONLY_INSTALL_MESSAGE
                    : (error instanceof Error ? error.message : String(error)),
                checkedAt: Date.now(),
            };
            return { ...this.snapshot };
        }

        const stageReport = parseLastJsonLine<StageReportJson>(stageResult.stdout);
        if (stageResult.exitCode !== 0 || !stageReport || stageReport.ok === false || !stageReport.planPath) {
            const code = stageReport?.code || 'stage_failed';
            const readonly = isReadonlyFsCode(code);
            this.snapshot = {
                phase: readonly ? 'readonly_install' : 'error',
                currentVersion: this.currentVersion,
                targetVersion: checkReport.latestVersion,
                errorCode: code,
                message: readonly
                    ? READONLY_INSTALL_MESSAGE
                    : (stageReport?.error || stageResult.stderr.trim() || '暂存增量更新包失败。'),
                checkedAt: Date.now(),
            };
            return { ...this.snapshot };
        }

        this.snapshot = {
            phase: 'ready',
            currentVersion: this.currentVersion,
            targetVersion: stageReport.targetVersion || checkReport.latestVersion,
            strategy: stageReport.strategy || checkReport.strategy,
            estimatedDownloadBytes: checkReport.estimatedDownloadBytes,
            downloadedBytes: stageReport.downloadedBytes,
            planPath: stageReport.planPath,
            notes: checkReport.notes,
            coordinatorBusy: false,
            blockers: [],
            checkedAt: Date.now(),
        };
        return { ...this.snapshot };
    }

    private async doApplyStaged(): Promise<NoduUpdateSnapshot> {
        if (this.snapshot.phase !== 'ready' || !this.snapshot.planPath || !this.appRoot) {
            return { ...this.snapshot };
        }

        const writeCheck = this.verifyTargetWritable();
        if (!writeCheck.writable && isReadonlyFsCode(writeCheck.code)) {
            this.snapshot = {
                ...this.snapshot,
                phase: 'readonly_install',
                errorCode: writeCheck.code,
                message: READONLY_INSTALL_MESSAGE,
            };
            return { ...this.snapshot };
        }

        let updaterBin: string;
        try {
            updaterBin = this.resolveUpdaterBinary();
        } catch (error) {
            this.snapshot = {
                ...this.snapshot,
                phase: 'error',
                errorCode: 'updater_not_found',
                message: error instanceof Error ? error.message : String(error),
            };
            return { ...this.snapshot };
        }

        const planPath = this.snapshot.planPath;
        if (this.snapshot.strategy === 'frontend_reload') {
            return this.applyFrontendReload(updaterBin, planPath);
        }
        return this.applyOutOfProcessRestart(updaterBin, planPath);
    }

    private async applyFrontendReload(updaterBin: string, planPath: string): Promise<NoduUpdateSnapshot> {
        const previous = this.snapshot;
        const trustKey = this.resolveEffectiveTrustKey();
        const applyArgs = [
            'apply',
            '--plan', planPath,
            ...(this.appRoot && supportsUpdaterSubcommandFlag(updaterBin, 'apply', '--app-root')
                ? ['--app-root', this.appRoot]
                : []),
            ...(trustKey && supportsUpdaterSubcommandFlag(updaterBin, 'apply', '--trust-public-key-hex')
                ? ['--trust-public-key-hex', trustKey]
                : []),
            '--json',
        ];
        let applyResult: UpdaterExecResult;
        try {
            applyResult = await this.execUpdaterCommand(updaterBin, applyArgs);
        } catch (error) {
            const errCode = (error as NodeJS.ErrnoException).code;
            const readonly = isReadonlyFsCode(errCode);
            this.snapshot = {
                ...previous,
                phase: readonly ? 'readonly_install' : 'error',
                errorCode: errCode || 'apply_exec_failed',
                message: readonly
                    ? READONLY_INSTALL_MESSAGE
                    : (error instanceof Error ? error.message : String(error)),
            };
            return { ...this.snapshot };
        }

        const applyReport = parseLastJsonLine<ApplyReportJson>(applyResult.stdout);
        if (applyResult.exitCode !== 0 || !applyReport || applyReport.ok === false) {
            const code = applyReport?.code || 'apply_failed';
            const readonly = isReadonlyFsCode(code);
            this.snapshot = {
                ...previous,
                phase: readonly ? 'readonly_install' : 'error',
                errorCode: code,
                message: readonly
                    ? READONLY_INSTALL_MESSAGE
                    : (applyReport?.error || applyResult.stderr.trim() || '刷新前端更新失败。'),
            };
            return { ...this.snapshot };
        }

        this.currentVersion = sanitizeSemver(applyReport.appliedVersion)
            || previous.targetVersion
            || this.currentVersion;
        this.snapshot = {
            phase: 'up_to_date',
            currentVersion: this.currentVersion,
            checkedAt: Date.now(),
        };
        await this.reloadAllWindows();
        return { ...this.snapshot };
    }

    private resolveMaintenanceSentinelHome(): string | undefined {
        if (this.deps.dacirHome?.trim()) {
            return path.resolve(this.deps.dacirHome.trim());
        }
        if (this.env.NODU_DACIR_HOME?.trim()) {
            return path.resolve(this.env.NODU_DACIR_HOME.trim());
        }
        if (!this.deps.drainCoordinator) {
            return path.join(os.homedir(), '.nodu-dacir');
        }
        return undefined;
    }

    private writeMaintenanceSentinel(): string | undefined {
        const homeDir = this.resolveMaintenanceSentinelHome();
        if (!homeDir) {
            return undefined;
        }
        fs.mkdirSync(homeDir, { recursive: true });
        const sentinelPath = path.join(homeDir, 'update-maintenance.json');
        const payload = JSON.stringify({
            pid: this.pid,
            expiresAtMs: Date.now() + MAINTENANCE_SENTINEL_TTL_MS,
        }) + '\n';
        fs.writeFileSync(sentinelPath, payload, { mode: 0o600 });
        return sentinelPath;
    }

    private removeMaintenanceSentinel(sentinelPath: string | undefined): void {
        if (!sentinelPath) {
            return;
        }
        try {
            fs.rmSync(sentinelPath, { force: true });
        } catch {
            // Best-effort sentinel cleanup.
        }
    }

    private cleanupRunnerDir(runnerDir: string | undefined): void {
        if (!runnerDir) {
            return;
        }
        try {
            fs.rmSync(runnerDir, { recursive: true, force: true });
        } catch {
            // Best-effort temp runner cleanup.
        }
    }

    private async applyOutOfProcessRestart(updaterBin: string, planPath: string): Promise<NoduUpdateSnapshot> {
        const probe = this.deps.probeCoordinator
            ? await this.deps.probeCoordinator()
            : await this.defaultProbeCoordinator();
        if (probe.busy || !probe.ready) {
            this.snapshot = {
                ...this.snapshot,
                phase: 'ready',
                coordinatorBusy: true,
                blockers: probe.blockers.length > 0 ? [...probe.blockers] : ['coordinator_unreachable'],
                message: COORDINATOR_BUSY_MESSAGE,
            };
            return { ...this.snapshot };
        }

        const ext = this.platform.startsWith('win32-') || process.platform === 'win32' ? '.exe' : '';
        let runnerDir: string | undefined;
        let tempRunner: string;
        try {
            fs.mkdirSync(this.tmpDir, { recursive: true });
            runnerDir = fs.mkdtempSync(path.join(this.tmpDir, 'nodu-upd-'));
            fs.chmodSync(runnerDir, 0o700);
            tempRunner = path.join(runnerDir, `nodu-updater${ext}`);
            fs.copyFileSync(updaterBin, tempRunner);
            fs.chmodSync(tempRunner, 0o700);
        } catch (error) {
            this.cleanupRunnerDir(runnerDir);
            this.snapshot = {
                ...this.snapshot,
                phase: 'error',
                errorCode: (error as NodeJS.ErrnoException).code || 'copy_runner_failed',
                message: error instanceof Error ? error.message : String(error),
            };
            return { ...this.snapshot };
        }

        let bundleArgs: string[] = [];
        if (this.bundleRoot) {
            const sigMode = this.deps.detectSignatureMode
                ? await this.deps.detectSignatureMode(this.bundleRoot)
                : await defaultDetectSignatureMode(this.bundleRoot);
            bundleArgs = ['--bundle-root', this.bundleRoot, '--signature-mode', sigMode];
        }

        let sentinelPath: string | undefined;
        try {
            sentinelPath = this.writeMaintenanceSentinel();
        } catch (error) {
            this.cleanupRunnerDir(runnerDir);
            this.snapshot = {
                ...this.snapshot,
                phase: 'error',
                errorCode: (error as NodeJS.ErrnoException).code || 'sentinel_write_failed',
                message: error instanceof Error ? error.message : String(error),
            };
            return { ...this.snapshot };
        }

        let drain: CoordinatorDrainOutcome;
        try {
            drain = this.deps.drainCoordinator
                ? await this.deps.drainCoordinator()
                : await this.defaultDrainCoordinator();
        } catch (error) {
            this.removeMaintenanceSentinel(sentinelPath);
            this.cleanupRunnerDir(runnerDir);
            const errCode = (error as NodeJS.ErrnoException).code || 'coordinator_unreachable';
            this.snapshot = {
                ...this.snapshot,
                phase: 'ready',
                coordinatorBusy: true,
                blockers: [errCode],
                message: COORDINATOR_BUSY_MESSAGE,
            };
            return { ...this.snapshot };
        }

        if (drain.busy || !drain.drained) {
            this.removeMaintenanceSentinel(sentinelPath);
            this.cleanupRunnerDir(runnerDir);
            this.snapshot = {
                ...this.snapshot,
                phase: 'ready',
                coordinatorBusy: true,
                blockers: drain.blockers.length > 0 ? [...drain.blockers] : ['coordinator_unreachable'],
                message: COORDINATOR_BUSY_MESSAGE,
            };
            return { ...this.snapshot };
        }

        const lockPath = drain.lockPath?.trim() || probe.lockPath?.trim() || undefined;
        const trustKey = this.resolveEffectiveTrustKey();
        const applyArgs = [
            'apply',
            '--plan', planPath,
            ...(this.appRoot && supportsUpdaterSubcommandFlag(updaterBin, 'apply', '--app-root')
                ? ['--app-root', this.appRoot]
                : []),
            '--wait-pid', String(this.pid),
            ...(lockPath ? ['--wait-lock-file', lockPath] : []),
            ...(sentinelPath && supportsUpdaterSubcommandFlag(updaterBin, 'apply', '--cleanup-sentinel')
                ? ['--cleanup-sentinel', sentinelPath]
                : []),
            ...bundleArgs,
            '--relaunch-bin', this.execPath,
            ...(trustKey && supportsUpdaterSubcommandFlag(updaterBin, 'apply', '--trust-public-key-hex')
                ? ['--trust-public-key-hex', trustKey]
                : []),
        ];

        const previousSnapshot = this.snapshot;
        this.snapshot = {
            ...this.snapshot,
            phase: 'applying',
            coordinatorBusy: false,
            blockers: [],
            message: undefined,
        };

        try {
            if (this.deps.quitAndSpawn) {
                await this.deps.quitAndSpawn(tempRunner, applyArgs);
            } else {
                const spawnEnv: NodeJS.ProcessEnv = { ...process.env, ...this.env };
                if (applyArgs.includes('--trust-public-key-hex')) {
                    if (!spawnEnv.NODU_UPDATER_ALLOW_TEST_KEY) {
                        spawnEnv.NODU_UPDATER_ALLOW_TEST_KEY = '1';
                    }
                } else {
                    delete spawnEnv[NODU_UPDATE_TRUST_KEY_ENV];
                }
                const child = spawn(tempRunner, applyArgs, {
                    detached: true,
                    stdio: 'ignore',
                    windowsHide: true,
                    env: spawnEnv,
                });
                await new Promise<void>((resolveSpawn, rejectSpawn) => {
                    const onSpawn = (): void => {
                        child.removeListener('error', onError);
                        resolveSpawn();
                    };
                    const onError = (err: Error): void => {
                        child.removeListener('spawn', onSpawn);
                        rejectSpawn(err);
                    };
                    child.once('spawn', onSpawn);
                    child.once('error', onError);
                });
                child.on('error', () => { /* Detached out-of-process runner owns its own receipt */ });
                child.unref();
                const quitFn = this.deps.quitApp ?? (() => this.electron?.app?.quit?.());
                await quitFn();
            }
        } catch (error) {
            this.removeMaintenanceSentinel(sentinelPath);
            this.cleanupRunnerDir(runnerDir);
            this.snapshot = {
                ...previousSnapshot,
                phase: 'error',
                coordinatorBusy: false,
                errorCode: (error as NodeJS.ErrnoException).code || 'spawn_runner_failed',
                message: error instanceof Error ? error.message : String(error),
            };
        }

        return { ...this.snapshot };
    }

    private verifyTargetWritable(): { writable: boolean; code?: string } {
        if (!this.appRoot) {
            return { writable: false, code: 'ENOENT' };
        }
        const appCheck = checkDirectoryWritable(this.appRoot);
        if (!appCheck.writable) {
            return appCheck;
        }
        if (this.bundleRoot) {
            const bundleCheck = checkDirectoryWritable(this.bundleRoot);
            if (!bundleCheck.writable) {
                return bundleCheck;
            }
        }
        return { writable: true };
    }

    private resolveUpdaterBinary(): string {
        if (this.deps.updaterBin) {
            const resolved = path.resolve(this.deps.updaterBin);
            if (fs.existsSync(resolved) && fs.statSync(resolved).isFile()) {
                return resolved;
            }
            throw new Error(`找不到更新组件：${resolved}`);
        }
        const envBin = this.env.NODU_UPDATER_BIN?.trim();
        if (envBin) {
            const resolved = path.resolve(envBin);
            if (fs.existsSync(resolved) && fs.statSync(resolved).isFile()) {
                return resolved;
            }
            throw new Error(`找不到更新组件：${resolved}`);
        }
        const hostTuple = `${process.platform}-${process.arch}`;
        const exe = process.platform === 'win32' ? 'nodu-updater.exe' : 'nodu-updater';
        const candidates = [
            ...(this.appRoot ? [
                path.join(this.appRoot, 'node_modules', '@scope', 'studio-extension', 'resources', 'bin', hostTuple, exe),
                path.join(this.appRoot, 'resources', 'bin', hostTuple, exe),
            ] : []),
            path.resolve(__dirname, '..', '..', 'resources', 'bin', hostTuple, exe),
            path.resolve(__dirname, '..', '..', '..', 'native', 'target', 'release', exe),
        ];
        for (const candidate of candidates) {
            if (fs.existsSync(candidate) && fs.statSync(candidate).isFile()) {
                return candidate;
            }
        }
        throw new Error(`未找到内置更新器 ${exe}。`);
    }

    private async reloadAllWindows(): Promise<void> {
        if (this.deps.reloadWindows) {
            await this.deps.reloadWindows();
            return;
        }
        const windows = this.electron?.BrowserWindow?.getAllWindows?.() ?? [];
        for (const win of windows) {
            if (!win.isDestroyed()) {
                win.webContents.reloadIgnoringCache();
            }
        }
    }

    private resolveEmbeddedExtensionDir(): string | undefined {
        const candidates = [
            ...(this.appRoot ? [
                path.join(this.appRoot, 'node_modules', '@scope', 'studio-extension'),
                this.appRoot,
            ] : []),
            path.resolve(__dirname, '..', '..'),
        ];
        return candidates.find(dir =>
            fs.existsSync(path.join(dir, 'resources', 'embedded-core', 'protocol.json'))
            && fs.existsSync(path.join(dir, 'resources', 'stm32')),
        );
    }

    private resolveCoordinatorDacirHome(): string {
        return this.deps.dacirHome?.trim()
            || this.env.NODU_DACIR_HOME?.trim()
            || path.join(os.homedir(), '.nodu-dacir');
    }

    private resolveCoordinatorHandshakeArgs(): Record<string, unknown> {
        const extDir = this.resolveEmbeddedExtensionDir() || path.resolve(__dirname, '..', '..');
        const coreDir = this.env.STUDIO_EMBEDDED_CORE_ROOT || path.join(extDir, 'resources', 'embedded-core');

        let protocol = 2;
        try {
            const protoRaw = JSON.parse(fs.readFileSync(path.join(coreDir, 'protocol.json'), 'utf8')) as {
                protocolVersion?: unknown;
            };
            if (typeof protoRaw.protocolVersion === 'number') {
                protocol = protoRaw.protocolVersion;
            }
        } catch {
            protocol = 2;
        }

        let coreDigest = '';
        try {
            const hash = crypto.createHash('sha256');
            let complete = true;
            for (const name of CORE_DIGEST_FILES) {
                const full = path.join(coreDir, name);
                if (!fs.existsSync(full) || !fs.statSync(full).isFile()) {
                    complete = false;
                    break;
                }
                hash.update(name).update(fs.readFileSync(full));
            }
            if (complete) {
                coreDigest = hash.digest('hex');
            }
        } catch {
            coreDigest = '';
        }

        const hostTuple = `${process.platform}-${process.arch}`;
        const exe = process.platform === 'win32' ? 'nodu-embedded.exe' : 'nodu-embedded';
        const packagedBin = path.join(extDir, 'resources', 'bin', hostTuple, exe);
        const binary = this.env.NODU_EMBEDDED_BIN
            || (fs.existsSync(packagedBin) ? packagedBin : path.resolve(extDir, '..', 'native', 'target', 'release', exe));
        const platDir = process.platform === 'win32' ? `win32-${process.arch}` : process.platform;
        const packagedToolkit = path.join(extDir, 'resources', 'toolkits', 'stm32', platDir);
        const toolkit = this.env.NODU_STM32_TOOLKIT
            || (fs.existsSync(path.join(packagedToolkit, 'toolkit.json'))
                ? packagedToolkit
                : path.resolve(extDir, '..', '.tools', 'stm32', platDir));
        const legacyData = this.env.NODU_EMBEDDED_HOME
            || (process.platform === 'win32' && this.env.LOCALAPPDATA
                ? path.join(this.env.LOCALAPPDATA, 'Nodu')
                : path.join(os.homedir(), '.nodu'));

        return {
            protocol,
            coreDigest,
            binary,
            resources: path.join(extDir, 'resources', 'stm32'),
            toolkit,
            role: 'desktop',
            app: 'nodu',
            legacyData,
        };
    }

    private async invokeCoordinatorRpcFailClosed(
        method: 'updateReadiness' | 'shutdownIfIdle',
        timeoutMs: number,
    ): Promise<
        | { readonly status: 'absent' }
        | { readonly status: 'ok'; readonly result: Record<string, unknown> }
        | { readonly status: 'blocked'; readonly blockers: readonly string[]; readonly message: string }
    > {
        const address = coordinatorEndpointForHome(this.resolveCoordinatorDacirHome());
        const connected = await connectCoordinatorFailClosed(address);
        if (connected.status === 'absent') {
            return { status: 'absent' };
        }
        if (connected.status === 'blocked') {
            return {
                status: 'blocked',
                blockers: [connected.code || 'coordinator_unreachable'],
                message: connected.message,
            };
        }

        const socket = connected.socket;
        let sequence = 0;
        const pending = new Map<
            number,
            {
                resolve: (value: unknown) => void;
                reject: (error: Error & { code?: string; detail?: unknown }) => void;
                timer: ReturnType<typeof setTimeout>;
            }
        >();

        const failAll = (code: string, reason: string): void => {
            for (const waiter of pending.values()) {
                clearTimeout(waiter.timer);
                waiter.reject(Object.assign(new Error(reason), { code }));
            }
            pending.clear();
        };

        let buffer = '';
        socket.setEncoding('utf8');
        socket.on('data', (chunk: string) => {
            buffer += chunk;
            if (buffer.length > MAX_IPC_BUFFER_BYTES) {
                failAll('frame_too_large', '协调服务响应超过大小限制。');
                socket.destroy();
                return;
            }
            let newlineIndex: number;
            while ((newlineIndex = buffer.indexOf('\n')) >= 0) {
                const line = buffer.slice(0, newlineIndex);
                buffer = buffer.slice(newlineIndex + 1);
                if (!line.trim()) {
                    continue;
                }
                let parsedMsg: unknown;
                try {
                    parsedMsg = JSON.parse(line);
                } catch {
                    failAll('malformed_ipc_frame', '协调服务返回了非法 JSON 帧。');
                    socket.destroy();
                    return;
                }
                if (!parsedMsg || typeof parsedMsg !== 'object' || Array.isArray(parsedMsg)) {
                    failAll('malformed_ipc_frame', '协调服务返回了无效的 IPC 消息结构。');
                    socket.destroy();
                    return;
                }
                const msg = parsedMsg as Record<string, unknown>;
                if (typeof msg.event === 'string') {
                    continue;
                }
                const id = typeof msg.id === 'number' ? msg.id : undefined;
                if (id === undefined) {
                    failAll('malformed_ipc_frame', '协调服务响应缺少请求 ID。');
                    socket.destroy();
                    return;
                }
                const waiter = pending.get(id);
                if (!waiter) {
                    continue;
                }
                clearTimeout(waiter.timer);
                pending.delete(id);
                if (typeof msg.error === 'string') {
                    const err = Object.assign(new Error(msg.error), {
                        code: typeof msg.code === 'string' && msg.code ? msg.code : 'coordinator_rpc_error',
                        detail: msg.detail,
                    });
                    waiter.reject(err);
                } else {
                    waiter.resolve(msg.result);
                }
            }
        });

        socket.on('error', (err: NodeJS.ErrnoException) => failAll(err.code || 'coordinator_unreachable', err.message));
        socket.on('close', () => failAll('coordinator_disconnected', '协调服务连接在响应前已关闭。'));

        const rpc = (rpcMethod: string, rpcArgs: Record<string, unknown>, rpcTimeoutMs: number): Promise<unknown> => {
            const id = ++sequence;
            return new Promise((resolvePromise, rejectPromise) => {
                const timer = setTimeout(() => {
                    pending.delete(id);
                    rejectPromise(
                        Object.assign(new Error(`协调服务请求 ${rpcMethod} 超时。`), { code: 'coordinator_timeout' }),
                    );
                }, rpcTimeoutMs);
                timer.unref?.();
                pending.set(id, {
                    resolve: resolvePromise,
                    reject: rejectPromise,
                    timer,
                });
                socket.write(JSON.stringify({ id, method: rpcMethod, args: rpcArgs }) + '\n');
            });
        };

        try {
            const helloArgs = this.resolveCoordinatorHandshakeArgs();
            const helloRaw = await rpc('hello', helloArgs, timeoutMs);
            if (!helloRaw || typeof helloRaw !== 'object' || Array.isArray(helloRaw)) {
                return {
                    status: 'blocked',
                    blockers: ['malformed_ipc_frame'],
                    message: '协调服务握手响应格式无效。',
                };
            }
            const helloObj = helloRaw as Record<string, unknown>;
            if (typeof helloObj.protocol === 'number' && helloObj.protocol !== helloArgs.protocol) {
                return {
                    status: 'blocked',
                    blockers: ['versionMismatch'],
                    message: '协调服务协议版本不匹配。',
                };
            }

            const resultRaw = await rpc(method, {}, timeoutMs);
            if (!resultRaw || typeof resultRaw !== 'object' || Array.isArray(resultRaw)) {
                return {
                    status: 'blocked',
                    blockers: ['malformed_ipc_frame'],
                    message: `协调服务 ${method} 响应格式无效。`,
                };
            }
            return {
                status: 'ok',
                result: resultRaw as Record<string, unknown>,
            };
        } catch (error) {
            const err = error as Error & { code?: string; detail?: { blockers?: unknown } };
            const detailBlockers = Array.isArray(err.detail?.blockers)
                ? err.detail.blockers.filter((item): item is string => typeof item === 'string')
                : [];
            const code = typeof err.code === 'string' && err.code ? err.code : 'coordinator_unreachable';
            const blockers = detailBlockers.length > 0 ? detailBlockers : [code];
            return {
                status: 'blocked',
                blockers,
                message: err.message,
            };
        } finally {
            try {
                socket.end();
                socket.destroy();
            } catch {
                // Ignore socket cleanup errors.
            }
        }
    }

    private async defaultProbeCoordinator(): Promise<CoordinatorReadinessProbe> {
        const outcome = await this.invokeCoordinatorRpcFailClosed('updateReadiness', COORDINATOR_PROBE_TIMEOUT_MS);
        if (outcome.status === 'absent') {
            return { running: false, ready: true, busy: false, blockers: [] };
        }
        if (outcome.status === 'blocked') {
            return {
                running: true,
                ready: false,
                busy: true,
                blockers: outcome.blockers,
                message: outcome.message,
            };
        }

        const raw = outcome.result;
        if (typeof raw.ready !== 'boolean' && typeof raw.busy !== 'boolean') {
            return {
                running: true,
                ready: false,
                busy: true,
                blockers: ['malformed_ipc_frame'],
                message: '协调服务 updateReadiness 缺少状态字段。',
            };
        }
        const blockers = Array.isArray(raw.blockers)
            ? raw.blockers.filter((item): item is string => typeof item === 'string')
            : [];
        const busy = raw.busy === true || raw.ready === false || blockers.length > 0;
        const lockPath = typeof raw.lockPath === 'string' && raw.lockPath.trim() ? raw.lockPath.trim() : undefined;
        const rawPid = raw.coordinatorPid ?? raw.pid;
        const coordinatorPid = typeof rawPid === 'number' && Number.isInteger(rawPid) && rawPid > 0 ? rawPid : undefined;
        return {
            running: true,
            ready: !busy,
            busy,
            blockers: busy && blockers.length === 0 ? ['coordinatorBusy'] : blockers,
            lockPath,
            coordinatorPid,
        };
    }

    private async defaultDrainCoordinator(): Promise<CoordinatorDrainOutcome> {
        const outcome = await this.invokeCoordinatorRpcFailClosed('shutdownIfIdle', COORDINATOR_DRAIN_TIMEOUT_MS);
        if (outcome.status === 'absent') {
            return { drained: true, busy: false, blockers: [] };
        }
        if (outcome.status === 'blocked') {
            return {
                drained: false,
                busy: true,
                blockers: outcome.blockers,
                message: outcome.message,
            };
        }

        const raw = outcome.result;
        if (raw.accepted === false) {
            return {
                drained: false,
                busy: true,
                blockers: ['coordinatorBusy'],
                message: '协调服务拒绝了空闲排空请求。',
            };
        }
        const lockPath = typeof raw.lockPath === 'string' && raw.lockPath.trim() ? raw.lockPath.trim() : undefined;
        const rawPid = raw.coordinatorPid ?? raw.pid;
        const coordinatorPid = typeof rawPid === 'number' && Number.isInteger(rawPid) && rawPid > 0 ? rawPid : undefined;
        return {
            drained: true,
            busy: false,
            blockers: [],
            lockPath,
            coordinatorPid,
        };
    }
}
