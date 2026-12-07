// SPDX-License-Identifier: MIT
import { createInterface } from 'readline';
import type { ProjectStatus } from '../../common/nodu-embedded-protocol';
import { OptionSpec, optionList, ParsedArgs, PositionalSpec } from './args';
import { Backend, BackendFactory, createEmbeddedBackend, EventHub, Session } from './backend';
import { CliError } from './errors';
import { createEventRenderer } from './human';
import { openProject } from './operations';
import { Output, TextSink } from './output';
import { resolveProjectRoot } from './project';

export interface CliIO {
    argv: readonly string[];
    stdout: TextSink;
    stderr: TextSink;
    stdin: NodeJS.ReadableStream;
    env: NodeJS.ProcessEnv;
    cwd: string;
    tty: { stdin: boolean; stdout: boolean; stderr: boolean };
    /** Terminal width of stdout, when it is a terminal. */
    columns?: number;
    /** Subscribes to Ctrl-C / termination; returns a remover. */
    interrupts(handler: () => void): () => void;
    /** Second Ctrl-C: leave immediately. */
    forceExit?(code: number): void;
    backendFactory?: BackendFactory;
    /** Line prompt on the terminal; injected by tests. */
    prompt?(question: string): Promise<string>;
}

export interface CommandOutcome { result: unknown; exitCode?: number }

export interface CommandSpec {
    name: string;
    summary: string;
    usage?: string;
    options?: readonly OptionSpec[];
    positionals?: readonly PositionalSpec[];
    /** Extra help lines (examples, notes). */
    notes?: readonly string[];
    run(context: CommandContext): Promise<CommandOutcome>;
}

/** What a command sees: parsed arguments, output, a lazily started backend and the project. */
export class CommandContext implements Session {
    private backendInstance?: Backend;
    private hubInstance?: EventHub;
    private readonly controller = new AbortController();
    private readonly interruptHandlers = new Set<() => void>();
    private interrupted = 0;
    private rootPromise?: Promise<string>;
    private readonly renderEvent: (event: string, data: unknown) => void;

    constructor(readonly io: CliIO, readonly args: ParsedArgs, readonly out: Output, readonly spec: CommandSpec) {
        this.renderEvent = createEventRenderer(out);
    }

    get backend(): Backend {
        if (!this.backendInstance) this.backendInstance = (this.io.backendFactory ?? createEmbeddedBackend)();
        return this.backendInstance;
    }
    get hub(): EventHub {
        if (!this.hubInstance) this.hubInstance = new EventHub(this.backend);
        return this.hubInstance;
    }
    get signal(): AbortSignal { return this.controller.signal; }
    get options(): ParsedArgs['options'] { return this.args.options; }
    get positionals(): string[] { return this.args.positionals; }
    /** Prompts are possible: a terminal on stdin and stderr, and not machine output. */
    get interactive(): boolean { return this.io.tty.stdin && this.io.tty.stderr && !this.out.json; }
    /** ANSI emphasis on a terminal stdout, unless `NO_COLOR` is set. */
    get color(): boolean { return this.io.tty.stdout && !this.out.json && !this.io.env.NO_COLOR && this.io.env.TERM !== 'dumb'; }

    emit(event: string, data: unknown): void {
        if (this.out.json) this.out.event(event, data);
        else this.renderEvent(event, data);
    }

    onInterrupt(handler: () => void): () => void {
        this.interruptHandlers.add(handler);
        if (this.controller.signal.aborted) handler();
        return () => { this.interruptHandlers.delete(handler); };
    }

    interrupt(): void {
        this.interrupted++;
        if (this.interrupted > 1) {
            this.out.log('已强制退出；后台任务可能仍在收尾。');
            this.io.forceExit?.(130);
            return;
        }
        this.out.log('正在停止，等待后台收尾…（再次按 Ctrl-C 强制退出）');
        this.controller.abort();
        for (const handler of [...this.interruptHandlers]) handler();
    }

    projectRoot(): Promise<string> {
        if (!this.rootPromise) this.rootPromise = resolveProjectRoot(optionList(this.options, 'project'), this.io.cwd);
        return this.rootPromise;
    }

    async project(): Promise<ProjectStatus> {
        return openProject(this, await this.projectRoot());
    }

    /** The project when one is specified or found; undefined otherwise. */
    async optionalProject(): Promise<ProjectStatus | undefined> {
        try { await this.projectRoot(); } catch (error) {
            if ((error as CliError).code === 'noProject' && !optionList(this.options, 'project').length) return undefined;
            throw error;
        }
        return this.project();
    }

    async ask(question: string): Promise<string> {
        if (this.io.prompt) return this.io.prompt(question);
        const reader = createInterface({ input: this.io.stdin, output: this.io.stderr as NodeJS.WritableStream, terminal: true });
        try { return await new Promise<string>(resolve => reader.question(question, resolve)); } finally { reader.close(); }
    }

    async confirm(question: string): Promise<boolean> {
        if (!this.interactive) return false;
        this.out.clearProgress();
        const answer = (await this.ask(`${question}（y/N）`)).trim().toLowerCase();
        return answer === 'y' || answer === 'yes';
    }

    async dispose(): Promise<void> {
        this.hubInstance?.close();
        await this.backendInstance?.dispose().catch(() => undefined);
    }
}
