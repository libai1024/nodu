// SPDX-License-Identifier: MIT
import * as React from '@theia/core/shared/react';
import { createRoot, Root } from '@theia/core/shared/react-dom/client';
import { inject, injectable } from '@theia/core/shared/inversify';
import { CommandService, DisposableCollection, Emitter, MessageService } from '@theia/core/lib/common';
import { PreferenceService } from '@theia/core/lib/common/preferences/preference-service';
import { PreferenceScope } from '@theia/core/lib/common/preferences/preference-scope';
import { getThemeMode } from '@theia/core/lib/common/theme';
import { ThemeService } from '@theia/core/lib/browser/theming';
import { FileDialogService } from '@theia/filesystem/lib/browser/file-dialog';
import { EditorManager } from '@theia/editor/lib/browser';
import { ScopeLayoutState } from './scope-layout-state';
import { SCOPE_LIGHT_THEME_ID, SCOPE_THEME_ID } from './scope-theme';
import { NoduArduinoModel } from './nodu-arduino-model';
import { ArduinoStoragePanel } from './nodu-arduino-storage';
import { NoduTutorModel } from './nodu-tutor-model';
import { AISettingsPanel } from './nodu-ai-provider-settings';
import { MinimalThemeIcon, NoduMinimalPreferencesProps } from './nodu-minimal-preferences';
import type { NoduUpdateMain, NoduUpdateSnapshot } from '../common/nodu-update-protocol';
import '../../style/professional-settings.css';

