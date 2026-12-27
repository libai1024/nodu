// SPDX-License-Identifier: MIT
import type { CpuRegister, DebugFrame, SourceStop } from '../common/nodu-records';
import { canSaveWatch, watchExpression, watchLimit } from '../common/nodu-debug-watch';
import type { NoduSourceDebug } from './nodu-source-debug';

interface Change { previous?: string | number }
interface Variable extends Change { name: string; type?: string; value?: string }
interface Watch extends Change { expression: string; value?: string; error?: string }
interface Peripheral { name: string; description: string; custom?: boolean }
interface Register extends CpuRegister, Change {
    address: number; skipped?: string; decoded?: { name: string; value: number; description: string }[];
}

const message = (error: unknown): string => (error as Error)?.message || String(error);
type Saved = Pick<Storage, 'getItem' | 'setItem'>;

/** Keep at most the last two adjacent pauses. Refreshing a frame at the same stop must not lose the delta. */
class PauseHistory {
    private session?: string;
    private pause?: number;
    private previous = new Map<string, string | number>();
    private latest = new Map<string, string | number>();

    begin({ sessionId, pauseId }: SourceStop): void {
        if (sessionId && this.session === sessionId && this.pause === pauseId) { return; }
        this.previous = sessionId && this.session === sessionId && this.pause !== undefined && pauseId === this.pause + 1
            ? this.latest : new Map();
        this.latest = new Map();
        this.session = sessionId; this.pause = pauseId;
    }

    compare(id: unknown[], value?: string | number): Change {
        const key = JSON.stringify(id), previous = this.previous.get(key);
        if (value === undefined || value === '<optimized out>' || value === '<unavailable>') {
            this.latest.delete(key); return {};
        }
        this.latest.set(key, value);
        return previous !== undefined && value !== previous ? { previous } : {};
    }
}

/** One pane for one project. Only bounded expression names survive it, never the values. */
export class DebugView {
    frames: DebugFrame[] = [];
    frame = 0;
    variables: Variable[] = [];
    watches: Watch[] = [];
    cpu: (CpuRegister & Change)[] = [];
    peripherals: Peripheral[] = [];
    registers: Register[] = [];
    localError = '';
    stackError = '';
    cpuError = '';
    registerError = '';
    storageError = '';
    reading = false;
    readingRegisters = false;
    private readonly history = new PauseHistory();
    private readonly key: string;
    private snapshot?: SourceStop;
    private selection = 0;
    private catalog = 0;
    private sample = 0;
    private definition = 0;

    constructor(private readonly path: string, private readonly source: Pick<NoduSourceDebug, 'state' | 'call'>,
        private readonly redraw: () => void, public peripheral: string, private readonly store: () => Saved) {
        this.key = 'nodu.source.watch.v1.' + path;
        try {
            const raw = store().getItem(this.key);
            if (!raw) { return; }
            if (raw.length > 16384) { throw new Error(); }
            const names: unknown = JSON.parse(raw);
            if (!Array.isArray(names)) { throw new Error(); }
            this.watches = [...new Set(names.filter(canSaveWatch))].slice(0, watchLimit).map(expression => ({ expression }));
        } catch { this.storageError = '本机监视列表无法读取，可在本次调试中添加。'; }
    }

    private save(): void {
        try {
            this.store().setItem(this.key, JSON.stringify(this.watches.map(w => w.expression).filter(canSaveWatch)));
            this.storageError = '';
        } catch { this.storageError = '监视列表未能保存到本机。'; }
    }

    private current(snapshot = this.snapshot): boolean {
        const state = this.source.state;
        return !!snapshot && this.snapshot === snapshot && state.state === 'stopped' && !!state.verified
            && state.path === this.path && state.sessionId === snapshot.sessionId && state.pauseId === snapshot.pauseId;
    }

    detach(): void {
        this.snapshot = undefined;
        ++this.selection; ++this.catalog; ++this.sample;
    }

    activate(): void {
        this.detach();
        this.frame = 0; this.frames = []; this.variables = []; this.cpu = []; this.peripherals = []; this.registers = [];
        this.watches = this.watches.map(({ expression }) => ({ expression }));
        this.reading = this.readingRegisters = false;
        this.localError = this.stackError = this.cpuError = this.registerError = '';
        this.snapshot = this.source.state;
        if (this.current()) { this.history.begin(this.snapshot); this.refresh(); }
        this.redraw();
    }

    refresh(): void {
        if (!this.current()) { return; }
        void this.select(this.frame, true);
        void this.readCpu();
        void this.catalogue();
    }

