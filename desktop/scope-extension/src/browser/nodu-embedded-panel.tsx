// SPDX-License-Identifier: MIT
import * as React from '@theia/core/shared/react';
import { inject, injectable, postConstruct } from '@theia/core/shared/inversify';
import { ReactWidget } from '@theia/core/lib/browser';
import { ClipboardService } from '@theia/core/lib/browser/clipboard-service';
import { EditorManager } from '@theia/editor/lib/browser/editor-manager';
import { URI } from '@theia/core/lib/common/uri';
import { BinaryBuffer } from '@theia/core/lib/common/buffer';
import { FileDialogService } from '@theia/filesystem/lib/browser/file-dialog';
import { FileService } from '@theia/filesystem/lib/browser/file-service';
import { MonitorSnapshot, logLine, monitorLog } from '../common/nodu-monitor-log';
import { CommandService, Emitter } from '@theia/core/lib/common';
import { Message } from '@theia/core/shared/@lumino/messaging';
import { C_COMMANDS } from './nodu-embedded-commands';
import { Diagnostic } from '../common/nodu-embedded-protocol';
import { NoduEmbeddedModel, PanelTab } from './nodu-embedded-model';
import { NoduSelect } from './nodu-select';
import { EspInspector } from './nodu-esp-inspector';
import { NoduArduinoModel } from './nodu-arduino-model';
import { SizeSection } from './nodu-size-view';

const LINE_ENDINGS: Record<string, string> = { lf: '\n', cr: '\r', crlf: '\r\n', none: '' };
const LINE_ENDING_OPTIONS = [
    { value: 'crlf', label: '\\r\\n' }, { value: 'lf', label: '\\n' },
    { value: 'cr', label: '\\r' }, { value: 'none', label: '无' },
];

/** Bottom panel for C projects: 问题 · 串口监视器 · 编译输出 (UI-DESIGN §7). */
@injectable()
export class NoduEmbeddedPanel extends ReactWidget {
    static readonly ID = 'nodu:c-panel';
    static readonly LABEL = '问题与输出';
    @inject(NoduEmbeddedModel) protected readonly model!: NoduEmbeddedModel;
    @inject(NoduArduinoModel) protected readonly arduino!: NoduArduinoModel;
    private inspect?: 'plot' | 'crash';
    @inject(EditorManager) protected readonly editors!: EditorManager;
    @inject(ClipboardService) protected readonly clipboard!: ClipboardService;
    @inject(FileDialogService) protected readonly dialogs!: FileDialogService;
    @inject(FileService) protected readonly files!: FileService;
    @inject(CommandService) protected readonly commands!: CommandService;
    private readonly monitorRef = React.createRef<HTMLPreElement>();
    private readonly outputRef = React.createRef<HTMLPreElement>();
    private follow = true;
    private draft = '';
    private lineEnding = 'crlf';
    private hex = false;
    private timestamps = false;
    private paused: MonitorSnapshot | undefined;
    private sending = false;
    private frame: number | undefined;
    private sizeOpen: boolean | undefined;

    @postConstruct()
    protected init(): void {
        this.id = NoduEmbeddedPanel.ID;
        this.title.label = NoduEmbeddedPanel.LABEL;
        this.title.iconClass = 'codicon codicon-output';
        this.title.closable = false;
        this.addClass('scope-widget');
        this.addClass('nodu-c-panel');
        this.toDispose.push(this.model.onDidChange(() => this.update()));
        this.toDispose.push(this.model.onDidChangeProject(() => { this.paused = undefined; this.follow = true; this.sizeOpen = undefined; this.update(); }));
        const refreshPorts = (): void => {
            if (this.isVisible && this.model.panelTab === 'monitor' && !document.hidden) { void this.model.refreshPorts(); }
        };
        const portTimer = window.setInterval(refreshPorts, 2000);
        window.addEventListener('focus', refreshPorts);
        document.addEventListener('visibilitychange', refreshPorts);
        this.toDispose.push({ dispose: () => {
            window.clearInterval(portTimer); window.removeEventListener('focus', refreshPorts);
            document.removeEventListener('visibilitychange', refreshPorts);
        } });
        // Serial data arrives every 40 ms; repaint at most once per frame.
        this.toDispose.push(this.model.onDidMonitor(() => {
            if (this.paused) { return; }
            if (this.frame !== undefined) { return; }
            this.frame = requestAnimationFrame(() => { this.frame = undefined; this.update(); requestAnimationFrame(() => this.scroll()); });
        }));
        this.toDispose.push({ dispose: () => { if (this.frame !== undefined) { cancelAnimationFrame(this.frame); } } });
        this.update();
    }

