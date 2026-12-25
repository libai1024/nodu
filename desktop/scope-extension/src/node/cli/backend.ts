// SPDX-License-Identifier: MIT
import type { CallOutcome } from '../../common/nodu-embedded-protocol';
import { CliError, toCliError } from './errors';

export interface BackendEventSink { onEvent(event: string, data: unknown): void }

export interface BackendInfo { binary: string; toolkit: string; dataDir: string; extensionDir: string }

/** The subset of `NoduEmbeddedServer` the CLI uses; tests inject fakes. */
export interface Backend {
    call(method: string, args: Record<string, unknown>, signal?: AbortSignal): Promise<CallOutcome>;
    addClient(client: BackendEventSink): () => void;
    dispose(): Promise<void>;
    describe?(): BackendInfo;
}

export type BackendFactory = () => Backend;

/** The same facade the desktop uses: Keil gate, trust policy and the shared device service. */
export const createEmbeddedBackend: BackendFactory = () => {
    // eslint-disable-next-line @typescript-eslint/no-require-imports
    const { NoduEmbeddedServer } = require('../nodu-embedded-server') as typeof import('../nodu-embedded-server');
    const server = new NoduEmbeddedServer();
    server.detachTransport = true;
    return {
        call: (method, args, signal) => server.call(method as never, args, signal),
        addClient: client => server.addClient(client),
        dispose: () => server.onStop(),
        describe: () => ({ binary: server['binary'](), toolkit: server['toolkitRoot'](), dataDir: server['dataDir'](), extensionDir: server['extensionDir']() }),
    };
};

type Listener = (event: string, data: unknown) => void;

/** One backend client fanned out to scoped listeners. */
export class EventHub {
    private readonly listeners = new Set<Listener>();
    private readonly detach: () => void;
    constructor(backend: Backend) {
        this.detach = backend.addClient({ onEvent: (event, data) => { for (const listener of [...this.listeners]) listener(event, data); } });
    }
    listen(listener: Listener): () => void {
        this.listeners.add(listener);
        return () => { this.listeners.delete(listener); };
    }
    close(): void { this.listeners.clear(); this.detach(); }
}

/**
 * Events of one project: anything carrying its path, plus build/flash runs
 * announced for that path (`build.started`, `flash.started`).
 */
export function projectEventFilter(projectPath: string): (event: string, data: unknown) => boolean {
    const runs = new Set<string>();
    return (_event, data) => {
        if (!data || typeof data !== 'object') return false;
        const record = data as { path?: unknown; buildId?: unknown; runId?: unknown };
        if (record.path === projectPath) {
            if (typeof record.buildId === 'string') runs.add(record.buildId);
            if (typeof record.runId === 'string') runs.add(record.runId);
            return true;
        }
        return (typeof record.buildId === 'string' && runs.has(record.buildId)) || (typeof record.runId === 'string' && runs.has(record.runId));
    };
}

/** Execution scope shared by CLI commands and MCP tools. */
export interface Session {
    readonly backend: Backend;
    readonly hub: EventHub;
    /** Aborted by Ctrl-C (CLI) or `notifications/cancelled` (MCP). */
    readonly signal: AbortSignal;
    emit(event: string, data: unknown): void;
    /** Runs on interruption; returns a remover. */
    onInterrupt(handler: () => void): () => void;
}

export async function call<T>(session: Pick<Session, 'backend'>, method: string, args: Record<string, unknown>, signal?: AbortSignal): Promise<T> {
    const outcome = await session.backend.call(method, args, signal);
    if (!outcome.ok) throw toCliError({ code: outcome.error.code || 'service', message: outcome.error.message, detail: outcome.error.detail });
    return outcome.result as T;
}

/** Forward the events of one project to the session until the returned function runs. */
export function watchProject(session: Session, projectPath: string): () => void {
    const relevant = projectEventFilter(projectPath);
    return session.hub.listen((event, data) => { if (relevant(event, data)) session.emit(event, data); });
}

export function cancelled(message = '操作已停止。'): CliError {
    return new CliError('cancelled', message);
}
