// SPDX-License-Identifier: MIT
import * as React from '@theia/core/shared/react';
import { ChipMark, FrameworkMark } from './nodu-project-icon';
import { ARDUINO_COMMANDS } from '../common/nodu-arduino-protocol';
import { NoduArduinoModel } from './nodu-arduino-model';
import { NoduArduinoDevicePanel } from './nodu-arduino-device';
import { ARDUINO_FLASH_COMMAND } from './nodu-arduino-contribution';
import { projectIconIdentity } from '../common/nodu-project-icon';
import { BoxLayout, Widget } from '@theia/core/shared/@lumino/widgets';
import { inject, injectable, postConstruct } from '@theia/core/shared/inversify';
import { CommandContribution, CommandRegistry, CommandService, DisposableCollection, MenuContribution, MenuModelRegistry, MAIN_MENU_BAR, environment } from '@theia/core/lib/common';
import { getThemeMode } from '@theia/core/lib/common/theme';
import { MessageService } from '@theia/core/lib/common/message-service';
import { FrontendApplicationContribution, ApplicationShell, CommonCommands, CommonMenus, KeybindingContribution, KeybindingRegistry, ReactWidget } from '@theia/core/lib/browser';
import { AbstractViewContribution } from '@theia/core/lib/browser/shell/view-contribution';
import { StatusBar, StatusBarAlignment } from '@theia/core/lib/browser/status-bar/status-bar';
import { ThemeService } from '@theia/core/lib/browser/theming';
import { WorkspaceService } from '@theia/workspace/lib/browser/workspace-service';
import { FileNavigatorContribution } from '@theia/navigator/lib/browser/navigator-contribution';
import { FileService } from '@theia/filesystem/lib/browser/file-service';
import { FileDialogService } from '@theia/filesystem/lib/browser/file-dialog';
import { EditorManager } from '@theia/editor/lib/browser/editor-manager';
import { EditorWidget } from '@theia/editor/lib/browser';
import { MonacoEditor } from '@theia/monaco/lib/browser/monaco-editor';
import * as monaco from '@theia/monaco-editor-core';
import { ClipboardService } from '@theia/core/lib/browser/clipboard-service';
import { OutputChannelManager, OutputChannelSeverity } from '@theia/output/lib/browser/output-channel';
import { OutputContribution } from '@theia/output/lib/browser/output-contribution';
import { ScopeSession } from './scope-session';
import { ScopeDeviceWidget, ScopeVisionWidget } from './scope-widgets';
import { registerScopeLanguages } from './scope-languages';
import { NoduDeviceModel } from './nodu-device-client';
import { copyImageParameters } from './nodu-image-clipboard';
import { ScopeLayoutState } from './scope-layout-state';
import { NoduDevicePanel } from './nodu-device-panel';
import { NoduBottomPanelWidget } from './nodu-bottom-panel';
import { NoduBoardFilesContribution } from './nodu-board-files';
import { NoduTutorModel } from './nodu-tutor-model';
import { TUTOR_COMMANDS, TUTOR_MENU } from './nodu-tutor-hints';
import { NoduTutorViewContribution, NoduTutorWidget } from './nodu-tutor-widget';
import { NoduBrand } from './scope-brand';
import { NoduEmbeddedModel } from './nodu-embedded-model';
import { NoduCToolbar, BootGuide } from './nodu-embedded-toolbar';
import { NoduCDevicePanel } from './nodu-embedded-device';
import { createPortal } from 'react-dom';
import '../../style/professional-workbench.css';
import { NoduMinimalAction, ActionIcon } from './nodu-minimal-action';
import { MinimalAction, MINIMAL_ACTIONS } from './nodu-minimal-action-state';
import { NoduMinimalPreferences } from './nodu-minimal-preferences';
import { NoduProfessionalSettings } from './nodu-professional-settings';
import { NoduMinimalSettingsHost } from './nodu-minimal-settings-host';
import { NoduToolbarPopover } from './nodu-toolbar-popover';
import { PreferenceService } from '@theia/core/lib/common/preferences/preference-service';
import { PreferenceScope } from '@theia/core/lib/common/preferences/preference-scope';
import '../../style/minimal-workbench.css';
import { C_COMMANDS, NODU_C_RUN_MENU } from './nodu-embedded-commands';
import { ConfirmDialog } from '@theia/core/lib/browser/dialogs';
import { SCOPE_LIGHT_THEME_ID, SCOPE_THEME_ID } from './scope-theme';
import { OpenerService, open } from '@theia/core/lib/browser/opener-service';
import { URI } from '@theia/core/lib/common/uri';
import { MAIXPY_RELEASES_URL } from './nodu-file-docs';
import { firmwareStatusText, fpsStatusText, serialPortStatusText } from '../common/nodu-status';
import { BOARD_MENU, TOOLS_MENU_GROUPS } from '../common/nodu-tools-menu';
import { ContextMenuRenderer } from '@theia/core/lib/browser/context-menu-renderer';
import { isOSX, isWindows } from '@theia/core/lib/common/os';
import type { NoduUpdateMain, NoduUpdateSnapshot } from '../common/nodu-update-protocol';
import '@theia/core/lib/electron-common/electron-api';
export { ScopeLayoutState } from './scope-layout-state';

/** Toolbar dropdown menus (rendered as context menus under their button). */
export const NODU_PROJECT_MENU = ['nodu-toolbar-project'];
export const NODU_RUN_MENU = ['nodu-toolbar-run'];
export const NODU_MORE_MENU = ['nodu-toolbar-more'];
/** Theia workspace items that a single-project beginner IDE does not expose in 文件. */
const HIDDEN_FILE_MENU_COMMANDS = ['workbench.action.newWindow', 'workspace:openWorkspace', 'workspace:openRecent', 'workspace:addFolder', 'workspace:saveAs', 'workspace:close'];

@injectable()
export class ScopeVisionContribution extends AbstractViewContribution<ScopeVisionWidget> {
    constructor() {
        super({ widgetId: ScopeVisionWidget.ID, widgetName: ScopeVisionWidget.LABEL,
            defaultWidgetOptions: { area: 'right', rank: 100 }, toggleCommandId: 'scope.vision' });
    }
}

@injectable()
export class ScopeDeviceContribution extends AbstractViewContribution<ScopeDeviceWidget> {
    @inject(ScopeLayoutState) protected readonly layoutState!: ScopeLayoutState;
    constructor() {
        super({ widgetId: ScopeDeviceWidget.ID, widgetName: ScopeDeviceWidget.LABEL,
            defaultWidgetOptions: { area: 'right', rank: 200 }, toggleCommandId: 'scope.devices' });
    }
    override async openView(args: { toggle?: boolean } = {}): Promise<ScopeDeviceWidget> {
        this.layoutState.setDeviceOpen(args.toggle ? !this.layoutState.deviceOpen : true);
        return this.widget;
    }
}

@injectable()
export class ScopeConsoleContribution extends AbstractViewContribution<NoduBottomPanelWidget> {
    constructor() {
        super({ widgetId: NoduBottomPanelWidget.ID, widgetName: NoduBottomPanelWidget.LABEL,
            defaultWidgetOptions: { area: 'bottom', rank: 50 } });
    }
}

@injectable()
export class ScopeToolbar extends ReactWidget {
    // Operations whose failure means the user's Python raised, not a device fault.
    private static readonly USER_CODE_OPS = new Set(['执行 REPL', '发送脚本', '运行脚本']);
    @inject(NoduDeviceModel) protected readonly device!: NoduDeviceModel;
    @inject(ScopeLayoutState) protected readonly layoutState!: ScopeLayoutState;
    @inject(CommandService) protected readonly commands!: CommandService;
    @inject(FileService) protected readonly files!: FileService;
    @inject(FileDialogService) protected readonly dialogs!: FileDialogService;
    @inject(EditorManager) protected readonly editors!: EditorManager;
    @inject(ThemeService) protected readonly themes!: ThemeService;
    @inject(ContextMenuRenderer) protected readonly contextMenu!: ContextMenuRenderer;
    @inject(NoduTutorModel) protected readonly tutor!: NoduTutorModel;
    @inject(NoduEmbeddedModel) protected readonly embedded!: NoduEmbeddedModel;
    @inject(CommandRegistry) protected readonly commandRegistry!: CommandRegistry;
    @inject(PreferenceService) protected readonly preferences!: PreferenceService;
    @inject(NoduProfessionalSettings) protected readonly professionalSettings!: NoduProfessionalSettings;
    @inject(MessageService) protected readonly messages!: MessageService;
    @inject(ApplicationShell) protected readonly shell!: ApplicationShell;
    @inject(NoduArduinoModel) protected readonly arduino!: NoduArduinoModel;
    private readonly selectedActions = new Map<string, MinimalAction>();
    private updater?: NoduUpdateMain;
    private updateSnapshot?: NoduUpdateSnapshot;

    setUpdater(updater: NoduUpdateMain | undefined): void {
        this.updater = updater;
        if (updater) { void this.refreshUpdate(); }
    }

    async refreshUpdate(): Promise<void> {
        if (!this.updater) { return; }
        try {
            this.updateSnapshot = await this.updater.getSnapshot();
            this.update();
        } catch { /* Update probe never blocks toolbar controls. */ }
    }

    private async checkUpdate(): Promise<void> {
        if (!this.updater) { return; }
        this.updateSnapshot = await this.updater.checkAndStage({ manual: true });
        this.update();
    }