    private scroll(): void {
        const node = this.model.panelTab === 'monitor' ? this.monitorRef.current : this.outputRef.current;
        if (node && this.follow && !(this.model.panelTab === 'monitor' && this.paused)) { node.scrollTop = node.scrollHeight; }
    }

    private async open(d: Diagnostic): Promise<void> {
        if (!d.absolute) { return; }
        const line = Math.max(0, (d.line ?? 1) - 1);
        const character = Math.max(0, (d.column ?? 1) - 1);
        await this.editors.open(URI.fromFilePath(this.model.toLocal(d.absolute)), { mode: 'activate', selection: { start: { line, character }, end: { line, character } } });
    }

    private tab(id: PanelTab, label: string, badge?: number): React.ReactNode {
        const selected = this.model.panelTab === id;
        return <button role="tab" id={`nodu-c-tab-${id}`} aria-selected={selected} aria-controls={`nodu-c-pane-${id}`} tabIndex={selected ? 0 : -1}
            className={`nodu-c-tab${selected ? ' nodu-c-tab-on' : ''}`}
            onKeyDown={event => {
                const tabs: PanelTab[] = ['problems', 'monitor', 'output'];
                const index = tabs.indexOf(id);
                const next = event.key === 'ArrowRight' ? tabs[(index + 1) % 3] : event.key === 'ArrowLeft' ? tabs[(index + 2) % 3]
                    : event.key === 'Home' ? tabs[0] : event.key === 'End' ? tabs[2] : undefined;
                if (next) { event.preventDefault(); this.model.panelTab = next; this.update(); requestAnimationFrame(() => this.node.querySelector<HTMLButtonElement>(`#nodu-c-tab-${next}`)?.focus()); }
            }}
            onClick={() => { this.model.panelTab = id; if (id === 'monitor') { void this.model.refreshPorts(); } this.follow = true; this.update(); requestAnimationFrame(() => this.scroll()); }}>
            {label}{badge ? <span className="nodu-c-badge" aria-label={`${badge} 个错误`}>{badge}</span> : null}
        </button>;
    }

    /** Set when the bottom panel hosts this widget; its header then provides the page tabs and actions. */
    private hosted = false;
    private readonly chromeChanged = new Emitter<void>();
    readonly onDidChangeChrome = this.chromeChanged.event;
    protected override onUpdateRequest(msg: Message): void {
        super.onUpdateRequest(msg);
        this.chromeChanged.fire();
    }
    headerActions(): React.ReactNode { return this.actions(); }
    setView(view: PanelTab): void {
        this.hosted = true;
        if (this.model.panelTab !== view) { this.model.panelTab = view; this.follow = true; }
        if (view === 'monitor') { void this.model.refreshPorts(); }
        this.update();
        requestAnimationFrame(() => this.scroll());
    }