function formatProPatchBytes(bytes: number | undefined): string {
    if (typeof bytes !== 'number' || !Number.isFinite(bytes) || bytes < 0) { return ''; }
    if (bytes < 1024) { return `${Math.round(bytes)} B`; }
    if (bytes < 1024 * 1024) { return `${(bytes / 1024).toFixed(1)} KB`; }
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function describeProUpdate(snapshot: NoduUpdateSnapshot | undefined): {
    summary: string;
    buttonLabel: string;
    buttonKind?: 'check' | 'apply';
    buttonReady?: boolean;
    buttonDisabled?: boolean;
} {
    const cur = snapshot?.currentVersion ? `当前 v${snapshot.currentVersion}` : '当前版本';
    if (!snapshot || snapshot.phase === 'idle') {
        return { summary: cur, buttonLabel: '检查更新', buttonKind: 'check' };
    }
    const size = formatProPatchBytes(snapshot.downloadedBytes ?? snapshot.estimatedDownloadBytes);
    const target = snapshot.targetVersion ? ` v${snapshot.targetVersion}` : '';
    const sizeSuffix = size ? ` (${size})` : '';
    switch (snapshot.phase) {
        case 'checking':
            return { summary: `${cur} · 正在检查更新…`, buttonLabel: '检查中…', buttonDisabled: true };
        case 'up_to_date':
            return { summary: `${cur} · 已是最新版本`, buttonLabel: '检查更新', buttonKind: 'check' };
        case 'available':
        case 'staging':
            return { summary: `${cur} · 正在暂存${target}${sizeSuffix}…`, buttonLabel: '暂存中…', buttonDisabled: true };
        case 'ready':
            return {
                summary: snapshot.coordinatorBusy
                    ? (snapshot.message || '正在进行编译、烧录或在线调试，请等待硬件操作结束后再重启更新。')
                    : `${cur} · 新版本${target} 已就绪${sizeSuffix}`,
                buttonLabel: snapshot.strategy === 'frontend_reload'
                    ? `刷新界面更新${target}${sizeSuffix}`
                    : `重启更新${target}${sizeSuffix}`,
                buttonKind: 'apply',
                buttonReady: true,
            };
        case 'applying':
            return { summary: `正在应用更新${target}…`, buttonLabel: '更新中…', buttonDisabled: true };
        case 'readonly_install':
            return {
                summary: snapshot.message || '当前安装目录为只读，请联系管理员或前往下载页手动升级。',
                buttonLabel: '检查更新',
                buttonKind: 'check',
            };
        case 'full_installer_required':
            return {
                summary: `发现${target} · ${snapshot.message || '请前往下载页获取完整安装包。'}`,
                buttonLabel: '检查更新',
                buttonKind: 'check',
            };
        case 'error':
            return {
                summary: snapshot.message || '检查更新失败，请稍后重试。',
                buttonLabel: '检查更新',
                buttonKind: 'check',
            };
    }
}

// Keep the existing 'ai' deep link for provider configuration commands.
export type ProfessionalSettingsPage = 'general' | 'storage' | 'ai' | 'teaching';
const SETTINGS_PAGES: readonly { page: ProfessionalSettingsPage; label: string; icon: string }[] = [
    { page: 'general', label: '通用', icon: 'settings-gear' },
    { page: 'storage', label: 'Arduino 存储', icon: 'database' },
    { page: 'ai', label: 'AI 服务商', icon: 'server' },
    { page: 'teaching', label: 'AI 教学', icon: 'mortar-board' },
];
const TEACHING_OPTIONS = [
    { key: 'hintsVisible', label: '代码虚影', description: '在编辑器中显示供跟写的参考代码。' },
    { key: 'highlightsVisible', label: '代码高光', description: '高亮当前步骤涉及的代码。' },
    { key: 'annotationsVisible', label: '浮动批注', description: '悬停教学代码时显示说明。' },
    { key: 'floatVisible', label: '任务步骤窗', description: '显示当前教学任务与步骤。' },
    { key: 'autoReview', label: '逐行 AI 检查', description: '完成一行后，将当前文件发送给所选模型进行检查。' },
] as const;
type SettingsValues = Pick<NoduMinimalPreferencesProps, 'theme' | 'onTheme' | 'mode' | 'onMode' | 'fontSize' | 'onFontSize' | 'autoSave' | 'onAutoSave' | 'wordWrap' | 'onWordWrap' | 'tabSize' | 'onTabSize'>;
interface ProfessionalSettingsProps extends SettingsValues {
    tutor: NoduTutorModel;
    arduino: NoduArduinoModel;
    choosePack(): Promise<string | undefined>;
    page: ProfessionalSettingsPage;
    onPage(page: ProfessionalSettingsPage): void;
    close(): void;
    allSettings(): void;
    updateSnapshot?: NoduUpdateSnapshot;
    onCheckUpdate?(): void | Promise<void>;
    onApplyUpdate?(): void | Promise<void>;
}

/** One modal surface; provider/key editing stays owned by AISettingsPanel. */
export function ProfessionalSettingsDialog(props: ProfessionalSettingsProps): React.ReactElement {
    const storageOnly = props.mode === 'simple' && props.page === 'storage';
    const id = React.useId(), dialog = React.useRef<HTMLDivElement>(null);
    const alive = React.useRef(true), pending = React.useRef(false);
    const [busy, setBusy] = React.useState(false), [error, setError] = React.useState(false);
    const fontSize = Math.min(40, Math.max(8, Number.isFinite(props.fontSize) ? Math.round(props.fontSize) : 14));
    React.useLayoutEffect(() => {
        alive.current = true;
        dialog.current?.querySelector<HTMLElement>(storageOnly ? '.nodu-professional-settings-header button' : '[role="tab"][aria-selected="true"]')?.focus({ preventScroll: true });
        return () => { alive.current = false; };
    }, []);
    const perform = async (action: () => void | Promise<void>): Promise<void> => {
        if (pending.current) { return; }
        pending.current = true; setBusy(true); setError(false);
        try { await action(); } catch { if (alive.current) { setError(true); } }
        finally { pending.current = false; if (alive.current) { setBusy(false); } }
    };
    const segment = (label: string, selected: boolean, action: () => void | Promise<void>, icon?: 'light' | 'dark'): React.ReactElement =>
        <button type="button" aria-label={label} title={label} aria-pressed={selected} aria-disabled={busy || undefined}
            onClick={() => { if (!selected) { void perform(action); } }}>{icon ? <><MinimalThemeIcon theme={icon}/><span>{label}</span></> : label}</button>;
    const toggle = (label: string, checked: boolean, action: () => void | Promise<void>, descriptionId?: string): React.ReactElement =>
        <button type="button" className="nodu-minimal-preferences-toggle" role="switch" aria-label={label} aria-checked={checked} aria-describedby={descriptionId}
            aria-disabled={busy || undefined} onClick={() => { void perform(action); }}><span/></button>;
    const keyboard = (event: React.KeyboardEvent<HTMLDivElement>): void => {
        if (event.nativeEvent.isComposing || event.keyCode === 229 || event.defaultPrevented) { return; }
        // A nested model dialog owns its own Escape and Tab cycle.
        if (event.target instanceof Element && event.target.closest('[role="dialog"]') !== dialog.current) { return; }
        if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); props.close(); return; }
        if (event.key !== 'Tab' || !dialog.current) { return; }
        const controls = Array.from(dialog.current.querySelectorAll<HTMLElement>('button:not([disabled]):not([tabindex="-1"]), input:not([disabled]), select:not([disabled]), [tabindex="0"]'))
            .filter(control => !control.closest('[hidden]'));
        const first = controls[0], last = controls.at(-1), active = dialog.current.ownerDocument.activeElement;
        if (!first) { event.preventDefault(); dialog.current.focus(); }
        else if (event.shiftKey && (active === first || !dialog.current.contains(active))) { event.preventDefault(); last?.focus(); }
        else if (!event.shiftKey && (active === last || !dialog.current.contains(active))) { event.preventDefault(); first.focus(); }
        event.stopPropagation();
    };
    const tab = ({ page, label, icon }: typeof SETTINGS_PAGES[number]): React.ReactElement => <button key={page} type="button" role="tab" id={`${id}-${page}-tab`}
        aria-selected={props.page === page} aria-controls={`${id}-${page}`} tabIndex={props.page === page ? 0 : -1}
        onClick={() => props.onPage(page)} onKeyDown={event => {
            if (!['ArrowUp', 'ArrowDown', 'Home', 'End'].includes(event.key)) { return; }
            event.preventDefault(); event.stopPropagation();
            const index = SETTINGS_PAGES.findIndex(item => item.page === page);
            const nextIndex = event.key === 'Home' ? 0 : event.key === 'End' ? SETTINGS_PAGES.length - 1
                : (index + (event.key === 'ArrowDown' ? 1 : -1) + SETTINGS_PAGES.length) % SETTINGS_PAGES.length;
            const next = SETTINGS_PAGES[nextIndex].page;
            props.onPage(next);
            dialog.current?.querySelector<HTMLElement>(`[id="${id}-${next}-tab"]`)?.focus();
        }}><i className={`codicon codicon-${icon}`} aria-hidden="true"/><span>{label}</span></button>;
    return <div className="nodu-professional-settings-backdrop" onPointerDown={event => { if (event.target === event.currentTarget) { event.preventDefault(); props.close(); } }}>
        <div ref={dialog} className={'scope-widget nodu-professional-settings' + (storageOnly ? ' nodu-storage-only' : '')} role="dialog" aria-modal="true" aria-label={storageOnly ? 'Arduino 存储' : '设置'} tabIndex={-1} onKeyDown={keyboard}>
            <div className="nodu-professional-settings-title"><h2>{storageOnly ? 'Arduino 存储' : '设置'}</h2></div>
            <header className="nodu-professional-settings-header"><button type="button" className="nodu-ai-icon" title="关闭 Esc" aria-label="关闭设置" onClick={props.close}><i className="codicon codicon-close" aria-hidden="true"/></button></header>
            {!storageOnly && <>
            <div className="nodu-professional-settings-tabs" role="tablist" aria-orientation="vertical" aria-label="设置分类">{SETTINGS_PAGES.map(tab)}</div>
            <section id={`${id}-general`} role="tabpanel" aria-labelledby={`${id}-general-tab`} hidden={props.page !== 'general'} className="nodu-professional-settings-general" aria-busy={busy}>
                <h3 className="nodu-professional-settings-page-title">通用</h3>
                <div className="nodu-professional-settings-group">
                <div className="nodu-minimal-preferences-row nodu-professional-settings-theme"><span>主题</span><div className="nodu-minimal-preferences-segments">
                    {segment('明亮', props.theme === 'light', () => props.onTheme('light'), 'light')}{segment('暗色', props.theme === 'dark', () => props.onTheme('dark'), 'dark')}
                </div></div>
                <div className="nodu-minimal-preferences-row"><span>模式</span><div className="nodu-minimal-preferences-segments">
                    {segment('极简', props.mode === 'simple', () => props.onMode('simple'))}{segment('专业', props.mode === 'pro', () => props.onMode('pro'))}
                </div></div>
                </div>
                <div className="nodu-professional-settings-group">
                <div className="nodu-minimal-preferences-row"><span>字号</span><div className="nodu-minimal-preferences-stepper">
                    <button type="button" aria-label="减小字号" disabled={fontSize <= 8} aria-disabled={busy || undefined} onClick={() => void perform(() => props.onFontSize(fontSize - 1))}><i className="codicon codicon-remove" aria-hidden="true"/></button>
                    <output aria-label="字号">{fontSize}</output>
                    <button type="button" aria-label="增大字号" disabled={fontSize >= 40} aria-disabled={busy || undefined} onClick={() => void perform(() => props.onFontSize(fontSize + 1))}><i className="codicon codicon-add" aria-hidden="true"/></button>
                </div></div>
                <div className="nodu-minimal-preferences-row"><span>自动保存</span>{toggle('自动保存', props.autoSave, () => props.onAutoSave(!props.autoSave))}</div>
                <div className="nodu-minimal-preferences-row"><span>自动换行</span>{toggle('自动换行', props.wordWrap, () => props.onWordWrap(!props.wordWrap))}</div>
                <div className="nodu-minimal-preferences-row"><span>缩进</span><div className="nodu-minimal-preferences-segments">
                    {[2, 4, 8].map(size => <React.Fragment key={size}>{segment(String(size), props.tabSize === size, () => props.onTabSize(size))}</React.Fragment>)}
                </div></div>
                </div>
                {(props.updateSnapshot !== undefined || !!props.onCheckUpdate || !!props.onApplyUpdate) && (() => {
                    const info = describeProUpdate(props.updateSnapshot);
                    const action = info.buttonKind === 'apply' ? props.onApplyUpdate : info.buttonKind === 'check' ? props.onCheckUpdate : undefined;
                    return <div className="nodu-professional-settings-group">
                        <div className="nodu-minimal-preferences-row">
                            <div>
                                <span>版本与更新</span>
                                <p className="nodu-professional-settings-description" role="status">{info.summary}</p>
                            </div>
                            <button type="button"
                                className={`nodu-minimal-preferences-update-action${info.buttonReady ? ' is-ready' : ''}`}
                                disabled={info.buttonDisabled || !action}
                                aria-disabled={busy || undefined}
                                onClick={() => { if (action) { void perform(action); } }}>
                                {info.buttonLabel}
                            </button>
                        </div>
                    </div>;
                })()}
                {error && props.page === 'general' && <div className="nodu-minimal-preferences-error" role="alert">设置未保存，请重试</div>}
                <button type="button" className="nodu-minimal-preferences-all" onClick={props.allSettings}>全部设置<i className="codicon codicon-chevron-right" aria-hidden="true"/></button>
            </section>
            <section id={`${id}-ai`} role="tabpanel" aria-labelledby={`${id}-ai-tab`} hidden={props.page !== 'ai'} className="nodu-professional-settings-ai">
                <AISettingsPanel tutor={props.tutor} visible={props.page === 'ai'}/>
            </section>
            <section id={`${id}-teaching`} role="tabpanel" aria-labelledby={`${id}-teaching-tab`} hidden={props.page !== 'teaching'} className="nodu-professional-settings-teaching" aria-busy={busy}>
                <h3 className="nodu-professional-settings-page-title">AI 教学</h3>
                <p className="nodu-professional-settings-description">在教学模式中提供代码指导与检查。</p>
                <div className="nodu-professional-settings-teaching-row nodu-professional-settings-teaching-master">
                    <div><span>AI 编辑指导</span><p id={`${id}-guidance-description`}>控制编辑器内的教学辅助，关闭后仍可使用 AI 对话。</p></div>
                    {toggle('AI 编辑指导', !props.tutor.paused, () => props.tutor.setPaused(!props.tutor.paused), `${id}-guidance-description`)}
                </div>
                <div className="nodu-professional-settings-teaching-options">
                    {TEACHING_OPTIONS.map(option => <div key={option.key} className="nodu-professional-settings-teaching-row">
                        <div><span>{option.label}</span><p id={`${id}-${option.key}-description`}>{option.description}</p></div>
                        {toggle(option.label, props.tutor[option.key], () => props.tutor.setDisplay(option.key, !props.tutor[option.key]), `${id}-${option.key}-description`)}
                    </div>)}
                </div>
                {props.tutor.paused && <p className="nodu-professional-settings-description" role="status">编辑指导已关闭；以上偏好会保留，重新开启后生效。</p>}
                {error && props.page === 'teaching' && <div className="nodu-minimal-preferences-error" role="alert">设置未保存，请重试</div>}
            </section>
            </>}
            <section id={`${id}-storage`} role={storageOnly ? 'region' : 'tabpanel'}
                aria-labelledby={storageOnly ? undefined : `${id}-storage-tab`} aria-label={storageOnly ? 'Arduino 工作目录' : undefined}
                hidden={props.page !== 'storage'} className="nodu-professional-settings-storage">
                {props.arduino && <ArduinoStoragePanel model={props.arduino} choosePack={props.choosePack} visible={props.page === 'storage'}/>}
            </section>
        </div>
    </div>;
}

