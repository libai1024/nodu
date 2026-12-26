// SPDX-License-Identifier: MIT
// STM32 HAL service (docs/0.2.1/FUNCTIONAL-DESIGN.md §10). The Node backend
// relays whitelisted requests to the `nodu-embedded` sidecar and fans its
// events out to every connected frontend.
import type { BuildFilesStatus, FlashReserve, FontOutcome, FramebufferConfig, HookResult, SizeReport } from './nodu-observe';
export * from './nodu-observe';

export const NODU_EMBEDDED_PATH = '/services/nodu-embedded';
export const NoduEmbeddedService = Symbol('NoduEmbeddedService');

/** Sidecar methods the frontend may call; anything else is refused in Node. */
export const EMBEDDED_METHODS = [
    'workbench',
    'keilStatus', 'generateKeil', 'openKeil', 'selectProjectChip',
    'openBuildLocation', 'createWorkspace', 'createModule', 'readToolkitLicense', 'setProjectOptions',
    'exportProject', 'detectExternal', 'importExternal', 'acceptToolkit', 'clangd',
    'editorPulse', 'editorClose', 'takeMonitorControl', 'linkOpen', 'linkInbox', 'linkAcknowledge', 'linkResult', 'ping', 'catalog', 'checkToolkit', 'createProject', 'openProject', 'trustProject', 'setProjectOption',
    'configure', 'build', 'cancel', 'listProbes', 'listPorts', 'identify', 'flash', 'reset',
    'listBackups', 'restore', 'openMonitor', 'closeMonitor', 'writeMonitor', 'monitorStatus',
    'upgradeProject', 'sizeReport',
    'listSymbols', 'readMemory', 'readSymbols', 'writeSymbol', 'readFramebuffer',
    'observeOpen', 'observeUpdate', 'observeClose', 'observeStatus',
    'rttOpen', 'rttWrite', 'rttClose', 'rttStatus',
    'listComponents', 'addComponent', 'generateFonts', 'test',
    'cliStatus', 'cliInstall',
    'aiListTools', 'aiCallTool', 'aiDebugSnapshot', 'aiCheckProvider',
] as const;
export type EmbeddedMethod = typeof EMBEDDED_METHODS[number];

export interface EmbeddedClient {
    /** Sidecar events (`build.progress`, `flash.step`, `monitor.data`, …) and `service.state`. */
    onEvent(event: string, data: unknown): void;
}

/** A sidecar failure: Chinese `message`, stable `code`, optional tool output in `detail`. */
export interface EmbeddedFailure { message: string; code: string; detail?: unknown }

/** Explicit envelope: RPC errors would lose `code` and `detail` on the way to the browser. */
export type CallOutcome = { ok: true; result: unknown } | { ok: false; error: EmbeddedFailure };

export interface NoduEmbeddedService {
    call(method: EmbeddedMethod, args: Record<string, unknown>): Promise<CallOutcome>;
    /** Home directory, used as the default location for new projects. */
    homeDirectory(): Promise<string>;

}

export interface Diagnostic {
    source: 'compiler' | 'linker' | 'cmake' | 'hook' | 'font';
    severity: 'error' | 'warning';
    file?: string | null;
    absolute?: string;
    line?: number;
    column?: number;
    message: string;
    flag?: string | null;
    inSdk?: boolean;
    notes?: { file: string; line: number; column: number; message: string }[];
    explanation?: { rule: string; title: string; explain: string; fix: string };
    /** Hook diagnostics: hook name and output tail. */
    hook?: string;
    output?: string;
    /** Font diagnostics: font name and warning code (`missingGlyphs`, …). */
    font?: string;
    code?: string;
}

/** `FLASH` carries `total` (chip Flash) and `reserved`; `size` is the usable part and the `percent` base. */
export interface Capacity { [region: string]: { used: number; size: number; percent: number; total?: number; reserved?: number } }

export interface EraseInfo { label: string; reserved?: number; reservedStart?: string; reservedLabel?: string }

