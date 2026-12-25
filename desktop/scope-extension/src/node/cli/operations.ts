// SPDX-License-Identifier: MIT
import type { BuildResult, ChipIdentity, FlashResult, PortInfo, ProbeInfo, ProjectStatus } from '../../common/nodu-embedded-protocol';
import type {
    AddComponentResult, FramebufferFormat, FramebufferFrame, GenerateFontsResult, ListComponentsResult, ListSymbolsResult,
    MonitorRttSnapshot, ReadMemoryResult, ReadSymbolsResult, SizeReport, TestResult, UpgradeResult, WriteSymbolResult,
} from '../../common/nodu-observe';
import { MonitorDecoder } from '../../common/nodu-monitor-decoder';
import { call, cancelled, Session, watchProject } from './backend';
import { CliError } from './errors';

export const PRESETS = ['debug', 'size-debug', 'release'] as const;
export const BAUD_RATES = [9600, 19200, 38400, 57600, 115200, 230400, 460800, 921600] as const;
export const ENCODINGS = ['utf-8', 'gbk'] as const;
export type MonitorEncoding = typeof ENCODINGS[number];

export async function openProject(session: Session, path: string): Promise<ProjectStatus> {
    return call<ProjectStatus>(session, 'openProject', { path });
}

export interface BuildOptions { clean?: boolean; preset?: string; size?: boolean }

/** Same entry as the desktop build button: Keil gate, hooks and fonts happen in the backend. */
export async function buildProject(session: Session, project: ProjectStatus, options: BuildOptions = {}): Promise<BuildResult> {
    if (session.signal.aborted) throw cancelled('编译已停止。');
    if (options.preset && options.preset !== project.preset) {
        project = await call<ProjectStatus>(session, 'setProjectOptions', { path: project.path, options: { preset: options.preset } });
        if (session.signal.aborted) throw cancelled('编译已停止。');
    }
    const stop = watchProject(session, project.path);
    try {
        return await call<BuildResult>(session, 'build', { path: project.path, clean: options.clean === true, ...(options.size ? { size: true } : {}) }, session.signal);
    } finally { stop(); }
}

/** Device work is not abortable mid-write; Ctrl-C asks the device queue to stop at a safe point. */
export async function deviceCall<T>(session: Session, method: string, args: Record<string, unknown>, project?: ProjectStatus): Promise<T> {
    if (session.signal.aborted) throw cancelled();
    const stopEvents = project ? watchProject(session, project.path) : () => undefined;
    const stopInterrupt = session.onInterrupt(() => { void call(session, 'cancel', { queue: 'device' }).catch(() => undefined); });
    try { return await call<T>(session, method, args); }
    finally { stopInterrupt(); stopEvents(); }
}

export interface FlashOptions {
    /** `auto`: build only when the saved build is missing or stale. */
    build: 'auto' | 'always' | 'never';
    probe?: string;
    method?: 'stlink' | 'uart';
    port?: string;
    compatibleConfirmed?: boolean;
    /** Custom remediation message when compatibility confirmation is missing. */
    confirmHint?: string;
    /** Interactive confirmation; absent in non-interactive use. */
    confirm?: (question: string) => Promise<boolean>;
}

export interface FlashOutcome { ok: boolean; build: BuildResult | null; flash: FlashResult | null }