/** Shared professional settings for the corner gear and every AI settings command. */
@injectable()
export class NoduProfessionalSettings {
    @inject(FileDialogService) protected readonly dialogs!: FileDialogService;
    @inject(NoduArduinoModel) protected readonly arduino!: NoduArduinoModel;
    @inject(NoduTutorModel) protected readonly tutor!: NoduTutorModel;
    @inject(PreferenceService) protected readonly preferences!: PreferenceService;
    @inject(ThemeService) protected readonly themes!: ThemeService;
    @inject(ScopeLayoutState) protected readonly layout!: ScopeLayoutState;
    @inject(CommandService) protected readonly commands!: CommandService;
    @inject(EditorManager) protected readonly editors!: EditorManager;
    @inject(MessageService) protected readonly messages!: MessageService;
    private readonly changed = new Emitter<void>();
    readonly onDidChange = this.changed.event;
    private host?: HTMLDivElement;
    private root?: Root;
    private listeners?: DisposableCollection;
    private anchor?: HTMLElement;
    private page: ProfessionalSettingsPage = 'general';
    private inert: { node: HTMLElement; previous: boolean }[] = [];
    private updater?: NoduUpdateMain;
    private updateSnapshot?: NoduUpdateSnapshot;
    get isOpen(): boolean { return !!this.host; }
    get currentUpdateSnapshot(): NoduUpdateSnapshot | undefined { return this.updateSnapshot; }

