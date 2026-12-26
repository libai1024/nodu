// SPDX-License-Identifier: MIT
import { inject, injectable, postConstruct } from '@theia/core/shared/inversify';
import { Emitter } from '@theia/core/lib/common';
import { WebSocketConnectionProvider } from '@theia/core/lib/browser/messaging/ws-connection-provider';
import { ArduinoBoard, ArduinoBoardOption, ArduinoClient, ArduinoConfigureRequest, ArduinoEvent, ArduinoPort, ArduinoProjectInfo, NODU_ARDUINO_PATH, NoduArduinoService } from '../common/nodu-arduino-protocol';
import type { ArduinoMaintenance } from '../common/nodu-arduino-storage-protocol';
import { NoduEmbeddedModel } from './nodu-embedded-model';
import { preferredArduinoUartPort } from '../common/nodu-arduino-ports';

export type ArduinoOperation = 'build' | 'upload' | 'flash' | 'prepare' | 'libraries' | 'export' | 'source';

/** Per-window Arduino configuration, sharing the existing project, task and serial surfaces. */
@injectable()
export class NoduArduinoModel implements ArduinoClient {
    @inject(WebSocketConnectionProvider) protected readonly connections!: WebSocketConnectionProvider;
    @inject(NoduEmbeddedModel) readonly embedded!: NoduEmbeddedModel;
    service!: NoduArduinoService;
    private readonly changed = new Emitter<void>();
    readonly onDidChange = this.changed.event;
    private readonly output = new Emitter<ArduinoEvent>();
    readonly onDidOutput = this.output.event;
    private scope = '';
    private refreshSequence = 0;
    private configureSequence = 0;
    generation = 0;
    project?: ArduinoProjectInfo;
    boards: ArduinoBoard[] = [];
    options: ArduinoBoardOption[] = [];
    ports: ArduinoPort[] = [];
    loading = false;
    configuring = false;
    error = '';
    operation?: ArduinoOperation;
    operationLabel = '';
    libraryRevision = 0;
    buildToken?: string;
    lastOperation?: import('../common/nodu-records').DeviceOperation;
    private pinned?: ArduinoPort;
    get selectedIdentity(): ArduinoPort | undefined {
        return this.pinned?.path === this.selectedPort ? this.pinned : this.ports.find(p => p.path === this.selectedPort);
    }
    async refreshOperation(): Promise<void> {
        const generation = this.generation;
        try {
            const record = await this.service.lastUpload(this.path);
            if (generation === this.generation) { this.lastOperation = record; this.fire(); }
        } catch {
            if (generation === this.generation) { this.error = '尚无法查询操作记录。请检查设备状态，不要重复烧录。'; this.fire(); }
        }
    }
    simulationReady = false;
    simulationError = '';
    builtRevision = -1;