export async function flashProject(session: Session, project: ProjectStatus, options: FlashOptions): Promise<FlashOutcome> {
    let build: BuildResult | null = null;
    let bundle: string;
    const needsBuild = options.build === 'always' || (options.build === 'auto' && (!project.currentBuild?.bundle || project.buildStale));
    if (needsBuild) {
        build = await buildProject(session, project);
        if (!build.ok) return { ok: false, build, flash: null };
        if (build.stale || !build.artifact?.bundleSha256) throw new CliError('staleBuild', '编译期间文件有修改，请重新运行。', { build });
        bundle = build.artifact.bundleSha256;
    } else {
        if (!project.currentBuild?.bundle) throw new CliError('noBuild', options.build === 'never'
            ? '还没有成功编译的程序。先运行 nodu build，或去掉 --no-build。' : '还没有成功编译的程序。');
        if (project.buildStale) throw new CliError('staleBuild', '编译之后文件有修改。去掉 --no-build 会先重新编译。');
        bundle = project.currentBuild.bundle;
    }
    if (session.signal.aborted) throw cancelled('烧写已停止。');
    const args: Record<string, unknown> = { path: project.path, bundle, compatibleConfirmed: options.compatibleConfirmed === true };
    if (options.method) args.method = options.method;
    if (options.probe) args.probe = options.probe;
    if (options.port) args.port = options.port;
    try {
        return { ok: true, build, flash: await deviceCall<FlashResult>(session, 'flash', args, project) };
    } catch (error) {
        const failure = error as CliError;
        if (failure.code === 'compatibilityConfirmation' && !args.compatibleConfirmed) {
            if (options.confirm && await options.confirm(`${failure.message} 确认目标芯片型号后继续烧写？`)) {
                args.compatibleConfirmed = true;
                return { ok: true, build, flash: await deviceCall<FlashResult>(session, 'flash', args, project) };
            }
            throw new CliError('compatibilityConfirmation', `${failure.message} ${options.confirmHint ?? '确认具体型号后加 --confirm-compatible 重试。'}`,
                { ...(failure.detail as object | undefined), flag: '--confirm-compatible' });
        }
        if (failure.code === 'noPort' && (options.method ?? project.flashMethod) === 'uart' && !options.port) {
            throw new CliError('noPort', `${failure.message} 使用 --port <串口> 指定 USB 转串口。`, failure.detail);
        }
        throw error;
    }
}

export function identifyChip(session: Session, project: ProjectStatus, probe?: string): Promise<ChipIdentity> {
    return deviceCall<ChipIdentity>(session, 'identify', { path: project.path, ...(probe ? { probe } : {}) }, project);
}

export function resetChip(session: Session, project: ProjectStatus, probe?: string): Promise<{ reset: boolean }> {
    return deviceCall<{ reset: boolean }>(session, 'reset', { path: project.path, ...(probe ? { probe } : {}) }, project);
}

export function listProbes(session: Session): Promise<ProbeInfo[]> { return call<ProbeInfo[]>(session, 'listProbes', {}); }
export function listPorts(session: Session): Promise<PortInfo[]> { return call<PortInfo[]>(session, 'listPorts', {}); }

export interface MonitorTarget {
    /** Serial path, or `rtt:<channel>` for RTT. */
    port: string;
    /** 0 for RTT. */
    baud: number;
    encoding: MonitorEncoding;
    rtt?: { channel: number; probe?: string };
}

export const RTT_CHANNEL_MAX = 15;

export function rttTarget(project: ProjectStatus | undefined, requested: { channel?: number; encoding?: string; probe?: string }): MonitorTarget {
    const channel = requested.channel ?? 0;
    if (!Number.isInteger(channel) || channel < 0 || channel > RTT_CHANNEL_MAX) throw new CliError('usage', `RTT 通道只能是 0–${RTT_CHANNEL_MAX}。`);
    const encoding = (requested.encoding ?? project?.manifest.monitor?.encoding ?? 'utf-8') as MonitorEncoding;
    if (!ENCODINGS.includes(encoding)) throw new CliError('badSerialConfig', '编码只能是 utf-8 或 gbk。');
    return { port: `rtt:${channel}`, baud: 0, encoding, rtt: { channel, ...(requested.probe ? { probe: requested.probe } : {}) } };
}

/** Explicit port → project's serial port → the only detected port. */
export async function chooseMonitorTarget(session: Session, project: ProjectStatus | undefined,
    requested: { port?: string; baud?: number; encoding?: string }): Promise<MonitorTarget> {
    const baud = requested.baud ?? project?.manifest.monitor?.baud ?? 115200;
    if (!(BAUD_RATES as readonly number[]).includes(baud)) throw new CliError('badSerialConfig', `波特率只能是 ${BAUD_RATES.join(' / ')}。`);
    const encoding = (requested.encoding ?? project?.manifest.monitor?.encoding ?? 'utf-8') as MonitorEncoding;
    if (!ENCODINGS.includes(encoding)) throw new CliError('badSerialConfig', '编码只能是 utf-8 或 gbk。');
    let port = requested.port ?? project?.manifest.flash?.port ?? undefined;
    if (!port) {
        const ports = await listPorts(session);
        if (ports.length !== 1) {
            throw new CliError('portRequired', ports.length
                ? `检测到 ${ports.length} 个串口，请用 --port 指定：${ports.map(item => item.path).join('、')}`
                : '没有检测到串口。连接 USB 转串口后重试。', { ports });
        }
        port = ports[0].path;
    }
    return { port, baud, encoding };
}

