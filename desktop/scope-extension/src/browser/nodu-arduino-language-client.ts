// SPDX-License-Identifier: MIT
import { inject, injectable } from '@theia/core/shared/inversify';
import { CommandContribution, CommandRegistry, CommandService, DisposableCollection } from '@theia/core/lib/common';
import { FrontendApplicationContribution } from '@theia/core/lib/browser';
import { WebSocketConnectionProvider } from '@theia/core/lib/browser/messaging/ws-connection-provider';
import { FileService } from '@theia/filesystem/lib/browser/file-service';
import { ARDUINO_LANGUAGE_COMMANDS, ArduinoLanguageSpec, NODU_ARDUINO_LANGUAGE_PATH, NoduArduinoLanguageService } from '../common/nodu-arduino-language-protocol';
import { NoduArduinoModel } from './nodu-arduino-model';
import { NoduDiagnostics } from './nodu-diagnostics';

const SOURCE = 'Arduino 编辑器';
const START_TIMEOUT_MS = 30_000;
const missingHandler = (error: unknown): boolean => typeof error === 'object' && error !== null
    && 'code' in error && error.code === 'NO_ACTIVE_HANDLER';

/** A dedicated Arduino client prevents the STM32 language service from claiming .ino documents. */
@injectable()
export class NoduArduinoLanguageClient implements FrontendApplicationContribution, CommandContribution {
    @inject(NoduArduinoModel) protected readonly model!: NoduArduinoModel;
    @inject(CommandService) protected readonly commands!: CommandService;
    @inject(CommandRegistry) protected readonly registry!: CommandRegistry;
    @inject(WebSocketConnectionProvider) protected readonly connection!: WebSocketConnectionProvider;
    @inject(FileService) protected readonly files!: FileService;
    @inject(NoduDiagnostics) protected readonly diagnostics!: NoduDiagnostics;
    private readonly subscriptions = new DisposableCollection();
    private service!: NoduArduinoLanguageService;
    private state = '';
    private generation = 0;
    private active = false;
    private stopped = false;
    private chain = Promise.resolve();
    private refreshTimer?: ReturnType<typeof setTimeout>;

    registerCommands(registry: CommandRegistry): void {
        registry.registerCommand(
            { id: ARDUINO_LANGUAGE_COMMANDS.restart, label: '重新启动 Arduino 编辑器服务', category: 'Nodu' },
            {
                execute: () => this.schedule(),
                isEnabled: () => !this.stopped && !!this.model.path && !!this.model.project?.ready && !this.model.busy,
            }
        );
    }

    onStart(): void {
        this.service = this.connection.createProxy<NoduArduinoLanguageService>(NODU_ARDUINO_LANGUAGE_PATH);
        this.subscriptions.push(this.model.onDidChange(() => this.observe()));
        this.subscriptions.push(this.files.onDidFilesChange(event => {
            if (!this.model.path || !event.changes.some(change => change.resource.path.fsPath().replace(/\\/g, '/') === `${this.model.path.replace(/\\/g, '/')}/sketch.yaml`)) { return; }
            clearTimeout(this.refreshTimer);
            this.refreshTimer = setTimeout(() => {
                if (!this.model.busy) { void this.schedule(); } else { this.state = ''; }
            }, 500);
        }));
        this.observe();
    }

    private observe(): void {
        if (this.model.busy) { return; }
        const next = `${this.model.path}:${this.model.project?.ready}:${this.model.project?.fqbn}:${this.model.libraryRevision}`;
        if (next === this.state) { return; }
        this.state = next;
        void this.schedule();
    }

    private current(generation: number): boolean {
        return !this.stopped && generation === this.generation;
    }

