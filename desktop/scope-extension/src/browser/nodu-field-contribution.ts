// SPDX-License-Identifier: MIT
// Entries of the field-feedback toolchain: upgrade build files, firmware components, the `nodu`
// command on PATH, `nodu.json` errors and live observation. Prompts stay in the status bar and
// menus: an upgradable or broken manifest is shown once per state, never as a modal on open.
import * as React from '@theia/core/shared/react';
import { inject, injectable } from '@theia/core/shared/inversify';
import { CommandContribution, CommandRegistry, CommandService, MAIN_MENU_BAR, MenuContribution, MenuModelRegistry } from '@theia/core/lib/common';
import { URI } from '@theia/core/lib/common/uri';
import { FrontendApplicationContribution, OpenerService, open } from '@theia/core/lib/browser';
import { ClipboardService } from '@theia/core/lib/browser/clipboard-service';
import { DiffUris } from '@theia/core/lib/browser/diff-uris';
import { StatusBarAlignment, StatusBarImpl } from '@theia/core/lib/browser/status-bar/status-bar';
import { EditorManager } from '@theia/editor/lib/browser/editor-manager';
import { FileService } from '@theia/filesystem/lib/browser/file-service';
import { NoduEmbeddedModel } from './nodu-embedded-model';
import { C_COMMANDS, NODU_C_RUN_MENU } from './nodu-embedded-commands';
import { NoduProjectDialog } from './nodu-project-dialogs';
import { CliInstallForm, ComponentsForm, UpgradeForm, manifestErrorLine } from './nodu-project-tools';
import { NODU_PROJECT_MENU } from './scope-workbench';
import { TOOLS_MENU_GROUPS } from '../common/nodu-tools-menu';
import { WORKBENCH_COMMAND } from './nodu-workbench-widget';

@injectable()
export class NoduFieldContribution implements FrontendApplicationContribution, CommandContribution, MenuContribution {
    @inject(NoduEmbeddedModel) protected readonly model!: NoduEmbeddedModel;
    @inject(CommandService) protected readonly commands!: CommandService;
    @inject(EditorManager) protected readonly editors!: EditorManager;
    @inject(FileService) protected readonly files!: FileService;
    @inject(OpenerService) protected readonly openers!: OpenerService;
    @inject(ClipboardService) protected readonly clipboard!: ClipboardService;
    @inject(StatusBarImpl) protected readonly status!: StatusBarImpl;
    private shown = '';

    onStart(): void {
        this.model.onDidChange(() => this.updateStatus());
        this.updateStatus();
    }

    /** One status item per manifest state; it disappears once the state is resolved. */
    private updateStatus(): void {
        const project = this.model.isC ? this.model.project : undefined;
        const failure = project?.manifestError;
        const upgradable = !!project?.buildFiles?.upgradable;
        const key = `${project?.path}:${failure?.code}:${failure?.message}:${upgradable}`;
        if (key === this.shown) { return; }
        this.shown = key;
        if (failure) {
            void this.status.setElement('nodu:c-manifest', {
                text: '$(error) nodu.json', alignment: StatusBarAlignment.LEFT, priority: 88, tooltip: failure.message,
                command: failure.code === 'buildFilesOutdated' && upgradable ? C_COMMANDS.upgradeBuildFiles : C_COMMANDS.openManifest,
                accessibilityInformation: { label: `nodu.json 有误：${failure.message}`, role: 'button' },
            });
        } else { void this.status.removeElement('nodu:c-manifest'); }
        if (upgradable && failure?.code !== 'buildFilesOutdated') {
            void this.status.setElement('nodu:c-upgrade', {
                text: '$(arrow-circle-up) 构建文件可升级', alignment: StatusBarAlignment.LEFT, priority: 87,
                tooltip: `构建文件 v${project!.buildFiles!.version} → v${project!.buildFiles!.latest}`, command: C_COMMANDS.upgradeBuildFiles,
                accessibilityInformation: { label: '构建文件可升级', role: 'button' },
            });
        } else { void this.status.removeElement('nodu:c-upgrade'); }
    }

    private projectUri(relative: string): URI | undefined {
        const project = this.model.project;
        return project && URI.fromFilePath(this.model.toLocal(project.path)).resolve(relative.replace(/\\/g, '/'));
    }