    private async applyUpdate(): Promise<void> {
        if (!this.updater) { return; }
        this.updateSnapshot = await this.updater.applyStaged();
        this.update();
    }

    @postConstruct()
    protected init(): void {
        this.id = 'scope:toolbar';
        this.addClass('scope-toolbar-widget');
        this.toDispose.push(this.device.onDidChange(() => this.update()));
        this.toDispose.push(this.embedded.onDidChange(() => this.update()));
        this.toDispose.push(this.arduino.onDidChange(() => this.update()));
        this.toDispose.push(this.layoutState.onDidChange(() => this.update()));
        this.toDispose.push(this.themes.onDidColorThemeChange(() => this.update()));
        this.toDispose.push(this.preferences.onPreferenceChanged(() => this.update()));
        this.toDispose.push(this.professionalSettings.onDidChange(() => {
            if (this.professionalSettings.currentUpdateSnapshot) {
                this.updateSnapshot = this.professionalSettings.currentUpdateSnapshot;
            }
            this.update();
        }));
        // Hint and anchor changes fire often; the toolbar only shows whether a plan exists and the panel is open.
        this.toDispose.push(this.tutor.onDidChange(() => this.update()));
        const outside = (event: PointerEvent): void => {
            const picker = this.node.querySelector('.scope-device-picker');
            const popover = document.getElementById('scope-device-popover');
            const target = event.target;
            const selectOwner = target instanceof Element ? target.closest<HTMLElement>('[data-nodu-select-trigger]')?.dataset.noduSelectTrigger : undefined;
            const belongsToPicker = selectOwner && (picker?.contains(document.getElementById(selectOwner)) || popover?.contains(document.getElementById(selectOwner)));
            if (this.layoutState.deviceOpen && target instanceof Node && !picker?.contains(target) && !popover?.contains(target) && !belongsToPicker) {
                this.layoutState.setDeviceOpen(false);
            }
        };
        const escape = (event: KeyboardEvent): void => {
            if (event.key === 'Escape' && this.layoutState.deviceOpen) {
                // The first Escape cancels the nested selector; the next closes the device popover.
                if (document.querySelector('#scope-device-popover .nodu-select[aria-expanded="true"]')) { return; }
                event.preventDefault(); event.stopPropagation(); this.layoutState.setDeviceOpen(false);
                this.node.querySelector<HTMLButtonElement>('.scope-device-chip')?.focus();
            }
        };
        document.addEventListener('pointerdown', outside, true);
        document.addEventListener('keydown', escape, true);
        this.toDispose.push({ dispose: () => { document.removeEventListener('pointerdown', outside, true); document.removeEventListener('keydown', escape, true); } });
        this.update();
    }

    protected render(): React.ReactNode {
        return <React.Fragment>
            {this.layoutState.mode === 'simple' ? this.renderMinimal() : this.renderProfessional()}
            {(!this.embedded.isEsp || this.embedded.isArduino) && <NoduToolbarPopover open={this.layoutState.deviceOpen} simple={this.layoutState.mode === 'simple'} compact={this.embedded.isArduino || this.layoutState.mode === 'simple' && this.embedded.isC} owner={this.node}>
                {this.embedded.unknownProject ? <section className="scope-device-section" aria-label="选择项目芯片"><h2>选择项目芯片</h2><p>当前目录没有明确的芯片配置。</p><div className="scope-device-actions"><button className="theia-button" onClick={() => { this.layoutState.setDeviceOpen(false); this.execute('nodu.project.selectChip'); }}>选择芯片…</button><button className="theia-button secondary" onClick={() => this.execute('nodu.project.open')}>打开项目…</button></div></section> : this.embedded.isArduino ? <NoduArduinoDevicePanel model={this.arduino} storage={anchor => this.professionalSettings.open('storage', anchor)} open={this.layoutState.deviceOpen} exec={id => { this.layoutState.setDeviceOpen(false); this.execute(id); }}/> : this.embedded.isC
                    ? <NoduCDevicePanel model={this.embedded} simple={this.layoutState.mode === 'simple'}
                        exec={id => { this.layoutState.setDeviceOpen(false); this.execute(id); }}
                        confirm={(title, msg, ok) => new ConfirmDialog({ title, msg, ok, cancel: '取消' }).open().then(value => {
                            if (!this.isDisposed) { this.node.querySelector<HTMLButtonElement>('.scope-device-chip')?.focus({ preventScroll: true }); }
                            return value === true;
                        })}
                        showOutput={() => { this.layoutState.setDeviceOpen(false); this.execute(C_COMMANDS.showOutput); }} />
                    : <NoduDevicePanel model={this.device} files={this.files} dialogs={this.dialogs} editors={this.editors}
                        compact={this.layoutState.mode === 'simple'} onConnected={() => this.layoutState.setDeviceOpen(false)}
                        selectProjectChip={() => { this.layoutState.setDeviceOpen(false); this.execute('nodu.project.selectChip'); }} showLogs={() => this.execute('scope.show-logs')} showBoardGuide={() => this.execute('scope.board-guide')} />}
            </NoduToolbarPopover>}
        </React.Fragment>;
    }

    private execute(id: string): void {
        void this.commands.executeCommand(id).catch(() => this.messages.error('操作未完成，请重试'));
    }

    private currentAction(scope: string): MinimalAction {
        if (!this.selectedActions.has(scope)) {
            let stored: string | null = null;
            try { stored = localStorage.getItem(`nodu.minimal-action:${scope}`); } catch { /* Storage may be unavailable. */ }
            this.selectedActions.set(scope, MINIMAL_ACTIONS.includes(stored as MinimalAction) ? stored as MinimalAction : 'build-flash');
        }
        return this.selectedActions.get(scope)!;
    }

    private renderMinimal(): React.ReactNode {
        const c = this.embedded.isC;
        const scope = this.embedded.project?.path ?? this.layoutState.projectPath;
        const action = this.currentAction(scope);
        const icon = (name: string): React.ReactNode => <i className={`codicon codicon-${name}`} aria-hidden="true" />;
        const panelVisible = c ? this.commandRegistry.isToggled(C_COMMANDS.togglePanel) : this.layoutState.consoleVisible;
        const savingOptions = c && this.embedded.savingOptions;
        const busy = c ? (this.embedded.busy && !savingOptions) || !!this.embedded.awaitUser : this.embedded.isArduino ? !!this.arduino.operation : !this.embedded.isEsp && (this.device.state.running || this.device.busy);
        const toggleDevice = (): void => {
            this.layoutState.setDeviceOpen(!this.layoutState.deviceOpen);
            if (this.embedded.isArduino && this.layoutState.deviceOpen) { void this.arduino.refresh(); }
            if (c && this.layoutState.deviceOpen) { void this.embedded.refreshDevices(); void this.embedded.loadBackups(); }
        };
        return <nav className="nodu-minimal-rail" aria-label="工作区">
            {this.renderProjectLogo()}
            <div className="nodu-minimal-tools">
                <button className="nodu-minimal-tool" aria-label="文件" title="文件" aria-pressed={this.layoutState.filesVisible} onClick={() => this.execute('scope.toggle-files')}>{icon('folder')}</button>
                <button className="nodu-minimal-tool" aria-label="搜索" title="搜索" onClick={() => this.execute('search-in-workspace.toggle')}>{icon('search')}</button>
                {(!this.embedded.isEsp || this.embedded.isArduino) && <div className="scope-device-picker">
                    <button className="nodu-minimal-tool scope-device-chip" aria-label="设备" title="设备" aria-haspopup="dialog" aria-controls="scope-device-popover"
                        aria-expanded={this.layoutState.deviceOpen} aria-pressed={this.layoutState.deviceOpen} onClick={toggleDevice}>{icon('circuit-board')}</button>
                </div>}
                {this.embedded.isArduino && <button className="nodu-minimal-tool" aria-label="库管理" title="库管理" onClick={() => this.execute(ARDUINO_COMMANDS.libraries)}>{icon('library')}</button>}
                {!c && !this.embedded.isEsp && !this.embedded.unknownProject && <button className="nodu-minimal-tool" aria-label="图像" title="图像" aria-pressed={this.layoutState.visionVisible} onClick={() => this.execute('scope.toggle-vision')}>{icon('device-camera')}</button>}
                <button className="nodu-minimal-tool" aria-label="终端与输出" title="终端与输出" aria-pressed={panelVisible}
                    onClick={() => this.execute(c ? C_COMMANDS.togglePanel : 'scope.toggle-console')}>{icon('terminal')}</button>
            </div>
            {this.renderSettings()}
            <div className="nodu-minimal-primary">
                <NoduMinimalAction action={action} allowSelection={c || this.embedded.isArduino} busy={busy} disabled={this.embedded.unknownProject || !!this.embedded.project?.manifest?.build?.sourceOnly || (this.embedded.isArduino ? this.arduino.loading || this.arduino.configuring : savingOptions)} scopeKey={scope}
                    stopDisabled={!c && !this.embedded.isEsp && !this.device.canStop}
                    onSelect={next => { this.selectedActions.set(scope, next); try { localStorage.setItem(`nodu.minimal-action:${scope}`, next); } catch { /* Keep the session selection. */ } this.update(); }}
                    onExecute={() => this.embedded.isArduino ? this.executeArduino(action) : this.execute(c ? action === 'build' ? C_COMMANDS.build : action === 'flash' ? C_COMMANDS.flash : C_COMMANDS.run : this.embedded.isEsp ? 'task:run:build' : 'scope.run-current')}
                    onStop={() => this.execute(c ? C_COMMANDS.stop : this.embedded.isArduino ? ARDUINO_COMMANDS.stop : 'scope.stop-device')} />
            </div>
            {c && <BootGuide model={this.embedded} exec={id => this.execute(id)} />}
        </nav>;
    }

