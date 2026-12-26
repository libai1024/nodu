// SPDX-License-Identifier: MIT
import * as React from '@theia/core/shared/react';
import { inject, injectable, postConstruct } from '@theia/core/shared/inversify';
import { CommandRegistry, CommandService, MenuModelRegistry } from '@theia/core/lib/common';
import { CommonMenus, ReactWidget } from '@theia/core/lib/browser';
import { ConfirmDialog } from '@theia/core/lib/browser/dialogs';
import { BinaryBuffer } from '@theia/core/lib/common/buffer';
import { FileDialogService } from '@theia/filesystem/lib/browser/file-dialog';
import { FileService } from '@theia/filesystem/lib/browser/file-service';
import { AbstractViewContribution } from '@theia/core/lib/browser/shell/view-contribution';
import URI from '@theia/core/lib/common/uri';
import { EditorManager } from '@theia/editor/lib/browser/editor-manager';
import { WorkspaceService } from '@theia/workspace/lib/browser/workspace-service';
import { NoduEmbeddedModel } from './nodu-embedded-model';
import { NoduTutorModel } from './nodu-tutor-model';
import { TUTOR_COMMANDS } from './nodu-tutor-hints';
import { NODU_PROJECT_MENU } from './scope-workbench';
import { WorkbenchPaneProps } from '../common/nodu-workbench';
import { NoduSourceDebug } from './nodu-source-debug';
import { DebugPane } from './nodu-debug-pane';
import { KeilImportPane } from './nodu-keil-import';
import { PeripheralsPane } from './nodu-peripherals-pane';
import { BuildProfilesPane, DeliveryPane, TelemetryPane, ToolkitsPane } from './nodu-workbench-panes';
import { CloudPane } from './nodu-cloud';
import { ObserveHost, ObservePane } from './nodu-observe-pane';
import { C_COMMANDS } from './nodu-embedded-commands';
import { ProjectStatus } from '../common/nodu-embedded-protocol';

/** Placeholder for the observation tab; the widget renders it with its own host. */
const ObserveTab = (): null => null;
const PANES = [
    ['debug', '在线调试', DebugPane], ['observe', '实时观测', ObserveTab], ['keil', 'Keil 导入', KeilImportPane],
    ['peripherals', '外设与接线', PeripheralsPane], ['telemetry', '运行观测', TelemetryPane],
    ['profiles', '构建配置', BuildProfilesPane], ['delivery', '工程交付', DeliveryPane],
    ['toolkits', '工具包', ToolkitsPane],
    ['cloud', 'OneNET / MQTT', CloudPane],
] as const;
export const WORKBENCH_COMMAND = 'nodu.workbench.open';

@injectable()
export class NoduWorkbenchWidget extends ReactWidget {
    static readonly ID = 'nodu:embedded-workbench';
    static readonly LABEL = '开发工作台';
    @inject(NoduSourceDebug) protected readonly source!: NoduSourceDebug;
    @inject(NoduEmbeddedModel) protected readonly model!: NoduEmbeddedModel;
    @inject(EditorManager) protected readonly editors!: EditorManager;
    @inject(WorkspaceService) protected readonly workspace!: WorkspaceService;
    @inject(CommandService) protected readonly commands!: CommandService;
    @inject(NoduTutorModel) protected readonly tutor!: NoduTutorModel;
    @inject(FileDialogService) protected readonly fileDialogs!: FileDialogService;
    @inject(FileService) protected readonly files!: FileService;
    private selected: string = 'debug';
    private error = '';
    private projectPath?: string;

    @postConstruct()
    protected init(): void {
        this.id = NoduWorkbenchWidget.ID;
        this.title.label = NoduWorkbenchWidget.LABEL;
        this.title.caption = '调试、外设、构建与交付';
        this.title.closable = true;
        this.title.iconClass = 'codicon codicon-tools';
        this.addClass('nodu-workbench');
        this.node.tabIndex = -1;
        this.toDispose.push(this.model.onDidChange(() => {
            const next = this.model.project?.path;
            if (this.projectPath && next !== this.projectPath) {
                const previous = this.projectPath;
                void this.model.call('workbench', { path: previous, action: 'debug.stop' }).catch(() => undefined);
            }
            this.projectPath = next;
            this.update();
        }));
        this.projectPath = this.model.project?.path;
        this.update();
    }

    protected onActivateRequest(): void { this.node.focus(); }

    override dispose(): void {
        if (this.projectPath) void this.model.call('workbench', { path: this.projectPath, action: 'debug.stop' }).catch(() => undefined);
        super.dispose();
    }

    selectPane(id: string): void { if (PANES.some(pane => pane[0] === id)) { this.selected = id; this.update(); } }

    private readonly observeHost: ObserveHost = {
        call: (method, args) => this.model.call(method, args),
        subscribe: listener => this.model.onDidEvent(({ event, data }) => listener(event, data)),
        probe: () => this.model.probe,
        confirm: (title, msg, ok) => new ConfirmDialog({ title, msg, ok, cancel: '取消' }).open().then(value => value === true),
        savePng: async (fileName, png) => {
            const uri = await this.fileDialogs.showSaveDialog({ title: '保存显存画面', saveLabel: '保存', inputValue: fileName });
            if (uri) { await this.files.writeFile(uri, BinaryBuffer.wrap(Uint8Array.from(atob(png), char => char.charCodeAt(0)))); }
        },
        saveWatch: async watch => {
            const project = this.model.project;
            if (!project) { return; }
            this.model.settingsChanged(await this.model.call<ProjectStatus>('setProjectOptions', { path: project.path, options: { watch } }));
        },
    };