    async openFile(relative: string, line?: number): Promise<void> {
        const uri = this.projectUri(relative);
        if (uri) { await this.editors.open(uri, { mode: 'activate', ...(line ? { selection: { start: { line: line - 1, character: 0 }, end: { line: line - 1, character: 0 } } } : {}) }); }
    }

    /** `nodu.json`, at the field a manifest error names when it can be found. */
    async openManifest(): Promise<void> {
        const uri = this.projectUri('nodu.json'), failure = this.model.project?.manifestError;
        if (!uri) { return; }
        let line: number | undefined;
        if (failure) { try { line = manifestErrorLine((await this.files.read(uri)).value, failure.message); } catch { /* Open at the top. */ } }
        await this.openFile('nodu.json', line);
    }

    private async compare(relative: string, proposal: string): Promise<void> {
        const left = this.projectUri(relative), right = this.projectUri(proposal);
        if (left && right) { await open(this.openers, DiffUris.encode(left, right, `${relative}（当前 ↔ 新版本）`)); }
    }

    private async afterWrite(): Promise<void> {
        await this.model.reload();
        if (this.model.project) { this.model.settingsChanged(this.model.project); }
    }

    private dialog(title: string, view: (close: () => void) => React.ReactNode, wide = false): Promise<void> {
        const active = document.activeElement as HTMLElement | null;
        return new NoduProjectDialog(title, view, wide).open().finally(() => { if (active?.isConnected) { active.focus({ preventScroll: true }); } });
    }

    registerCommands(registry: CommandRegistry): void {
        const c = (): boolean => this.model.isC;
        registry.registerCommand({ id: C_COMMANDS.upgradeBuildFiles, label: '升级构建文件…', category: 'STM32' }, {
            isVisible: () => c() && !!this.model.project?.buildFiles?.upgradable,
            isEnabled: () => c() && !!this.model.project?.buildFiles?.upgradable && !this.model.busy,
            execute: () => this.model.project && this.dialog('升级构建文件', close => React.createElement(UpgradeForm, {
                model: this.model, project: this.model.project!, close, openFile: path => { close(); return this.openFile(path); },
                compare: (path, proposal) => { close(); return this.compare(path, proposal); }, applied: () => this.afterWrite(),
            })),
        });
        registry.registerCommand({ id: C_COMMANDS.addComponent, label: '添加固件组件…', category: 'STM32' }, {
            isVisible: c, isEnabled: () => c() && !this.model.busy && !this.model.project?.manifest.build?.sourceOnly,
            execute: () => this.model.project && this.dialog('添加固件组件', close => React.createElement(ComponentsForm, {
                model: this.model, project: this.model.project!, close, openFile: path => { close(); return this.openFile(path); }, applied: () => this.afterWrite(),
            }), true),
        });
        registry.registerCommand({ id: C_COMMANDS.openManifest, label: '打开 nodu.json', category: 'STM32' }, {
            isVisible: c, isEnabled: c, execute: () => this.openManifest(),
        });
        registry.registerCommand({ id: C_COMMANDS.observe, label: '实时观测', category: 'STM32' }, {
            isVisible: c, isEnabled: c, execute: () => this.commands.executeCommand(WORKBENCH_COMMAND, 'observe'),
        });
        registry.registerCommand({ id: C_COMMANDS.installCli, label: '安装 nodu 命令到 PATH…', category: 'Nodu' }, {
            execute: () => this.dialog('nodu 命令', close => React.createElement(CliInstallForm, { model: this.model, close, copy: async text => { await this.clipboard.writeText(text); } })),
        });
    }

    registerMenus(menus: MenuModelRegistry): void {
        menus.registerMenuAction([...NODU_PROJECT_MENU, '1_new'], { commandId: C_COMMANDS.addComponent, order: '0c' });
        menus.registerMenuAction([...NODU_PROJECT_MENU, '4_settings'], { commandId: C_COMMANDS.upgradeBuildFiles, order: '0b' });
        menus.registerMenuAction([...NODU_C_RUN_MENU, '1_view'], { commandId: C_COMMANDS.observe, order: '0b' });
        menus.registerMenuAction([...MAIN_MENU_BAR, '5_scope', TOOLS_MENU_GROUPS.noduGroup], { commandId: C_COMMANDS.installCli, order: 'z' });
    }
}