    private renderPreferences(): React.ReactNode {
        if (this.layoutState.mode === 'pro') {
            const updateReady = this.updateSnapshot?.phase === 'ready';
            return <button type="button" className="nodu-minimal-preferences-trigger" aria-label="设置" title="设置" aria-haspopup="dialog"
                aria-expanded={this.professionalSettings.isOpen} onClick={event => this.professionalSettings.toggle('general', event.currentTarget)}>
                <i className="codicon codicon-settings-gear" aria-hidden="true"/>
                {updateReady && <span className="nodu-minimal-preferences-dot" aria-hidden="true"/>}
            </button>;
        }
        const scope = this.embedded.project?.path ?? this.layoutState.projectPath;
        const preference = (key: string, value: unknown): Promise<void> => this.preferences.set(key, value, PreferenceScope.User);
        return <NoduMinimalPreferences layoutNode={this.shell.mainPanel.node} theme={getThemeMode(this.themes.getCurrentTheme().type)}
                    onTheme={mode => this.themes.setCurrentTheme(mode === 'light' ? SCOPE_LIGHT_THEME_ID : SCOPE_THEME_ID)}
                    mode={this.layoutState.mode} onMode={async mode => { await this.commands.executeCommand(`scope.layout.${mode}`); this.editors.currentEditor?.activate(); }}
                    fontSize={this.preferences.get<number>('editor.fontSize', 14)} onFontSize={value => preference('editor.fontSize', value)}
                    autoSave={this.preferences.get<string>('files.autoSave', 'afterDelay') !== 'off'} onAutoSave={value => preference('files.autoSave', value ? 'afterDelay' : 'off')}
                    wordWrap={this.preferences.get<string>('editor.wordWrap', 'off') !== 'off'} onWordWrap={value => preference('editor.wordWrap', value ? 'on' : 'off')}
                    tabSize={this.preferences.get<number>('editor.tabSize', 4)} onTabSize={value => preference('editor.tabSize', value)}
                    onStorage={anchor => this.professionalSettings.open('storage', anchor)}
                    onAllSettings={() => this.execute('preferences:open')}
                    onOpen={() => { this.layoutState.setDeviceOpen(false); if (this.updater) { void this.refreshUpdate(); } }}
                    {...(this.updater ? {
                        updateSnapshot: this.updateSnapshot,
                        onCheckUpdate: () => this.checkUpdate(),
                        onApplyUpdate: () => this.applyUpdate(),
                    } : {})}
                    scopeKey={scope} />;
    }

    /** Use the same corner in both modes; native titlebars share the editor-area fallback. */
    private renderSettings(): React.ReactNode {
        const titlebar = environment.electron.is() && (isOSX || this.shell.topPanel.hasClass('nodu-project-titlebar'));
        if (titlebar) {
            if (this.layoutState.mode === 'pro') { return this.renderPreferences(); }
            return createPortal(<div className="nodu-titlebar-settings">{this.renderPreferences()}</div>, this.shell.topPanel.node);
        }
        return <NoduMinimalSettingsHost panel={this.shell.mainPanel}>{this.renderPreferences()}</NoduMinimalSettingsHost>;
    }

    private renderProjectLogo(): React.ReactNode {
        const titlebar = isWindows && environment.electron.is() && this.shell.topPanel.isVisible
            ? this.shell.topPanel.node.querySelector('.theia-icon') : null;
        const simple = this.layoutState.mode === 'simple';
        const target = titlebar || (!simple ? this.shell.leftPanelHandler.container.node.querySelector('.theia-app-sidebar-container') : null);
        const button = <button className={`nodu-minimal-logo${titlebar ? ' nodu-titlebar-project' : simple ? '' : ' nodu-pro-project'}`} title={this.layoutState.project}
            aria-label="项目菜单" aria-haspopup="menu" onClick={event => this.openMenu(NODU_PROJECT_MENU, event.currentTarget)}>
            <NoduBrand />
        </button>;
        return target ? createPortal(button, target) : simple ? button : null;
    }

    private renderProfessional(): React.ReactNode {
        if (this.embedded.unknownProject) return <header className="nodu-professional-bar" aria-label="Nodu 工具栏">{this.renderProjectLogo()}<button className="scope-action scope-device-chip" onClick={() => this.execute('nodu.project.selectChip')}><i className="codicon codicon-chip" aria-hidden="true"/>选择芯片…</button><span>未指定项目芯片</span>{this.renderSettings()}</header>;
        return <>
            {this.renderProjectLogo()}
            {this.embedded.isC ? this.renderC() : this.embedded.isArduino ? this.renderArduino() : this.renderPythonOrEsp()}
        </>;
    }

    /** Target-specific execution is retained; K210 never receives STM32 flash commands. */
    private renderPythonOrEsp(): React.ReactNode {
        const esp = this.embedded.isEsp;
        const { phase } = this.device.state;
        const deviceError = !!this.device.error && !ScopeToolbar.USER_CODE_OPS.has(this.device.errorOperation);
        const chipState = deviceError || phase === 'error' ? 'error' : phase === 'connecting' ? 'connecting' : this.device.connected ? 'connected' : 'disconnected';
        const board = this.device.boardLabel;
        const running = this.device.state.running;
        return <header className="nodu-professional-bar" aria-label="Nodu 工具栏">
            {esp ? <span className="nodu-pro-target"><ChipMark tag={this.embedded.espChip}/><span>{this.embedded.espChip.toUpperCase()}</span></span>
                : <div className="scope-device-picker">
                    <button className={`scope-action scope-device-chip nodu-chip-${chipState}`} aria-label="设备与端口" aria-haspopup="dialog"
                        aria-controls="scope-device-popover" aria-expanded={this.layoutState.deviceOpen} aria-pressed={this.layoutState.deviceOpen}
                        onClick={() => this.layoutState.setDeviceOpen(!this.layoutState.deviceOpen)} title={this.device.error || `${board}，设备与端口`}>
                        <span className="scope-status-dot" aria-hidden="true"/><ChipMark tag="K210"/><span className="scope-device-chip-board">{board}</span><i className="codicon codicon-chevron-down" aria-hidden="true"/>
                    </button>
                </div>}
            <div className="nodu-pro-actions" role="group" aria-label={esp ? '项目任务' : '开发板操作'}>
                {esp ? <>
                    <button className="nodu-pro-action" data-action="build" aria-label="编译" title="编译" onClick={() => this.execute('task:run:build')}><ActionIcon action="build"/></button>
                    <button className="nodu-pro-action" aria-label="项目任务" title="项目任务" onClick={() => this.execute('task:run')}><i className="codicon codicon-tasklist" aria-hidden="true"/></button>
                </> : <>
                    <button className="nodu-pro-action" data-action="run" aria-label="运行到开发板内存" title="运行到开发板内存（⌘ / Ctrl Enter）"
                        disabled={this.device.busy || running} aria-busy={running || undefined} onClick={() => this.execute('scope.run-current')}>
                        {running ? <i className="codicon codicon-loading codicon-modifier-spin" aria-hidden="true"/> : <ActionIcon action="build-flash"/>}
                    </button>
                    <button className="nodu-pro-action" aria-label="停止" title="停止" disabled={!this.device.canStop} onClick={() => this.execute('scope.stop-device')}><ActionIcon action="build-flash" stop/></button>
                </>}
            </div>
            {this.renderAI()}
            {this.renderMore()}
            {this.renderSettings()}
        </header>;
    }

    private executeArduino(action: MinimalAction): void {
        if (action !== 'build' && !this.arduino.selectedPort) { this.layoutState.setDeviceOpen(true); void this.arduino.refresh(); return; }
        if (action === 'flash' && !this.arduino.canFlash) { this.embedded.setTask('请先编译', 'warn', { target: 'output' }); return; }
        this.execute(action === 'build' ? ARDUINO_COMMANDS.build : action === 'flash' ? ARDUINO_FLASH_COMMAND : ARDUINO_COMMANDS.upload);
    }