    protected render(): React.ReactNode {
        const model = this.model;
        const errors = model.errors.length;
        return <div className={`nodu-c-panel-content${this.hosted ? ' nodu-c-hosted' : ''}`}>
            {!this.hosted && <div className="nodu-c-panel-bar">
                <div role="tablist" aria-label="问题与输出" className="nodu-c-tabs">
                    {this.tab('problems', '问题', errors)}
                    {this.tab('monitor', '串口监视器')}
                    {this.tab('output', '编译输出')}
                </div>
                <span className="nodu-c-panel-actions">{this.actions()}</span>
            </div>}
            <div className="nodu-c-pane" id={`nodu-c-pane-${model.panelTab}`} role="tabpanel" aria-labelledby={`nodu-c-tab-${model.panelTab}`}>
                {model.panelTab === 'problems' && this.problems()}
                {model.panelTab === 'monitor' && this.monitor()}
                {model.panelTab === 'output' && <div className="nodu-c-output">
                    <pre ref={this.outputRef} className="nodu-c-log" tabIndex={0} aria-label="编译与下载输出" onScroll={this.onScroll}>{model.output.join('\n')}</pre>
                    {/* The hosted panel has no 问题 page of its own: capacity and size follow the build log. */}
                    {this.hosted && this.sizeSection()}
                </div>}
            </div>
        </div>;
    }

    private readonly onScroll = (event: React.UIEvent<HTMLPreElement>): void => {
        const node = event.currentTarget;
        this.follow = node.scrollHeight - node.scrollTop - node.clientHeight < 24;
    };

    private actions(): React.ReactNode {
        const model = this.model;
        if (model.panelTab === 'monitor') {
            return <>
                {this.hosted && <div className="nodu-c-monitor-conn">{this.connection()}</div>}
                {this.hosted && <span className="nodu-panel-divider" aria-hidden="true"/>}
                {model.isArduino && (['plot', 'crash'] as const).map(mode => <button key={mode} className="nodu-panel-icon"
                    aria-pressed={this.inspect === mode} aria-label={mode === 'plot' ? '串口绘图' : '崩溃定位'} title={mode === 'plot' ? '串口绘图与 CSV' : '崩溃定位'}
                    onClick={() => { this.inspect = this.inspect === mode ? undefined : mode; this.update(); }}>
                    <i className={'codicon codicon-' + (mode === 'plot' ? 'graph-line' : 'bug')} aria-hidden="true"/></button>)}
                <button className="nodu-panel-icon" aria-pressed={this.timestamps} aria-label="时间戳" title="时间戳" disabled={this.hex} onClick={() => { this.timestamps = !this.timestamps; this.update(); }}><i className="codicon codicon-history" aria-hidden="true"/></button>
                <button className="nodu-panel-icon" aria-pressed={!!this.paused} aria-label={this.paused ? '继续显示' : '暂停显示'} title={this.paused ? '继续显示' : '暂停显示，继续接收'} onClick={() => { this.paused = this.paused ? undefined : this.snapshot(); this.follow = !this.paused; this.update(); requestAnimationFrame(() => this.scroll()); }}><i className={`codicon codicon-${this.paused ? 'play' : 'debug-pause'}`} aria-hidden="true"/></button>
                <button className="nodu-panel-icon" aria-pressed={this.hex} aria-label="十六进制显示" title="十六进制显示" onClick={() => { this.hex = !this.hex; this.update(); }}><i className="codicon codicon-symbol-numeric" aria-hidden="true"/></button>
                <button className="nodu-panel-icon" aria-label="保存日志" title="保存日志" onClick={() => void this.saveLog()}><i className="codicon codicon-save" aria-hidden="true"/></button>
                <button className="nodu-panel-icon" aria-label="复制输出" title="复制输出" onClick={() => void this.clipboard.writeText(monitorLog(this.snapshot(), this.hex, this.timestamps))}><i className="codicon codicon-copy" aria-hidden="true"/></button>
                <button className="nodu-panel-icon" aria-label="清空" title="清空" onClick={() => { model.clearMonitor(); if (this.paused) { this.paused = { lines: [], partial: '', hex: '' }; } this.update(); }}><i className="codicon codicon-clear-all" aria-hidden="true"/></button>
            </>;
        }
        if (model.panelTab === 'output') {
            return <>{model.isC && <button className="nodu-panel-icon" aria-label="打开产物目录" title="打开 BIN/HEX 所在目录" onClick={() => void this.commands.executeCommand(C_COMMANDS.openBuildLocation)}><i className="codicon codicon-folder-opened" aria-hidden="true"/></button>}
                <button className="nodu-panel-icon" aria-label="复制输出" title="复制输出" onClick={() => void this.clipboard.writeText(model.output.join('\n'))}><i className="codicon codicon-copy" aria-hidden="true"/></button></>;
        }
        return null;
    }

