// SPDX-License-Identifier: MIT
// Non-halting observation over SWD (contracts §3.2): a value tree sampled by the sidecar,
// framebuffer mirrors and a guarded RAM write. The pane owns at most one observation
// session and closes it when it unmounts, so the halting debugger never meets `debugBusy`
// from a session nobody is looking at.
import * as React from '@theia/core/shared/react';
import type {
    EmbeddedMethod, FramebufferFrame, ObserveDataEvent, ObserveFrameEvent, ObserveSnapshot, ObserveStateEvent, ObserveStatusResult,
    ProjectStatus, SymbolRow, ValueRow, Verified, WatchValue, WriteSymbolResult
} from '../common/nodu-embedded-protocol';
import { NoduSelect } from './nodu-select';

export interface ObserveHost {
    call<T>(method: EmbeddedMethod, args: Record<string, unknown>): Promise<T>;
    /** Sidecar events of every session; the pane filters by its own session id. */
    subscribe(listener: (event: string, data: unknown) => void): { dispose(): void };
    /** ST-LINK chosen in the device popover; empty selects automatically. */
    probe(): string;
    confirm(title: string, message: string, ok: string): Promise<boolean>;
    savePng(fileName: string, png: string): Promise<void>;
    /** Store the list as `debug.watch` and refresh the project. */
    saveWatch(expressions: string[]): Promise<void>;
}

export const OBSERVE_INTERVALS = [100, 200, 500, 1000, 2000] as const;
export const MAX_EXPRESSIONS = 32;
const MAX_CHILDREN = 128;

type Phase = 'idle' | 'connecting' | 'running' | 'suspended';

/* ---------- value formatting (pure, unit tested) ---------- */

const isRecord = (value: WatchValue | undefined): value is { [member: string]: WatchValue } =>
    !!value && typeof value === 'object' && !Array.isArray(value);
const isEnum = (value: WatchValue | undefined): value is { enum: string | null; value: number | string } =>
    isRecord(value) && 'enum' in value && 'value' in value && Object.keys(value).length === 2;

function number(value: number, hex: boolean): string {
    if (Number.isInteger(value)) { return hex ? (value < 0 ? '-0x' + (-value).toString(16).toUpperCase() : '0x' + value.toString(16).toUpperCase()) : String(value); }
    return String(Number(value.toPrecision(7)));
}

/** One-line text of a decoded value; containers show their size. */
export function formatWatch(value: WatchValue | undefined, hex = false, text?: string): string {
    if (value === undefined) { return '—'; }
    if (value === null) { return 'null'; }
    if (typeof value === 'number') { return number(value, hex); }
    if (typeof value === 'boolean') { return value ? 'true' : 'false'; }
    if (typeof value === 'string') { return hex && /^-?\d+$/.test(value) ? (BigInt(value) < 0n ? '-0x' + (-BigInt(value)).toString(16).toUpperCase() : '0x' + BigInt(value).toString(16).toUpperCase()) : value; }
    if (Array.isArray(value)) { return text !== undefined ? `${JSON.stringify(text)} [${value.length}]` : `[${value.length}]`; }
    if (isEnum(value)) { return value.enum ? `${value.enum} (${formatWatch(value.value, hex)})` : formatWatch(value.value, hex); }
    return `{${Object.keys(value).length}}`;
}

/** Members of a struct, union or array; scalars and enums have none. */
export function watchChildren(value: WatchValue | undefined): [string, WatchValue][] {
    if (Array.isArray(value)) { return value.map((item, index) => [`[${index}]`, item]); }
    if (isRecord(value) && !isEnum(value)) { return Object.entries(value); }
    return [];
}