    private renderArduino(): React.ReactNode {
        const model = this.arduino, busy = model.busy || model.loading;
        const portAvailable = model.ports.some(port => port.path === model.selectedPort);
        const portStatus = model.selectedPort ? portAvailable ? '串口可用' : '串口未连接' : '未选择串口';
        const chip = this.embedded.flashing ? 'writing' : model.operation ? 'connecting' : portAvailable ? 'connected' : 'disconnected';
        return <header className="nodu-professional-bar nodu-c-toolbar" aria-label="Nodu 工具栏">
            <div className="scope-device-picker"><button className={`scope-action scope-device-chip nodu-chip-${chip}`} aria-label={`开发板与串口，${model.boardName}，${portStatus}`} aria-haspopup="dialog" aria-controls="scope-device-popover" aria-expanded={this.layoutState.deviceOpen} aria-pressed={this.layoutState.deviceOpen}
                title={`${model.boardName}${model.selectedPort ? `，${model.selectedPort}` : ''}，${portStatus}`} onClick={() => { const open = !this.layoutState.deviceOpen; this.layoutState.setDeviceOpen(open); if (open) { void model.refresh(); } }}>
                <span className="scope-status-dot" aria-hidden="true"/><FrameworkMark framework="arduino"/><span className="scope-device-chip-board">{model.boardName}</span><i className="codicon codicon-chevron-down" aria-hidden="true"/>
            </button></div>
            <div className="nodu-pro-actions" role="group" aria-label="编译与烧录">
                <button className="nodu-pro-action" data-action="build" aria-label="编译" title="编译（Ctrl / ⌘ B）" disabled={busy} aria-busy={this.embedded.building || undefined} onClick={() => this.execute(ARDUINO_COMMANDS.build)}>{this.embedded.building ? <i className="codicon codicon-loading codicon-modifier-spin" aria-hidden="true"/> : <ActionIcon action="build"/>}</button>
                <button className="nodu-pro-action" data-action="flash" aria-label="烧录" title="烧录现有构建" disabled={busy || !model.canFlash || !model.selectedPort} onClick={() => this.execute(ARDUINO_FLASH_COMMAND)}><ActionIcon action="flash"/></button>
                <button className="nodu-pro-action" data-action="run" aria-label="运行（编译并烧录）" title="运行：编译并烧录（Ctrl / ⌘ R）" disabled={busy || !model.selectedPort} aria-busy={this.embedded.flashing || undefined} onClick={() => this.execute(ARDUINO_COMMANDS.upload)}><ActionIcon action="build-flash"/></button>
                <button className="nodu-pro-action nodu-pro-stop" aria-label="停止" title="停止" disabled={!model.operation} onClick={() => this.execute(ARDUINO_COMMANDS.stop)}><ActionIcon action="build-flash" stop/></button>
            </div>
            {this.renderMore()}{this.renderSettings()}
            <span role="status" aria-live="polite" className="scope-visually-hidden">{this.embedded.task?.text}</span>
        </header>;
    }

    private renderAI(): React.ReactNode {
        if (this.layoutState.mode === 'simple') { return undefined; }
        const on = !this.tutor.paused;
        return <button className="nodu-pro-teaching" role="switch" aria-checked={on} aria-label="AI 教学"
            onClick={() => this.execute(TUTOR_COMMANDS.guidance)} title={on ? '关闭编辑指导，保留 AI 对话' : '开启编辑指导'}>
            <i className="codicon codicon-lightbulb" aria-hidden="true"/><span className="nodu-pro-teaching-label">AI 教学</span>
            <span className="nodu-pro-switch" aria-hidden="true"><span/></span>
        </button>;
    }

    private renderMore(): React.ReactNode {
        return <button className="nodu-pro-action" aria-label="视图与更多操作" aria-haspopup="menu" title="视图与更多操作"
            onClick={event => this.openMenu([...NODU_MORE_MENU, this.embedded.isC ? 'stm32' : this.embedded.isEsp ? 'esp' : 'k210'], event.currentTarget)}><i className="codicon codicon-ellipsis" aria-hidden="true"/></button>;
    }

    private renderC(): React.ReactNode {
        return <NoduCToolbar model={this.embedded} simple={false} project={this.layoutState.project}
            deviceOpen={this.layoutState.deviceOpen} filesVisible={this.layoutState.filesVisible}
            panelVisible={this.commandRegistry.isToggled(C_COMMANDS.togglePanel)} rightVisible={this.layoutState.rightVisible}
            setDeviceOpen={open => this.layoutState.setDeviceOpen(open)} exec={id => this.execute(id)}
            openMenu={(path, anchor) => this.openMenu(path, anchor)} projectMenu={NODU_PROJECT_MENU} moreMenu={NODU_MORE_MENU}
            confirm={(title, msg, ok) => new ConfirmDialog({ title, msg, ok, cancel: '取消' }).open().then(v => v === true)}
            tutorButton={this.renderAI()} moreButton={this.renderMore()} settingsButton={this.renderSettings()} externalDevicePanel />;
    }

    /** Toolbar dropdowns are ordinary Theia menus anchored under their button. */
    private openMenu(menuPath: string[], anchor: HTMLElement): void {
        this.layoutState.setDeviceOpen(false);
        this.onBeforeMenu?.(menuPath);
        const rect = anchor.getBoundingClientRect();
        this.contextMenu.render({ menuPath, anchor: { x: rect.left, y: rect.bottom + 2 }, context: anchor, includeAnchorArg: false });
    }

    /** Set by the workbench to lazily link submenus owned by other contributions. */
    onBeforeMenu?: (menuPath: string[]) => void;
}

@injectable()
export class ScopeWorkbenchContribution implements FrontendApplicationContribution, CommandContribution, MenuContribution, KeybindingContribution {
    @inject(NoduEmbeddedModel) protected readonly embedded!: NoduEmbeddedModel;
    @inject(NoduTutorModel) protected readonly tutorModel!: NoduTutorModel;
    @inject(NoduTutorViewContribution) protected readonly tutorView!: NoduTutorViewContribution;
    @inject(ApplicationShell) protected readonly shell!: ApplicationShell;
    @inject(ScopeToolbar) protected readonly toolbar!: ScopeToolbar;
    @inject(ScopeSession) protected readonly session!: ScopeSession;
    @inject(NoduDeviceModel) protected readonly device!: NoduDeviceModel;
    @inject(ScopeLayoutState) protected readonly layoutState!: ScopeLayoutState;
    @inject(ScopeVisionContribution) protected readonly vision!: ScopeVisionContribution;
    @inject(ScopeDeviceContribution) protected readonly devices!: ScopeDeviceContribution;
    @inject(ScopeConsoleContribution) protected readonly consoleView!: ScopeConsoleContribution;
    @inject(WorkspaceService) protected readonly workspace!: WorkspaceService;
    @inject(FileService) protected readonly files!: FileService;
    @inject(EditorManager) protected readonly editors!: EditorManager;
    @inject(FileNavigatorContribution) protected readonly navigator!: FileNavigatorContribution;
    @inject(OutputChannelManager) protected readonly output!: OutputChannelManager;
    @inject(OutputContribution) protected readonly outputView!: OutputContribution;
    @inject(StatusBar) protected readonly status!: StatusBar;
    @inject(MessageService) protected readonly messages!: MessageService;
    @inject(ClipboardService) protected readonly clipboard!: ClipboardService;
    @inject(ThemeService) protected readonly themes!: ThemeService;
    @inject(OpenerService) protected readonly opener!: OpenerService;
    @inject(MenuModelRegistry) protected readonly menuRegistry!: MenuModelRegistry;
    @inject(NoduBoardFilesContribution) protected readonly boardFiles!: NoduBoardFilesContribution;
    protected readonly toDispose = new DisposableCollection();
    // Each panel auto-opens at most once per session (first run / first frame);
    // a manual toggle also counts, so a panel the user closed never pops back.
    private readonly autoRevealed = { console: false, vision: false };
    private readonly linkedProjectSubmenus = new Set<string>();
    private readonly linkedProfessionalMenus = new Set<string>();
    private layoutQueue: Promise<unknown> = Promise.resolve();
    private layoutApplied = false;
    private layoutPlatform: 'k210' | 'stm32' = 'k210';
    private syncFrame: number | undefined;
    private geometry = '';
    private workbenchBody?: Widget;
    // Traceback navigation: the editor that started the current run, plus the
    // stderr tail and the highlight ids it produced.
    private runTarget?: { widget: EditorWidget; control: monaco.editor.IStandaloneCodeEditor; model: monaco.editor.ITextModel; version: number; path: string };
    private tracebackTail = '';
    private tracebackDecorations: string[] = [];
    private readonly panelProfiles = {
        simple: { files: false, vision: false },
        pro: { files: true, vision: true }
    };

    private serializeLayout(action: () => Promise<unknown>): Promise<unknown> {
        const next = this.layoutQueue.then(action, action);
        this.layoutQueue = next.catch(() => undefined);
        return next;
    }

    private schedulePanelSync(): void {
        if (this.syncFrame !== undefined) { return; }
        this.syncFrame = requestAnimationFrame(() => { this.syncFrame = undefined; this.syncPanels(); });
    }

    private syncPanels(): void {
        const left = this.shell.leftPanelHandler;
        const right = this.shell.rightPanelHandler;
        const files = this.filesWidget();
        const vision = this.vision.tryGetWidget();
        const console = this.consoleView.tryGetWidget();
        this.layoutState.setPanels(!!files?.isVisible && this.shell.getAreaFor(files) === 'left',
            !!console?.isVisible && this.shell.getAreaFor(console) === 'bottom' && !this.shell.bottomPanel.isHidden,
            !!vision?.isVisible && this.shell.getAreaFor(vision) === 'right' && right.tabBar.currentTitle?.owner === vision,
            !right.dockPanel.isHidden && !!right.tabBar.currentTitle);
        const geometry = `${this.layoutState.mode}:${left.dockPanel.isHidden}:${right.dockPanel.isHidden}`;
        if (geometry !== this.geometry) {
            this.geometry = geometry;
            left.container.fit(); right.container.fit(); this.shell.mainPanel.fit(); this.refitMainTabBars(); this.shell.fit(); this.shell.update();
        }
    }

