// SPDX-License-Identifier: MIT
import { execFileSync, spawn } from 'child_process';
import { createHash } from 'crypto';
import {
    chmodSync,
    copyFileSync,
    existsSync,
    lstatSync,
    mkdirSync,
    mkdtempSync,
    readdirSync,
    readFileSync,
    realpathSync,
    rmSync,
    statSync,
    writeFileSync,
} from 'fs';
import { createConnection, Socket } from 'net';
import { homedir, tmpdir } from 'os';
import { basename, dirname, isAbsolute, join, relative, resolve } from 'path';
import {
    NODU_DEFAULT_UPDATE_FEED_URL,
    NODU_UPDATE_FEED_ENV,
    NODU_UPDATE_TRUST_KEY_ENV,
    NoduApplyStrategy,
} from '../../common/nodu-update-protocol';
import { CliError, EXIT } from './errors';
import { cliVersion, extensionRoot } from './paths';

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

const MAX_UPDATER_OUTPUT_BYTES = 8 * 1024 * 1024;
const COORDINATOR_CONNECT_TIMEOUT_MS = 2000;
const COORDINATOR_RPC_TIMEOUT_MS = 8000;
const MAINTENANCE_SENTINEL_TTL_MS = 60_000;

const SEMVER_2_RE =
    /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-((?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*)(?:\.(?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*))*))?(?:\+([0-9a-zA-Z-]+(?:\.[0-9a-zA-Z-]+)*))?$/;

export interface UpdaterCommonOptions {
    readonly env?: NodeJS.ProcessEnv;
    readonly cwd?: string;
    readonly extRoot?: string;
    readonly appRoot?: string;
    readonly feedUrl?: string;
    readonly trustKeyHex?: string;
    readonly allowCustomTrustKey?: boolean;
    readonly signal?: AbortSignal;
}

export interface UpdaterApplyOptions extends UpdaterCommonOptions {
    readonly planPath?: string;
}

export interface NativeCheckReport {
    readonly ok: true;
    readonly status: 'not_needed' | 'update_available';
    readonly updateAvailable: boolean;
    readonly currentVersion: string;
    readonly latestVersion: string;
    readonly platform: string;
    readonly channel: string;
    readonly publishedAt: string;
    readonly strategy?: NoduApplyStrategy;
    readonly transferMode: 'not_needed' | 'local_only' | 'patch_archive' | 'cas_blobs' | 'hybrid_patch_and_blobs';
    readonly estimatedDownloadBytes: number;
    readonly addedFiles: number;
    readonly modifiedFiles: number;
    readonly removedFiles: number;
    readonly unchangedFiles: number;
    readonly minRuntimeVersion?: string;
    readonly notes?: string;
}

export interface NativeStageReport {
    readonly ok: true;
    readonly sourceVersion: string;
    readonly targetVersion: string;
    readonly platform: string;
    readonly strategy: NoduApplyStrategy;
    readonly transferMode: 'local_only' | 'patch_archive' | 'cas_blobs' | 'hybrid_patch_and_blobs';
    readonly planPath: string;
    readonly stagingTxDir: string;
    readonly downloadedBytes: number;
    readonly pakRequests: number;
    readonly blobRequests: number;
    readonly deltaReconstructedFiles: number;
    readonly stagedFiles: number;
    readonly removedFiles: number;
    readonly unchangedFiles: number;
}

export interface NativeApplyReport {
    readonly ok: true;
    readonly appliedVersion: string;
    readonly previousVersion: string;
    readonly strategy: NoduApplyStrategy;
    readonly appliedFiles: number;
    readonly removedFiles: number;
    readonly receiptPath: string;
    readonly relaunchedPid?: number;
}

export interface UpdateCheckResult {
    readonly ok: true;
    readonly action: 'check';
    readonly status: 'not_needed' | 'update_available';
    readonly updateAvailable: boolean;
    readonly currentVersion: string;
    readonly latestVersion: string;
    readonly targetVersion: string;
    readonly platform: string;
    readonly channel: string;
    readonly publishedAt: string;
    readonly strategy: NoduApplyStrategy | null;
    readonly transferMode: NativeCheckReport['transferMode'];
    readonly estimatedDownloadBytes: number;
    readonly addedFiles: number;
    readonly modifiedFiles: number;
    readonly removedFiles: number;
    readonly unchangedFiles: number;
    readonly minRuntimeVersion?: string;
    readonly notes?: string;
}

export interface UpdateStageResult {
    readonly ok: true;
    readonly action: 'stage';
    readonly currentVersion: string;
    readonly sourceVersion: string;
    readonly targetVersion: string;
    readonly platform: string;
    readonly strategy: NoduApplyStrategy;
    readonly transferMode: NativeStageReport['transferMode'];
    readonly planPath: string;
    readonly stagingTxDir: string;
    readonly downloadedBytes: number;
    readonly estimatedDownloadBytes: number;
    readonly pakRequests: number;
    readonly blobRequests: number;
    readonly deltaReconstructedFiles: number;
    readonly stagedFiles: number;
    readonly removedFiles: number;
    readonly unchangedFiles: number;
}

export interface UpdateApplyResult {
    readonly ok: true;
    readonly action: 'apply';
    readonly currentVersion: string;
    readonly previousVersion: string;
    readonly targetVersion: string;
    readonly appliedVersion: string;
    readonly strategy: NoduApplyStrategy;
    readonly appliedFiles: number;
    readonly removedFiles: number;
    readonly planPath: string;
    readonly receiptPath: string;
    readonly relaunchedPid?: number;
}

interface StagePlanSummary {
    readonly appRoot?: string;
    readonly targetVersion?: string;
    readonly sourceVersion?: string;
    readonly strategy?: NoduApplyStrategy;
}

interface UpdateReadinessSnapshot {
    readonly ready?: boolean;
    readonly busy?: boolean;
    readonly blockers?: readonly string[];
    readonly activeDebug?: boolean;
    readonly activeDeviceOperations?: number;
    readonly lockPath?: string;
    readonly coordinatorPid?: number;
    readonly pid?: number;
}

interface ShutdownIfIdleSnapshot {
    readonly accepted?: boolean;
    readonly draining?: boolean;
    readonly lockPath?: string;
    readonly coordinatorPid?: number;
    readonly pid?: number;
}

interface ParsedSemVer {
    readonly major: bigint;
    readonly minor: bigint;
    readonly patch: bigint;
    readonly prerelease: readonly string[];
}

interface CoordinatorDrainContext {
    readonly sentinelPath?: string;
    readonly lockPath?: string;
    readonly coordinatorPid?: number;
}

const updaterHelpCache = new Map<string, string>();

function readJsonObject(file: string): Record<string, unknown> | undefined {
    try {
        const parsed = JSON.parse(readFileSync(file, 'utf8'));
        return parsed && typeof parsed === 'object' && !Array.isArray(parsed) ? (parsed as Record<string, unknown>) : undefined;
    } catch {
        return undefined;
    }
}