    private async revealSource(file: string): Promise<void> {
        const root = this.model.project?.path;
        if (!root) { return; }
        await this.editors.open(URI.fromFilePath(this.model.toLocal(root)).resolve(file), { mode: 'activate' });
    }

    private sizeSection(): React.ReactNode {
        const build = this.model.lastBuild;
        if (!build?.capacity) { return null; }
        const model = this.model;
        const id = build.receipt?.buildId || build.buildId;
        const suffix = typeof id === 'string' && id ? ' · ' + id.slice(0, 8) : '';
        if (model.isArduino) {
            return <div className="nodu-c-build-summary" aria-label="Arduino 构建记录">
                {build.ok && <strong title={id}>Arduino CLI 构建通过{suffix}</strong>}
                {model.diagnosticsStale && <span>源码已更改</span>}
                {Object.entries(build.capacity).map(([region, size]) =>
                    <span key={region}>{region === 'FLASH' ? '应用分区' : '静态 RAM'}　{size.used.toLocaleString()} / {size.size.toLocaleString()} B · {size.percent}%</span>)}
            </div>;
        }
        const keil = build.keil;
        return <>
            {build.ok && <div className="nodu-c-build-summary" aria-label="构建记录">
                <strong title={id}>GCC 构建通过{suffix}</strong>
                {model.diagnosticsStale && <span>源码已更改</span>}
                {keil && <span>Keil 兼容检查通过</span>}
                {keil?.compilation === 'unavailable' && <span>本机未检测到 Keil，未实编</span>}
                {keil?.compilation === 'passed' && keil.targets.map(target =>
                    <span key={target.name} title={target.log}>{target.name} 实编通过{target.warnings ? ' · ' + target.warnings + ' 个警告' : ''}</span>)}
            </div>}
            <SizeSection capacity={build.capacity} report={build.size ?? model.sizeReport} loading={model.sizeLoading} error={model.sizeError || build.sizeError?.message || ''}
                open={this.sizeOpen} reveal={file => void this.revealSource(file)}
                toggle={open => {
                    this.sizeOpen = open; this.update();
                    if (open && !build.size && !model.sizeReport && build.ok && !this.model.diagnosticsStale) { void model.loadSizeReport(); }
                }}/>
        </>;
    }

    private problems(): React.ReactNode {
        const build = this.model.lastBuild;
        if (!build) { return <p className="nodu-c-empty">尚未编译</p>; }
        const capacity = this.sizeSection();
        if (!build.diagnostics.length) {
            return <div>{this.model.diagnosticsStale && <p className="nodu-c-stale" role="status">已过期</p>}{capacity}<p className="nodu-c-empty">{build.ok ? '没有错误或警告。' : '编译失败，请查看编译输出。'}</p></div>;
        }
        return <div className={this.model.diagnosticsStale ? 'nodu-c-diagnostics-stale' : ''}>
            {this.model.diagnosticsStale && <p className="nodu-c-stale" role="status">已过期</p>}
            {capacity}
            <ul className="nodu-c-problems" aria-label="编译问题">
                {build.diagnostics.map((d, index) => <li key={index} className={`nodu-c-problem nodu-c-${d.severity}`}>
                    <button className="nodu-c-problem-head" onClick={() => void this.open(d)} disabled={!d.absolute}>
                        <i className={`codicon codicon-${d.severity === 'error' ? 'error' : 'warning'}`} aria-label={d.severity === 'error' ? '错误' : '警告'}/>
                        <span className="nodu-c-problem-title">{d.explanation?.title ?? d.message}</span>
                        {d.file && <span className="nodu-c-problem-where">{d.file}{d.line ? `:${d.line}` : ''}{d.column ? `:${d.column}` : ''}</span>}
                    </button>
                    {d.explanation && <div className="nodu-c-problem-body">
                        <p>{d.explanation.explain}</p>
                        <p><strong>改法：</strong>{d.explanation.fix}</p>
                    </div>}
                    <p className="nodu-c-problem-raw">{d.inSdk ? '来自 HAL：' : ''}编译器原文：{d.message}</p>
                    {d.notes?.map((note, i) => <p key={i} className="nodu-c-problem-raw">↳ {note.file}:{note.line} {note.message}</p>)}
                </li>)}
            </ul>
        </div>;
    }