    private refitMainTabBars(): void {
        // Lumino clamps each tab-area's allocated height to the sizeHint captured at
        // attach time. Mode-scoped CSS changes the natural height (breadcrumbs row,
        // tab height), so re-seat the hints from live measurement before relayout.
        const layout = (this.shell.mainPanel as unknown as { layout?: { _root?: unknown } }).layout;
        const visit = (node: unknown): void => {
            const n = node as { tabBar?: { node: HTMLElement }; sizers?: { sizeHint: number; size: number }[]; children?: ReadonlyArray<unknown> } | undefined;
            if (!n || typeof n !== 'object') { return; }
            if (n.tabBar?.node && n.sizers?.length === 2) {
                const bar = n.tabBar.node;
                bar.style.height = '';
                // Hidden tab areas measure 0; keep their old hint so re-showing them does not collapse.
                const hint = bar.offsetHeight;
                if (hint > 0) { n.sizers[0].sizeHint = hint; n.sizers[0].size = hint; }
            }
            if (n.children) { for (const child of n.children) { visit(child); } }
        };
        if (layout?._root) { visit(layout._root); this.shell.mainPanel.update(); }
    }

    private async settlePanels(): Promise<void> {
        await this.shell.pendingUpdates;
        await Promise.all([this.shell.leftPanelHandler.state.pendingUpdate, this.shell.rightPanelHandler.state.pendingUpdate]);
        this.syncPanels();
    }

    initialize(): void {
        registerScopeLanguages();
        // Apply the mode class before widgets attach: Lumino only measures
        // dock-panel tab-bar height once, at attach/structural change.
        document.body.classList.toggle('nodu-simple', this.layoutState.mode === 'simple');
        document.body.classList.toggle('nodu-pro', this.layoutState.mode === 'pro');
    }

    async onStart(): Promise<void> {
        const shellLayout = this.shell.layout as BoxLayout;
        const sideAreas = Array.from(shellLayout.widgets).find(widget => widget.id === 'theia-left-right-split-panel');
        if (sideAreas) {
            const body = new Widget();
            body.id = 'nodu-workbench-body';
            body.layout = new BoxLayout({ direction: 'left-to-right', spacing: 0 });
            sideAreas.parent = null;
            shellLayout.insertWidget(1, body);
            BoxLayout.setStretch(body, 1);
            (body.layout as BoxLayout).addWidget(sideAreas);
            BoxLayout.setStretch(sideAreas, 1);
            this.workbenchBody = body;
        }
        this.positionToolbar();
        // Editors persist local files; ScopeSession supplies synthetic sample frames.
        const channel = this.output.getChannel('Nodu · 示例');
        this.toDispose.push(this.session.onDidLog(line => channel.appendLine(line)));
        const deviceChannel = this.output.getChannel('Nodu · 设备');
        for (const log of this.device.logs) { deviceChannel.append(log.text, log.stream === 'stderr' ? OutputChannelSeverity.Error : OutputChannelSeverity.Info); }
        this.toDispose.push(this.device.onDidLog(log => {
            deviceChannel.append(log.text, log.stream === 'stderr' ? OutputChannelSeverity.Error : OutputChannelSeverity.Info);
            if (log.stream === 'stderr') { this.followTraceback(log.text); }
        }));
        // Panel geometry, tab activation and external close commands all update the toolbar.
        const observer = new MutationObserver(() => this.schedulePanelSync());
        for (const node of [this.shell.leftPanelHandler.container.node, this.shell.rightPanelHandler.container.node, this.shell.bottomPanel.node]) {
            observer.observe(node, { attributes: true, childList: true, subtree: true, attributeFilter: ['class', 'style', 'hidden'] });
        }
        this.toDispose.push({ dispose: () => { observer.disconnect(); if (this.syncFrame !== undefined) { cancelAnimationFrame(this.syncFrame); } } });
        this.toDispose.push(this.shell.onDidChangeActiveWidget(() => this.schedulePanelSync()));
        this.toDispose.push(this.shell.onDidChangeCurrentWidget(() => this.schedulePanelSync()));
        this.toDispose.push(this.shell.onDidAddWidget(() => this.schedulePanelSync()));
        this.toDispose.push(this.shell.onDidRemoveWidget(() => this.schedulePanelSync()));
        for (const commandId of HIDDEN_FILE_MENU_COMMANDS) { this.menuRegistry.unregisterMenuAction(commandId, CommonMenus.FILE); }
        this.toolbar.onBeforeMenu = path => {
            if (path === NODU_PROJECT_MENU) { this.linkProjectSubmenus(); }
            if (path[0] === NODU_MORE_MENU[0]) { this.linkProfessionalSubmenus(path); }
        };
        let lastDeviceStatus = '';
        this.toDispose.push(this.device.onDidChange(() => {
            if (!this.embedded.isC && this.device.frame && !this.autoRevealed.vision) { this.autoReveal('vision'); }
            const next = `${this.device.statusLabel}:${this.device.state.port || ''}:${this.device.state.fps ?? ''}:${this.device.state.firmware ?? ''}`;
            if (next !== lastDeviceStatus) { lastDeviceStatus = next; this.updateStatus(); }
        }));
        let lastRunning = this.session.running;
        this.toDispose.push(this.session.onDidChange(() => {
            if (lastRunning !== this.session.running) { lastRunning = this.session.running; this.updateStatus(); }
        }));
        this.toDispose.push(this.workspace.onWorkspaceChanged(roots => this.layoutState.setProject(roots[0]?.resource.path.base || '打开项目', roots[0]?.resource.toString() || '')));
        void this.workspace.roots.then(roots => this.layoutState.setProject(roots[0]?.resource.path.base || '打开项目', roots[0]?.resource.toString() || ''));
        this.toDispose.push(this.embedded.onDidChange(() => {
            this.updateStatus();
            if (this.layoutApplied && this.layoutPlatform !== (this.embedded.isC ? 'stm32' : 'k210')) {
                void this.serializeLayout(() => this.applyPlatformLayout());
            }
        }));
        this.updateStatus();
    }

    /** Link after all contributions have registered their commands and submenus. */
    private linkProfessionalSubmenus(path: string[]): void {
        const sources = [{ source: TUTOR_MENU, group: '2_ai' }];
        if (path[1] !== 'esp') { sources.push({ source: path[1] === 'stm32' ? NODU_C_RUN_MENU : NODU_RUN_MENU, group: '1_actions' }); }
        for (const { source, group } of sources) {
            const key = `${path.join('/')}/${group}`;
            if (!this.linkedProfessionalMenus.has(key) && this.menuRegistry.getMenu(source)) {
                this.toDispose.push(this.menuRegistry.linkCompoundMenuNode({ newParentPath: [...path, group], submenuPath: source }));
                this.linkedProfessionalMenus.add(key);
            }
        }
    }

    private positionToolbar(): void {
        if (!this.workbenchBody) { return; }
        const simple = this.layoutState.mode === 'simple';
        this.toolbar.toggleClass('nodu-minimal-toolbar', simple);
        // Native Windows/Linux title bars can hide Theia's topPanel entirely.
        // Keep their normal toolbar row unless a custom project title is mounted.
        const titlebar = !simple && environment.electron.is() && (isOSX || this.shell.topPanel.hasClass('nodu-project-titlebar'));
        this.toolbar.toggleClass('nodu-professional-toolbar', !simple);
        this.toolbar.toggleClass('nodu-titlebar-toolbar', titlebar);
        const parent = simple ? this.workbenchBody : titlebar ? this.shell.topPanel : this.shell;
        if (this.toolbar.parent !== parent) {
            this.toolbar.parent = null;
            if (titlebar) { this.shell.topPanel.addWidget(this.toolbar); }
            else {
                (parent.layout as BoxLayout).insertWidget(simple ? 0 : 1, this.toolbar);
                BoxLayout.setStretch(this.toolbar, 0);
            }
        }
        this.toolbar.update();
        this.toolbar.fit(); this.workbenchBody.fit(); this.shell.fit();
    }

    async initializeLayout(): Promise<void> {
        await this.navigator.openView({ activate: false });
        await this.vision.openView({ activate: false });
        await this.consoleView.openView({ activate: false, reveal: false });
        this.shell.resize(220, 'left');
        this.shell.resize(340, 'right');
        (await this.consoleView.widget).restoreHeight();
        const root = (await this.workspace.roots)[0];
        if (root && !this.editors.all.length) {
            const opened = new Set<EditorWidget>();
            const current = (): boolean => this.workspace.tryGetRoots()[0]?.resource.toString() === root.resource.toString()
                && this.editors.all.every(widget => opened.has(widget));
            const sketch = `${root.resource.path.base}.ino`;
            // Only open files that exist; never create or overwrite a user's project on startup.
            // This default-layout hook is shared by IDE and launcher project opens; restored layouts bypass it.
            for (const file of [sketch, 'thresholds.py', 'camera.py', 'main.py', 'main/main.c']) {
                if (!current()) { return; }
                const uri = root.resource.resolve(file);
                const exists = await this.files.exists(uri);
                // A user-opened/restored editor or another workspace wins over a late filesystem response.
                if (!current()) { return; }
                if (exists) {
                    opened.add(await this.editors.open(uri, { mode: 'activate' }));
                    if (file === sketch) { return; }
                }
            }
        }
    }