export interface MonitorChunk { offset: number; bytes: Buffer; text: string }

const RING_BYTES = 256 * 1024;

type MonitorState = { state?: string; open?: boolean; port?: string; baud?: number; canWrite?: boolean; shared?: boolean; session?: string | null; sessionId?: string | null; message?: string; owner?: string };

/**
 * One subscription to the shared serial monitor or to an RTT channel. Joining
 * a port the desktop already monitors is allowed; sending requires the
 * sending role. Serial and RTT can be open at the same time; events are told
 * apart by `port` (`rtt:<channel>` for RTT) and, for RTT, by `session`.
 */
export class MonitorSession {
    private readonly decoder = new MonitorDecoder();
    private ring = Buffer.alloc(0);
    private ringStart = 0;
    private total = 0;
    private stopEvents?: () => void;
    private readonly dataListeners = new Set<(chunk: MonitorChunk) => void>();
    private readonly stateListeners = new Set<(state: { state: string; message?: string }) => void>();
    snapshot?: MonitorState;
    state = 'closed';

    constructor(private readonly session: Session, readonly target: MonitorTarget, readonly projectPath?: string) { }

    get end(): number { return this.total; }
    get canWrite(): boolean { return this.snapshot?.canWrite !== false; }
    get isRtt(): boolean { return !!this.target.rtt; }
    private get rttSession(): string | undefined { return this.snapshot?.session ?? this.snapshot?.sessionId ?? undefined; }

    async open(): Promise<void> {
        this.stopEvents = this.session.hub.listen((event, data) => this.receive(event, data));
        try {
            if (this.target.rtt) {
                if (!this.projectPath) throw new CliError('projectRequired', 'RTT 需要工程：控制块地址取自当前构建的程序。');
                const snapshot = await deviceCall<MonitorRttSnapshot>(this.session, 'rttOpen',
                    { path: this.projectPath, channel: this.target.rtt.channel, ...(this.target.rtt.probe ? { probe: this.target.rtt.probe } : {}) });
                this.snapshot = snapshot as unknown as MonitorState;
            } else {
                this.snapshot = await call<MonitorState>(this.session, 'openMonitor', { ...(this.projectPath ? { path: this.projectPath } : {}), port: this.target.port, baud: this.target.baud });
            }
            this.state = this.snapshot?.state || 'open';
        } catch (error) { this.stopEvents(); this.stopEvents = undefined; throw error; }
    }

    private mine(record: { port?: unknown; session?: unknown; sessionId?: unknown }): boolean {
        const port = typeof record.port === 'string' ? record.port : undefined;
        if (!this.target.rtt) return !port || !port.startsWith('rtt:');
        if (port !== this.target.port) return false;
        const own = this.rttSession, theirs = typeof record.session === 'string' ? record.session : typeof record.sessionId === 'string' ? record.sessionId : undefined;
        return !own || !theirs || own === theirs;
    }

    async takeControl(): Promise<void> {
        this.snapshot = { ...this.snapshot!, ...await call<object>(this.session, 'takeMonitorControl', { confirm: true }) };
    }

    onData(listener: (chunk: MonitorChunk) => void): () => void { this.dataListeners.add(listener); return () => { this.dataListeners.delete(listener); }; }
    onState(listener: (state: { state: string; message?: string }) => void): () => void { this.stateListeners.add(listener); return () => { this.stateListeners.delete(listener); }; }

    private receive(event: string, data: unknown): void {
        const record = (data ?? {}) as { data?: unknown; state?: unknown; message?: unknown; reason?: unknown; port?: unknown; session?: unknown; sessionId?: unknown };
        if (!event.startsWith('monitor.') || !this.mine(record)) return;
        if (event === 'monitor.data' && typeof record.data === 'string') {
            const bytes = Buffer.from(record.data, 'base64');
            if (!bytes.length) return;
            const offset = this.total;
            this.total += bytes.length;
            this.ring = Buffer.concat([this.ring, bytes]);
            if (this.ring.length > RING_BYTES) this.ring = Buffer.from(this.ring.subarray(this.ring.length - RING_BYTES));
            this.ringStart = this.total - this.ring.length;
            const text = this.decoder.decode(bytes, this.target.encoding);
            for (const listener of [...this.dataListeners]) listener({ offset, bytes, text });
        } else if (event === 'monitor.state' && typeof record.state === 'string') {
            this.state = record.state;
            const message = typeof record.message === 'string' ? record.message : typeof record.reason === 'string' ? record.reason : undefined;
            for (const listener of [...this.stateListeners]) listener({ state: record.state, message });
        }
    }