    private monitor(): React.ReactNode {
        const model = this.model;
        const rtt = model.monitorSource === 'rtt';
        const state = rtt ? model.rtt : model.monitor;
        const snapshot = this.snapshot();
        const canSend = state.open && state.state === 'open' && !model.monitorLocked;
        const send = async (): Promise<void> => {
            if (!this.draft || this.sending || !canSend) { return; }
            const draft = this.draft;
            this.sending = true; this.update();
            try {
                const sent = await model.sendMonitor(draft + (LINE_ENDINGS[this.lineEnding] ?? ''));
                if (sent && this.draft === draft) { this.draft = ''; }
            } catch (error) { model.monitorError = error instanceof Error ? error.message : '发送失败'; }
            finally { this.sending = false; this.update(); }
        };
        return <div className="nodu-c-monitor">
            {/* Hosted: shown only when the panel is too narrow for the header row (CSS container query). */}
            <div className={`nodu-c-monitor-bar${this.hosted ? ' nodu-c-monitor-bar-hosted' : ''}`}>{this.connection()}</div>
            {model.monitorError && <div className="nodu-c-monitor-error" role="alert">{model.monitorError}</div>}
            {model.isArduino && this.inspect ? <EspInspector key={this.arduino.path + this.inspect} mode={this.inspect} snapshot={snapshot} model={this.arduino}
                reveal={async (file, line) => { await this.editors.open(URI.fromFilePath(model.toLocal(file)), { mode: 'activate', selection: { start: { line: line - 1, character: 0 } } }); }}
                save={async text => {
                    const uri = await this.dialogs.showSaveDialog({ title: '导出串口采样', saveLabel: '导出', inputValue: 'samples.csv' });
                    if (uri) await this.files.writeFile(uri, BinaryBuffer.fromString(text));
                }}/> : <pre ref={this.monitorRef} className="nodu-c-log nodu-c-monitor-log" tabIndex={0} aria-label={rtt ? 'RTT 输出' : '串口输出'} aria-live="off" onScroll={this.onScroll}>
                {this.hex ? snapshot.hex : <>
                    {snapshot.lines.map((line, index) => <div key={index} className={`nodu-c-line-${line.kind}`}>{logLine(line, this.timestamps)}</div>)}
                    {snapshot.partial && <div className="nodu-c-line-data">{logLine({ text: snapshot.partial, kind: 'data', at: snapshot.partialAt }, this.timestamps)}</div>}
                </>}
            </pre>}
            <div className="nodu-c-monitor-input">
                <input aria-label={rtt ? '发送到 RTT' : '发送到串口'} placeholder="发送到开发板" value={this.draft} disabled={!canSend || this.sending}
                    onChange={event => { this.draft = event.currentTarget.value; this.update(); }}
                    onKeyDown={event => { if (event.key === 'Enter' && !(event.nativeEvent as KeyboardEvent).isComposing && event.keyCode !== 229) { event.preventDefault(); void send(); } }}/>
                <NoduSelect aria-label="发送行尾" className="nodu-c-monitor-ending" value={this.lineEnding} options={LINE_ENDING_OPTIONS}
                    onChange={value => { this.lineEnding = value; this.update(); }}/>
                <button className="theia-button secondary" disabled={!canSend || !this.draft || this.sending} onClick={() => void send()}>发送</button>
            </div>
        </div>;
    }

