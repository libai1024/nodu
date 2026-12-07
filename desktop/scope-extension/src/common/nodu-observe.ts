// SPDX-License-Identifier: MIT
// Wire types of the field-feedback sidecar methods (contracts §3.1–§3.3): size
// reports, build-file upgrades, non-halting observation, RTT, components, fonts
// and host tests. Shared by the backend, the CLI and the workbench UI.

/* ---------- Size report (`sizeReport`, `build.size`) ---------- */

export interface RegionUsage { used: number; size: number; percent: number }
/** `size` is what the program may use (chip Flash minus the reserved tail); `percent` uses `size`. */
export interface FlashUsage extends RegionUsage { total: number; reserved: number }
export interface SizeSection { name: string; bytes: number; address: string; region: string; flash: number; ram: number; loadRegion?: string }
export interface SizeSymbol {
    name: string; bytes: number; section: string; file: string | null; address: string;
    region: 'FLASH' | 'RAM' | 'FLASH+RAM'; aliases: string[];
}
export interface SizeFile { file: string; flash: number; ram: number; library: string }
export type SizeGroupKind = 'project' | 'hal' | 'library' | 'toolchain' | 'linker' | 'target' | 'other';
export interface SizeLibrary { name: string; kind: SizeGroupKind; flash: number; ram: number; path?: string }
export interface SizeReport {
    flash: FlashUsage;
    ram: RegionUsage;
    accounted: { flash: number; ram: number };
    padding: { flash: number; ram: number };
    sections: SizeSection[];
    topSymbols: SizeSymbol[];
    topFiles: SizeFile[];
    libraries: SizeLibrary[];
}
export interface SizeReportArgs { path: string; top?: number; bundle?: string }

/* ---------- Build files (`openProject.buildFiles`, `upgradeProject`) ---------- */

export interface BuildFilesStatus {
    version: number;
    latest: number;
    upgradable: boolean;
    /** Build files the user changed; an upgrade keeps them and writes a proposal. */
    modified: string[];
    /** v2 manifest features the current build files do not support. */
    outdated: string[];
    /** Why this project cannot be upgraded (external, source-only, adapter projects). */
    reason?: string;
}
export type UpgradeAction = 'replace' | 'create' | 'current' | 'keepModified';
export interface UpgradeResult {
    from: number;
    to: number;
    version?: number;
    applied: boolean;
    files: { path: string; action: UpgradeAction; proposal?: string }[];
    notes: string[];
}

/** `openProject.reserve`: Flash tail kept out of builds and downloads. */
export interface FlashReserve { bytes: number; start: number; startHex: string }

/* ---------- Build hooks (`build.hooks`, `build.hook` event) ---------- */

export interface HookResult { name: string; program?: string; ok: boolean; ms: number; code?: string; missingOutputs?: string[] }
export interface BuildHookEvent { buildId: string; name: string; program?: string; state: 'started' | 'done' | 'failed'; ms?: number; output?: string }

/* ---------- Observation (contracts §3.2) ---------- */

export const FRAMEBUFFER_FORMATS = ['ssd1306', 'ssd1306-col', 'mono-hmsb', 'rgb565', 'rgb565-be'] as const;
export type FramebufferFormat = typeof FRAMEBUFFER_FORMATS[number];

/** `nodu.json` → `debug.framebuffers[]`. */
export interface FramebufferConfig { name: string; symbol: string; width: number; height: number; format: FramebufferFormat }

/** Decoded target value: numbers (64-bit beyond ±2^53 as decimal strings; NaN/Infinity as strings), booleans, pointers as `"0x…"`. */
export type WatchValue =
    | number | string | boolean | null
    | { enum: string | null; value: number | string }
    | WatchValue[]
    | { [member: string]: WatchValue };

export interface ObserveError { code: string; message: string }

export interface SymbolRow {
    name: string;
    /** Unambiguous expression for this symbol (`main.c::s_count`). */
    expression: string;
    address: number;
    size: number | null;
    type: string | null;
    file: string | null;
    section: string | null;
}
export interface ListSymbolsArgs { path: string; query?: string; limit?: number }
export interface ListSymbolsResult { bundle: string; symbols: SymbolRow[] }