    setUpdater(updater: NoduUpdateMain | undefined): void {
        this.updater = updater;
        if (updater) { void this.refreshUpdate(); }
    }
    async refreshUpdate(): Promise<void> {
        if (!this.updater) { return; }
        try {
            this.updateSnapshot = await this.updater.getSnapshot();
            this.render();
            this.changed.fire();
        } catch { /* Non-blocking update snapshot fetch. */ }
    }

    toggle(page: ProfessionalSettingsPage = 'general', anchor?: HTMLElement): void {
        if (this.host) { this.close(); } else { this.open(page, anchor); }
    }
    open(page: ProfessionalSettingsPage = 'general', anchor?: HTMLElement): void {
        const mode = this.layout.mode;
        if (mode !== 'pro' && page !== 'storage') { return; }
        this.page = page;
        if (this.host) { this.render(); return; }
        this.anchor = anchor ?? (document.activeElement instanceof HTMLElement ? document.activeElement : undefined);
        this.layout.setDeviceOpen(false);
        const host = document.createElement('div');
        host.className = 'nodu-professional-settings-host';
        this.host = host; document.body.appendChild(host);
        // Prevent background controls from entering the modal keyboard/accessibility cycle.
        this.inert = Array.from(document.body.children).filter((node): node is HTMLElement => node instanceof HTMLElement && node !== host)
            .map(node => { const previous = node.inert; node.inert = true; return { node, previous }; });
        this.root = createRoot(host);
        this.listeners = new DisposableCollection();
        const project = this.layout.projectPath;
        this.listeners.push(this.layout.onDidChange(() => { if (this.layout.mode !== mode || this.layout.projectPath !== project) { this.close(false); } }));
        this.listeners.push(this.preferences.onPreferenceChanged(() => this.render()));
        this.listeners.push(this.themes.onDidColorThemeChange(() => this.render()));
        this.listeners.push(this.tutor.onDidChange(() => this.render()));
        this.render(); this.changed.fire();
        if (mode === 'pro') { void this.tutor.refreshSettings(); }
        if (this.updater) { void this.refreshUpdate(); }
    }
    close(restoreFocus = true): void {
        if (!this.host) { return; }
        this.listeners?.dispose(); this.listeners = undefined;
        this.root?.unmount(); this.root = undefined;
        this.host.remove(); this.host = undefined;
        for (const { node, previous } of this.inert) { node.inert = previous; }
        this.inert = [];
        const anchor = this.anchor; this.anchor = undefined;
        this.changed.fire();
        if (restoreFocus && anchor?.isConnected) { anchor.focus({ preventScroll: true }); }
    }
    private render(): void {
        if (!this.root) { return; }
        const preference = (key: string, value: unknown): Promise<void> => this.preferences.set(key, value, PreferenceScope.User);
        this.root.render(<ProfessionalSettingsDialog arduino={this.arduino} choosePack={async () => {
            const picked = await this.dialogs.showOpenDialog({ title: '选择 Nodu ESP32 离线包', openLabel: '选择',
                canSelectFiles: true, canSelectMany: false, canSelectFolders: false, filters: { 'ESP32 离线包': ['zip'] } });
            const uri = Array.isArray(picked) ? picked[0] : picked;
            if (uri && uri.scheme !== 'file') { throw new Error('请选择本机文件。'); }
            return uri?.path.fsPath();
        }} tutor={this.tutor} page={this.page} onPage={page => { this.page = page; this.render(); }} close={() => this.close()}
            theme={getThemeMode(this.themes.getCurrentTheme().type)} onTheme={theme => this.themes.setCurrentTheme(theme === 'light' ? SCOPE_LIGHT_THEME_ID : SCOPE_THEME_ID)}
            mode={this.layout.mode} onMode={async mode => { await this.commands.executeCommand(`scope.layout.${mode}`); this.editors.currentEditor?.activate(); }}
            fontSize={this.preferences.get<number>('editor.fontSize', 14)} onFontSize={value => preference('editor.fontSize', value)}
            autoSave={this.preferences.get<string>('files.autoSave', 'afterDelay') !== 'off'} onAutoSave={value => preference('files.autoSave', value ? 'afterDelay' : 'off')}
            wordWrap={this.preferences.get<string>('editor.wordWrap', 'off') !== 'off'} onWordWrap={value => preference('editor.wordWrap', value ? 'on' : 'off')}
            tabSize={this.preferences.get<number>('editor.tabSize', 4)} onTabSize={value => preference('editor.tabSize', value)}
            {...(this.updater ? {
                updateSnapshot: this.updateSnapshot,
                onCheckUpdate: async () => { this.updateSnapshot = await this.updater!.checkAndStage({ manual: true }); this.render(); this.changed.fire(); },
                onApplyUpdate: async () => { this.updateSnapshot = await this.updater!.applyStaged(); this.render(); this.changed.fire(); },
            } : {})}
            allSettings={() => { this.close(); void this.commands.executeCommand('preferences:open').catch(() => this.messages.error('无法打开全部设置')); }}/>);
    }
}