/** Paths whose leaf text differs between two samples (`expr`, `expr.member`, `expr[2]`). */
export function changedPaths(previous: ReadonlyMap<string, WatchValue>, next: readonly ValueRow[]): Set<string> {
    const out = new Set<string>();
    const walk = (path: string, before: WatchValue | undefined, after: WatchValue): void => {
        const kids = watchChildren(after);
        if (!kids.length) { if (before !== undefined && JSON.stringify(before) !== JSON.stringify(after)) { out.add(path); } return; }
        const old = new Map(watchChildren(before));
        for (const [key, child] of kids) { walk(key.startsWith('[') ? path + key : `${path}.${key}`, old.get(key), child); }
    };
    for (const row of next) { if (!row.error) { walk(row.expression, previous.get(row.expression), row.value); } }
    return out;
}

/** Text typed for a write: booleans, decimal and hex integers, floats; anything else is an enum name. */
export function parseWriteValue(text: string): number | boolean | string {
    const value = text.trim();
    if (value === 'true' || value === 'false') { return value === 'true'; }
    if (/^[-+]?0x[0-9a-f]+$/i.test(value)) {
        const negative = value.startsWith('-'), parsed = BigInt(value.replace(/^[-+]/, ''));
        const signed = negative ? -parsed : parsed;
        return signed <= BigInt(Number.MAX_SAFE_INTEGER) && signed >= BigInt(Number.MIN_SAFE_INTEGER) ? Number(signed) : signed.toString();
    }
    if (/^[-+]?\d+$/.test(value)) { return Number.isSafeInteger(Number(value)) ? Number(value) : BigInt(value).toString(); }
    if (/^[-+]?(?:\d+\.\d*|\.\d+|\d+)(?:e[-+]?\d+)?$/i.test(value)) { return Number(value); }
    return value;
}

/* ---------- view ---------- */

const STATE_TEXT: Record<Phase, string> = { idle: '未开始', connecting: '正在连接', running: '观测中', suspended: '已暂停' };

function VerifiedBadge({ verified }: { verified: Verified }): React.ReactElement {
    if (verified === true) { return <span className="nodu-observe-verified nodu-c-ok-text"><i className="codicon codicon-pass" aria-hidden="true"/>与当前构建一致</span>; }
    if (verified === false) { return <span className="nodu-observe-verified nodu-observe-warn" role="alert"><i className="codicon codicon-warning" aria-hidden="true"/>板上程序与当前构建不一致</span>; }
    return <span className="nodu-observe-verified nodu-c-muted">程序未核对</span>;
}

interface NodeProps {
    path: string; label: string; value: WatchValue | undefined; text?: string; type?: string | null; error?: string;
    depth: number; hex: boolean; changed: ReadonlySet<string>; expanded: ReadonlySet<string>;
    toggle(path: string): void; remove?(): void;
}

function WatchNode(props: NodeProps): React.ReactElement {
    const { path, label, value, depth } = props;
    const kids = props.error ? [] : watchChildren(value);
    const open = props.expanded.has(path);
    const shown = open ? kids.slice(0, MAX_CHILDREN) : [];
    return <li className="nodu-observe-node">
        <div className="nodu-observe-row" style={{ paddingLeft: depth * 16 }}>
            {kids.length ? <button className="nodu-observe-twisty" aria-expanded={open} aria-label={`${open ? '收起' : '展开'} ${path}`} onClick={() => props.toggle(path)}>
                <i className={`codicon codicon-chevron-${open ? 'down' : 'right'}`} aria-hidden="true"/></button> : <span className="nodu-observe-twisty" aria-hidden="true"/>}
            <code className="nodu-observe-name">{label}</code>
            <span className={`nodu-observe-value${props.error ? ' nodu-observe-error' : props.changed.has(path) ? ' nodu-observe-changed' : ''}`}>{props.error ?? formatWatch(value, props.hex, props.text)}</span>
            {props.type && <span className="nodu-observe-type">{props.type}</span>}
            {props.remove && <button className="nodu-observe-remove" aria-label={`移除 ${path}`} title="移除" onClick={props.remove}><i className="codicon codicon-close" aria-hidden="true"/></button>}
        </div>
        {shown.length > 0 && <ul>
            {shown.map(([key, child]) => <WatchNode key={key} {...props} remove={undefined} type={undefined} text={undefined} error={undefined}
                path={key.startsWith('[') ? path + key : `${path}.${key}`} label={key} value={child} depth={depth + 1}/>)}
            {kids.length > shown.length && <li className="nodu-observe-more" style={{ paddingLeft: (depth + 1) * 16 + 22 }}>另有 {kids.length - shown.length} 项</li>}
        </ul>}
    </li>;
}