export interface ReadMemoryArgs { path: string; address: number | string; length: number; probe?: string }
export interface ReadMemoryResult { address: number; data: string; halted: false }

export interface ValueRow {
    expression: string;
    address: number | null;
    size: number | null;
    type: string | null;
    value: WatchValue;
    /** Text before the first NUL of a top-level `char[]`. */
    text?: string;
    error?: ObserveError;
}
/** `true` Flash matches the current build, `false` it differs (values still returned), `null` not compared. */
export type Verified = boolean | null;
export interface ReadSymbolsArgs { path: string; expressions: string[]; probe?: string; verify?: boolean }
export interface ReadSymbolsResult { bundle: string; verified: Verified; values: ValueRow[]; warning?: string }

export interface WriteSymbolArgs { path: string; expression: string; value: unknown; probe?: string }
export interface WriteSymbolResult { expression: string; address: number; previous: WatchValue; written: WatchValue }

export type ReadFramebufferArgs =
    | { path: string; name: string; probe?: string }
    | { path: string; symbol: string; width: number; height: number; format: FramebufferFormat; probe?: string };
export interface FramebufferFrame { name: string; width: number; height: number; format: FramebufferFormat; address: number; png: string; sha256: string }

export type ObserveState = 'running' | 'suspended' | 'closed';
export interface ObserveRttOptions { channel?: number }
export interface ObserveOpenArgs {
    path: string;
    probe?: string;
    /** Defaults to `debug.watch` of the manifest. At most 32. */
    expressions?: string[];
    /** Names from `debug.framebuffers`, or inline specs. Defaults to every `debug.framebuffers` entry. */
    framebuffers?: (string | FramebufferConfig)[];
    /** Expression sampling period, ≥ 100; default 500. */
    intervalMs?: number;
    /** Framebuffer sampling period, ≥ 200; default 1000. */
    frameIntervalMs?: number;
    /** Also open RTT on the same OpenOCD connection (same as a later `rttOpen`). */
    rtt?: boolean | ObserveRttOptions;
    /** `false` skips the Flash comparison. */
    verify?: boolean;
    /** Join the running watch of this board without changing what it samples. */
    attach?: boolean;
}
export interface ObserveUpdateArgs { session: string; expressions?: string[]; framebuffers?: (string | FramebufferConfig)[]; intervalMs?: number; frameIntervalMs?: number }
export interface ObserveSnapshot {
    session: string;
    state: ObserveState;
    path: string;
    bundle: string;
    probe: string;
    expressions: string[];
    framebuffers: string[];
    intervalMs: number;
    frameIntervalMs: number;
    verified: Verified;
    rtt: MonitorRttSnapshot | null;
    reason?: string;
    /** Set when `verified` is false: the board runs other firmware than the current build. */
    warning?: string;
    /** Another client already had this session open; the shared service added this one as a subscriber. */
    shared?: boolean;
}
export interface ObserveClosed { session: string; state: 'closed' | 'running'; reason?: string; shared?: boolean }
/** `observeStatus`: the live session of this service, if any. */
export type ObserveStatusResult = ObserveSnapshot | { session: null; state: 'closed' };

/** `observe.data`: one sample of every expression. `t` is milliseconds since the session opened. */
export interface ObserveDataEvent { session: string; seq: number; t: number; values: ValueRow[] }
/** `observe.frame`: emitted only when the picture (`sha256`) or the error changed; with `error`, `png` and `sha256` are empty. */
export interface ObserveFrameEvent { session: string; name: string; width: number; height: number; format: FramebufferFormat; png: string; sha256: string; address?: number; error?: ObserveError }
export interface ObserveStateEvent { session: string; state: ObserveState; reason?: string; code?: string }

/* ---------- RTT as a monitor source ---------- */

/** RTT ports are named `rtt:<channel>`; serial ports never start with `rtt:`. */
export const RTT_PORT_PREFIX = 'rtt:';
export const isRttPort = (port: string | undefined): boolean => typeof port === 'string' && port.startsWith(RTT_PORT_PREFIX);