function isDirectory(dir: string): boolean {
    try {
        return statSync(dir).isDirectory();
    } catch {
        return false;
    }
}

function isFile(file: string): boolean {
    try {
        return statSync(file).isFile();
    } catch {
        return false;
    }
}

function getUpdaterHelpText(updaterBin: string): string {
    let cacheKey = updaterBin;
    try {
        cacheKey = `${updaterBin}::${statSync(updaterBin).mtimeMs}`;
    } catch {
        // Fallback to path-only cache key.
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

export function supportsUpdaterSubcommandFlag(updaterBin: string, subcmd: string, flag: string): boolean {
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

function tryParseSemver(raw: string): ParsedSemVer | undefined {
    const match = SEMVER_2_RE.exec(raw.trim());
    if (!match) {
        return undefined;
    }
    return {
        major: BigInt(match[1]),
        minor: BigInt(match[2]),
        patch: BigInt(match[3]),
        prerelease: match[4] ? match[4].split('.') : [],
    };
}

/**
 * Strict SemVer 2.0.0 precedence comparison (numeric core + numeric/ASCII dot-separated prerelease identifiers).
 */
export function compareSemver(a: string, b: string): number {
    const pa = tryParseSemver(a);
    const pb = tryParseSemver(b);
    if (!pa || !pb) {
        throw new CliError(
            'invalid_argument',
            `无效的语义化版本号比较：${JSON.stringify(a)} vs ${JSON.stringify(b)}`,
            { left: a, right: b },
            EXIT.usage,
        );
    }
    if (pa.major !== pb.major) return pa.major < pb.major ? -1 : 1;
    if (pa.minor !== pb.minor) return pa.minor < pb.minor ? -1 : 1;
    if (pa.patch !== pb.patch) return pa.patch < pb.patch ? -1 : 1;

    if (pa.prerelease.length === 0 && pb.prerelease.length === 0) return 0;
    if (pa.prerelease.length === 0) return 1;
    if (pb.prerelease.length === 0) return -1;

    const len = Math.min(pa.prerelease.length, pb.prerelease.length);
    for (let i = 0; i < len; i++) {
        const idA = pa.prerelease[i];
        const idB = pb.prerelease[i];
        if (idA === idB) continue;
        const numA = /^\d+$/.test(idA);
        const numB = /^\d+$/.test(idB);
        if (numA && numB) {
            const biA = BigInt(idA);
            const biB = BigInt(idB);
            if (biA !== biB) return biA < biB ? -1 : 1;
            continue;
        }
        if (numA !== numB) {
            // Numeric identifiers always have lower precedence than non-numeric identifiers.
            return numA ? -1 : 1;
        }
        return idA < idB ? -1 : 1;
    }
    return pa.prerelease.length - pb.prerelease.length;
}

export function hostPlatformTuple(): string {
    const plat = process.platform === 'win32' ? 'win32' : process.platform;
    return `${plat}-${process.arch}`;
}

export function resolveUpdatePlatform(env: NodeJS.ProcessEnv = process.env): string {
    const explicit = env.NODU_UPDATE_PLATFORM?.trim();
    return explicit || hostPlatformTuple();
}

export function resolveFeedUrl(feedUrlOption?: string, env: NodeJS.ProcessEnv = process.env): string {
    return feedUrlOption?.trim() || env[NODU_UPDATE_FEED_ENV]?.trim() || NODU_DEFAULT_UPDATE_FEED_URL;
}

export function resolveTrustPublicKeyHex(
    trustKeyOption?: string,
    env: NodeJS.ProcessEnv = process.env,
    options: { allowCustomTrustKey?: boolean; isPackaged?: boolean } = {},
): string | undefined {
    const explicit = trustKeyOption?.trim();
    if (explicit) {
        return explicit;
    }
    const allowEnvOverride =
        options.allowCustomTrustKey === true
        || env.NODU_UPDATER_ALLOW_TEST_KEY === '1'
        || options.isPackaged !== true;
    if (!allowEnvOverride) {
        return undefined;
    }
    return env[NODU_UPDATE_TRUST_KEY_ENV]?.trim() || undefined;
}

export function resolveUpdaterBin(options: { env?: NodeJS.ProcessEnv; cwd?: string; extRoot?: string; platform?: string } = {}): string {
    const env = options.env ?? process.env;
    const cwd = options.cwd ?? process.cwd();
    const extRoot = options.extRoot ?? extensionRoot();
    const explicit = env.NODU_UPDATER_BIN?.trim();
    if (explicit) {
        const resolvedExplicit = resolve(cwd, explicit);
        if (!isFile(resolvedExplicit)) {
            throw new CliError('environment', `指定的更新器二进制不存在：${resolvedExplicit}`, { updaterBin: resolvedExplicit }, EXIT.environment);
        }
        return resolvedExplicit;
    }

    const exe = process.platform === 'win32' ? 'nodu-updater.exe' : 'nodu-updater';
    const hostTuple = hostPlatformTuple();
    const targetTuple = options.platform ?? resolveUpdatePlatform(env);
    const desktopRoot = resolve(extRoot, '..');

    const candidates = [
        join(extRoot, 'resources', 'bin', hostTuple, exe),
        ...(targetTuple !== hostTuple ? [join(extRoot, 'resources', 'bin', targetTuple, exe)] : []),
        join(desktopRoot, 'native', 'target', 'release', exe),
        join(desktopRoot, 'native', 'target', 'debug', exe),
    ];

    const found = candidates.find(isFile);
    if (!found) {
        throw new CliError(
            'environment',
            '未找到 nodu-updater 原生更新器二进制。开发者请先运行 npm run build:native。',
            { candidates },
            EXIT.environment,
        );
    }
    return found;
}

function isPackagedAppPayloadRoot(candidate: string): boolean {
    if (!isFile(join(candidate, 'package.json')) || !isDirectory(join(candidate, 'lib', 'frontend'))) {
        return false;
    }
    if (isDirectory(join(candidate, 'node_modules', '@scope', 'studio-extension'))) {
        return true;
    }
    const pkg = readJsonObject(join(candidate, 'package.json'));
    return pkg?.name === 'nodu-ide';
}

export function resolveAppRoot(options: { appRoot?: string; env?: NodeJS.ProcessEnv; cwd?: string; extRoot?: string } = {}): {
    readonly appRoot: string;
    readonly explicit: boolean;
} {
    const env = options.env ?? process.env;
    const cwd = options.cwd ?? process.cwd();
    const extRoot = options.extRoot ?? extensionRoot();
    const explicitRaw = options.appRoot?.trim() || env.NODU_UPDATE_APP_ROOT?.trim();
    if (explicitRaw) {
        const resolved = resolve(cwd, explicitRaw);
        if (!isDirectory(resolved)) {
            throw new CliError('environment', `指定的应用目录不存在：${resolved}`, { appRoot: resolved }, EXIT.environment);
        }
        return { appRoot: resolved, explicit: true };
    }

    // In a packaged installation, `@scope/studio-extension` sits at `<appRoot>/node_modules/@scope/studio-extension`
    // (3 levels below `<appRoot>`); also check 2 levels up for unscoped layouts.
    const packagedCandidates = [resolve(extRoot, '..', '..', '..'), resolve(extRoot, '..', '..')];
    const detected = packagedCandidates.find(isPackagedAppPayloadRoot);
    if (detected) {
        return { appRoot: detected, explicit: false };
    }

    throw new CliError('environment', '当前处于源码开发目录，请通过 --app-root 指定打包应用目录。', undefined, EXIT.environment);
}

export function resolveCurrentVersion(appRoot: string, extRoot = extensionRoot()): string {
    const buildInfo = readJsonObject(join(appRoot, 'build-info.json'));
    if (typeof buildInfo?.version === 'string' && buildInfo.version.trim()) {
        return buildInfo.version.trim();
    }
    const appPkg = readJsonObject(join(appRoot, 'package.json'));
    if (typeof appPkg?.version === 'string' && appPkg.version.trim()) {
        return appPkg.version.trim();
    }
    const fallback = cliVersion(extRoot);
    return fallback.app?.version ?? fallback.version;
}

export function resolveRuntimeVersion(appRoot: string, env: NodeJS.ProcessEnv = process.env): string | undefined {
    const candidates = [
        env.NODU_UPDATE_RUNTIME_VERSION?.trim(),
        (() => {
            const info = readJsonObject(join(appRoot, 'build-info.json'));
            const raw = info?.runtimeVersion ?? info?.electronVersion;
            return typeof raw === 'string' ? raw.trim() : undefined;
        })(),
        process.versions.electron?.trim(),
    ];
    return candidates.find(item => typeof item === 'string' && /^\d+\.\d+\.\d+/.test(item));
}

export function updaterExitCode(code: string): number {
    if (code === 'invalid_argument') {
        return EXIT.usage;
    }
    if (code === 'permission_denied' || code === 'runtime_incompatible' || code === 'network_error') {
        return EXIT.environment;
    }
    return EXIT.failure;
}

function formatUpdaterFailure(code: string, rawError: string): string {
    switch (code) {
        case 'signature_invalid':
            return `更新元数据签名校验失败：${rawError}`;
        case 'downgrade_rejected':
            return `拒绝降级或重复应用旧版本：${rawError}`;
        case 'platform_mismatch':
            return `更新源平台架构不匹配：${rawError}`;
        case 'runtime_incompatible':
            return `当前宿主运行时版本过低，请下载完整安装包升级：${rawError}`;
        case 'path_escape':
            return `检测到越界或受保护路径，已拒绝更新：${rawError}`;
        case 'digest_mismatch':
            return `增量数据或目标文件 SHA-256 校验不一致：${rawError}`;
        case 'delta_corrupt':
            return `增量补丁数据损坏：${rawError}`;
        case 'size_limit_exceeded':
            return `更新载荷超出安全体积上限：${rawError}`;
        case 'permission_denied':
            return `应用目录无写入权限（只读安装位置）：${rawError}`;
        case 'network_error':
            return `无法访问更新源：${rawError}`;
        case 'lock_timeout':
            return `等待应用进程或更新锁释放超时：${rawError}`;
        case 'swap_rolled_back':
            return `应用更新失败，已自动回滚至原版本：${rawError}`;
        case 'rollback_failed':
            return `应用更新失败且回滚遇到错误：${rawError}`;
        case 'invalid_argument':
            return `更新参数无效：${rawError}`;
        default:
            return `更新操作失败（${code}）：${rawError}`;
    }
}

export async function execUpdaterJson<T>(
    updaterBin: string,
    args: readonly string[],
    options: { env?: NodeJS.ProcessEnv; cwd?: string; signal?: AbortSignal } = {},
): Promise<T> {
    if (options.signal?.aborted) {
        throw new CliError('cancelled', '更新操作已停止。', undefined, EXIT.failure);
    }
    const finalArgs = args.includes('--json') ? [...args] : [...args, '--json'];
    const childEnv: NodeJS.ProcessEnv = { ...process.env, ...options.env };
    if (finalArgs.includes('--trust-public-key-hex') && !childEnv.NODU_UPDATER_ALLOW_TEST_KEY) {
        childEnv.NODU_UPDATER_ALLOW_TEST_KEY = '1';
    }

    return new Promise<T>((resolvePromise, rejectPromise) => {
        let settled = false;
        const finish = (fn: () => void): void => {
            if (settled) return;
            settled = true;
            if (options.signal) options.signal.removeEventListener('abort', onAbort);
            fn();
        };

        const child = spawn(updaterBin, finalArgs, {
            cwd: options.cwd ?? process.cwd(),
            env: childEnv,
            stdio: ['ignore', 'pipe', 'pipe'],
            windowsHide: true,
        });

        let stdout = '';
        let stderr = '';
        let overflowed = false;

        const onAbort = (): void => {
            try {
                child.kill('SIGTERM');
            } catch {
                // Ignore if already exited.
            }
            finish(() => rejectPromise(new CliError('cancelled', '更新操作已停止。', undefined, EXIT.failure)));
        };
        options.signal?.addEventListener('abort', onAbort, { once: true });

        child.stdout.setEncoding('utf8');
        child.stderr.setEncoding('utf8');
        child.stdout.on('data', (chunk: string) => {
            if (stdout.length + chunk.length > MAX_UPDATER_OUTPUT_BYTES) {
                overflowed = true;
                try { child.kill('SIGTERM'); } catch { /* ignore */ }
                return;
            }
            stdout += chunk;
        });
        child.stderr.on('data', (chunk: string) => {
            if (stderr.length < MAX_UPDATER_OUTPUT_BYTES) {
                stderr += chunk.slice(0, MAX_UPDATER_OUTPUT_BYTES - stderr.length);
            }
        });

        child.on('error', error => {
            finish(() =>
                rejectPromise(
                    new CliError(
                        'environment',
                        `无法启动更新器（${updaterBin}）：${error.message}`,
                        { updaterBin },
                        EXIT.environment,
                    ),
                ),
            );
        });

        child.on('close', exitCode => {
            if (overflowed) {
                finish(() =>
                    rejectPromise(new CliError('size_limit_exceeded', '更新器输出超出大小上限。', undefined, EXIT.failure)),
                );
                return;
            }
            const lastLine = stdout
                .split(/\r?\n/)
                .map(line => line.trim())
                .filter(Boolean)
                .at(-1);

            let parsed: Record<string, unknown> | undefined;
            if (lastLine) {
                try {
                    const candidate = JSON.parse(lastLine);
                    if (candidate && typeof candidate === 'object' && !Array.isArray(candidate)) {
                        parsed = candidate as Record<string, unknown>;
                    }
                } catch {
                    parsed = undefined;
                }
            }

            if (parsed && parsed.ok === false) {
                const code = typeof parsed.code === 'string' && parsed.code ? parsed.code : 'update_failed';
                const rawError = typeof parsed.error === 'string' && parsed.error ? parsed.error : stderr.trim() || '未知错误';
                finish(() =>
                    rejectPromise(
                        new CliError(
                            code,
                            formatUpdaterFailure(code, rawError),
                            { updaterCode: code, rawError },
                            updaterExitCode(code),
                        ),
                    ),
                );
                return;
            }

            if (exitCode !== 0 || !parsed || parsed.ok !== true) {
                const detailText = stderr.trim() || stdout.trim() || `退出码 ${exitCode ?? -1}`;
                finish(() =>
                    rejectPromise(
                        new CliError(
                            'update_failed',
                            `更新器执行失败：${detailText}`,
                            { exitCode, stderr: stderr.trim() || undefined },
                            EXIT.failure,
                        ),
                    ),
                );
                return;
            }

            finish(() => resolvePromise(parsed as unknown as T));
        });
    });
}

function normalizePathCase(targetPath: string): string {
    const resolved = resolve(targetPath);
    return process.platform === 'win32' ? resolved.toLowerCase() : resolved;
}

function sameResolvedAppRoot(planAppRoot: string, resolvedAppRoot: string): boolean {
    const absPlanRoot = resolve(planAppRoot);
    const absTargetRoot = resolve(resolvedAppRoot);
    try {
        if (existsSync(absPlanRoot) && lstatSync(absPlanRoot).isSymbolicLink()) {
            return false;
        }
        if (existsSync(absTargetRoot) && lstatSync(absTargetRoot).isSymbolicLink()) {
            return false;
        }
    } catch {
        return false;
    }
    if (normalizePathCase(absPlanRoot) === normalizePathCase(absTargetRoot)) {
        return true;
    }
    try {
        if (!isDirectory(absPlanRoot) || !isDirectory(absTargetRoot)) {
            return false;
        }
        return normalizePathCase(realpathSync(absPlanRoot)) === normalizePathCase(realpathSync(absTargetRoot));
    } catch {
        return false;
    }
}

// Match nodu-updater's installation::state_dir. Receipts and rollback data
// must stay outside the resources sealed by macOS.
function installationStagingRoot(appRoot: string): string {
    const app = realpathSync(appRoot);
    const bundle = dirname(dirname(dirname(app)));
    const isBundle = process.platform === 'darwin'
        && bundle.toLowerCase().endsWith('.app')
        && join(bundle, 'Contents', 'Resources', 'app') === app
        && isFile(join(bundle, 'Contents', 'Info.plist'));
    let dir = isBundle ? dirname(bundle) : app;
    const parts = isBundle
        ? ['.nodu-update', basename(bundle) + '.state', 'staging']
        : ['.nodu-update', 'staging'];
    for (const part of parts) {
        dir = join(dir, part);
        const stat = lstatSync(dir, { throwIfNoEntry: false });
        if (stat && (!stat.isDirectory() || stat.isSymbolicLink())) {
            throw new CliError('path_escape', '更新暂存目录不可重定向。', { appRoot, dir }, EXIT.failure);
        }
    }
    return dir;
}

function isPlanInsideAppStaging(planPath: string, resolvedAppRoot: string): boolean {
    try {
        if (lstatSync(planPath).isSymbolicLink()) {
            return false;
        }
        const stagingRoot = installationStagingRoot(resolvedAppRoot);
        if (!isDirectory(stagingRoot) || lstatSync(stagingRoot).isSymbolicLink()) {
            return false;
        }
        const txDir = dirname(planPath);
        if (lstatSync(txDir).isSymbolicLink()) {
            return false;
        }
        const realPlanDir = normalizePathCase(realpathSync(txDir));
        const realStaging = normalizePathCase(realpathSync(stagingRoot));
        const rel = relative(realStaging, realPlanDir);
        return Boolean(rel) && !rel.startsWith('..') && !isAbsolute(rel) && basename(planPath) === 'stage-plan.json';
    } catch {
        return false;
    }
}

function validateStagePlan(planPath: string, resolvedAppRoot: string, currentVersion: string): Required<Pick<StagePlanSummary, 'appRoot' | 'sourceVersion' | 'targetVersion'>> & StagePlanSummary {
    if (!isPlanInsideAppStaging(planPath, resolvedAppRoot)) {
        throw new CliError(
            'path_escape',
            formatUpdaterFailure('path_escape', `更新计划文件必须位于目标应用的暂存目录内：${planPath}`),
            { planPath, appRoot: resolvedAppRoot },
            EXIT.failure,
        );
    }

    const parsed = readJsonObject(planPath) as StagePlanSummary | undefined;
    if (!parsed) {
        throw new CliError(
            'invalid_argument',
            formatUpdaterFailure('invalid_argument', `无法解析更新计划 JSON：${planPath}`),
            { planPath },
            EXIT.usage,
        );
    }

    if (typeof parsed.appRoot !== 'string' || !parsed.appRoot.trim() || !sameResolvedAppRoot(parsed.appRoot, resolvedAppRoot)) {
        throw new CliError(
            'path_escape',
            formatUpdaterFailure(
                'path_escape',
                `更新计划中的 appRoot（${String(parsed.appRoot ?? '')}）与目标应用目录（${resolvedAppRoot}）不一致`,
            ),
            { planPath, planAppRoot: parsed.appRoot, appRoot: resolvedAppRoot },
            EXIT.failure,
        );
    }

    const sourceVersion = typeof parsed.sourceVersion === 'string' ? parsed.sourceVersion.trim() : '';
    const targetVersion = typeof parsed.targetVersion === 'string' ? parsed.targetVersion.trim() : '';
    if (!tryParseSemver(currentVersion) || !tryParseSemver(sourceVersion) || !tryParseSemver(targetVersion)) {
        throw new CliError(
            'invalid_argument',
            formatUpdaterFailure(
                'invalid_argument',
                `更新计划版本号无效（当前=${currentVersion}, source=${sourceVersion}, target=${targetVersion}）`,
            ),
            { currentVersion, sourceVersion, targetVersion },
            EXIT.usage,
        );
    }

    if (sourceVersion !== currentVersion.trim() || compareSemver(targetVersion, currentVersion) <= 0) {
        throw new CliError(
            'downgrade_rejected',
            formatUpdaterFailure(
                'downgrade_rejected',
                `计划版本 ${sourceVersion} -> ${targetVersion} 与当前已安装版本 ${currentVersion} 不匹配或不是更高版本`,
            ),
            { currentVersion, sourceVersion, targetVersion },
            EXIT.failure,
        );
    }

    return {
        ...parsed,
        appRoot: parsed.appRoot,
        sourceVersion,
        targetVersion,
    };
}

function discoverStagedPlanPath(appRoot: string, currentVersion: string): string {
    const stagingDir = installationStagingRoot(appRoot);
    if (!isDirectory(stagingDir)) {
        throw new CliError(
            'noStagedUpdate',
            `未找到已暂存的更新计划（${stagingDir}）；请先运行 nodu update stage，或通过 --plan 指定 stage-plan.json。`,
            { appRoot, stagingDir },
            EXIT.failure,
        );
    }
    interface PlanCandidate {
        readonly planPath: string;
        readonly targetVersion: string;
        readonly sourceVersion: string;
        readonly matchesCurrent: boolean;
        readonly mtimeMs: number;
    }
    const candidates: PlanCandidate[] = [];
    const currentValid = Boolean(tryParseSemver(currentVersion));
    for (const entry of readdirSync(stagingDir, { withFileTypes: true })) {
        if (entry.isSymbolicLink() || !entry.isDirectory() || !entry.name.startsWith('tx-')) continue;
        const planPath = join(stagingDir, entry.name, 'stage-plan.json');
        if (!isFile(planPath)) continue;
        try {
            if (lstatSync(planPath).isSymbolicLink()) continue;
        } catch {
            continue;
        }
        const parsed = readJsonObject(planPath) as StagePlanSummary | undefined;
        const targetVersion =
            typeof parsed?.targetVersion === 'string' && parsed.targetVersion.trim()
                ? parsed.targetVersion.trim()
                : entry.name.slice(3);
        if (!tryParseSemver(targetVersion)) {
            continue;
        }
        const sourceVersion = typeof parsed?.sourceVersion === 'string' ? parsed.sourceVersion.trim() : '';
        const matchesCurrent =
            currentValid
            && sourceVersion === currentVersion.trim()
            && Boolean(parsed?.appRoot && sameResolvedAppRoot(parsed.appRoot, appRoot))
            && compareSemver(targetVersion, currentVersion) > 0;
        const mtimeMs = statSync(planPath).mtimeMs;
        candidates.push({ planPath, targetVersion, sourceVersion, matchesCurrent, mtimeMs });
    }
    if (!candidates.length) {
        throw new CliError(
            'noStagedUpdate',
            `未找到已暂存的更新计划（${stagingDir}）；请先运行 nodu update stage，或通过 --plan 指定 stage-plan.json。`,
            { appRoot, stagingDir },
            EXIT.failure,
        );
    }
    const pool = candidates.some(item => item.matchesCurrent)
        ? candidates.filter(item => item.matchesCurrent)
        : candidates;
    pool.sort((left, right) => {
        const sem = compareSemver(right.targetVersion, left.targetVersion);
        return sem !== 0 ? sem : right.mtimeMs - left.mtimeMs;
    });
    return pool[0].planPath;
}

export function coordinatorEndpointForHome(dacirHome: string): string {
    const hash = createHash('sha256').update(dacirHome).digest('hex').slice(0, 20);
    if (process.platform === 'win32') {
        return `\\\\.\\pipe\\nodu-dacir-${hash}`;
    }
    const uid = typeof process.getuid === 'function' ? process.getuid() : 0;
    return join(tmpdir(), `nodu-dacir-${uid}-${hash}.sock`);
}

function computeEmbeddedCoreDigest(coreRoot: string): string | undefined {
    try {
        const digest = createHash('sha256');
        for (const name of CORE_DIGEST_FILES) {
            const full = join(coreRoot, name);
            if (!isFile(full)) return undefined;
            digest.update(name).update(readFileSync(full));
        }
        return digest.digest('hex');
    } catch {
        return undefined;
    }
}

function resolveCoordinatorHandshakeConfig(appRoot: string, extRoot: string, env: NodeJS.ProcessEnv): {
    protocol: number;
    coreDigest: string;
    binary: string;
    resources: string;
    toolkit: string;
    legacyData: string;
} {
    const appExtRoot = join(appRoot, 'node_modules', '@scope', 'studio-extension');
    const effectiveExtRoot = isDirectory(join(appExtRoot, 'resources')) ? appExtRoot : extRoot;
    const coreRoot = env.STUDIO_EMBEDDED_CORE_ROOT || join(effectiveExtRoot, 'resources', 'embedded-core');
    const protocolJson = readJsonObject(join(coreRoot, 'protocol.json'));
    const protocol = typeof protocolJson?.protocolVersion === 'number' ? protocolJson.protocolVersion : 2;
    const coreDigest = computeEmbeddedCoreDigest(coreRoot) ?? '';

    const exe = process.platform === 'win32' ? 'nodu-embedded.exe' : 'nodu-embedded';
    const hostTuple = hostPlatformTuple();
    const binaryCandidates = [
        env.NODU_EMBEDDED_BIN,
        join(effectiveExtRoot, 'resources', 'bin', hostTuple, exe),
        join(extRoot, 'resources', 'bin', hostTuple, exe),
        join(resolve(extRoot, '..'), 'native', 'target', 'release', exe),
        join(resolve(extRoot, '..'), 'native', 'target', 'debug', exe),
    ].filter((item): item is string => typeof item === 'string' && item.length > 0);
    const binary = binaryCandidates.find(isFile) ?? binaryCandidates[0];

    const resourcesCandidates = [
        join(effectiveExtRoot, 'resources', 'stm32'),
        join(extRoot, 'resources', 'stm32'),
    ];
    const resources = resourcesCandidates.find(isDirectory) ?? resourcesCandidates[0];

    const platDir = process.platform === 'win32' ? `win32-${process.arch}` : process.platform;
    const toolkitCandidates = [
        env.NODU_STM32_TOOLKIT,
        join(effectiveExtRoot, 'resources', 'toolkits', 'stm32', platDir),
        join(extRoot, 'resources', 'toolkits', 'stm32', platDir),
        join(resolve(extRoot, '..'), '.tools', 'stm32', platDir),
    ].filter((item): item is string => typeof item === 'string' && item.length > 0);
    const toolkit = toolkitCandidates.find(dir => isFile(join(dir, 'toolkit.json'))) ?? toolkitCandidates[0];

    const legacyData =
        env.NODU_EMBEDDED_HOME ||
        (process.platform === 'win32' && env.LOCALAPPDATA ? join(env.LOCALAPPDATA, 'Nodu') : join(homedir(), '.nodu'));

    return { protocol, coreDigest, binary, resources, toolkit, legacyData };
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

function connectCoordinatorFailClosed(address: string): Promise<Socket | undefined> {
    if (process.platform !== 'win32') {
        try {
            lstatSync(address);
        } catch (error) {
            const errCode = (error as NodeJS.ErrnoException).code;
            if (errCode === 'ENOENT') {
                return Promise.resolve(undefined);
            }
            const blocker = errCode || 'coordinator_unreachable';
            return Promise.reject(
                new CliError(
                    blocker,
                    `无法探测协调服务套接字（${blocker}），已拒绝应用进程外更新。`,
                    { ready: false, busy: true, blockers: [blocker] },
                    EXIT.failure,
                ),
            );
        }
    }

    return new Promise<Socket | undefined>((resolvePromise, rejectPromise) => {
        let settled = false;
        const socket = createConnection(address);
        const timer = setTimeout(() => {
            if (settled) return;
            settled = true;
            socket.destroy();
            rejectPromise(
                new CliError(
                    'coordinator_timeout',
                    '连接协调服务超时，无法确认硬件空闲状态，已拒绝应用更新。',
                    { ready: false, busy: true, blockers: ['coordinator_timeout'] },
                    EXIT.failure,
                ),
            );
        }, COORDINATOR_CONNECT_TIMEOUT_MS);

        socket.once('connect', () => {
            if (settled) return;
            settled = true;
            clearTimeout(timer);
            resolvePromise(socket);
        });
        socket.once('error', (error: NodeJS.ErrnoException) => {
            if (settled) return;
            settled = true;
            clearTimeout(timer);
            socket.destroy();
            if (isAbsentCoordinatorConnectCode(error.code)) {
                resolvePromise(undefined);
                return;
            }
            const blocker = error.code || 'coordinator_unreachable';
            rejectPromise(
                new CliError(
                    blocker,
                    `协调服务连接异常（${blocker}: ${error.message}），已拒绝应用进程外更新。`,
                    { ready: false, busy: true, blockers: [blocker] },
                    EXIT.failure,
                ),
            );
        });
    });
}

function describeBlockerZh(blocker: string): string {
    switch (blocker) {
        case 'debug_active':
            return '在线调试（停核）正在进行';
        case 'device_write_active':
            return '固件烧写或设备写操作正在进行';
        case 'device_operation_active':
            return '设备识别或探针操作正在进行';
        case 'toolkit_switching':
            return '工具包切换或维护正在进行';
        case 'build_active':
            return '工程编译或配置正在进行';
        case 'sidecar_busy':
            return '后台原生任务正在执行';
        default:
            return blocker;
    }
}

function formatReadinessBusyMessage(readiness: UpdateReadinessSnapshot): string {
    const reasons = (readiness.blockers ?? []).map(describeBlockerZh);
    return reasons.length
        ? `协调服务正忙（${reasons.join('、')}），请等待当前操作完成后再应用更新。`
        : '协调服务正忙，请等待当前操作完成后再应用更新。';
}

function writeMaintenanceSentinel(dacirHome: string): string {
    mkdirSync(dacirHome, { recursive: true });
    const sentinelPath = join(dacirHome, 'update-maintenance.json');
    const payload = JSON.stringify({
        pid: process.pid,
        expiresAtMs: Date.now() + MAINTENANCE_SENTINEL_TTL_MS,
    }) + '\n';
    writeFileSync(sentinelPath, payload, { mode: 0o600 });
    return sentinelPath;
}

function removeMaintenanceSentinel(sentinelPath: string | undefined): void {
    if (!sentinelPath) return;
    try {
        rmSync(sentinelPath, { force: true });
    } catch {
        // Best-effort sentinel cleanup.
    }
}

function toFailClosedCoordinatorError(error: unknown): CliError {
    if (error instanceof CliError) {
        return error;
    }
    const rpcErr = error as { code?: string; message?: string; detail?: { blockers?: unknown } | unknown };
    const code = typeof rpcErr?.code === 'string' && rpcErr.code ? rpcErr.code : 'coordinator_unreachable';
    const rawDetail = rpcErr?.detail as { blockers?: unknown } | undefined;
    const detailBlockers = Array.isArray(rawDetail?.blockers)
        ? rawDetail.blockers.filter((item): item is string => typeof item === 'string')
        : [];
    const blockers = detailBlockers.length > 0 ? detailBlockers : [code];

    if (code === 'versionMismatch') {
        return new CliError(
            'versionMismatch',
            '检测到仍在运行的旧版 Nodu/DACIR 协调服务，请先关闭后再应用更新。',
            { ready: false, busy: true, blockers, detail: rpcErr?.detail },
            EXIT.environment,
        );
    }
    if (code === 'coordinatorBusy') {
        return new CliError(
            'coordinatorBusy',
            rpcErr?.message || '协调服务正忙，请等待当前操作完成后再应用更新。',
            { ready: false, busy: true, blockers, detail: rpcErr?.detail },
            EXIT.failure,
        );
    }
    return new CliError(
        code,
        `协调服务暂不可安全接管（${code}${rpcErr?.message ? `: ${rpcErr.message}` : ''}），已中止进程外更新。`,
        { ready: false, busy: true, blockers, detail: rpcErr?.detail },
        EXIT.failure,
    );
}

/**
 * Fail-closed, non-spawning coordinator check & drain before `out_of_process_restart` updates:
 * - Only treats `ENOENT` or `ECONNREFUSED` / dead Unix `ENOTSOCK` as absent/idle;
 * - Never fails open on timeouts, `versionMismatch`, `serviceShuttingDown`, `serviceUpdating`,
 *   permission errors, malformed IPC frames, or unexpected RPC errors;
 * - Writes `<dacirHome>/update-maintenance.json` before `shutdownIfIdle` (and removes it immediately if refused).
 */
async function prepareCoordinatorForOutOfProcessApply(options: {
    appRoot: string;
    explicitAppRoot: boolean;
    env: NodeJS.ProcessEnv;
    extRoot: string;
}): Promise<CoordinatorDrainContext> {
    // When targeting an explicit `--app-root` sandbox without an isolated `NODU_DACIR_HOME`,
    // never touch the host user's default `~/.nodu-dacir` coordinator.
    if (options.explicitAppRoot && !options.env.NODU_DACIR_HOME) {
        return {};
    }

    const dacirHome = options.env.NODU_DACIR_HOME?.trim() || join(homedir(), '.nodu-dacir');
    const address = coordinatorEndpointForHome(dacirHome);
    const socket = await connectCoordinatorFailClosed(address);
    if (!socket) {
        const sentinelPath = writeMaintenanceSentinel(dacirHome);
        return { sentinelPath };
    }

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
        if (buffer.length > MAX_UPDATER_OUTPUT_BYTES) {
            failAll('frame_too_large', '协调服务响应超过大小限制。');
            socket.destroy();
            return;
        }
        let newlineIndex: number;
        while ((newlineIndex = buffer.indexOf('\n')) >= 0) {
            const line = buffer.slice(0, newlineIndex);
            buffer = buffer.slice(newlineIndex + 1);
            if (!line.trim()) continue;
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
            if (typeof msg.event === 'string') continue;
            const id = typeof msg.id === 'number' ? msg.id : undefined;
            if (id === undefined) {
                failAll('malformed_ipc_frame', '协调服务响应缺少请求 ID。');
                socket.destroy();
                return;
            }
            const waiter = pending.get(id);
            if (!waiter) continue;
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
    socket.on('close', () => failAll('coordinator_disconnected', '协调服务连接在握手或排空完成前已关闭。'));

    const rpc = <T>(method: string, args: Record<string, unknown>): Promise<T> => {
        const id = ++sequence;
        return new Promise<T>((resolvePromise, rejectPromise) => {
            const timer = setTimeout(() => {
                pending.delete(id);
                rejectPromise(Object.assign(new Error(`协调服务请求 ${method} 超时。`), { code: 'coordinator_timeout' }));
            }, COORDINATOR_RPC_TIMEOUT_MS);
            pending.set(id, {
                resolve: value => resolvePromise(value as T),
                reject: rejectPromise,
                timer,
            });
            socket.write(JSON.stringify({ id, method, args }) + '\n');
        });
    };

    let sentinelPath: string | undefined;
    try {
        const helloArgs = resolveCoordinatorHandshakeConfig(options.appRoot, options.extRoot, options.env);
        const helloResult = await rpc<Record<string, unknown> | undefined>('hello', {
            protocol: helloArgs.protocol,
            coreDigest: helloArgs.coreDigest,
            binary: helloArgs.binary,
            resources: helloArgs.resources,
            toolkit: helloArgs.toolkit,
            role: 'desktop',
            app: 'nodu',
            legacyData: helloArgs.legacyData,
        });
        if (!helloResult || typeof helloResult !== 'object' || Array.isArray(helloResult)) {
            throw Object.assign(new Error('协调服务握手响应格式无效。'), { code: 'malformed_ipc_frame' });
        }
        if (typeof helloResult.protocol === 'number' && helloResult.protocol !== helloArgs.protocol) {
            throw Object.assign(new Error('协调服务协议版本不匹配。'), { code: 'versionMismatch' });
        }

        const readiness = await rpc<UpdateReadinessSnapshot | undefined>('updateReadiness', {});
        if (
            !readiness
            || typeof readiness !== 'object'
            || Array.isArray(readiness)
            || (typeof readiness.ready !== 'boolean' && typeof readiness.busy !== 'boolean')
        ) {
            throw Object.assign(new Error('协调服务 updateReadiness 响应格式无效。'), { code: 'malformed_ipc_frame' });
        }
        const blockers = Array.isArray(readiness.blockers)
            ? readiness.blockers.filter((item): item is string => typeof item === 'string')
            : [];
        if (readiness.ready === false || readiness.busy === true || blockers.length > 0) {
            throw new CliError(
                'coordinatorBusy',
                formatReadinessBusyMessage({ ...readiness, blockers }),
                { ready: false, busy: true, blockers: blockers.length > 0 ? blockers : ['coordinatorBusy'] },
                EXIT.failure,
            );
        }

        sentinelPath = writeMaintenanceSentinel(dacirHome);
        const shutdownRes = await rpc<ShutdownIfIdleSnapshot | undefined>('shutdownIfIdle', {});
        if (!shutdownRes || typeof shutdownRes !== 'object' || Array.isArray(shutdownRes) || shutdownRes.accepted === false) {
            throw Object.assign(new Error('协调服务未确认排空关闭请求。'), { code: 'coordinatorBusy' });
        }

        const lockPath =
            (typeof shutdownRes.lockPath === 'string' && shutdownRes.lockPath.trim() ? shutdownRes.lockPath.trim() : undefined)
            ?? (typeof readiness.lockPath === 'string' && readiness.lockPath.trim() ? readiness.lockPath.trim() : undefined);
        const rawPid = shutdownRes.coordinatorPid ?? shutdownRes.pid ?? readiness.coordinatorPid ?? readiness.pid;
        const coordinatorPid = typeof rawPid === 'number' && Number.isInteger(rawPid) && rawPid > 0 ? rawPid : undefined;

        return { sentinelPath, lockPath, coordinatorPid };
    } catch (error) {
        removeMaintenanceSentinel(sentinelPath);
        throw toFailClosedCoordinatorError(error);
    } finally {
        socket.end();
        socket.destroy();
    }
}

export async function runUpdateCheck(options: UpdaterCommonOptions = {}): Promise<UpdateCheckResult> {
    const env = options.env ?? process.env;
    const cwd = options.cwd ?? process.cwd();
    const extRoot = options.extRoot ?? extensionRoot();
    const platform = resolveUpdatePlatform(env);
    const updaterBin = resolveUpdaterBin({ env, cwd, extRoot, platform });
    const { appRoot, explicit } = resolveAppRoot({ appRoot: options.appRoot, env, cwd, extRoot });
    const currentVersion = resolveCurrentVersion(appRoot, extRoot);
    const runtimeVersion = resolveRuntimeVersion(appRoot, env);
    const feedUrl = resolveFeedUrl(options.feedUrl, env);
    const trustPublicKeyHex = resolveTrustPublicKeyHex(options.trustKeyHex, env, {
        allowCustomTrustKey: options.allowCustomTrustKey,
        isPackaged: !explicit,
    });

    const args = [
        'check',
        '--app-root',
        appRoot,
        '--current-version',
        currentVersion,
        '--platform',
        platform,
        '--feed-url',
        feedUrl,
        ...(runtimeVersion ? ['--runtime-version', runtimeVersion] : []),
        ...(trustPublicKeyHex ? ['--trust-public-key-hex', trustPublicKeyHex] : []),
        '--json',
    ];

    const report = await execUpdaterJson<NativeCheckReport>(updaterBin, args, { env, cwd, signal: options.signal });
    return {
        ok: true,
        action: 'check',
        status: report.status,
        updateAvailable: report.updateAvailable,
        currentVersion: report.currentVersion,
        latestVersion: report.latestVersion,
        targetVersion: report.latestVersion,
        platform: report.platform,
        channel: report.channel,
        publishedAt: report.publishedAt,
        strategy: report.strategy ?? null,
        transferMode: report.transferMode,
        estimatedDownloadBytes: report.estimatedDownloadBytes,
        addedFiles: report.addedFiles,
        modifiedFiles: report.modifiedFiles,
        removedFiles: report.removedFiles,
        unchangedFiles: report.unchangedFiles,
        ...(report.minRuntimeVersion !== undefined ? { minRuntimeVersion: report.minRuntimeVersion } : {}),
        ...(report.notes !== undefined ? { notes: report.notes } : {}),
    };
}

export async function runUpdateStage(options: UpdaterCommonOptions = {}): Promise<UpdateStageResult> {
    const env = options.env ?? process.env;
    const cwd = options.cwd ?? process.cwd();
    const extRoot = options.extRoot ?? extensionRoot();
    const platform = resolveUpdatePlatform(env);
    const updaterBin = resolveUpdaterBin({ env, cwd, extRoot, platform });
    const { appRoot, explicit } = resolveAppRoot({ appRoot: options.appRoot, env, cwd, extRoot });
    const currentVersion = resolveCurrentVersion(appRoot, extRoot);
    const runtimeVersion = resolveRuntimeVersion(appRoot, env);
    const feedUrl = resolveFeedUrl(options.feedUrl, env);
    const trustPublicKeyHex = resolveTrustPublicKeyHex(options.trustKeyHex, env, {
        allowCustomTrustKey: options.allowCustomTrustKey,
        isPackaged: !explicit,
    });

    const args = [
        'stage',
        '--app-root',
        appRoot,
        '--current-version',
        currentVersion,
        '--platform',
        platform,
        '--feed-url',
        feedUrl,
        ...(runtimeVersion ? ['--runtime-version', runtimeVersion] : []),
        ...(trustPublicKeyHex ? ['--trust-public-key-hex', trustPublicKeyHex] : []),
        '--json',
    ];

    const report = await execUpdaterJson<NativeStageReport>(updaterBin, args, { env, cwd, signal: options.signal });
    return {
        ok: true,
        action: 'stage',
        currentVersion: report.sourceVersion,
        sourceVersion: report.sourceVersion,
        targetVersion: report.targetVersion,
        platform: report.platform,
        strategy: report.strategy,
        transferMode: report.transferMode,
        planPath: report.planPath,
        stagingTxDir: report.stagingTxDir,
        downloadedBytes: report.downloadedBytes,
        estimatedDownloadBytes: report.downloadedBytes,
        pakRequests: report.pakRequests,
        blobRequests: report.blobRequests,
        deltaReconstructedFiles: report.deltaReconstructedFiles,
        stagedFiles: report.stagedFiles,
        removedFiles: report.removedFiles,
        unchangedFiles: report.unchangedFiles,
    };
}

export async function runUpdateApply(options: UpdaterApplyOptions = {}): Promise<UpdateApplyResult> {
    const env = options.env ?? process.env;
    const cwd = options.cwd ?? process.cwd();
    const extRoot = options.extRoot ?? extensionRoot();
    const platform = resolveUpdatePlatform(env);
    const updaterBin = resolveUpdaterBin({ env, cwd, extRoot, platform });

    const { appRoot: resolvedAppRoot, explicit: explicitAppRoot } = resolveAppRoot({
        appRoot: options.appRoot,
        env,
        cwd,
        extRoot,
    });
    const currentVersion = resolveCurrentVersion(resolvedAppRoot, extRoot);
    const trustPublicKeyHex = resolveTrustPublicKeyHex(options.trustKeyHex, env, {
        allowCustomTrustKey: options.allowCustomTrustKey,
        isPackaged: !explicitAppRoot,
    });

    let planPath: string;
    const explicitPlanRaw = options.planPath?.trim();
    if (explicitPlanRaw) {
        planPath = resolve(cwd, explicitPlanRaw);
        if (!isFile(planPath)) {
            throw new CliError('noStagedUpdate', `指定的更新计划文件不存在：${planPath}`, { planPath }, EXIT.failure);
        }
    } else {
        planPath = discoverStagedPlanPath(resolvedAppRoot, currentVersion);
    }

    const validatedPlan = validateStagePlan(planPath, resolvedAppRoot, currentVersion);

    const baseApplyArgs: string[] = [
        'apply',
        '--plan',
        planPath,
        ...(supportsUpdaterSubcommandFlag(updaterBin, 'apply', '--app-root') ? ['--app-root', resolvedAppRoot] : []),
        ...(trustPublicKeyHex && supportsUpdaterSubcommandFlag(updaterBin, 'apply', '--trust-public-key-hex')
            ? ['--trust-public-key-hex', trustPublicKeyHex]
            : []),
    ];

    if (validatedPlan.strategy !== 'out_of_process_restart') {
        const report = await execUpdaterJson<NativeApplyReport>(updaterBin, [...baseApplyArgs, '--json'], {
            env,
            cwd,
            signal: options.signal,
        });
        return {
            ok: true,
            action: 'apply',
            currentVersion: report.previousVersion,
            previousVersion: report.previousVersion,
            targetVersion: report.appliedVersion,
            appliedVersion: report.appliedVersion,
            strategy: report.strategy,
            appliedFiles: report.appliedFiles,
            removedFiles: report.removedFiles,
            planPath,
            receiptPath: report.receiptPath,
            ...(report.relaunchedPid !== undefined ? { relaunchedPid: report.relaunchedPid } : {}),
        };
    }

    const drainCtx = await prepareCoordinatorForOutOfProcessApply({
        appRoot: resolvedAppRoot,
        explicitAppRoot,
        env,
        extRoot,
    });

    let runnerDir: string | undefined;
    try {
        runnerDir = mkdtempSync(join(tmpdir(), 'nodu-upd-'));
        chmodSync(runnerDir, 0o700);
        const runnerBin = join(runnerDir, basename(updaterBin));
        copyFileSync(updaterBin, runnerBin);
        chmodSync(runnerBin, 0o700);

        const oopArgs: string[] = [
            ...baseApplyArgs,
            ...(drainCtx.lockPath ? ['--wait-lock-file', drainCtx.lockPath] : []),
            ...(typeof drainCtx.coordinatorPid === 'number'
            && drainCtx.coordinatorPid > 0
            && drainCtx.coordinatorPid !== process.pid
                ? ['--wait-pid', String(drainCtx.coordinatorPid)]
                : []),
            ...(drainCtx.sentinelPath && supportsUpdaterSubcommandFlag(updaterBin, 'apply', '--cleanup-sentinel')
                ? ['--cleanup-sentinel', drainCtx.sentinelPath]
                : []),
            '--json',
        ];

        const report = await execUpdaterJson<NativeApplyReport>(runnerBin, oopArgs, {
            env,
            cwd,
            signal: options.signal,
        });
        return {
            ok: true,
            action: 'apply',
            currentVersion: report.previousVersion,
            previousVersion: report.previousVersion,
            targetVersion: report.appliedVersion,
            appliedVersion: report.appliedVersion,
            strategy: report.strategy,
            appliedFiles: report.appliedFiles,
            removedFiles: report.removedFiles,
            planPath,
            receiptPath: report.receiptPath,
            ...(report.relaunchedPid !== undefined ? { relaunchedPid: report.relaunchedPid } : {}),
        };
    } finally {
        removeMaintenanceSentinel(drainCtx.sentinelPath);
        if (runnerDir) {
            try {
                rmSync(runnerDir, { recursive: true, force: true });
            } catch {
                // Best-effort cleanup if Windows still briefly holds an executable handle.
            }
        }
    }
}