    protected render(): React.ReactNode {
        const project = this.model.project;
        if (!project) return <div className="nodu-workbench-empty"><h2>开发工作台</h2><p>打开 STM32 工程后，可在这里调试、管理外设、构建和交付。</p></div>;
        const Pane = PANES.find(pane => pane[0] === this.selected)?.[2] || DebugPane;
        const props: WorkbenchPaneProps = {
            project,
            call: async (action, args = {}) => {
                try { return await this.model.call('workbench', { ...args, path: project.path, action }); }
                finally {
                    if (this.model.workbenchProgress?.action === action) { this.model.workbenchProgress = undefined; this.model.fire(); }
                }
            },
            refresh: () => this.model.reload(),
            reveal: async (file, line) => {
                const uri = file.startsWith('/') || /^[A-Za-z]:[\\/]/.test(file)
                    ? URI.fromFilePath(file) : URI.fromFilePath(project.path).resolve(file.replace(/\\/g, '/'));
                await this.editors.open(uri, { mode: 'activate', ...(line ? { selection: { start: { line: Math.max(0, line - 1), character: 0 } } } : {}) });
            },
            openProject: async path => { await this.workspace.open(URI.fromFilePath(path), { preserveWindow: true }); },
            explain: async text => {
                await this.commands.executeCommand(TUTOR_COMMANDS.openPanel);
                this.tutor.setMode('ask');
                const draft = this.tutor.drafts[this.tutor.mode];
                const evidence = { project: project.path, chip: project.chip.id, build: project.currentBuild?.bundle,
                    sourceBuildStale: project.buildStale, evidence: text };
                this.tutor.setDraft((draft ? draft + '\n\n' : '') + '请结合当前工程和以下运行证据定位问题，并给出下一步检查建议。\n' + JSON.stringify(evidence, null, 2));
            },
        };
        return <div className="nodu-workbench-shell">
            <header className="nodu-workbench-heading"><div><h1>开发工作台</h1><p>{project.name} · {project.chip.name}</p></div>
                {!project.trusted && project.toolkit.ok && <button onClick={() => void this.model.call('trustProject', { path: project.path }).then(() => this.model.reload()).catch(error => { this.error = (error as Error).message; this.update(); })}>信任此工程并启用开发操作</button>}
            </header>
            {!project.toolkit.ok && <p role="alert" className="nodu-workbench-error">{project.toolkit.message || '工具包需要检查'} <button onClick={() => this.selectPane('toolkits')}>打开工具包管理</button></p>}
            {project.manifestError && <p role="alert" className="nodu-workbench-error">{project.manifestError.message} <button onClick={() => void this.commands.executeCommand(C_COMMANDS.openManifest)}>打开 nodu.json</button></p>}
            {this.error && <p role="alert" className="nodu-workbench-error">{this.error}</p>}
            {this.model.workbenchProgress && <p className="nodu-workbench-progress" role="status">{this.model.workbenchProgress.text}</p>}
            <nav className="nodu-workbench-tabs" aria-label="工作台功能" role="tablist">{PANES.map(([id, name]) => <button key={id} id={`nodu-wb-tab-${id}`} role="tab" aria-selected={this.selected === id} aria-controls="nodu-wb-content" tabIndex={this.selected === id ? 0 : -1}
                onKeyDown={event => {
                    const index = PANES.findIndex(pane => pane[0] === id);
                    const next = event.key === 'ArrowRight' ? (index + 1) % PANES.length : event.key === 'ArrowLeft' ? (index + PANES.length - 1) % PANES.length : undefined;
                    if (next === undefined) return;
                    event.preventDefault(); this.selected = PANES[next][0]; this.update();
                    requestAnimationFrame(() => this.node.querySelector<HTMLButtonElement>(`#nodu-wb-tab-${this.selected}`)?.focus());
                }} onClick={() => this.selectPane(id)}>{name}</button>)}</nav>
            <main id="nodu-wb-content" role="tabpanel" aria-labelledby={`nodu-wb-tab-${this.selected}`}>
                {this.selected === 'observe' ? <ObservePane key={project.path + this.selected} project={project} host={this.observeHost}/>
                    : this.selected === 'debug' ? <DebugPane key={project.path + this.selected} {...props} source={this.source} releaseObservation={() => this.model.releaseObservation()}/>
                    : <Pane key={project.path + this.selected} {...props} source={this.source}/>}
            </main>
        </div>;
    }
}

@injectable()
export class NoduWorkbenchContribution extends AbstractViewContribution<NoduWorkbenchWidget> {
    constructor() { super({ widgetId: NoduWorkbenchWidget.ID, widgetName: NoduWorkbenchWidget.LABEL, defaultWidgetOptions: { area: 'main' } }); }
    override registerCommands(commands: CommandRegistry): void {
        commands.registerCommand({ id: WORKBENCH_COMMAND, label: NoduWorkbenchWidget.LABEL, category: 'Nodu' }, {
            execute: async (pane?: string) => { const widget = await this.openView({ activate: true }); if (pane) widget.selectPane(pane); },
        });
    }
    override registerMenus(menus: MenuModelRegistry): void {
        menus.registerMenuAction([...NODU_PROJECT_MENU, '4_develop'], { commandId: 'nodu.debug.start', label: '开始或继续调试', order: '1' });
        menus.registerMenuAction([...NODU_PROJECT_MENU, '4_develop'], { commandId: WORKBENCH_COMMAND, label: '开发工作台…', order: '0' });
        menus.registerMenuAction(CommonMenus.VIEW_VIEWS, { commandId: WORKBENCH_COMMAND, order: 'nodu_workbench' });
    }
}
