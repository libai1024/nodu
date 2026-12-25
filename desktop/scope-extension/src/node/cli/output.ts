// SPDX-License-Identifier: MIT
import { CliError } from './errors';

export interface TextSink { write(text: string): unknown }

/**
 * `--json`: stdout carries only NDJSON — `{"event","data"}` lines and one
 * final `{"result"}` or `{"error"}` line. Human logs always go to stderr.
 */
export class Output {
    private finished = false;
    private progressShown = false;

    constructor(readonly json: boolean, private readonly stdout: TextSink, private readonly stderr: TextSink,
        private readonly stderrTTY = false, readonly verbose = false, private readonly stdoutTTY = false) { }

    private line(value: unknown): void { this.stdout.write(JSON.stringify(value) + '\n'); }

    event(event: string, data: unknown): void {
        if (this.json && !this.finished) this.line({ event, data });
    }

    /** People-facing process log (stderr in both modes). */
    log(text: string): void {
        this.clearProgress();
        this.stderr.write(text.endsWith('\n') ? text : text + '\n');
    }

    /** A single updating status line; only drawn on an interactive stderr. */
    progress(text: string): void {
        if (!this.stderrTTY) return;
        const width = 100;
        const shown = text.length > width ? text.slice(0, width - 1) + '…' : text;
        this.stderr.write(`\r\x1b[2K${shown}`);
        this.progressShown = true;
    }

    clearProgress(): void {
        if (!this.progressShown) return;
        this.stderr.write('\r\x1b[2K');
        this.progressShown = false;
    }

    /** Human summary on stdout; suppressed in JSON mode. */
    human(lines: string | readonly string[]): void {
        if (this.json) return;
        this.clearProgress();
        const text = typeof lines === 'string' ? lines : lines.join('\n');
        if (text) this.stdout.write(text.endsWith('\n') ? text : text + '\n');
    }

    /** Raw output for human mode (e.g. cursor redraws or `--raw` streams). */
    raw(text: string): void {
        if (this.json || !text) return;
        this.clearProgress();
        this.stdout.write(text);
    }

    /** Untrusted stream output (serial / RTT): strips C0/C1 controls on a TTY unless `raw` is true. */
    stream(text: string, raw = false): void {
        if (this.json || !text) return;
        this.clearProgress();
        const safe = this.stdoutTTY && !raw ? stripTerminalControls(text) : text;
        if (safe) this.stdout.write(safe);
    }

    result(value: unknown): void {
        if (this.finished) return;
        this.finished = true;
        this.clearProgress();
        if (this.json) this.line({ result: value === undefined ? null : value });
    }

    error(error: CliError): void {
        if (this.finished) return;
        this.finished = true;
        this.clearProgress();
        if (this.json) this.line({ error: { code: error.code, message: error.message, detail: error.detail ?? null } });
        else this.stderr.write(`错误：${error.message}\n`);
    }

    get done(): boolean { return this.finished; }
}

export function formatBytes(bytes: number): string {
    if (!Number.isFinite(bytes)) return '-';
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(bytes % 1024 ? 1 : 0)} KiB`;
    return `${(bytes / 1024 / 1024).toFixed(2)} MiB`;
}

export function formatMs(ms: number): string {
    if (!Number.isFinite(ms)) return '-';
    return ms < 1000 ? `${Math.round(ms)} ms` : `${(ms / 1000).toFixed(1)} s`;
}

/** Strips C0 (except `\t`, `\n`, `\r`), DEL (`0x7f`) and C1 (`0x80`–`0x9f`) control characters. */
export function stripTerminalControls(text: string): string {
    return text.replace(/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/g, '');
}