    async onDidInitializeLayout(): Promise<void> { await this.serializeLayout(() => this.applyLayout(this.layoutState.mode)); }
    onStop(): void { this.clearTracebackDecoration(); this.toDispose.dispose(); this.session.dispose(); this.device.dispose(); }

    protected updateStatus(): void {
        if (this.layoutState.mode === 'simple') {
            const text = this.embedded.isC ? this.embedded.project!.chip.name : this.embedded.isEsp ? this.embedded.espChip.toUpperCase() : this.embedded.unknownProject ? '选择芯片' : 'K210';
            void this.status.setElement('scope:minimal-target', { text: `$(chip) ${text}`, className: `nodu-chip-status nodu-project-icon--${projectIconIdentity(text).vendor}`, alignment: StatusBarAlignment.LEFT, priority: 1100,
                command: this.embedded.isEsp ? undefined : this.embedded.unknownProject ? 'nodu.project.selectChip' : 'scope.show-devices', tooltip: '设备' });
        } else { this.status.removeElement('scope:minimal-target'); }
        if (this.embedded.isC) {
            for (const item of ['scope:device', 'scope:demo', 'scope:firmware', 'scope:serial-port', 'scope:fps']) {
                this.status.removeElement(item);
            }
            return;
        }
        // Original right-side items keep the label with an empty value while
        // disconnected; FPS stays visible in simple mode like before.
        const fps = this.device.state.fps;
        void this.status.setElement('scope:fps', { text: fpsStatusText(fps), alignment: StatusBarAlignment.RIGHT, priority: 80, className: 'nodu-statusbar-fps', tooltip: '可能与摄像头帧率(FPS)不同', accessibilityInformation: { label: typeof fps === 'number' ? `帧缓冲帧率 ${fps.toFixed(1)} FPS` : '帧缓冲帧率', role: 'status' } });
        if (this.layoutState.mode === 'simple') {
            this.status.removeElement('scope:device'); this.status.removeElement('scope:demo');
            this.status.removeElement('scope:firmware'); this.status.removeElement('scope:serial-port');
            return;
        }
        const fw = this.device.state.firmware ? ` · ${this.device.state.firmware.split(' ').slice(0, 2).join(' ')}` : '';
        void this.status.setElement('scope:device', { text: `$(${this.device.connected ? 'plug' : 'debug-disconnect'}) ${this.device.statusLabel}${this.device.state.port ? ` · ${this.device.state.port}` : ''}${fw}`, alignment: StatusBarAlignment.LEFT, priority: 1000, command: 'scope.show-devices', tooltip: this.device.error || '管理设备', color: this.device.connected ? 'var(--theia-scope-ok)' : undefined });
        void this.status.setElement('scope:firmware', { text: firmwareStatusText(this.device.state.firmware), alignment: StatusBarAlignment.RIGHT, priority: 100, command: 'scope.firmware-releases', tooltip: '点击查看最新的固件版本及说明', accessibilityInformation: { label: `固件版本 ${this.device.state.firmware ?? '无'}`, role: 'button' } });
        void this.status.setElement('scope:serial-port', { text: serialPortStatusText(this.device.state.port), alignment: StatusBarAlignment.RIGHT, priority: 90, tooltip: '开发板串口', accessibilityInformation: { label: `串行端口 ${this.device.state.port || '无'}`, role: 'status' } });
        if (this.session.running) {
            void this.status.setElement('scope:demo', { text: '$(play) 示例播放中', alignment: StatusBarAlignment.LEFT, priority: 990, command: 'scope.show-demo-logs', tooltip: '查看示例日志' });
        } else {
            this.status.removeElement('scope:demo');
        }
    }

    protected async applyLayout(mode: 'simple' | 'pro'): Promise<void> {
        if (this.layoutApplied) {
            this.syncPanels();
            const previous = this.panelProfiles[this.layoutState.mode];
            previous.files = this.layoutState.filesVisible;
            // STM32 has no camera panel; do not overwrite the user's K210 preference.
            if (this.layoutPlatform === 'k210') { previous.vision = this.layoutState.visionVisible; }
        }
        this.layoutState.setMode(mode);
        this.positionToolbar();
        // Simple mode has no AI; also close a sidebar restored from a professional-mode layout.
        const tutor = mode === 'simple' ? this.shell.getWidgetById(NoduTutorWidget.ID) : undefined;
        // Closing for simple mode keeps the professional-mode preference.
        if (tutor) { const keep = this.tutorModel.panelPreferred; await this.shell.closeWidget(tutor.id); this.tutorModel.setPanelPreferred(keep); }
        document.body.classList.toggle('nodu-simple', mode === 'simple');
        document.body.classList.toggle('nodu-pro', mode === 'pro');
        this.layoutState.setDeviceOpen(false);
        // Remove restored legacy settings containers; the form now lives once in the toolbar.
        const legacy = this.devices.tryGetWidget();
        if (legacy && this.shell.getAreaFor(legacy)) { await this.shell.closeWidget(legacy.id); }
        await this.ensureSimplePanel(this.filesWidget(), 'left');
        await this.ensureSimplePanel(this.vision.tryGetWidget(), 'right');
        await this.ensureSimplePanel(this.consoleView.tryGetWidget(), 'bottom');
        // Professional mode docks 开发板文件 beside the local explorer (added, not revealed).
        if (mode === 'pro' && !this.boardFiles.tryGetWidget()?.isAttached) { await this.boardFiles.openView({ activate: false, reveal: false }); }
        const profile = this.panelProfiles[mode];
        if (profile.files) { await this.navigator.openView({ reveal: true, activate: false }); }
        else { await this.shell.collapsePanel('left'); }
        if (!this.embedded.isC && profile.vision) { await this.vision.openView({ reveal: true, activate: false }); }
        else { await this.shell.collapsePanel('right'); }
        await this.openTutorSidebar(!this.embedded.isC && profile.vision);
        // The bottom area has one shared visibility, active page and set of sessions.
        // Changing the surrounding layout must not hide/reveal it or move focus.
        if (!this.layoutApplied && mode === 'simple') { await this.shell.collapsePanel('bottom'); }
        this.layoutPlatform = this.embedded.isC ? 'stm32' : 'k210';
        this.layoutApplied = true;
        this.updateStatus();
        await this.settlePanels();
    }

    /** Professional mode keeps the AI sidebar on the right; the framebuffer stays in front when it is shown. */
    private async openTutorSidebar(behindVision: boolean): Promise<void> {
        if (this.layoutState.mode !== 'pro' || !this.tutorModel.panelPreferred) { return; }
        await this.tutorView.openView({ area: 'right', activate: false, reveal: !behindVision });
    }

    private async applyPlatformLayout(): Promise<void> {
        const platform = this.embedded.isC ? 'stm32' : 'k210';
        if (!this.layoutApplied || platform === this.layoutPlatform) { return; }
        this.syncPanels();
        const profile = this.panelProfiles[this.layoutState.mode];
        if (this.layoutPlatform === 'k210') { profile.vision = this.layoutState.visionVisible; }
        this.layoutPlatform = platform;
        if (platform === 'stm32') {
            // Leave an unrelated right-side tool alone when it is the active view.
            if (this.layoutState.visionVisible) { await this.shell.collapsePanel('right'); }
        } else if (profile.vision) {
            await this.ensureSimplePanel(this.vision.tryGetWidget(), 'right');
            await this.vision.openView({ reveal: true, activate: false });
        }
        await this.openTutorSidebar(platform === 'k210' && profile.vision);
        this.updateStatus();
        await this.settlePanels();
    }

    private async ensureSimplePanel(widget: Widget | undefined, area: 'left' | 'right' | 'bottom'): Promise<void> {
        // Reparent the same auxiliary widget if it was dragged in professional mode.
        if (this.layoutState.mode === 'simple' && widget && this.shell.getAreaFor(widget) !== area) {
            await this.shell.addWidget(widget, { area });
        }
    }

    private filesWidget(): Widget | undefined {
        // Explorer's shell widget is its ViewContainer, not the nested file tree.
        return this.shell.getWidgetById(this.navigator.effectiveWidgetId);
    }

    private async showConsole(activate: boolean): Promise<void> {
        const widget = await this.consoleView.widget;
        await this.ensureSimplePanel(widget, 'bottom');
        await this.consoleView.openView({ area: 'bottom', reveal: true, activate });
        if (widget.node.clientHeight < 180) { widget.restoreHeight(); }
    }

    /** 示例 / 最近的文件 live under the 文件 menu (NoduFileDocsContribution); link, never copy. */
    private linkProjectSubmenus(): void {
        const submenus: [string, string][] = [['examples', '0'], ['recent', '1'], ['documents', '2']];
        for (const [id, order] of submenus) {
            if (this.linkedProjectSubmenus.has(id)) { continue; }
            const submenuPath = [...CommonMenus.FILE, '2z_nodu', id];
            if (!this.menuRegistry.getMenu(submenuPath)) { continue; }
            try {
                this.toDispose.push(this.menuRegistry.linkCompoundMenuNode({ newParentPath: [...NODU_PROJECT_MENU, '2_browse'], submenuPath, order }));
                this.linkedProjectSubmenus.add(id);
            } catch { /* Submenu not ready (examples still loading); retry on next open. */ }
        }
    }