    async select(frame: number, stack = false): Promise<void> {
        if (!this.current()) { return; }
        const token = ++this.selection;
        const valid = (): boolean => this.current() && token === this.selection;
        this.frame = frame; this.variables = []; this.localError = '';
        this.watches = this.watches.map(({ expression }) => ({ expression }));
        this.reading = true; this.redraw();
        if (stack) {
            this.stackError = '';
            try {
                const frames = await this.source.call<DebugFrame[]>('debug.stack');
                if (!valid()) { return; }
                this.frames = frames;
            } catch (error) {
                if (!valid()) { return; }
                this.frames = []; this.stackError = message(error);
            }
        }
        const at = this.frames.find(row => Number(row.level) === frame);
        const scope = [frame, at?.fullname ?? at?.file, at?.func];
        const delta = (kind: string, name: string, value?: string): Change =>
            at?.func ? this.history.compare([kind, ...scope, name], value) : {};
        try {
            const variables = await this.source.call<Variable[]>('debug.locals', { frame });
            if (!valid()) { return; }
            this.variables = variables.map(item => ({ ...item, ...delta('local', item.name, item.value) }));
        } catch (error) {
            if (!valid()) { return; }
            this.localError = message(error);
        }
        this.redraw();
        for (const item of this.watches) {
            if (!valid()) { return; }
            const { expression } = item;
            try {
                const value = await this.source.call<Watch>('debug.watch', { frame, expression });
                if (!valid()) { return; }
                Object.assign(item, { value: value.value, ...delta('watch', expression, value.value) });
            } catch (error) {
                if (!valid()) { return; }
                item.error = message(error);
            }
        }
        this.reading = false; this.redraw();
    }

    add(text: string): void {
        const expression = watchExpression(text);
        if (this.watches.some(item => item.expression === expression)) { throw new Error('该表达式已在监视列表中。'); }
        if (this.watches.length >= watchLimit) { throw new Error('最多同时监视 ' + watchLimit + ' 项。'); }
        this.watches.push({ expression });
        this.save(); this.redraw();
        if (this.current()) { void this.select(this.frame); }
    }

    remove(expression: string): void {
        this.watches = this.watches.filter(item => item.expression !== expression);
        this.save(); this.redraw();
    }

    private cpuRead = 0;
    private async readCpu(): Promise<void> {
        const snapshot = this.snapshot, id = ++this.cpuRead;
        this.cpuError = '';
        try {
            const cpu = await this.source.call<CpuRegister[]>('debug.cpuRegisters');
            if (!this.current(snapshot) || id !== this.cpuRead) { return; }
            this.cpu = cpu.map(item => ({ ...item, ...this.history.compare(['cpu', item.name], item.value) }));
        } catch (error) {
            if (!this.current(snapshot) || id !== this.cpuRead) { return; }
            this.cpu = []; this.cpuError = message(error);
        }
        this.redraw();
    }

    async catalogue(svdPath?: string): Promise<void> {
        if (!this.current()) { return; }
        const id = ++this.catalog;
        const saved = this.peripheral;
        this.selectPeripheral(saved);
        try {
            const list = await this.source.call<Peripheral[]>('debug.peripherals', {
                summary: true, svdPath: svdPath?.trim() || undefined, builtin: svdPath !== undefined && !svdPath.trim(),
            });
            if (!this.current() || this.catalog !== id) { return; }
            this.peripherals = list;
            if (svdPath !== undefined) { ++this.definition; }
            const chosen = list.find(p => p.name === this.peripheral) ?? list[0];
            this.selectPeripheral(chosen?.name || '');
            if (svdPath === undefined && chosen && !chosen.custom && /^(?:GPIO[ABC]|RCC|EXTI|AFIO)$/.test(chosen.name)) {
                await this.readRegisters(true);
            }
        } catch (error) {
            if (!this.current() || this.catalog !== id) { return; }
            this.peripherals = []; this.registerError = message(error); this.redraw();
        }
    }

    selectPeripheral(name: string): void {
        ++this.sample;
        this.peripheral = name; this.registers = []; this.readingRegisters = false; this.registerError = ''; this.redraw();
    }

    async readRegisters(automatic = false): Promise<void> {
        if (!this.current() || !this.peripherals.some(p => p.name === this.peripheral)) { return; }
        const id = ++this.sample, peripheral = this.peripheral;
        this.readingRegisters = true; this.registerError = ''; this.redraw();
        try {
            const rows = await this.source.call<Register[]>('debug.registers', { peripheral, automatic });
            if (!this.current() || this.sample !== id) { return; }
            this.registers = rows.map(item => ({ ...item,
                ...this.history.compare(['peripheral', this.definition, peripheral, item.address, item.name], item.value) }));
        } catch (error) {
            if (!this.current() || this.sample !== id) { return; }
            this.registerError = message(error); this.registers = [];
        }
        this.readingRegisters = false; this.redraw();
    }
}