    /** Bytes after `cursor` (or the most recent `limit` bytes) from the bounded buffer. */
    read(cursor: number | undefined, limit: number): { bytes: Buffer; from: number; next: number; gap: boolean; truncated: boolean } {
        const wanted = cursor === undefined ? Math.max(this.ringStart, this.total - limit) : Math.max(0, Math.min(cursor, this.total));
        const from = Math.max(wanted, this.ringStart);
        const available = this.total - from;
        const bytes = Buffer.from(this.ring.subarray(from - this.ringStart, from - this.ringStart + Math.min(available, limit)));
        return { bytes, from, next: from + bytes.length, gap: wanted < this.ringStart, truncated: available > limit };
    }

    async write(text: string): Promise<{ sent: number }> {
        if (this.target.rtt) {
            const session = this.rttSession;
            return call<{ sent: number }>(this.session, 'rttWrite', { ...(session ? { session } : {}), text, encoding: this.target.encoding });
        }
        return call<{ sent: number }>(this.session, 'writeMonitor', { text, encoding: this.target.encoding });
    }

    async close(): Promise<void> {
        this.stopEvents?.();
        this.stopEvents = undefined;
        if (this.state === 'closed') return;
        this.state = 'closed';
        if (this.target.rtt) {
            const session = this.rttSession;
            await call(this.session, 'rttClose', session ? { session } : {}).catch(() => undefined);
        } else await call(this.session, 'closeMonitor', {}).catch(() => undefined);
    }
}

export const LINE_ENDINGS = { lf: '\n', crlf: '\r\n', cr: '\r', none: '' } as const;
export type LineEnding = keyof typeof LINE_ENDINGS;

/* ---------- Size, upgrade, fonts, components, host tests ---------- */

export type SizeResult = SizeReport & { bundle?: string; buildId?: string };

/** Offline: reads the ELF and map of the current (or given) build. */
export function sizeReport(session: Session, project: ProjectStatus, options: { top?: number; bundle?: string } = {}): Promise<SizeResult> {
    return call<SizeResult>(session, 'sizeReport', { path: project.path, ...(options.top ? { top: options.top } : {}), ...(options.bundle ? { bundle: options.bundle } : {}) });
}

export function upgradeProject(session: Session, project: ProjectStatus, apply: boolean): Promise<UpgradeResult> {
    return call<UpgradeResult>(session, 'upgradeProject', { path: project.path, apply });
}

export function generateFonts(session: Session, project: ProjectStatus): Promise<GenerateFontsResult> {
    return call<GenerateFontsResult>(session, 'generateFonts', { path: project.path });
}

export function listComponents(session: Session, project: ProjectStatus): Promise<ListComponentsResult> {
    return call<ListComponentsResult>(session, 'listComponents', { path: project.path });
}

export function addComponent(session: Session, project: ProjectStatus, id: string, options: Record<string, number | boolean | string>, apply: boolean): Promise<AddComponentResult> {
    return call<AddComponentResult>(session, 'addComponent', { path: project.path, id, ...(Object.keys(options).length ? { options } : {}), apply });
}

/** Build-queue work: Ctrl-C (or MCP cancellation) sends one `cancel{queue:'build'}`. */
export async function runTests(session: Session, project: ProjectStatus, filter?: string, timeoutSec?: number): Promise<TestResult> {
    if (session.signal.aborted) throw cancelled('测试已停止。');
    const stopEvents = watchProject(session, project.path);
    const stopInterrupt = session.onInterrupt(() => { void call(session, 'cancel', { queue: 'build', path: project.path }).catch(() => undefined); });
    try { return await call<TestResult>(session, 'test', { path: project.path, ...(filter ? { filter } : {}), ...(timeoutSec ? { timeoutSec } : {}) }); }
    finally { stopInterrupt(); stopEvents(); }
}

/* ---------- Non-halting observation ---------- */

/** `0x2000_0000`, `0x400`, `1024` → number; undefined when not an unsigned 32-bit integer. */
export function parseUnsigned(raw: string): number | undefined {
    const text = raw.replace(/_/g, '');
    const value = /^0x[0-9a-f]+$/i.test(text) ? parseInt(text.slice(2), 16) : /^\d+$/.test(text) ? Number(text) : NaN;
    return Number.isSafeInteger(value) && value <= 0xffff_ffff ? value : undefined;
}

