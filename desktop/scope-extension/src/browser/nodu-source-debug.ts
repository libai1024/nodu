// SPDX-License-Identifier: MIT
import { injectable, inject } from '@theia/core/shared/inversify';
import { CommandRegistry, Emitter, MessageService, URI } from '@theia/core/lib/common';
import { KeybindingRegistry } from '@theia/core/lib/browser';
import { EditorManager } from '@theia/editor/lib/browser/editor-manager';
import { MonacoEditor } from '@theia/monaco/lib/browser/monaco-editor';
import { BreakpointManager } from '@theia/debug/lib/browser/breakpoint/breakpoint-manager';
import { SourceBreakpoint } from '@theia/debug/lib/browser/breakpoint/breakpoint-marker';
import { DebugCommands } from '@theia/debug/lib/browser/debug-commands';
import { NoduEmbeddedModel } from './nodu-embedded-model';
import { C_COMMANDS } from './nodu-embedded-commands';
import type { PointStatus, SourceStop } from '../common/nodu-records';
import type { WorkbenchCall } from '../common/nodu-workbench';

const shortcuts = [
    ['start', '开始或继续调试', 'f5'], ['stop', '结束调试', 'shift+f5'], ['pause', '暂停', 'f6'],
    ['stepOver', '单步越过', 'f10'], ['stepIn', '单步进入', 'f11'], ['stepOut', '跳出', 'shift+f11'],
] as const;

