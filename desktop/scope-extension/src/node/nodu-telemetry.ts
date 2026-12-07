// SPDX-License-Identifier: MIT
import { StringDecoder } from 'string_decoder';
import { randomUUID } from 'crypto';
import { WorkbenchHost } from '../common/nodu-workbench';
import { atomicWrite, jsonText, projectFile, workbenchError } from './nodu-workbench-files';

export interface TelemetrySample { time: number; values: Record<string, number> }
interface Limits { [key: string]: { min?: number; max?: number; timeoutMs?: number } }
interface Capture {
    id: string; path: string; port: string; sessionId?: string; bundle: string;
    startedAt: number; stoppedAt?: number; error?: string; samples: TelemetrySample[]; limits: Limits;
}

/** Record numeric fields and omit raw serial text and recognizable credential fields. */
export function parseTelemetry(line: string): Record<string, number> | undefined {
    if (line.length > 8192) return undefined;
    const values: Record<string, number> = Object.create(null);
    const add = (key: string, value: unknown) => {
        if (/^[a-zA-Z_][\w.-]{0,63}$/.test(key) && !/(?:^|[._-])(?:(?:api|device|product|access)[_-]?key|token|password|passwd|pwd|secret|authorization|credential)(?:$|[._-])/i.test(key)
            && typeof value === 'number' && Number.isFinite(value) && Object.keys(values).length < 32) values[key] = value;
    };
    try {
        const data = JSON.parse(line);
        if (data && typeof data === 'object' && !Array.isArray(data)) for (const [key, value] of Object.entries(data)) add(key, value);
    } catch {
        for (const match of line.matchAll(/(?:^|[,;\s])([a-zA-Z_][\w.-]{0,63})\s*[=:]\s*(-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)(?=$|[,;\s])/g)) add(match[1], Number(match[2]));
    }
    return Object.keys(values).length ? values : undefined;
}

export class TelemetryRecorder {
    private capture?: Capture;
    private decoder = new StringDecoder('utf8');
    private partial = '';
    private droppingLine = false;
    private fields = new Set<string>();
    constructor(private readonly now: () => number = Date.now) { }

    private stop(error?: string): void {
        if (this.capture && this.capture.stoppedAt === undefined) {
            this.capture.error = error;
            this.capture.stoppedAt = this.now();
        }
    }

    observe(event: string, value: unknown): void {
        const capture = this.capture;
        if (!capture || capture.stoppedAt !== undefined) return;
        const data = value as { data?: string; sessionId?: string; session?: string; port?: string; state?: string; path?: string } | undefined;
        if (event === 'service.state' || (event === 'flash.started' || event === 'build.started') && (!data?.path || data.path === capture.path)) {
            this.stop('服务或固件运行已变化，请重新开始采集。'); return;
        }
        if (!data || data.port !== capture.port) return;
        const session = data.sessionId ?? data.session;
        if (event === 'monitor.state' && (data.state !== 'open' || session !== capture.sessionId)) {
            this.stop('串口连接或会话已变化，请重新开始采集。'); return;
        }
        if (event !== 'monitor.data' || typeof data.data !== 'string') return;
        if (session !== capture.sessionId) { this.stop('串口会话已变化，已结束本次采集。'); return; }
        if (data.data.length > 90000 || !/^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/.test(data.data)) { this.stop('串口采集数据格式无效。'); return; }
        this.partial += this.decoder.write(Buffer.from(data.data, 'base64'));
        let end: number;
        while ((end = this.partial.indexOf('\n')) >= 0) {
            const line = this.partial.slice(0, end).trim(); this.partial = this.partial.slice(end + 1);
            const values = this.droppingLine ? undefined : parseTelemetry(line);
            this.droppingLine = false;
            if (values) {
                for (const name of Object.keys(values)) this.fields.add(name);
                if (this.fields.size > 32) { this.stop('采集字段超过 32 个，请缩小串口数值输出范围后重新采集。'); return; }
                capture.samples.push({ time: this.now(), values });
                if (capture.samples.length > 2000) capture.samples.shift();
            }
        }
        if (this.partial.length > 8192) { this.partial = ''; this.droppingLine = true; }
    }