export interface ObservePaneProps { project: ProjectStatus; host: ObserveHost }

export function ObservePane({ project, host }: ObservePaneProps): React.ReactElement {
    const watchDefaults = project.manifest.debug?.watch ?? [];
    const framebuffers = project.manifest.debug?.framebuffers ?? [];
    const [expressions, setExpressions] = React.useState<string[]>(() => [...watchDefaults]);
    const [draft, setDraft] = React.useState('');
    const [interval, setIntervalMs] = React.useState(500);
    const [phase, setPhase] = React.useState<Phase>('idle');
    const [reason, setReason] = React.useState('');
    const [verified, setVerified] = React.useState<Verified>(null);
    const [values, setValues] = React.useState<ValueRow[]>([]);
    const [changed, setChanged] = React.useState<ReadonlySet<string>>(new Set());
    const [expanded, setExpanded] = React.useState<ReadonlySet<string>>(new Set());
    const [frames, setFrames] = React.useState<Record<string, ObserveFrameEvent | FramebufferFrame>>({});
    const [zoom, setZoom] = React.useState(3);
    const [hex, setHex] = React.useState(false);
    const [symbols, setSymbols] = React.useState<SymbolRow[]>([]);
    const [error, setError] = React.useState('');
    /** Another client observes this board: joining keeps its expressions. */
    const [joinable, setJoinable] = React.useState(false);
    const [busy, setBusy] = React.useState(false);
    const [writeTarget, setWriteTarget] = React.useState('');
    const [writeValue, setWriteValue] = React.useState('');
    const [writeResult, setWriteResult] = React.useState('');
    const session = React.useRef<string | null>(null);
    const opening = React.useRef<{ event: string; data: unknown }[] | undefined>(undefined);
    const latest = React.useRef(new Map<string, WatchValue>());
    const mounted = React.useRef(true);
    const pending = React.useRef(false);
    /** Stop pressed while connecting: the session that opens is closed at once. */
    const abandoned = React.useRef(false);

    const accept = (event: string, data: unknown): void => {
        const d = (data ?? {}) as { session?: string };
        if (!session.current || d.session !== session.current) { if (opening.current) { opening.current.push({ event, data }); } return; }
        if (event === 'observe.data') {
            const sample = data as ObserveDataEvent;
            setChanged(changedPaths(latest.current, sample.values));
            latest.current = new Map(sample.values.map(row => [row.expression, row.value]));
            setValues(sample.values);
        } else if (event === 'observe.frame') {
            const frame = data as ObserveFrameEvent;
            setFrames(previous => ({ ...previous, [frame.name]: frame }));
        } else if (event === 'observe.state') {
            const state = data as ObserveStateEvent;
            setReason(state.reason ?? '');
            if (state.state === 'closed') { session.current = null; setPhase('idle'); }
            else { setPhase(state.state === 'suspended' ? 'suspended' : 'running'); }
        }
    };
    const acceptRef = React.useRef(accept);
    acceptRef.current = accept;

    const adopt = (snapshot: ObserveSnapshot): void => {
        session.current = snapshot.session;
        setPhase(snapshot.state === 'suspended' ? 'suspended' : snapshot.state === 'closed' ? 'idle' : 'running');
        setVerified(snapshot.verified ?? null); setReason(snapshot.reason ?? '');
        if (snapshot.expressions?.length) { setExpressions(snapshot.expressions); }
        if (snapshot.intervalMs) { setIntervalMs(snapshot.intervalMs); }
    };

    React.useEffect(() => {
        mounted.current = true;
        const subscription = host.subscribe((event, data) => { if (mounted.current && event.startsWith('observe.')) { acceptRef.current(event, data); } });
        // A running session (another window, the CLI) is joined so its samples reach this pane.
        void host.call<ObserveStatusResult>('observeStatus', {}).then(async status => {
            if (!mounted.current || !status.session || (status as ObserveSnapshot).path !== project.path || session.current) { return; }
            const joined = await host.call<ObserveSnapshot>('observeOpen', { path: project.path, attach: true }).catch(() => undefined);
            if (!mounted.current) { if (joined?.session) { void host.call('observeClose', { session: joined.session }).catch(() => undefined); } return; }
            adopt(joined?.session ? joined : status as ObserveSnapshot);
        }).catch(() => undefined);
        return () => {
            mounted.current = false; subscription.dispose();
            if (session.current) { void host.call('observeClose', { session: session.current }).catch(() => undefined); session.current = null; }
        };
    }, [project.path]);

    React.useEffect(() => {
        const query = draft.trim();
        if (!query || !project.currentBuild) { setSymbols([]); return undefined; }
        const timer = setTimeout(() => {
            void host.call<{ symbols: SymbolRow[] }>('listSymbols', { path: project.path, query, limit: 30 })
                .then(result => { if (mounted.current) { setSymbols(result.symbols); } }).catch(() => undefined);
        }, 250);
        return () => clearTimeout(timer);
    }, [draft]);

    const run = async (task: () => Promise<void>): Promise<void> => {
        if (pending.current) { return; }
        pending.current = true; setBusy(true); setError('');
        try { await task(); } catch (e) { if (mounted.current) { setError(e instanceof Error ? e.message : String(e)); } }
        finally { pending.current = false; if (mounted.current) { setBusy(false); } }
    };
    const update = async (args: Record<string, unknown>): Promise<void> => {
        if (session.current) { await host.call('observeUpdate', { session: session.current, ...args }); }
    };

    const start = (attach = false): Promise<void> => run(async () => {
        opening.current = []; abandoned.current = false; setJoinable(false);
        setPhase('connecting'); setReason(''); setValues([]); setChanged(new Set()); latest.current = new Map();
        try {
            const snapshot = await host.call<ObserveSnapshot>('observeOpen', attach ? { path: project.path, attach: true } : { path: project.path, probe: host.probe() || undefined,
                expressions, intervalMs: interval, framebuffers: framebuffers.map(fb => fb.name) });
            if (!mounted.current || abandoned.current) { void host.call('observeClose', { session: snapshot.session }).catch(() => undefined); return; }
            adopt({ ...snapshot, state: snapshot.state ?? 'running' });
            for (const early of opening.current) { accept(early.event, early.data); }
        } catch (e) { setPhase('idle'); setJoinable((e as { code?: string }).code === 'observeBusy'); throw e; }
        finally { opening.current = undefined; }
    });
    const stop = (): Promise<void> => {
        if (phase === 'connecting') { abandoned.current = true; setPhase('idle'); setReason(''); return Promise.resolve(); }
        return run(async () => { await close(); });
    };
    const close = async (): Promise<void> => {
        const id = session.current;
        session.current = null; setPhase('idle'); setReason('');
        if (id) { await host.call('observeClose', { session: id }); }
    };

    const add = (event?: React.FormEvent): void => {
        event?.preventDefault();
        const expression = draft.trim();
        if (!expression || expressions.includes(expression) || expressions.length >= MAX_EXPRESSIONS) { return; }
        const next = [...expressions, expression];
        setExpressions(next); setDraft('');
        void run(() => update({ expressions: next }));
    };
    const remove = (expression: string): void => {
        const next = expressions.filter(item => item !== expression);
        setExpressions(next);
        setValues(rows => rows.filter(row => row.expression !== expression));
        void run(() => update({ expressions: next }));
    };
    const toggle = (path: string): void => setExpanded(previous => {
        const next = new Set(previous);
        if (!next.delete(path)) { next.add(path); }
        return next;
    });

    const write = (event: React.FormEvent): void => {
        event.preventDefault();
        const expression = writeTarget.trim(), text = writeValue.trim();
        if (!expression || !text) { return; }
        void run(async () => {
            setWriteResult('');
            const current = values.find(row => row.expression === expression);
            const now = current ? formatWatch(current.value, hex, current.text) : '当前值';
            if (!await host.confirm('修改运行中的变量', `把 ${expression} 从 ${now} 改为 ${text}。\n程序不停止，立即读到新值。`, '写入')) { return; }
            const result = await host.call<WriteSymbolResult>('writeSymbol', { path: project.path, expression, value: parseWriteValue(text), probe: host.probe() || undefined });
            if (mounted.current) { setWriteResult(`已写入 ${result.expression}：${formatWatch(result.previous, hex)} → ${formatWatch(result.written, hex)}`); setWriteValue(''); }
        });
    };

    const snapshot = (name: string): Promise<void> => run(async () => {
        const frame = await host.call<FramebufferFrame>('readFramebuffer', { path: project.path, name, probe: host.probe() || undefined });
        if (mounted.current) { setFrames(previous => ({ ...previous, [name]: frame })); }
    });

    const active = phase === 'running' || phase === 'suspended';
    const rows = expressions.map(expression => values.find(row => row.expression === expression) ?? { expression, address: null, size: null, type: null, value: undefined as unknown as WatchValue });
    const unsaved = JSON.stringify(expressions) !== JSON.stringify(watchDefaults);
    const canStart = !!project.currentBuild && (expressions.length > 0 || framebuffers.length > 0);
    // A session the sidecar closed (probe unplugged, resume failed) keeps its reason until the next start.
    const status = phase === 'suspended' ? `${STATE_TEXT.suspended}${reason ? ` · ${reason}` : ''}` : phase === 'idle' && reason ? `已停止 · ${reason}` : STATE_TEXT[phase];
    const listId = `nodu-observe-symbols-${project.name.replace(/[^\w-]/g, '_')}`;

    return <section className="nodu-workbench-pane nodu-observe" aria-label="实时观测">
        <header className="nodu-observe-bar">
            <h2>实时观测</h2>
            <span className={`nodu-observe-state nodu-observe-${phase}`} role="status" aria-live="polite"><span className="scope-status-dot" aria-hidden="true"/>{status}</span>
            {active && <VerifiedBadge verified={verified}/>}
            <span className="nodu-observe-spacer"/>
            <label className="nodu-observe-inline">采样
                <NoduSelect aria-label="采样间隔" className="nodu-observe-interval" value={interval} disabled={busy}
                    options={OBSERVE_INTERVALS.map(ms => ({ value: ms, label: ms < 1000 ? `${ms} ms` : `${ms / 1000} s` }))}
                    onChange={value => { const ms = Number(value); setIntervalMs(ms); void run(() => update({ intervalMs: ms })); }}/>
            </label>
            <button className="nodu-observe-icon" aria-pressed={hex} aria-label="十六进制显示" title="十六进制显示" onClick={() => setHex(!hex)}><i className="codicon codicon-symbol-numeric" aria-hidden="true"/></button>
            {active || phase === 'connecting'
                ? <button className="nodu-primary" disabled={busy && phase !== 'connecting'} onClick={() => void stop()}><i className="codicon codicon-debug-stop" aria-hidden="true"/>停止</button>
                : <button className="nodu-primary" disabled={busy || !canStart} title={project.currentBuild ? undefined : '先编译工程'} onClick={() => void start(false)}><i className="codicon codicon-play" aria-hidden="true"/>开始观测</button>}
        </header>
        {!project.currentBuild && <p className="nodu-observe-hint" role="status">先编译工程，再开始观测。</p>}
        {error && <p className="nodu-workbench-error" role="alert">{error}
            {joinable && <> <button className="scope-text-button" disabled={busy} onClick={() => void start(true)}>加入这次观测</button></>}</p>}
        <div className="nodu-observe-grid">
            <div className="nodu-observe-variables">
                <div className="nodu-observe-section-head"><h3>变量</h3><span className="nodu-c-muted">{expressions.length}/{MAX_EXPRESSIONS}</span>
                    {unsaved && <button className="scope-text-button" disabled={busy} onClick={() => void run(() => host.saveWatch(expressions))}>设为工程默认</button>}</div>
                {rows.length ? <ul className="nodu-observe-tree" aria-label="变量值">{rows.map(row => <WatchNode key={row.expression} path={row.expression} label={row.expression}
                    value={row.value} text={row.text} type={row.type} error={row.error?.message} depth={0} hex={hex} changed={changed} expanded={expanded}
                    toggle={toggle} remove={() => remove(row.expression)}/>)}</ul>
                    : <p className="nodu-c-muted nodu-observe-empty">添加全局或静态变量，如 g_count、g_scale.raw</p>}
                <form className="nodu-observe-add" onSubmit={add}>
                    <input aria-label="变量表达式" placeholder="变量表达式" value={draft} list={listId} spellCheck={false} autoComplete="off"
                        disabled={expressions.length >= MAX_EXPRESSIONS} onChange={event => setDraft(event.currentTarget.value)}/>
                    <datalist id={listId}>{symbols.map(symbol => <option key={symbol.expression} value={symbol.expression}>{symbol.type ?? ''}</option>)}</datalist>
                    <button type="submit" disabled={!draft.trim() || expressions.includes(draft.trim()) || expressions.length >= MAX_EXPRESSIONS}>添加</button>
                </form>
                <details className="nodu-observe-write">
                    <summary>修改变量</summary>
                    <form onSubmit={write}>
                        <label>变量<input aria-label="要修改的变量" value={writeTarget} list={listId} spellCheck={false} autoComplete="off" onChange={event => setWriteTarget(event.currentTarget.value)}/></label>
                        <label>新值<input aria-label="新值" value={writeValue} spellCheck={false} autoComplete="off" onChange={event => setWriteValue(event.currentTarget.value)}/></label>
                        <button type="submit" disabled={busy || !project.trusted || !writeTarget.trim() || !writeValue.trim()}>写入…</button>
                    </form>
                    {!project.trusted && <p className="nodu-c-muted">信任此工程后可修改变量。</p>}
                    {writeResult && <p role="status">{writeResult}</p>}
                </details>
            </div>
            {framebuffers.length > 0 && <div className="nodu-observe-frames">
                <div className="nodu-observe-section-head"><h3>显存</h3>
                    <label className="nodu-observe-inline">放大<NoduSelect aria-label="显存放大倍数" className="nodu-observe-zoom" value={zoom}
                        options={[1, 2, 3, 4, 6].map(value => ({ value, label: `×${value}` }))} onChange={value => setZoom(Number(value))}/></label></div>
                {framebuffers.map(fb => {
                    const frame = frames[fb.name];
                    const failure = frame && 'error' in frame ? frame.error : undefined;
                    const png = frame && !failure && 'png' in frame ? frame.png : undefined;
                    return <figure key={fb.name} className="nodu-observe-frame">
                        <div className="nodu-observe-canvas" style={{ width: fb.width * zoom, aspectRatio: `${fb.width} / ${fb.height}` }}>
                            {png ? <img src={`data:image/png;base64,${png}`} width={fb.width * zoom} height={fb.height * zoom} alt={`${fb.name} 显存画面`}/>
                                : <span className="nodu-c-muted">{failure?.message ?? `${fb.width} × ${fb.height}`}</span>}
                        </div>
                        <figcaption>
                            <span><strong>{fb.name}</strong> <span className="nodu-c-muted">{fb.symbol} · {fb.width}×{fb.height} · {fb.format}</span></span>
                            <span className="nodu-observe-frame-actions">
                                {!active && <button disabled={busy || !project.currentBuild} onClick={() => void snapshot(fb.name)}>读取一次</button>}
                                <button disabled={!png} onClick={() => void run(() => host.savePng(`${fb.name}.png`, png!))}>保存 PNG</button>
                            </span>
                        </figcaption>
                    </figure>;
                })}
            </div>}
        </div>
    </section>;
}