    private async startPlugin(spec: ArduinoLanguageSpec, generation: number): Promise<boolean> {
        const deadline = Date.now() + START_TIMEOUT_MS;
        let lastRegistrationError: unknown;
        while (this.current(generation)) {
            if (this.registry.getActiveHandler(ARDUINO_LANGUAGE_COMMANDS.start, spec)) {
                try {
                    await this.commands.executeCommand(ARDUINO_LANGUAGE_COMMANDS.start, spec);
                    return true;
                } catch (error) {
                    // A plugin-host reconnect can revoke the activation bridge between checking
                    // and executing. Only this pre-execution failure is retried automatically.
                    if (!missingHandler(error)) { throw error; }
                    if (!lastRegistrationError) {
                        this.diagnostics.record(SOURCE, `启动命令 ${ARDUINO_LANGUAGE_COMMANDS.start} 在注册期间被撤销。`, error);
                    }
                    lastRegistrationError = error;
                }
            }
            if (!this.current(generation)) { return false; }
            if (Date.now() >= deadline) {
                if (lastRegistrationError) {
                    this.diagnostics.record(SOURCE, `启动命令 ${ARDUINO_LANGUAGE_COMMANDS.start} 最后一次注册错误。`, lastRegistrationError);
                }
                const pluginRegistered = !!this.registry.getCommand(ARDUINO_LANGUAGE_COMMANDS.start);
                const message = pluginRegistered
                    ? 'Arduino 编辑器插件尚未就绪，请重试；若仍失败，请查看日志。'
                    : 'Arduino 编辑器插件尚未就绪（未检测到内置插件 nodu-arduino-language，请更新或重新打包应用）。';
                throw Object.assign(
                    new Error(message, { cause: lastRegistrationError }),
                    {
                        code: pluginRegistered ? 'ARDUINO_PLUGIN_NOT_READY' : 'ARDUINO_PLUGIN_MISSING',
                        command: ARDUINO_LANGUAGE_COMMANDS.start,
                    }
                );
            }
            await new Promise(resolve => setTimeout(resolve, 100));
        }
        return false;
    }

    private schedule(): Promise<void> {
        if (this.stopped) { return Promise.resolve(); }
        const generation = ++this.generation;
        const path = this.model.path;
        const ready = this.model.project?.ready;
        let stage = '等待';
        this.chain = this.chain.then(async () => {
            if (!this.current(generation)) { return; }
            if (this.active) {
                stage = '停止旧会话';
                try {
                    await this.commands.executeCommand(ARDUINO_LANGUAGE_COMMANDS.stop);
                } catch (error) {
                    if (!missingHandler(error)) { throw error; }
                    this.diagnostics.record(SOURCE, '插件命令已撤销，等待重新注册。', error);
                }
                this.active = false;
            }
            if (!path || !ready || !this.current(generation)) { return; }
            stage = '读取工具配置';
            const spec = await this.service.spec({ path });
            if (!this.current(generation) || this.model.path !== path) { return; }
            if (!spec.ok) { throw new Error(spec.error || 'Arduino 编辑器环境尚未准备完成。'); }
            stage = '启动插件';
            if (!await this.startPlugin(spec, generation)) { return; }
            // Track even a superseded start so the next queued generation stops that session.
            this.active = true;
            if (!this.current(generation)) { return; }
            this.diagnostics.resolve(SOURCE, path);
            this.diagnostics.record(SOURCE, 'Arduino 编辑器服务已启动。', { path, command: spec.command || '' });
        }).catch(error => {
            if (!this.current(generation)) { return; }
            this.diagnostics.report({
                source: SOURCE,
                key: path,
                message: 'Arduino 编辑器服务未启动',
                error,
                context: {
                    path,
                    stage,
                    command: stage === '停止旧会话' ? ARDUINO_LANGUAGE_COMMANDS.stop : ARDUINO_LANGUAGE_COMMANDS.start,
                },
                isCurrent: () => this.current(generation),
                retry: () => this.schedule(),
            });
        });
        return this.chain;
    }

    onStop(): void {
        this.stopped = true;
        ++this.generation;
        clearTimeout(this.refreshTimer);
        this.subscriptions.dispose();
        void this.chain.then(async () => {
            if (!this.active) { return; }
            this.active = false;
            try { await this.commands.executeCommand(ARDUINO_LANGUAGE_COMMANDS.stop); }
            catch { /* Ignore teardown handler detachment */ }
        }).catch(() => undefined);
    }
}