    private autoReveal(panel: 'console' | 'vision'): void {
        // Frames may already be flowing when the page loads; the startup layout would collapse the
        // panel again and the one-shot would be spent. Keep it for the first frame after layout.
        if (this.autoRevealed[panel] || !this.layoutApplied || (panel === 'vision' && this.embedded.isC)) { return; }
        this.autoRevealed[panel] = true;
        void this.serializeLayout(async () => {
            if (panel === 'vision' && this.embedded.isC) { return; }
            this.syncPanels();
            if (panel === 'console' && !this.layoutState.consoleVisible) { await this.showConsole(false); }
            if (panel === 'vision' && !this.layoutState.visionVisible) {
                await this.ensureSimplePanel(this.vision.tryGetWidget(), 'right');
                await this.vision.openView({ reveal: true, activate: false });
            }
            await this.settlePanels();
        });
    }

    private async toggleFiles(): Promise<void> {
        await this.ensureSimplePanel(this.filesWidget(), 'left');
        this.syncPanels();
        if (this.layoutState.filesVisible) { await this.shell.collapsePanel('left'); }
        else { await this.navigator.openView({ reveal: true, activate: false }); }
        await this.settlePanels();
    }

    /** VS Code style secondary side bar toggle; an empty right area opens the AI sidebar in professional mode. */
    private async toggleRight(): Promise<void> {
        this.syncPanels();
        if (this.layoutState.rightVisible) { await this.shell.collapsePanel('right'); }
        else if (this.shell.getWidgets('right').length) { this.shell.expandPanel('right'); }
        else if (this.layoutState.mode === 'pro') { await this.tutorView.openView({ area: 'right', reveal: true, activate: false }); }
        await this.settlePanels();
    }

    private async toggleVision(): Promise<void> {
        this.autoRevealed.vision = true;
        await this.ensureSimplePanel(this.vision.tryGetWidget(), 'right');
        this.syncPanels();
        this.layoutState.setDeviceOpen(false);
        if (this.layoutState.visionVisible) { await this.shell.collapsePanel('right'); }
        else { await this.vision.openView({ reveal: true, activate: false }); }
        await this.settlePanels();
    }

    private async toggleConsole(): Promise<void> {
        this.autoRevealed.console = true;
        await this.ensureSimplePanel(this.consoleView.tryGetWidget(), 'bottom');
        this.syncPanels();
        if (this.layoutState.consoleVisible) { await this.shell.collapsePanel('bottom'); }
        else { await this.showConsole(true); }
        await this.settlePanels();
    }

    registerCommands(registry: CommandRegistry): void {
        const deviceCommands = new Set(['scope.run-current', 'scope.stop-device', 'scope.toggle-run', 'scope.toggle-connect', 'scope.reset-device']);
        const command = (id: string, label: string, execute: () => unknown, proOnly = false) => {
            const available = () => (!proOnly || this.layoutState.mode === 'pro') && (!deviceCommands.has(id) || (!this.embedded.isC && !this.embedded.isEsp));
            return registry.registerCommand({ id, label, category: '见微 Nodu' }, { execute, isVisible: available, isEnabled: available });
        };
        registry.registerCommand({ id: 'scope.layout.simple', label: '简洁模式', category: '见微 Nodu' }, {
            execute: () => this.serializeLayout(() => this.applyLayout('simple')), isToggled: () => this.layoutState.mode === 'simple',
        });
        registry.registerCommand({ id: 'scope.layout.pro', label: '专业模式', category: '见微 Nodu' }, {
            execute: () => this.serializeLayout(() => this.applyLayout('pro')), isToggled: () => this.layoutState.mode === 'pro',
        });
        const panel = (id: string, label: string, execute: () => Promise<void>, visible: () => boolean) => registry.registerCommand({ id, label, category: '见微 Nodu' }, { execute: () => this.serializeLayout(execute), isToggled: visible });
        panel('scope.toggle-files', '文件列表', () => this.toggleFiles(), () => this.layoutState.filesVisible);
        panel('scope.toggle-console', '开发面板', () => this.toggleConsole(), () => this.layoutState.consoleVisible);
        panel('scope.toggle-vision', '帧缓冲', () => this.toggleVision(), () => this.layoutState.visionVisible);
        panel('scope.toggle-right', '右侧栏', () => this.toggleRight(), () => this.layoutState.rightVisible);
        command('scope.show-files', '显示项目文件', () => this.serializeLayout(async () => { await this.ensureSimplePanel(this.filesWidget(), 'left'); await this.navigator.openView({ activate: true }); await this.settlePanels(); }));
        command('scope.show-vision', '显示帧缓冲', () => this.serializeLayout(async () => { await this.ensureSimplePanel(this.vision.tryGetWidget(), 'right'); await this.vision.openView({ activate: true }); await this.settlePanels(); }));
        command('scope.show-devices', '显示设备与连接', () => this.layoutState.setDeviceOpen(true));
        command('scope.run-current', '运行当前代码', () => this.runCurrentEditor());
        command('scope.stop-device', '停止脚本 / 取消设备操作', () => this.device.stop());
        // Original IDE shortcuts: Ctrl/⌘+R toggles run/stop, Ctrl/⌘+E toggles connect.
        command('scope.toggle-run', '运行 / 停止', () => { if (this.device.state.running || this.device.busy) { void this.device.stop(); } else { void this.runCurrentEditor(); } });
        command('scope.toggle-connect', '连接 / 断开设备', () => {
            const phase = this.device.state.phase;
            if (this.device.connected || this.device.busy || phase === 'connecting') { void this.device.disconnect(); return; }
            if (this.device.selectedPort) { void this.device.connect(); return; }
            this.layoutState.setDeviceOpen(true);
            void this.device.scanPorts();
        });
        command('scope.reset-device', '复位设备', () => this.device.resetDevice());
        // The toggle stays inside the two product themes; other registered themes stay reachable via command palette.
        command('scope.toggle-theme', '切换深浅主题', () => this.themes.setCurrentTheme(getThemeMode(this.themes.getCurrentTheme().type) === 'dark' ? SCOPE_LIGHT_THEME_ID : SCOPE_THEME_ID));
        command('scope.run-demo', '播放 / 暂停示例', async () => { const widget = await this.vision.openView({ activate: true }); widget.showLocalDemo(); this.session.toggleRun(); }, true);
        command('scope.show-logs', '显示设备日志', () => this.serializeLayout(async () => { await this.showConsole(true); await this.settlePanels(); }));
        command('scope.show-demo-logs', '显示示例日志', () => { this.output.getChannel('Nodu · 示例').show(); return this.outputView.openView({ activate: true }); }, true);
        command('scope.apply-thresholds', '复制示例 LAB 参数', () => this.applyThresholds(), true);
        command('scope.firmware-releases', '最新固件版本及说明', () => open(this.opener, new URI(MAIXPY_RELEASES_URL)).catch(error => this.messages.error(`固件版本：${error instanceof Error ? error.message : String(error)}`)));
        // Original 工具 ▸ 选择开发板: the ids are the reset-sequence indices
        // persisted as nodu.board-id; the panel applies the same
        // connected/busy disable rule to its select.
        for (const entry of BOARD_MENU) {
            registry.registerCommand({ id: `scope.select-board.${entry.boardId}`, label: entry.label, category: '见微 Nodu' }, {
                execute: () => this.device.selectBoardId(entry.boardId),
                isToggled: () => this.device.boardId === entry.boardId,
                isEnabled: () => !this.device.connected && !this.device.busy,
            });
        }
        // Electron-only 窗口 menu commands (browser keeps them out of the palette).
        registry.registerCommand({ id: 'scope.window-minimize', label: '最小化', category: '见微 Nodu' }, {
            execute: () => { if (window.electronTheiaCore) { window.electronTheiaCore.minimize(); } },
            isVisible: () => environment.electron.is(),
        });
        registry.registerCommand({ id: 'scope.window-zoom', label: '缩放', category: '见微 Nodu' }, {
            execute: () => {
                if (!window.electronTheiaCore) { return; }
                if (window.electronTheiaCore.isMaximized()) { window.electronTheiaCore.unMaximize(); }
                else { window.electronTheiaCore.maximize(); }
            },
            isVisible: () => environment.electron.is(),
        });
    }

