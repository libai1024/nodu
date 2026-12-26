// SPDX-License-Identifier: MIT
import { WorkbenchHost } from '../common/nodu-workbench';
import { DebugController, DEBUG_ACTIONS } from './nodu-debug-controller';
import { handleKeilImport, KEIL_IMPORT_ACTIONS } from './nodu-keil-import';
import { handlePeripherals } from './nodu-peripherals';
import { handleBuildProfiles } from './nodu-build-profiles';
import { createDelivery } from './nodu-delivery';
import { handleToolkits } from './nodu-toolkit-manager';
import { TelemetryRecorder } from './nodu-telemetry';
import { CloudController, CLOUD_ACTIONS } from './nodu-cloud';
import { mutateProject, workbenchError } from './nodu-workbench-files';

export const WORKBENCH_ACTIONS = new Set([
    ...CLOUD_ACTIONS,
    ...DEBUG_ACTIONS,
    ...KEIL_IMPORT_ACTIONS,
    'workbench.cancel',
    'peripherals.status', 'peripherals.preview', 'peripherals.apply', 'peripherals.prepareTest',
    'profiles.list', 'profiles.save', 'profiles.activate', 'profiles.batch', 'delivery.export',
    'toolkits.list', 'toolkits.check', 'toolkits.install', 'toolkits.repair', 'toolkits.select', 'toolkits.rollback',
    'telemetry.start', 'telemetry.stop', 'telemetry.status', 'telemetry.export',
]);
const READ_ONLY = new Set(['debug.status', 'profiles.list', 'toolkits.list', 'toolkits.check', 'peripherals.status', 'peripherals.preview', 'keilImport.inspect', 'telemetry.status', 'cloud.status']);

/** The root owns orchestration, cancellation and normal build-entry integration. */
export class NoduWorkbench {
    readonly debug = new DebugController();
    readonly telemetry = new TelemetryRecorder();
    readonly cloud = new CloudController();
    private readonly jobs = new Map<string, AbortController>();
    private readonly running = new Set<Promise<unknown>>();
    private closing = false;

    observe(event: string, value: unknown): void {
        if (event === 'debug.closed') this.debug.coordinatorClosed(value);
        this.telemetry.observe(event, value);
    }

    cancel(path: string): void { this.jobs.get(path)?.abort(); }

    handle(action: string, args: Record<string, unknown>, host: WorkbenchHost): Promise<unknown> {
        if (this.closing) return Promise.reject(workbenchError('workbenchClosed', '开发工作台正在关闭。'));
        const operation = this.execute(action, args, host);
        this.running.add(operation);
        void operation.finally(() => this.running.delete(operation)).catch(() => undefined);
        return operation;
    }

    private async execute(action: string, args: Record<string, unknown>, host: WorkbenchHost): Promise<unknown> {
        if (!WORKBENCH_ACTIONS.has(action)) throw workbenchError('badRequest', '不支持的工作台操作。');
        if (action === 'workbench.cancel') {
            this.cancel(host.project.path);
            return { cancelled: true };
        }
        if (host.signal?.aborted) throw workbenchError('cancelled', '工作台操作已停止。');
        if (!READ_ONLY.has(action) && !action.startsWith('toolkits.') && !host.project.trusted) throw workbenchError('untrusted', '请先信任当前工程，再使用开发工作台。');
        if (action.startsWith('debug.')) return this.debug.handle(action, args, host);
        if (action.startsWith('telemetry.')) return this.telemetry.handle(action, args, host);
        if (action === 'keilImport.cancel') return handleKeilImport(action, args, host);
        if (action === 'cloud.mqtt.disconnect') return this.cloud.handle(action, args, host);
        const mutation = !READ_ONLY.has(action);
        if (mutation && this.jobs.has(host.project.path)) throw workbenchError('workbenchBusy', '当前工程已有工作台操作正在执行。');
        const controller = new AbortController();
        if (mutation) this.jobs.set(host.project.path, controller);
        const operationSignal = host.signal ? AbortSignal.any([host.signal, controller.signal]) : controller.signal;
        const operationHost: WorkbenchHost = { ...host, signal: operationSignal,
            request: (method, body, signal) => host.request(method, body, signal || operationSignal) };
        try {
            if (action.startsWith('cloud.')) return await this.cloud.handle(action, args, operationHost);
            if (action.startsWith('keilImport.')) return await handleKeilImport(action, args, operationHost);
            if (action.startsWith('peripherals.')) {
                if (action === 'peripherals.apply') return await mutateProject(operationHost, () => handlePeripherals(action, args, operationHost));
                return await handlePeripherals(action, args, operationHost);
            }
            if (action.startsWith('profiles.')) return await handleBuildProfiles(action, args, operationHost);
            if (action.startsWith('toolkits.')) return await handleToolkits(action, args, operationHost);
            if (action === 'delivery.export') return await createDelivery(args, operationHost);
            throw workbenchError('badRequest', '工作台操作尚未注册。');
        } finally { if (this.jobs.get(host.project.path) === controller) this.jobs.delete(host.project.path); }
    }

    async dispose(): Promise<void> {
        this.closing = true;
        for (const job of this.jobs.values()) job.abort();
        await this.debug.dispose();
        await this.cloud.dispose();
        await Promise.allSettled([...this.running]);
    }
}