export const MAX_EXPRESSIONS = 32;
export const MAX_MEMORY_READ = 4096;

/** Explicit expressions, else the manifest's `debug.watch`. */
export function watchExpressions(project: ProjectStatus, given: readonly string[], where = '在命令后写变量名'): string[] {
    const expressions = given.length ? [...given] : [...(project.manifest.debug?.watch ?? [])];
    if (!expressions.length) throw new CliError('usage', `缺少表达式。${where}（如 g_count、g_scale.raw），或在 nodu.json 的 debug.watch 中列出默认表达式。`);
    if (expressions.length > MAX_EXPRESSIONS) throw new CliError('usage', `一次最多 ${MAX_EXPRESSIONS} 个表达式，收到 ${expressions.length} 个。`);
    return expressions;
}

export function listSymbols(session: Session, project: ProjectStatus, query?: string, limit?: number): Promise<ListSymbolsResult> {
    return call<ListSymbolsResult>(session, 'listSymbols', { path: project.path, ...(query ? { query } : {}), ...(limit ? { limit } : {}) });
}

export function readMemory(session: Session, project: ProjectStatus, address: number, length: number, probe?: string): Promise<ReadMemoryResult> {
    return deviceCall<ReadMemoryResult>(session, 'readMemory', { path: project.path, address, length, ...(probe ? { probe } : {}) }, project);
}

export function readSymbols(session: Session, project: ProjectStatus, expressions: readonly string[], options: { probe?: string; verify?: boolean } = {}): Promise<ReadSymbolsResult> {
    return deviceCall<ReadSymbolsResult>(session, 'readSymbols',
        { path: project.path, expressions, ...(options.probe ? { probe: options.probe } : {}), ...(options.verify === false ? { verify: false } : {}) }, project);
}

export function writeSymbol(session: Session, project: ProjectStatus, expression: string, value: unknown, probe?: string): Promise<WriteSymbolResult> {
    return deviceCall<WriteSymbolResult>(session, 'writeSymbol', { path: project.path, expression, value, ...(probe ? { probe } : {}) }, project);
}

export interface FramebufferRequest { name?: string; symbol?: string; width?: number; height?: number; format?: FramebufferFormat; probe?: string }

/** A configured `debug.framebuffers` entry by name (or the only one), or an inline spec. */
export function framebufferArgs(project: ProjectStatus, request: FramebufferRequest): Record<string, unknown> {
    const probe = request.probe ? { probe: request.probe } : {};
    if (request.symbol) {
        if (!request.width || !request.height || !request.format) throw new CliError('usage', '直接指定显存变量时需要同时给出宽、高和格式。');
        return { path: project.path, ...(request.name ? { name: request.name } : {}), symbol: request.symbol, width: request.width, height: request.height, format: request.format, ...probe };
    }
    const configured = project.manifest.debug?.framebuffers ?? [];
    if (request.name) return { path: project.path, name: request.name, ...probe };
    if (configured.length === 1) return { path: project.path, name: configured[0].name, ...probe };
    throw new CliError('usage', configured.length
        ? `工程配置了 ${configured.length} 块显存，请指定名称：${configured.map(item => item.name).join('、')}`
        : '工程没有配置显存（nodu.json 的 debug.framebuffers）。直接读取时给出变量、宽、高和格式。');
}

export function readFramebuffer(session: Session, project: ProjectStatus, request: FramebufferRequest): Promise<FramebufferFrame> {
    return deviceCall<FramebufferFrame>(session, 'readFramebuffer', framebufferArgs(project, request), project);
}

/* ---------- AI bus & unified hardware debug snapshot ---------- */

export interface DebugSnapshotOptions { sourceSubdir?: string }

export function debugSnapshot(session: Session, project: ProjectStatus, options: DebugSnapshotOptions = {}): Promise<Record<string, unknown>> {
    return call<Record<string, unknown>>(session, 'aiDebugSnapshot', {
        path: project.path,
        ...(options.sourceSubdir ? { sourceSubdir: options.sourceSubdir } : {}),
    });
}

export function aiListTools(session: Session, allowDeviceWrite = false): Promise<Record<string, unknown>> {
    return call<Record<string, unknown>>(session, 'aiListTools', { allowDeviceWrite });
}