    get path(): string { return this.embedded.isArduino ? this.embedded.espPath : ''; }
    get busy(): boolean { return this.configuring || !!this.operation || this.embedded.busy; }
    get selectedPort(): string { return this.project?.port ?? ''; }
    get boardName(): string { return this.project?.boardName || this.embedded.espChip.toUpperCase(); }
    get canFlash(): boolean { return !!this.buildToken && this.builtRevision === this.embedded.sourceGeneration && !this.embedded.diagnosticsStale; }
    fire(): void { this.changed.fire(); }
    @postConstruct()
    protected init(): void {
        this.service = this.connections.createProxy<NoduArduinoService>(NODU_ARDUINO_PATH, this);
        this.embedded.arduinoMonitor = {
            save: monitor => this.configure({ monitor }).then(() => undefined),
            selectPort: port => this.configure({ monitor: { port } }).then(() => undefined),
            ports: async () => {
                await this.refreshPorts();
                return this.ports.map(port => ({ path: port.path, description: port.label ?? '', vid: port.vid, pid: port.pid, serial_number: port.serialNumber }));
            },
            busy: () => this.configuring || this.operation === 'upload' || this.operation === 'flash',
        };
        this.embedded.onDidChange(() => this.observeProject()); this.observeProject();
    }
    onArduinoOutput(event: ArduinoEvent): void { this.output.fire(event); }
    private observeProject(): void {
        const scope = `${this.embedded.projectGeneration}:${this.path}`;
        if (scope === this.scope) { return; }
        this.scope = scope; ++this.generation; ++this.refreshSequence; ++this.configureSequence;
        this.project = undefined; this.lastOperation = undefined; this.pinned = undefined; this.boards = []; this.options = []; this.ports = []; this.error = '';
        this.loading = false; this.configuring = false; this.buildToken = undefined; this.builtRevision = -1; this.simulationReady = false; this.simulationError = '';
        this.embedded.arduinoMonitorConfig = { baud: 115200, encoding: 'utf-8' };
        if (this.path) { this.embedded.monitorPort = ''; void this.refresh(); void this.refreshOperation(); }
        this.fire();
    }
    async refresh(): Promise<void> {
        const path = this.path, generation = this.generation, sequence = ++this.refreshSequence;
        if (!path) { return; }
        const current = (): boolean => this.path === path && this.generation === generation && this.refreshSequence === sequence;
        this.loading = true; this.error = ''; this.fire();
        try {
            const project = await this.service.inspect(path);
            if (!current()) { return; }
            this.project = project;
            this.pinned = project.identity ?? this.pinned;
            await this.embedded.applyArduinoMonitorSettings(project.monitor, project.port);
            if (!current()) { return; }
            const results = await Promise.allSettled([this.service.boards(path), this.service.boardOptions(path), this.refreshPorts()]);
            if (!current()) { return; }
            if (results[0].status === 'fulfilled') { this.boards = results[0].value; }
            if (results[1].status === 'fulfilled') { this.options = results[1].value; }
            for (const result of results) { if (result.status === 'rejected' && project.ready) { this.error = result.reason instanceof Error ? result.reason.message : String(result.reason); break; } }
        } catch (cause) { if (current()) { this.error = cause instanceof Error ? cause.message : String(cause); } }
        finally { if (current()) { this.loading = false; await this.reconcile(this.ports); this.fire(); this.embedded.fire(); await this.selectDefaultUart(); } }
    }
    async maintenanceCompleted(action: ArduinoMaintenance): Promise<void> {
        if (!this.path || !this.project || this.project.path !== this.path || action.kind === 'clean') { return; }
        if (action.kind === 'import' || action.kind === 'download') {
            if (this.project.missingPack) {
                this.project = { ...this.project, ready: false, missingPack: undefined };
                this.error = ''; this.fire();
            }
            return; // Only explicit preparation or a build may expand an imported compiler.
        }
        if (this.project.chip === action.chip && !this.busy) {
            ++this.libraryRevision;
            await this.refresh();
        }
    }
    async refreshPorts(): Promise<void> {
        const generation = this.generation, path = this.path;
        if (!path) { return; }
        const ports = await this.service.ports();
        if (generation !== this.generation || path !== this.path) { return; }
        this.ports = ports;
        await this.reconcile(ports);
        if (generation !== this.generation || path !== this.path) return;
        this.embedded.ports = ports.map(port => ({ path: port.path, description: port.label ?? '', vid: port.vid, pid: port.pid, serial_number: port.serialNumber }));
        this.fire();
        await this.selectDefaultUart();
    }
    private async reconcile(ports: ArduinoPort[]): Promise<void> {
        const held = this.pinned;
        if (held && this.selectedPort === held.path && !this.busy && !this.loading) {
            const same = ports.filter(p => held.serialNumber ? p.serialNumber === held.serialNumber && p.vid === held.vid
                : p.path === held.path && p.vid === held.vid && p.pid === held.pid && !p.serialNumber);
            if (same.length === 1 && same[0].path !== held.path && held.serialNumber) {
                await this.configure({ port: same[0].path });
            } else if (same.length > 1 || (!same.length && ports.some(p => p.path === held.path))) {
                await this.configure({ port: '' });
                this.error = '串口身份变化或存在多个相同设备，请重新选择。';
            } else if (same.length === 1) this.pinned = same[0];
        }
        this.pinned ??= ports.find(p => p.path === this.selectedPort);
    }
    private async selectDefaultUart(): Promise<void> {
        if (!this.project || this.project.port !== undefined || this.busy || this.loading || this.embedded.monitorBusy) { return; }
        const port = preferredArduinoUartPort(this.ports);
        if (port) { await this.configure({ port: port.path }); }
    }
    async configure(change: Omit<ArduinoConfigureRequest, 'path'>): Promise<boolean> {
        if (!this.path || this.busy || this.loading || this.embedded.monitorBusy) { return false; }
        const path = this.path, generation = this.generation, sequence = ++this.configureSequence;
        const current = (): boolean => path === this.path && generation === this.generation && sequence === this.configureSequence;
        this.configuring = true; this.error = ''; this.fire(); this.embedded.fire();
        try {
            const project = await this.service.configure({ path, ...change, ...(change.port ? { identity: this.ports.find(p => p.path === change.port) } : {}) });
            if (!current()) { return false; }
            this.project = this.project?.missingPack
                ? { ...project, ready: false, missingPack: this.project.missingPack } : project;
            if (change.port !== undefined) this.pinned = this.ports.find(p => p.path === change.port);
            if (change.fqbn || change.options) { this.embedded.setDiagnostics([]); this.embedded.lastBuild = undefined; this.buildToken = undefined; this.builtRevision = -1; this.simulationReady = false; this.simulationError = ''; this.embedded.sourceChanged(path + '/sketch.yaml', true); }
            await this.embedded.applyArduinoMonitorSettings(project.monitor, project.port);
            if (!current()) { return false; }
            if (change.fqbn || change.options) {
                const options = await this.service.boardOptions(path);
                if (!current()) { return false; } this.options = options;
            }
            return true;
        } catch (cause) {
            if (current()) { this.error = cause instanceof Error ? cause.message : String(cause); this.embedded.monitorError = this.error; }
            return false;
        } finally { if (current()) { this.configuring = false; this.fire(); this.embedded.fire(); } }
    }
}