    /** Port, baud, encoding and open/close; in the bottom panel these sit in its header row. */
    private connection(): React.ReactNode {
        const model = this.model;
        const config = model.monitorConfig;
        // RTT (channel 0 over the ST-LINK) is offered beside the serial ports; it needs no port.
        const rtt = model.monitorSource === 'rtt';
        const rttAvailable = !!model.project && !model.isArduino;
        const state = rtt ? model.rtt : model.monitor;
        const status = state.state === 'open' ? '已连接'
            : state.state === 'disconnected' ? (rtt ? '已断开' : '等待重连')
            : state.state === 'connecting' ? '连接中'
            : state.state === 'lent' || state.state === 'suspended' ? '下载中' : '未连接';
        const source = rtt ? state.port || 'rtt:0' : model.monitorPort;
        return <>
                <span className={`nodu-c-monitor-state nodu-c-monitor-${state.state}`} role="status" title={state.message || status}><span className="scope-status-dot" aria-hidden="true"/><span className="nodu-c-monitor-label">{status}</span></span>
            <NoduSelect aria-label="串口" className="nodu-c-monitor-port" disabled={model.monitorSettingsLocked || state.state === 'lent'} value={source}
                options={[{ value: '', label: '选择串口' },
                    ...(model.monitorPort && !model.ports.some(port => port.path === model.monitorPort) ? [{ value: model.monitorPort, label: `${model.monitorPort.replace('/dev/', '')}（未连接）` }] : []),
                    ...model.ports.map(port => ({ value: port.path, label: port.path.replace('/dev/', '') })),
                    ...(rttAvailable ? [{ value: 'rtt:0', label: 'RTT（ST-LINK）', detail: '通道 0' }] : [])]}
                onChange={value => {
                    if (value.startsWith('rtt:')) { model.setMonitorSource?.('rtt'); return; }
                    if (rtt) { model.setMonitorSource?.('serial'); }
                    model.setMonitorPort(value);
                }}/>
            {!rtt && <NoduSelect aria-label="波特率" className="nodu-c-monitor-baud" disabled={model.monitorSettingsLocked || state.state === 'lent'} value={config.baud}
                options={[9600, 19200, 38400, 57600, 115200, 230400, 460800, 921600].map(value => ({ value, label: String(value) }))}
                onChange={value => void model.setOption('monitorBaud', Number(value))}/>}
            <NoduSelect aria-label="编码" className="nodu-c-monitor-encoding" disabled={model.monitorSettingsLocked || state.state === 'lent'} value={config.encoding}
                options={[{ value: 'utf-8', label: 'UTF-8' }, { value: 'gbk', label: 'GBK' }]}
                onChange={value => void model.setOption('monitorEncoding', value)}/>
            <button className="theia-button secondary" aria-busy={model.monitorBusy} disabled={(!rtt && !model.monitorPort) || model.monitorLocked || state.state === 'lent'} onClick={() => void model.toggleMonitor()}>{state.open ? '关闭' : '打开'}</button>
        </>;
    }

    private snapshot(): MonitorSnapshot {
        return this.paused ?? { lines: [...this.model.monitorLines], partial: this.model.monitorPartial,
            partialAt: this.model.monitorPartialAt, hex: this.model.monitorHex ?? this.model.monitorBytes.hex() };
    }

    private async saveLog(): Promise<void> {
        const text = monitorLog(this.snapshot(), this.hex, this.timestamps);
        try {
            const uri = await this.dialogs.showSaveDialog({ title: '保存串口日志', saveLabel: '保存', inputValue: `serial-${new Date().toISOString().replace(/[:.]/g, '-')}.log` });
            if (uri) { await this.files.writeFile(uri, BinaryBuffer.fromString(text)); }
        } catch (error) { this.model.monitorError = `保存失败：${error instanceof Error ? error.message : String(error)}`; this.update(); }
    }
}