export interface RttOpenArgs { path: string; probe?: string; channel?: number }
/** `data` is base64 bytes; `text` is encoded with `encoding` (default UTF-8) like `writeMonitor`. */
export interface RttWriteArgs { session?: string; data?: string; text?: string; encoding?: 'utf-8' | 'gbk' }
export interface RttWriteResult { session: string; sent: number; data?: string }
export interface MonitorRttSnapshot {
    open: boolean;
    state: 'closed' | 'connecting' | 'open' | 'suspended' | 'disconnected';
    /** `rtt:<channel>`. */
    port: string;
    channel: number;
    /** RTT session id; `monitor.data` / `monitor.state` events for RTT carry it as `session` and `sessionId`. */
    session: string | null;
    sessionId?: string | null;
    path?: string;
    channels?: { up: RttChannelRow[]; down: RttChannelRow[] };
    message?: string;
}
export interface RttChannelRow { index: number; name: string; size: number; flags: number }

/* ---------- Components (contracts §3.3) ---------- */

export type ComponentOptionType = 'integer' | 'boolean' | 'enum';
export interface ComponentOption {
    id: string;
    label: string;
    description?: string;
    type: ComponentOptionType;
    default: number | boolean | string;
    min?: number;
    max?: number;
    values?: { value: string; label: string; requires?: string[] }[];
}
export interface ComponentInfo {
    id: string;
    version: number;
    name: string;
    description: string;
    installed: boolean;
    /** Installed version from `nodu.lock.json`, when installed. */
    installedVersion?: number;
    /** Any recorded component file differs from what was written. */
    modified: boolean;
    /** The chip family is supported. */
    available: boolean;
    reason?: string;
    requires: string[];
    options: ComponentOption[];
    notes: string[];
}
export interface ListComponentsResult { components: ComponentInfo[] }
export type ComponentFileAction = 'create' | 'replace' | 'current' | 'keepModified' | 'edit' | 'manual';
export interface ComponentFile { path: string; action: ComponentFileAction; component?: string; proposal?: string; note?: string }
export interface AddComponentArgs { path: string; id: string; options?: Record<string, number | boolean | string>; apply: boolean }
export interface AddComponentResult {
    id: string;
    version: number;
    files: ComponentFile[];
    applied: boolean;
    options: Record<string, number | boolean | string>;
    notes: string[];
}

/* ---------- Fonts ---------- */

export type FontWarningCode = 'missingGlyphs' | 'glyphClipped' | 'nonUtf8Source' | 'sourceSkipped' | 'noSourceFiles';
export interface FontWarning { code: FontWarningCode | string; message: string; file?: string; chars?: string[] }
export interface FontOutcome { name: string; glyphs: number; bytes: number; output: string; header?: string | null; changed: boolean; warnings: FontWarning[] }
export interface GenerateFontsResult { fonts: FontOutcome[] }

/* ---------- Host tests ---------- */

export interface TestCase { name: string; ok: boolean; ms: number; output: string; failures?: { file: string; line: number; message: string }[]; crashed?: boolean }
export interface TestArgs { path: string; filter?: string }
export interface TestResult {
    ok: boolean;
    total: number;
    passed: number;
    failed: number;
    cases: TestCase[];
    /** Sanitizers the test build actually used (`address`, `undefined`; empty = none). */
    sanitizers: string[];
    /** Why tests could not run (no `tests/`, no host compiler). `ok` is false. */
    unavailable?: { code: 'noTests' | 'noHostCompiler' | 'configureFailed' | string; message: string };
    notices?: string[];
    ms: number;
    /** Where a run without a complete result stopped (`build`: compile error; `run`: crash or bad arguments). */
    phase?: 'build' | 'run';
    message?: string;
    exitCode?: number | null;
    output?: string;
}
/** `test.output`: one line of configure, build or test output. */
export interface TestOutputEvent { testId: string; path: string; phase: 'configure' | 'build' | 'run'; line: string }

/* ---------- PATH install (backend `cliStatus` / `cliInstall`) ---------- */

export type { CliShimStatus, CliShimInstallResult } from '../node/cli/install';