    private report(): unknown {
        const capture = this.capture;
        if (!capture) return { active: false, samples: [], series: [] };
        const names = [...new Set([...Object.keys(capture.limits), ...capture.samples.flatMap(sample => Object.keys(sample.values))])];
        const series = names.map(name => {
            const points = capture.samples.filter(sample => name in sample.values);
            const latest = points.at(-1);
            const limits = capture.limits[name] || {};
            const abnormal = points.filter(sample => limits.min !== undefined && sample.values[name] < limits.min || limits.max !== undefined && sample.values[name] > limits.max).length;
            return { name, latest: latest?.values[name] ?? null, min: points.length ? Math.min(...points.map(sample => sample.values[name])) : null, max: points.length ? Math.max(...points.map(sample => sample.values[name])) : null,
                count: points.length, abnormal, timedOut: (capture.stoppedAt ?? this.now()) - (latest?.time ?? capture.startedAt) > (limits.timeoutMs || 5000), lastAt: latest?.time ?? null };
        });
        return { ...capture, active: capture.stoppedAt === undefined, series, source: 'serial', firmwareVerification: 'unverified', physicalObservation: 'pending' };
    }

    async handle(action: string, args: Record<string, unknown>, host: WorkbenchHost): Promise<unknown> {
        if (this.capture && this.capture.path !== host.project.path && action !== 'telemetry.start') return { active: false, samples: [], series: [] };
        if (this.capture?.stoppedAt === undefined && this.capture?.path === host.project.path
            && (host.project.buildStale || host.project.currentBuild?.bundle !== this.capture.bundle)) this.stop('当前构建已变化，已结束原固件的数据采集。');
        if (action === 'telemetry.start') {
            const monitor = await host.request('monitorStatus', {}) as { open?: boolean; state?: string; port?: string; sessionId?: string; session?: string; path?: string };
            if (!monitor.port || monitor.open !== true || monitor.state !== 'open' || !(monitor.sessionId || monitor.session)
                || monitor.path && monitor.path !== host.project.path) throw workbenchError('monitorClosed', '请先在串口面板连接本工程的串口。');
            if (!host.project.currentBuild || host.project.buildStale) throw workbenchError('staleBuild', '请先编译当前工程，再记录运行数据。');
            const limits = (args.limits || {}) as Limits;
            if (typeof limits !== 'object' || Array.isArray(limits)) throw workbenchError('telemetryLimits', '阈值配置必须是字段对象。');
            if (Object.keys(limits).length > 32) throw workbenchError('telemetryLimits', '最多设置 32 个采集字段。');
            for (const [name, value] of Object.entries(limits)) {
                if (!/^[a-zA-Z_][\w.-]{0,63}$/.test(name) || !value || typeof value !== 'object') throw workbenchError('telemetryLimits', '阈值字段无效。');
                for (const n of [value.min, value.max, value.timeoutMs]) if (n !== undefined && (typeof n !== 'number' || !Number.isFinite(n))) throw workbenchError('telemetryLimits', '阈值必须是有限数值。');
                if (value.min !== undefined && value.max !== undefined && value.min > value.max || value.timeoutMs !== undefined && (value.timeoutMs < 100 || value.timeoutMs > 3600000)) throw workbenchError('telemetryLimits', '阈值范围或超时时间无效。');
            }
            this.capture = { id: randomUUID(), path: host.project.path, port: monitor.port, sessionId: monitor.sessionId || monitor.session,
                bundle: host.project.currentBuild.bundle, startedAt: this.now(), samples: [], limits: JSON.parse(JSON.stringify(limits)) };
            this.decoder = new StringDecoder('utf8'); this.partial = ''; this.droppingLine = false;
            this.fields = new Set(Object.keys(limits));
            return this.report();
        }
        if (action === 'telemetry.stop') { this.stop(); return this.report(); }
        if (action === 'telemetry.status') return this.report();
        if (action === 'telemetry.export') {
            if (!this.capture?.samples.length) throw workbenchError('telemetryEmpty', '尚未采集到数值数据。');
            const file = await projectFile(host.project.path, `.nodu/observations/${this.capture.id}.json`);
            await atomicWrite(file, jsonText(this.report()));
            return { path: file, report: this.report() };
        }
        throw workbenchError('badRequest', '不支持的采集操作。');
    }
}