export interface BuildResult {
    receipt?: import('./nodu-records').BuildReceipt;
    ok: boolean;
    buildId: string;
    stale?: boolean;
    phase?: string;
    diagnostics: Diagnostic[];
    errors: number;
    warnings: number;
    capacity?: Capacity;
    artifact?: { bundleSha256: string; binaryBytes: number; erase: EraseInfo; reserve?: FlashReserve };
    ms: number;
    keil?: { compatibility: 'passed'; compilation: 'passed' | 'unavailable'; targets: { name: string; warnings: number; log: string }[] };
    output?: string;
    /** preBuild hooks in run order (empty when none ran). */
    hooks?: HookResult[];
    /** Generated font tables (preparation phase, after hooks). */
    fonts?: FontOutcome[];
    /** Attached at ≥ 80 % Flash or when requested with `size: true` (top 5). */
    size?: SizeReport;
    sizeError?: { code: string; message: string };
    /** The preparation phase ran in `configure {prepare}` and was skipped here. */
    prepared?: boolean;
    /** Failure code of a hook or font phase (`hookFailed`, `hookTimeout`, `fontNotFound`, …). */
    code?: string;
    message?: string;
}

/** `build` arguments beyond `path`. */
export interface BuildArgs { path: string; clean?: boolean; size?: boolean; prepared?: boolean; expectedInputDigest?: string; hostPath?: string }
/** `configure` arguments; `prepare` runs hooks and fonts first (contracts §2). */
export interface ConfigureArgs { path: string; force?: boolean; invalidateCurrent?: boolean; prepare?: boolean; clean?: boolean; hostPath?: string }
export interface ConfigureResult {
    ok: boolean;
    ran: boolean;
    compileCommands?: string;
    inputDigest?: string;
    diagnostics: Diagnostic[];
    hooks?: HookResult[];
    fonts?: FontOutcome[];
    phase?: 'hook' | 'font';
    code?: string;
    message?: string;
    output?: string;
}
/** `build.hook` event; `build.output` lines of a hook carry `hook`. */
export interface BuildOutputEvent { buildId: string; line: string; hook?: string }

export interface ChipIdentity {
    method: 'stlink' | 'uart';
    deviceId: number;
    deviceIdHex: string;
    flashKiB: number | null;
    uid: string | null;
    readProtected: boolean | null;
    voltage?: number | null;
    probe?: string | null;
    /** Mismatch explanation, or null when the chip matches the project. */
    matches?: string | null;
    deviceName?: string;
    hasBackup?: boolean;
}

export interface FlashResult {
    operation?: import('./nodu-records').DeviceOperation;
    autoBoot?: boolean;
    ok: true;
    runId: string;
    method: 'stlink' | 'uart';
    identity: ChipIdentity;
    backup: BackupRecord | null;
    erase: EraseInfo;
    bytes: number;
    readbackSha256: string;
    running: boolean | null;
    needsBootRestore: boolean;
    ms: number;
}

export interface BackupRecord {
    id: string;
    createdAt: string;
    deviceId: number;
    deviceName: string;
    uid: string;
    flashKiB: number;
    bytes: number;
    sha256: string;
    method: string;
    firstBackup?: boolean;
    factory: boolean; // Legacy storage flag; UI calls this a first backup, never factory firmware.
}

export interface ProbeInfo { id?: string; location?: string; vid: number; pid: number; model: string; serial: string; product: string; driver: 'ok' | 'missing' }
export interface PortInfo { path: string; description: string; vid?: number; pid?: number; serial_number?: string; stlinkVcp?: boolean }

export interface ProjectStatus {
    path: string;
    name: string;
    manifest: ProjectManifest;
    chip: { id: string; name: string; core: string; family: string; series: string; flash: { size: number; eraseUnit: string; base?: number; pageSize?: number; sectors?: number[] }; ram: { size: number }; sdk: { dir: string; version: string } };
    board: { id: string; name: string; clock?: { sysclk?: number; source?: string; note?: string; verified?: string | null }; boot?: { note?: string; boot0?: string; verified?: string | null }; debugUart?: { instance: string; tx: string; rx: string; via: string; note?: string }; sources?: { title?: string; url?: string; checked?: string }[] };
    preset: BuildPreset | string;
    flashMethod: 'stlink' | 'uart';
    trusted: boolean;
    lockedToolkitVersion?: string | null;
    currentBuild: { receipt?: import('./nodu-records').BuildReceipt; bundle: string; binaryBytes: number; capacity?: Capacity } | null;
    buildStale: boolean;
    inputDigest?: string | null;
    toolkit: { ok: boolean; version?: string; root?: string; code?: string; message?: string };
    /** Build-file version and upgrade state (contracts §2). */
    buildFiles?: BuildFilesStatus;
    /** Flash tail reserve, or null when none is configured. */
    reserve?: FlashReserve | null;
    /** Why the manifest cannot build now (`badManifest`, `buildFilesOutdated`), or null. */
    manifestError?: { code: string; message: string } | null;
}