    registerMenus(menus: MenuModelRegistry): void {
        const menu = [...MAIN_MENU_BAR, '5_scope'];
        menus.registerSubmenu(menu, '工具');
        const boards = [...menu, TOOLS_MENU_GROUPS.boardSubmenu];
        menus.registerSubmenu(boards, '选择开发板', { sortString: '0' });
        BOARD_MENU.forEach((entry, order) => {
            menus.registerMenuAction(boards, { commandId: `scope.select-board.${entry.boardId}`, order: String(order) });
        });
        const nodu = [...menu, TOOLS_MENU_GROUPS.noduGroup];
        for (const [order, commandId] of ['scope.run-current', 'scope.stop-device', 'scope.reset-device', 'scope.show-vision', 'scope.show-devices', 'scope.board-guide', 'scope.show-logs', 'scope.toggle-theme', 'scope.layout.simple', 'scope.layout.pro'].entries()) {
            menus.registerMenuAction(nodu, { commandId, order: String(order) });
        }
        // 项目 ▾: new/open, then examples + recent (linked lazily, see linkProjectSubmenus), then save.
        const electronSplitOpen = !isOSX && environment.electron.is();
        menus.registerMenuAction([...NODU_PROJECT_MENU, '1_new'], { commandId: 'scope.new-script', label: '新建文件', order: '0' });
        menus.registerMenuAction([...NODU_PROJECT_MENU, '1_new'], { commandId: electronSplitOpen ? 'workspace:openFile' : 'workspace:open', label: '打开…', order: '1' });
        if (electronSplitOpen) { menus.registerMenuAction([...NODU_PROJECT_MENU, '1_new'], { commandId: 'workspace:openFolder', label: '打开文件夹…', order: '2' }); }
        menus.registerMenuAction([...NODU_PROJECT_MENU, '3_save'], { commandId: CommonCommands.SAVE.id, label: '保存到电脑', order: '0' });
        menus.registerMenuAction([...NODU_PROJECT_MENU, '3_save'], { commandId: CommonCommands.SAVE_AS.id, label: '另存为…', order: '1' });
        menus.registerMenuAction([...NODU_PROJECT_MENU, '3_save'], { commandId: ARDUINO_COMMANDS.exportSource, label: '导出 Arduino 源码工程…', order: '1', when: 'nodu.arduinoProject' });
        menus.registerMenuAction([...NODU_PROJECT_MENU, '3_save'], { commandId: ARDUINO_COMMANDS.exportSimulation, label: '导出仿真包…', order: '2', when: 'nodu.arduinoProject' });
        menus.registerMenuAction([...NODU_MORE_MENU, 'esp', '1_export'], { commandId: ARDUINO_COMMANDS.exportSimulation, label: '导出仿真包…', order: '0', when: 'nodu.arduinoProject' });
        // 运行 ▾: the three distinct "where does this code go" semantics.
        menus.registerMenuAction([...NODU_RUN_MENU, '1_run'], { commandId: 'scope.run-current', label: '运行（开发板内存，不保存）', order: '0' });
        menus.registerMenuAction([...NODU_RUN_MENU, '2_board'], { commandId: 'scope.save-current-to-board', label: '保存到开发板…', order: '0' });
        menus.registerMenuAction([...NODU_RUN_MENU, '2_board'], { commandId: 'scope.save-boot-script', label: '设为开机脚本（boot.py）…', order: '1' });
        menus.registerMenuAction([...NODU_RUN_MENU, '3_other'], { commandId: 'scope.send-file', label: '发送其他文件到开发板…', order: '0' });
        // One overflow per target preserves existing commands without exposing unrelated hardware actions.
        for (const platform of ['stm32', 'k210', 'esp'] as const) {
            const root = [...NODU_MORE_MENU, platform];
            const panels = ['scope.toggle-files', platform === 'stm32' ? C_COMMANDS.togglePanel : 'scope.toggle-console', 'scope.toggle-right', TUTOR_COMMANDS.openPanel];
            if (platform !== 'esp') { panels.push('scope.toggle-vision'); }
            panels.forEach((commandId, order) => menus.registerMenuAction([...root, '0_panels'], { commandId, order: String(order) }));
            menus.registerSubmenu([...root, '1_actions'], '更多运行方式');
            menus.registerSubmenu([...root, '2_ai'], 'AI 教学');
            menus.registerMenuAction([...root, '3_app'], { commandId: 'workbench.action.showCommands', label: '命令面板', order: '0' });
            menus.registerMenuAction([...root, '3_app'], { commandId: 'scope.about', order: '1' });
        }
        // 查看: layout mode and the three panels.
        for (const [order, commandId] of ['scope.layout.simple', 'scope.layout.pro', 'scope.toggle-files', 'scope.toggle-console', 'scope.toggle-vision'].entries()) {
            menus.registerMenuAction(CommonMenus.VIEW_LAYOUT, { commandId, order: `0_nodu_${order}` });
        }
        const demoMenu = [...nodu, 'local-demo'];
        menus.registerSubmenu(demoMenu, '示例', { sortString: 'z' });
        for (const [order, commandId] of ['scope.run-demo', 'scope.apply-thresholds', 'scope.show-demo-logs'].entries()) { menus.registerMenuAction(demoMenu, { commandId, order: String(order) }); }
        if (environment.electron.is()) {
            // Theia registers workbench.action.toggleFullScreen (⌃⌘F) only in
            // Electron builds; the browser never gets a 窗口 menu.
            const windowMenu = [...MAIN_MENU_BAR, '8_window'];
            menus.registerSubmenu(windowMenu, '窗口');
            menus.registerMenuAction(windowMenu, { commandId: 'scope.window-minimize', order: '0' });
            menus.registerMenuAction(windowMenu, { commandId: 'scope.window-zoom', order: '1' });
            menus.registerMenuAction(windowMenu, { commandId: 'workbench.action.toggleFullScreen', label: '进入全屏', order: '2' });
        }
    }

    registerKeybindings(keys: KeybindingRegistry): void {
        keys.registerKeybinding({ command: 'scope.run-current', keybinding: 'ctrlcmd+enter', when: 'editorTextFocus && !nodu.cProject && !nodu.espProject' });
        // Inside a terminal these keys forward raw bytes instead (terminalFocus).
        keys.registerKeybinding({ command: 'scope.toggle-run', keybinding: 'ctrlcmd+r', when: '!terminalFocus && !nodu.cProject && !nodu.espProject' });
        keys.registerKeybinding({ command: 'scope.toggle-connect', keybinding: 'ctrlcmd+e', when: '!terminalFocus && !nodu.cProject && !nodu.espProject' });
        if (environment.electron.is()) {
            // Original 窗口 ▸ 最小化 accelerator (⌘M on macOS).
            keys.registerKeybinding({ command: 'scope.window-minimize', keybinding: 'ctrlcmd+m' });
        }
    }

    protected async runCurrentEditor(): Promise<void> {
        if (!this.device.connected) {
            this.layoutState.setDeviceOpen(true);
            await this.messages.info('请先连接设备。');
            return;
        }
        if (this.device.busy || this.device.state.running) { await this.messages.info('设备正在运行或处理操作。请先停止 / 取消，再运行脚本。'); return; }
        if (!this.device.state.capabilities.script) { this.device.reportError('运行脚本', new Error('当前固件不支持脚本运行。')); return; }
        const widget = this.editors.currentEditor;
        if (!widget) { await this.messages.info('请先打开要运行的 Python 文件。'); return; }
        const editor = MonacoEditor.get(widget)?.getControl();
        const model = editor?.getModel();
        if (model && model.getLanguageId() !== 'python' && !widget.editor.uri.path.toString().toLowerCase().endsWith('.py')) { await this.messages.info('请打开 Python 文件，再运行到设备。'); return; }
        // Run Monaco's current buffer, including unsaved changes.
        const code = model?.getValue() ?? widget.editor.document.getText();
        if (!code.trim()) { await this.messages.info('当前代码为空，请输入 Python 代码。'); return; }
        // Clear the previous run's decoration first: the stored ids belong to
        // the old run's model and must be removed on that model, not the new one.
        this.clearTracebackDecoration();
        // Beginners otherwise see no reaction: the output lands in a hidden panel.
        this.autoReveal('console');
        // Traceback frames resolve only against this exact buffer and version.
        if (editor && model) {
            this.runTarget = { widget, control: editor, model, version: model.getVersionId(), path: widget.editor.uri.path.toString() };
        } else {
            this.runTarget = undefined;
        }
        await this.device.runScript(code, widget.editor.uri.path.base || '当前 Python 代码');
    }

    /**
     * Follow stderr `File "…", line n` frames from a device traceback onto the
     * editor that produced the running script. Only `<stdin>` or the captured
     * source path/basename map to it; board-internal paths are logged but
     * never open foreign files. A moved/edited/disposed buffer is skipped.
     */
    private followTraceback(text: string): void {
        const target = this.runTarget;
        if (!target || target.widget.isDisposed || target.model.isDisposed()
            || target.control.getModel() !== target.model || target.model.getVersionId() !== target.version) {
            return;
        }
        this.tracebackTail = (this.tracebackTail + text).slice(-16384);
        const frames = /File "([^"\n]+)", line (\d+)/g;
        let match: RegExpExecArray | null;
        let line = 0;
        while ((match = frames.exec(this.tracebackTail)) !== null) {
            const name = match[1];
            if (name === '<stdin>' || name === target.path || name.split('/').pop() === target.path.split('/').pop()) {
                line = parseInt(match[2], 10);
            }
        }
        if (!line || !Number.isInteger(line) || line < 1 || line > target.model.getLineCount()) { return; }
        target.control.revealLineInCenter(line);
        target.control.setPosition({ lineNumber: line, column: 1 });
        this.tracebackDecorations = target.model.deltaDecorations(this.tracebackDecorations, [{
            range: new monaco.Range(line, 1, line, target.model.getLineMaxColumn(line)),
            options: { isWholeLine: true, className: 'nodu-traceback-line' },
        }]);
    }

    private clearTracebackDecoration(): void {
        const target = this.runTarget;
        if (target && !target.model.isDisposed() && this.tracebackDecorations.length) {
            target.model.deltaDecorations(this.tracebackDecorations, []);
        }
        this.tracebackDecorations = [];
        this.tracebackTail = '';
    }

    protected async applyThresholds(): Promise<void> {
        // Sample thresholds are copied to the clipboard without editing source files.
        await copyImageParameters(this.clipboard, `(${this.session.threshold.join(', ')})`);
        void this.messages.info('已复制示例 LAB 参数。');
    }
}