/** Theia owns breakpoints and F9. Only send enabled project breakpoints to the current MI session. */
@injectable()
export class NoduSourceDebug {
    @inject(NoduEmbeddedModel) protected readonly model!: NoduEmbeddedModel;
    @inject(BreakpointManager) protected readonly manager!: BreakpointManager;
    @inject(EditorManager) protected readonly editors!: EditorManager;
    @inject(MessageService) protected readonly messages!: MessageService;
    private commands!: CommandRegistry;
    state: SourceStop = { state: 'closed' };
    private readonly changed = new Emitter<void>();
    readonly onDidChange = this.changed.event;
    private synced = new Set<string>();
    private status = new Map<string, PointStatus>();
    private queue = Promise.resolve();
    private clearLine?: () => void;
    private project?: string;
    private get paused(): boolean { return this.state.state === 'stopped' && !!this.state.verified; }
    private get stale(): boolean {
        const project = this.model.project;
        return !project || project.buildStale || this.model.hasUnsavedSources() || this.state.bundle !== project.currentBuild?.bundle;
    }
    onStart(): void {
        // The stock launch.json handler is registered after project contributions.
        this.commands.registerHandler(DebugCommands.START.id, { isEnabled: () => this.model.isC, execute: () => this.execute('start') });
        this.model.onDidEvent(({ event, data }) => {
            if (event === 'debug.state') this.receive(data as SourceStop);
        });
        this.manager.onDidChangeMarkers(() => {
            this.changed.fire();
            if (this.paused) void this.sync().catch(reason => this.messages.warn(reason.message));
        });
        const update = (): void => {
            const path = this.model.project?.path;
            if (path !== this.project) {
                this.project = path;
                this.receive({ state: 'closed' });
                if (path && this.model.project?.trusted) void this.refresh();
            } else if (this.clearLine && this.stale) this.clearHighlight();
        };
        this.model.onDidChange(update);
        update();
    }
    async refresh(): Promise<void> {
        const previous = this.state;
        try {
            const state = await this.call<SourceStop>('debug.status');
            if (previous === this.state) this.receive(state);
        } catch { /* Opening an untrusted project must not launch a debugger. */ }
    }
    private clearHighlight(): void { this.clearLine?.(); this.clearLine = undefined; }
    private receive(state: SourceStop): void {
        if (state.path && this.model.project?.path !== state.path) return;
        if (state.sessionId !== this.state.sessionId || state.state === 'closed' || state.state === 'error') {
            this.status.clear(); this.synced.clear();
        }
        this.state = state;
        this.clearHighlight();
        this.changed.fire();
        if (!this.paused || this.stale) return;
        void this.sync().catch(reason => this.messages.warn(reason.message));
        void this.reveal(state).catch(() => undefined);
    }
    private async reveal(state: SourceStop): Promise<void> {
        const frame = state.frame, line = Number(frame?.line);
        if (!frame?.fullname || !(line > 0) || !state.path) return;
        const uri = URI.fromFilePath(this.model.toLocal(frame.fullname));
        if (!URI.fromFilePath(this.model.toLocal(state.path)).isEqualOrParent(uri)) return;
        const widget = await this.editors.open(uri, { selection: { start: { line: line - 1, character: 0 } } });
        if (state !== this.state || this.stale || !(widget.editor instanceof MonacoEditor)) return;
        const text = widget.editor.getControl().getModel();
        if (!text || line > text.getLineCount()) return;
        const ids = text.deltaDecorations([], [{ range: { startLineNumber: line, endLineNumber: line, startColumn: 1, endColumn: 1 },
            options: { isWholeLine: true, className: 'nodu-execution-line' } }]);
        this.clearLine = () => { if (!text.isDisposed()) text.deltaDecorations(ids, []); };
    }
    get points() {
        const path = this.model.project?.path;
        if (!path) return [];
        const root = URI.fromFilePath(this.model.toLocal(path));
        return this.manager.getBreakpoints().flatMap(bp => {
            const file = root.relative(bp.uri)?.toString();
            if (!file || file.startsWith('..') || bp.uri.scheme !== 'file') return [];
            return [{ bp, file, id: bp.origin.id, raw: bp.origin.raw, enabled: bp.enabled && this.manager.breakpointsEnabled, status: this.status.get(bp.origin.id) }];
        });
    }
    add(file: string, line: number, condition: string): void {
        const root = URI.fromFilePath(this.model.toLocal(this.model.project!.path));
        const uri = root.resolve(file.replace(/\\/g, '/'));
        if (!file || !root.isEqualOrParent(uri) || !Number.isSafeInteger(line) || line < 1) throw new Error('请输入工程内的文件和有效行号。');
        this.manager.addBreakpoint(SourceBreakpoint.create(uri, { line, condition: condition || undefined }));
    }
    remove(id: string): void {
        const point = this.points.find(p => p.id === id);
        if (point) this.manager.removeBreakpoint(point.bp);
    }
    private sync(): Promise<void> {
        const state = this.state;
        const next = this.queue.then(async () => {
            if (state !== this.state || !this.paused || this.stale) return;
            const points = this.points.filter(p => p.enabled);
            const files = new Set(points.map(p => p.file));
            const statuses = new Map<string, PointStatus>();
            for (const file of new Set([...this.synced, ...files])) {
                if (this.state !== state) return;
                const breakpoints = points.filter(p => p.file === file).map(p => ({ ...p.raw, id: p.id }));
                this.synced.add(file);
                const result = await this.call<PointStatus[]>('debug.setBreakpoints', { file, breakpoints });
                for (const status of result) statuses.set(status.id, status);
            }
            if (this.state === state) {
                this.synced = files; this.status = statuses; this.changed.fire();
            }
        });
        this.queue = next.catch(() => undefined);
        return next;
    }
    readonly call: WorkbenchCall = async <T>(action: string, args: Record<string, unknown> = {}): Promise<T> => {
        const path = this.model.project?.path;
        if (!path) throw new Error('请先打开 STM32 工程。');
        const { sessionId, pauseId } = this.state;
        const result = await this.model.call<T>('workbench', { ...args, path, action, sessionId,
            pauseId: this.paused && action !== 'debug.stop' ? pauseId : undefined });
        if (this.model.project?.path !== path || (action === 'debug.peripherals' && sessionId !== this.state.sessionId)
            || (['debug.stack', 'debug.cpuRegisters', 'debug.locals', 'debug.watch', 'debug.memory', 'debug.fault', 'debug.registers', 'debug.setBreakpoints'].includes(action)
            && sessionId && (sessionId !== this.state.sessionId || (pauseId !== this.state.pauseId || !this.paused)))) {
            throw new Error('调试现场已变化。');
        }
        return result;
    };
    async flashCurrent(): Promise<void> {
        if (this.state.state !== 'error' || !this.state.error?.includes('实板固件') || this.state.path !== this.model.project?.path) return;
        await this.commands.executeCommand(C_COMMANDS.flash);
    }
    async control(action: string, probe?: string): Promise<void> {
        if (action === 'debug.start') {
            const project = this.model.project;
            if (!project?.trusted) throw new Error('请先信任当前工程。');
            if (!project.currentBuild || project.buildStale || this.model.hasUnsavedSources()) await this.commands.executeCommand(C_COMMANDS.build);
            if (this.model.project?.path !== project.path || !this.model.project.currentBuild || this.model.project.buildStale || this.model.hasUnsavedSources()) throw new Error('请先保存并成功编译当前工程。');
            const state = await this.call<SourceStop>(action, { probe: probe || this.model.probe || undefined });
            if (this.state.sessionId !== state.sessionId || !this.state.verified) this.receive(state);
            return;
        }
        if (action === 'debug.continue' || action.startsWith('debug.step')) {
            if (this.stale) throw new Error('源码与调试固件不同。请结束调试，重新编译并烧录后再连接。');
            await this.sync();
            if (this.points.some(p => p.enabled && !p.status?.verified)) throw new Error('有未生效的断点，请查看详情并修正或禁用。');
        }
        await this.call(action);
    }
    private async execute(action: string): Promise<void> {
        try {
            if (action === 'start') {
                if (this.paused) return await this.control('debug.continue');
                if (this.state.state === 'running' || this.state.state === 'starting') return;
                await this.commands.executeCommand('nodu.workbench.open', 'debug');
                await this.control('debug.start');
                if (this.paused && this.points.some(p => p.enabled)) await this.control('debug.continue');
            } else await this.control('debug.' + action);
        } catch (error) { void this.messages.error((error as Error).message); }
    }
    registerCommands(commands: CommandRegistry): void {
        this.commands = commands;
        for (const [action, label] of shortcuts) commands.registerCommand({ id: 'nodu.debug.' + action, category: 'STM32', label }, {
            execute: () => this.execute(action), isEnabled: () => this.model.isC, isVisible: () => this.model.isC,
        });
    }
    registerKeybindings(keys: KeybindingRegistry): void {
        for (const [action, , keybinding] of shortcuts) keys.registerKeybinding({ command: 'nodu.debug.' + action, keybinding, when: 'nodu.cProject && !terminalFocus' });
    }
}