export const BUILD_PRESETS = ['debug', 'size-debug', 'release'] as const;
export type BuildPreset = typeof BUILD_PRESETS[number];

export interface LibraryItem {
    path: string;
    sources?: string[];
    exclude?: string[];
    includeDirs?: string[];
    defines?: string[];
    warnings?: 'off' | 'on';
    optimize?: 'default' | 's' | '2' | 'g';
}
export interface LibrariesConfig { scan?: string[]; items?: LibraryItem[] }
export interface HookConfig { name: string; run: string[]; inputs?: string[]; outputs?: string[]; timeoutSec?: number }
export interface FontConfig {
    name: string;
    font: string;
    scan: string[];
    exclude?: string[];
    extra?: string;
    output: string;
    symbol: string;
    layout?: 'rows-msb' | 'rows-lsb' | 'columns-lsb' | 'ssd1306' | 'columns-msb';
    ascii?: boolean;
    header?: boolean;
}

/** `nodu.json` as the UI and CLI read it (contracts §1). Unknown fields are preserved by the sidecar. */
export interface ProjectManifest {
    schema?: number;
    keil?: { autoSync?: boolean };
    target: { mcu: string; board: string; vendor?: 'st' | 'compatible' };
    flash?: { autoBoot?: { enabled: boolean; confirmed: boolean; boot0HighDtr: boolean; resetActiveRts: boolean }; method?: string; port?: string | null; reserveTailKiB?: number };
    monitor?: { baud?: number; encoding?: string };
    build?: {
        preset?: string; printfFloat?: boolean; sourceOnly?: boolean; clockHz?: number; external?: boolean; adapter?: string;
        includeDirs?: string[]; libraries?: LibrariesConfig; hooks?: { preBuild?: HookConfig[] };
    };
    debug?: { watch?: string[]; framebuffers?: FramebufferConfig[] };
    fonts?: FontConfig[];
}

/** `setProjectOptions.options`: v2 fields replace the whole value; `null` removes it. */
export interface ProjectOptions {
    preset?: BuildPreset;
    printfFloat?: boolean;
    chipVendor?: 'st' | 'compatible';
    keilAutoSync?: boolean;
    autoBoot?: unknown;
    reserveTailKiB?: number | null;
    libraries?: LibrariesConfig | null;
    includeDirs?: string[] | null;
    hooks?: { preBuild?: HookConfig[] } | HookConfig[] | null;
    watch?: string[] | null;
    framebuffers?: FramebufferConfig[] | null;
    fonts?: FontConfig[] | null;
}

export interface CatalogTemplate { id: string; name: string; description: string; available: boolean; needsInput: string[]; reason: string | null }
export interface CatalogBoard {
    id: string; version: number; reference: string; name: string; description: string;
    mcu: string; chipName: string; core: string; flashKiB: number; ramKiB: number; gpioPorts: string;
    debugUart: { instance: string; tx: string; rx: string; via: string; note?: string } | null;
    led: { pin: string } | null;
    templates: CatalogTemplate[];
}

/** Manual connection state. A disconnected session never reopens itself. */
export interface MonitorSnapshot {
    open: boolean;
    state: 'closed' | 'connecting' | 'open' | 'disconnected' | 'lent' | 'suspended';
    /** Serial path, or `rtt:<channel>` for an RTT source. */
    port: string;
    baud: number;
    session?: string;
    owner?: string;
    message?: string;
}
/** `port` tells serial (`/dev/cu.…`, `COM3`) and RTT (`rtt:0`) sources apart; `session` identifies the connection. */
export interface MonitorData { port: string; session: string; sessionId?: string; data: string }
/** New backends include the exact encoded wire bytes for TX display. */
export interface MonitorWriteResult { sent: number; data?: string }

export type { BoardOperation, PreparedImage, CoreInfo } from '../../resources/embedded-core/protocol.js';
