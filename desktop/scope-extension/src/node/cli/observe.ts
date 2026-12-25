// SPDX-License-Identifier: MIT
import type { ProjectStatus } from '../../common/nodu-embedded-protocol';
import type { ObserveDataEvent, ObserveSnapshot, ObserveStateEvent, ValueRow } from '../../common/nodu-observe';
import { call, Session } from './backend';
import { CliError, toCliError } from './errors';
import { deviceCall, readSymbols } from './operations';

export interface WatchOptions { expressions: readonly string[]; intervalMs: number; probe?: string; verify?: boolean }

/** Polling mode: another window owns the observation session. */
export type WatchSnapshot = ObserveSnapshot & { polling?: boolean };

/** Failures a later poll can recover from (download, identify or reset in progress). */
const TRANSIENT = new Set(['deviceBusy', 'debugBusy', 'probeBusy', 'timeout', 'disconnected']);

/**
 * One subscription to a non-halting observation session. Events that arrive
 * before `observeOpen` answers are held until the session id is known. When
 * another window is already observing (`observeBusy`), the expressions are
 * polled with `readSymbols` instead, so that window's sampling is untouched.
 */
export class ObserveWatch {
    snapshot?: WatchSnapshot;
    private timer?: ReturnType<typeof setTimeout>;
    private stopEvents?: () => void;
    private early: [string, Record<string, unknown>][] = [];
    private readonly dataListeners = new Set<(sample: ObserveDataEvent) => void>();
    private readonly stateListeners = new Set<(state: ObserveStateEvent) => void>();
    private closed = false;

    constructor(private readonly session: Session, private readonly project: ProjectStatus) { }

    onData(listener: (sample: ObserveDataEvent) => void): () => void { this.dataListeners.add(listener); return () => { this.dataListeners.delete(listener); }; }
    onState(listener: (state: ObserveStateEvent) => void): () => void { this.stateListeners.add(listener); return () => { this.stateListeners.delete(listener); }; }

    async open(options: WatchOptions): Promise<WatchSnapshot> {
        this.stopEvents = this.session.hub.listen((event, data) => this.receive(event, data));
        try {
            this.snapshot = await deviceCall<ObserveSnapshot>(this.session, 'observeOpen', {
                path: this.project.path, expressions: options.expressions, framebuffers: [], intervalMs: options.intervalMs,
                ...(options.probe ? { probe: options.probe } : {}), ...(options.verify === false ? { verify: false } : {}),
            });
        } catch (error) {
            this.stopEvents();
            this.stopEvents = undefined;
            if ((error as CliError).code === 'observeBusy') return this.poll(options);
            throw error;
        }
        const held = this.early;
        this.early = [];
        for (const [event, data] of held) this.dispatch(event, data);
        return this.snapshot;
    }

    private receive(event: string, data: unknown): void {
        if (!event.startsWith('observe.') || !data || typeof data !== 'object') return;
        const record = data as Record<string, unknown>;
        if (!this.snapshot) {
            if (this.early.length < 64) this.early.push([event, record]);
            return;
        }
        this.dispatch(event, record);
    }

    private dispatch(event: string, record: Record<string, unknown>): void {
        if (record.session !== this.snapshot?.session) return;
        if (event === 'observe.data' && Array.isArray(record.values)) {
            for (const listener of [...this.dataListeners]) listener(record as unknown as ObserveDataEvent);
        } else if (event === 'observe.state' && typeof record.state === 'string') {
            for (const listener of [...this.stateListeners]) listener(record as unknown as ObserveStateEvent);
        }
    }

    private async poll(options: WatchOptions): Promise<WatchSnapshot> {
        const read = (verify?: boolean): Promise<{ bundle: string; verified: boolean | null; values: ValueRow[] }> =>
            readSymbols(this.session, this.project, options.expressions, { probe: options.probe, verify });
        const first = await read(options.verify);
        const started = Date.now();
        let seq = 0, suspended = false;
        const session = 'poll';
        this.snapshot = {
            session, state: 'running', path: this.project.path, bundle: first.bundle, probe: options.probe ?? '', expressions: [...options.expressions],
            framebuffers: [], intervalMs: options.intervalMs, frameIntervalMs: 0, verified: first.verified, rtt: null, shared: true, polling: true,
        };
        const state = (change: ObserveStateEvent): void => { for (const listener of [...this.stateListeners]) listener(change); };
        const sample = (values: ValueRow[]): void => {
            const event: ObserveDataEvent = { session, seq: ++seq, t: Date.now() - started, values };
            for (const listener of [...this.dataListeners]) listener(event);
        };
        const tick = async (): Promise<void> => {
            if (this.closed) return;
            const began = Date.now();
            try {
                const result = await read(false);
                if (this.closed) return;
                if (suspended) { suspended = false; state({ session, state: 'running' }); }
                sample(result.values);
            } catch (error) {
                const failure = toCliError(error);
                if (this.closed) return;
                if (!TRANSIENT.has(failure.code)) { this.closed = true; state({ session, state: 'closed', reason: failure.message, code: failure.code }); return; }
                if (!suspended) { suspended = true; state({ session, state: 'suspended', reason: failure.message, code: failure.code }); }
            }
            if (!this.closed) this.timer = setTimeout(() => void tick(), Math.max(0, options.intervalMs - (Date.now() - began)));
        };
        this.timer = setTimeout(() => { if (!this.closed) { sample(first.values); this.timer = setTimeout(() => void tick(), options.intervalMs); } }, 0);
        return this.snapshot;
    }

    async close(): Promise<void> {
        this.stopEvents?.();
        this.stopEvents = undefined;
        clearTimeout(this.timer);
        if (this.closed || !this.snapshot) { this.closed = true; return; }
        this.closed = true;
        if (this.snapshot.polling) return;
        await call(this.session, 'observeClose', { session: this.snapshot.session }).catch(() => undefined);
    }
}
