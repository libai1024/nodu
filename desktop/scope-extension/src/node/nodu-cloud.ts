// SPDX-License-Identifier: MIT
import { createHash, createHmac, randomUUID } from 'crypto';
import { promises as fs } from 'fs';
import { join, resolve } from 'path';
import { connect, IClientOptions, MqttClient } from 'mqtt';
import type { WorkbenchHost } from '../common/nodu-workbench';
import { CloudCommand, CloudLog, CloudModel, CloudPublicConfig, CloudQuery, CloudStatus, CloudValue, parseCloudModel, sameCloudValue, validateCloudParams, validateCloudValue } from '../common/nodu-cloud';

export const CLOUD_ACTIONS = ['cloud.status', 'cloud.save', 'cloud.model', 'cloud.query', 'cloud.set', 'cloud.verify',
    'cloud.mqtt.connect', 'cloud.mqtt.disconnect', 'cloud.mqtt.post', 'cloud.mqtt.apply'] as const;
interface PrivateConfig {
    schema: 1; http: { productId: string; deviceName: string; productKey?: string };
    mqtt: { productId: string; deviceName: string; deviceKey?: string; endpoint: 'legacy' | 'product'; independent: boolean; certificate?: string };
    maxAgeSeconds: number; model?: CloudModel;
}
export interface CloudDependencies {
    fetch?: typeof fetch; createMqtt?: (url: string, options: IClientOptions) => MqttClient;
    now?: () => number; sleep?: (milliseconds: number) => Promise<void>; requestTimeoutMs?: number;
}
interface Session {
    query?: CloudQuery; commands: CloudCommand[]; logs: CloudLog[]; mqtt: CloudStatus['mqtt'];
    client?: MqttClient; connectionId?: string; identity?: string; connecting?: AbortController; expiry?: ReturnType<typeof setTimeout>;
    config?: PrivateConfig; host: WorkbenchHost;
}
const API = 'https://iot-api.heclouds.com';
const owners = new Map<string, Session>();
const object = (value: unknown): value is Record<string, unknown> => !!value && typeof value === 'object' && !Array.isArray(value);
const fail = (code: string, message: string): never => { throw Object.assign(new Error(message), { code }); };
const initial = (): PrivateConfig => ({ schema: 1, http: { productId: '', deviceName: '' }, mqtt: { productId: '', deviceName: '', endpoint: 'legacy', independent: false }, maxAgeSeconds: 15 });
const identity = (part: { productId: string; deviceName: string }): string => `${part.productId}/${part.deviceName}`;

function base64Key(key: string): Buffer {
    if (key.length > 2048 || !/^[A-Za-z0-9+/]+={0,2}$/.test(key) || key.length % 4 !== 0) return fail('cloudCredential', '密钥需要有效的 Base64 编码。');
    const decoded = Buffer.from(key, 'base64');
    if (!decoded.length || decoded.toString('base64') !== key) return fail('cloudCredential', '密钥 Base64 编码无效。');
    return decoded;
}

export function cloudToken(key: string, resource: string, version: '2018-10-31' | '2022-05-01', expirySeconds: number): string {
    if (!Number.isSafeInteger(expirySeconds) || /[\r\n]/.test(resource)) return fail('cloudCredential', '签名资源或有效期无效。');
    const expiry = String(expirySeconds), method = 'sha256';
    const sign = createHmac(method, base64Key(key)).update([expiry, method, resource, version].join('\n')).digest('base64');
    return Object.entries({ version, res: resource, et: expiry, method, sign }).map(([name, value]) => `${name}=${encodeURIComponent(value)}`).join('&');
}

function publicConfig(config: PrivateConfig): CloudPublicConfig {
    return { http: { productId: config.http.productId, deviceName: config.http.deviceName, hasProductKey: !!config.http.productKey },
        mqtt: { productId: config.mqtt.productId, deviceName: config.mqtt.deviceName, endpoint: config.mqtt.endpoint,
            independent: config.mqtt.independent, hasDeviceKey: !!config.mqtt.deviceKey, hasCertificate: !!config.mqtt.certificate }, maxAgeSeconds: config.maxAgeSeconds };
}

function validateIdentity(part: { productId: string; deviceName: string }, complete = true): void {
    if ((!part.productId || !part.deviceName) && complete) fail('cloudConfiguration', '请填写产品 ID 和设备名称。');
    if (part.productId && !/^[A-Za-z0-9_-]{1,64}$/.test(part.productId)) fail('cloudConfiguration', '产品 ID 仅支持 1 至 64 位字母、数字、下划线和连字符。');
    if (part.deviceName && !/^[A-Za-z0-9_.:-]{1,64}$/.test(part.deviceName)) fail('cloudConfiguration', '设备名称仅支持 1 至 64 位字母、数字、点、冒号、下划线和连字符。');
}

export function cloudPropertyRows(document: unknown, model: CloudModel | undefined, now: number, maxAgeSeconds: number): CloudValue[] {
    const data = object(document) && Object.hasOwn(document, 'list') ? document.list : document;
    if (!Array.isArray(data) || data.length > 2000) return fail('cloudResponse', '属性查询响应缺少有效 data 数组。');
    const seen = new Set<string>();
    return data.map(row => {
        if (!object(row) || typeof row.identifier !== 'string' || seen.has(row.identifier)) return fail('cloudResponse', '属性查询响应包含缺失或重复的 identifier。');
        seen.add(row.identifier);
        const definition = model?.properties.find(property => property.identifier === row.identifier);
        const type = typeof row.data_type === 'string' ? row.data_type : definition?.dataType.type ?? 'unknown';
        let value = row.value;
        if (typeof value === 'string' && type !== 'string') { try { value = JSON.parse(value); } catch { /* Validation below reports malformed values. */ } }
        const stamp = typeof row.time === 'number' || typeof row.time === 'string' && /^\d+$/.test(row.time) ? Number(row.time) : NaN;
        const reportedMs = Number.isSafeInteger(stamp) && stamp > 0 ? stamp : null;
        const ageSeconds = reportedMs === null ? null : (now - reportedMs) / 1000;
        const result: CloudValue = { identifier: row.identifier, value, type, reportedMs, ageSeconds,
            fresh: ageSeconds !== null && ageSeconds >= 0 && ageSeconds <= maxAgeSeconds, valid: false };
        try {
            if (value === null || value === undefined) throw new Error('平台尚未收到属性值。');
            if (!definition) throw new Error('当前物模型未定义该属性。');
            if (type !== definition.dataType.type) throw new Error('平台属性类型与当前物模型不一致。');
            validateCloudValue(definition.dataType, value, row.identifier); result.valid = true;
        } catch (error) { result.error = error instanceof Error ? error.message : '属性类型无效。'; }
        return result;
    });
}

export class CloudController {
    private readonly sessions = new Map<string, Session>();
    private readonly queues = new Map<string, Promise<unknown>>();
    private readonly credentials = new Set<string>();
    private readonly requests = new Set<AbortController>();
    private disposed = false;
    constructor(private readonly dependencies: CloudDependencies = {}) {}
    private now(): number { return (this.dependencies.now ?? Date.now)(); }
    private key(host: WorkbenchHost): string { return createHash('sha256').update(resolve(host.project.path)).digest('hex'); }
    private session(host: WorkbenchHost): Session {
        const key = this.key(host); let session = this.sessions.get(key);
        if (!session) {
            session = { host, commands: [], logs: [], mqtt: { status: 'disconnected', subscriptions: [], posts: [], commands: [], testValues: {} } };
            this.sessions.set(key, session);
        }
        session.host = host; return session;
    }
    private sanitize<T>(input: T): T {
        const walk = (value: unknown, name = '', depth = 0): unknown => {
            if (depth > 16) return '[depth limit]';
            if (/^(?:product_?key|device_?key|api_?key|password|authorization|token|secret)$/i.test(name)) return '[redacted]';
            if (typeof value === 'string') {
                let text = value.slice(0, 65536);
                for (const secret of this.credentials) if (secret.length >= 4) text = text.split(secret).join('[redacted]');
                return text.replace(/version=(?:2018-10-31|2022-05-01)&res=[^\s"']+/g, '[redacted token]');
            }
            if (Array.isArray(value)) return value.slice(0, 2000).map(item => walk(item, '', depth + 1));
            if (object(value)) return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, walk(item, key, depth + 1)]));
            return value;
        };
        return walk(input) as T;
    }
    private remember(config: PrivateConfig): void {
        if (config.http.productKey) this.credentials.add(config.http.productKey);
        if (config.mqtt.deviceKey) this.credentials.add(config.mqtt.deviceKey);
    }
    private log(session: Session, kind: string, message: string, topic?: string, payload?: unknown): void {
        const entry: CloudLog = this.sanitize({ at: this.now(), kind, message, ...(topic ? { topic } : {}), ...(payload === undefined ? {} : { payload }) });
        session.logs.push(entry); session.logs.splice(0, Math.max(0, session.logs.length - 200));
        session.host.emit('cloud.log', entry);
    }
    private async configFile(host: WorkbenchHost): Promise<string> {
        const directory = join(host.dataDir, 'cloud');
        await fs.mkdir(directory, { recursive: true, mode: 0o700 });
        if ((await fs.lstat(directory)).isSymbolicLink()) fail('cloudStorage', '云端配置目录不能是符号链接。');
        return join(directory, `${this.key(host)}.json`);
    }
    private async readConfig(host: WorkbenchHost): Promise<PrivateConfig> {
        const file = await this.configFile(host), stat = await fs.lstat(file).catch(error => { if (error.code === 'ENOENT') return undefined; throw error; });
        if (!stat) return initial();
        if (!stat.isFile() || stat.size > 1024 * 1024 || process.platform !== 'win32' && (stat.mode & 0o077) !== 0) fail('cloudStorage', '云端私有配置需要普通文件和 0600 权限。');
        try {
            const config = JSON.parse(await fs.readFile(file, 'utf8')) as PrivateConfig;
            if (!config || config.schema !== 1 || !object(config.http) || !object(config.mqtt)
                || !Number.isFinite(config.maxAgeSeconds) || config.maxAgeSeconds < 1 || config.maxAgeSeconds > 3600
                || !['legacy', 'product'].includes(config.mqtt.endpoint) || typeof config.mqtt.independent !== 'boolean') throw new Error();
            for (const part of [config.http, config.mqtt]) if (typeof part.productId !== 'string' || typeof part.deviceName !== 'string') throw new Error();
            if (config.http.productKey !== undefined && typeof config.http.productKey !== 'string' || config.mqtt.deviceKey !== undefined && typeof config.mqtt.deviceKey !== 'string') throw new Error();
            this.remember(config);
            validateIdentity(config.http, false); validateIdentity(config.mqtt, false);
            if (config.http.productKey) base64Key(config.http.productKey);
            if (config.mqtt.deviceKey) base64Key(config.mqtt.deviceKey);
            if (config.model) config.model = parseCloudModel(config.model);
            return config;
        } catch { return fail('cloudStorage', '云端私有配置格式损坏。请修复或移走本机配置文件后重新保存连接信息。'); }
    }
    private async writeConfig(host: WorkbenchHost, config: PrivateConfig): Promise<void> {
        const file = await this.configFile(host), temporary = `${file}.${randomUUID()}.tmp`;
        const handle = await fs.open(temporary, 'wx', 0o600);
        try { await handle.writeFile(JSON.stringify(config, null, 2)); await handle.sync(); await handle.close(); await fs.rename(temporary, file); }
        finally { await handle.close().catch(() => undefined); await fs.unlink(temporary).catch(() => undefined); }
        this.remember(config);
    }
    private status(config: PrivateConfig, session: Session): CloudStatus {
        const query = session.query && { ...session.query, values: session.query.values.map(value => {
            const ageSeconds = value.reportedMs === null ? null : (this.now() - value.reportedMs) / 1000;
            return { ...value, ageSeconds, fresh: ageSeconds !== null && ageSeconds >= 0 && ageSeconds <= config.maxAgeSeconds };
        }) };
        return this.sanitize({ config: publicConfig(config), ...(config.model ? { model: config.model } : {}), query,
            commands: session.commands, mqtt: session.mqtt, logs: session.logs });
    }
    private async save(args: Record<string, unknown>, host: WorkbenchHost, config: PrivateConfig, session: Session): Promise<CloudStatus> {
        if (session.client || session.mqtt.status === 'connecting') fail('cloudBusy', '请先断开 MQTT 测试连接，再修改连接配置。');
        const update = object(args.config) ? args.config : args;
        for (const name of ['http', 'mqtt'] as const) {
            const part = update[name]; if (!object(part)) continue;
            for (const field of ['productId', 'deviceName'] as const) if (typeof part[field] === 'string') config[name][field] = (part[field] as string).trim();
            if (name === 'http' && typeof part.productKey === 'string' && part.productKey.trim()) { base64Key(part.productKey.trim()); config.http.productKey = part.productKey.trim(); }
            if (name === 'mqtt' && typeof part.deviceKey === 'string' && part.deviceKey.trim()) { base64Key(part.deviceKey.trim()); config.mqtt.deviceKey = part.deviceKey.trim(); }
            if (part.clearKey === true) { if (name === 'http') delete config.http.productKey; else delete config.mqtt.deviceKey; }
            validateIdentity(config[name], false);
        }
        if (object(update.mqtt)) {
            if (update.mqtt.endpoint !== undefined) { if (!['legacy', 'product'].includes(String(update.mqtt.endpoint))) fail('cloudConfiguration', 'MQTT 端点无效。'); config.mqtt.endpoint = update.mqtt.endpoint as 'legacy' | 'product'; }
            if (typeof update.mqtt.independent === 'boolean') config.mqtt.independent = update.mqtt.independent;
            if (typeof update.mqtt.certificateFile === 'string' && update.mqtt.certificateFile.trim()) {
                const file = update.mqtt.certificateFile.trim(), stat = await fs.lstat(file);
                if (!stat.isFile() || stat.size > 65536) fail('cloudConfiguration', 'CA 证书需要 64 KB 以内的普通 PEM 文件。');
                const certificate = await fs.readFile(file, 'utf8');
                if (!certificate.includes('-----BEGIN CERTIFICATE-----') || certificate.includes('PRIVATE KEY')) fail('cloudConfiguration', '请选择只包含公开 CA 证书的 PEM 文件。');
                config.mqtt.certificate = certificate;
            }
            if (update.mqtt.clearCertificate === true) delete config.mqtt.certificate;
        }
        if (update.maxAgeSeconds !== undefined) {
            const seconds = Number(update.maxAgeSeconds);
            if (!Number.isFinite(seconds) || seconds < 1 || seconds > 3600) fail('cloudConfiguration', '属性时效阈值需为 1 至 3600 秒。');
            config.maxAgeSeconds = seconds;
        }
        await this.writeConfig(host, config);
        session.query = undefined; session.commands = [];
        this.log(session, 'configuration', '已保存本机私有连接配置。');
        return this.status(config, session);
    }
    private async request(method: 'GET' | 'POST', route: 'query-device-property' | 'set-device-property', config: PrivateConfig, host: WorkbenchHost, params?: Record<string, unknown>): Promise<Record<string, unknown>> {
        validateIdentity(config.http);
        if (!config.http.productKey) fail('cloudCredential', 'HTTP 查询和控制需要产品密钥 product_key。');
        const token = cloudToken(config.http.productKey!, `products/${config.http.productId}`, '2022-05-01', Math.floor(this.now() / 1000) + 3600);
        this.credentials.add(token);
        const url = new URL(`${API}/thingmodel/${route}`), target = { product_id: config.http.productId, device_name: config.http.deviceName };
        if (method === 'GET') for (const [key, value] of Object.entries(target)) url.searchParams.set(key, value);
        const controller = new AbortController(); this.requests.add(controller);
        const abort = (): void => controller.abort();
        host.signal?.addEventListener('abort', abort, { once: true });
        if (host.signal?.aborted) controller.abort();
        const timer = setTimeout(abort, this.dependencies.requestTimeoutMs ?? 12000);
        try {
            const response = await (this.dependencies.fetch ?? fetch)(url, { method, redirect: 'error', signal: controller.signal,
                headers: { authorization: token, Accept: 'application/json', ...(method === 'POST' ? { 'Content-Type': 'application/json' } : {}) },
                ...(method === 'POST' ? { body: JSON.stringify({ ...target, params }) } : {}) });
            if (!response.ok || response.status >= 300) fail('cloudHttp', `OneNET HTTP ${response.status}。`);
            if (Number(response.headers.get('content-length') ?? 0) > 2 * 1024 * 1024) fail('cloudResponse', 'OneNET 响应超过 2 MB。');
            const reader = response.body?.getReader(); if (!reader) fail('cloudResponse', 'OneNET 响应正文为空。');
            const chunks: Uint8Array[] = []; let length = 0;
            for (;;) {
                const { done, value } = await reader!.read(); if (done) break;
                length += value.byteLength;
                if (length > 2 * 1024 * 1024) { await reader!.cancel(); fail('cloudResponse', 'OneNET 响应超过 2 MB。'); }
                chunks.push(value);
            }
            const result: unknown = JSON.parse(Buffer.concat(chunks).toString('utf8'));
            if (!object(result) || typeof result.code !== 'number') fail('cloudResponse', 'OneNET 响应缺少明确的平台 code。');
            return result as Record<string, unknown>;
        } catch (error) {
            const message = controller.signal.aborted ? 'OneNET 请求已取消或超时，执行结果需通过状态回读确认。' : error instanceof Error ? error.message : 'OneNET 请求失败。';
            throw Object.assign(new Error(this.sanitize(message)), { code: 'cloudRequest' });
        } finally { clearTimeout(timer); host.signal?.removeEventListener('abort', abort); this.requests.delete(controller); }
    }
    private async query(config: PrivateConfig, host: WorkbenchHost, session: Session): Promise<CloudQuery> {
        const response = await this.request('GET', 'query-device-property', config, host);
        if (response.code !== 0) fail('cloudPlatform', `OneNET 拒绝查询，平台 code ${response.code}。`);
        const queriedAt = this.now(), result: CloudQuery = { productId: config.http.productId, deviceName: config.http.deviceName, queriedAt,
            values: cloudPropertyRows(response.data, config.model, queriedAt, config.maxAgeSeconds) };
        session.query = result; this.log(session, 'query', `已读取 ${result.values.length} 个设备上报属性。`); return this.sanitize(result);
    }
    private async verify(command: CloudCommand, config: PrivateConfig, host: WorkbenchHost, session: Session): Promise<CloudCommand> {
        if (command.productId !== config.http.productId || command.deviceName !== config.http.deviceName) fail('cloudConfiguration', '当前观察设备与此控制记录不一致。');
        try {
            const query = await this.query(config, host, session); command.after = query.values;
            const rows = Object.entries(command.params).map(([name, expected]) => {
                const row = query.values.find(value => value.identifier === name), before = command.before.find(value => value.identifier === name);
                return { ready: !!row?.valid && row.fresh && row.reportedMs! > command.requestedAt && row.reportedMs! > (before?.reportedMs ?? 0), match: !!row && sameCloudValue(row.value, expected) };
            });
            command.readback = rows.every(row => row.ready && row.match) ? 'matched' : rows.some(row => row.ready && !row.match) ? 'mismatch' : 'pending';
        } catch (error) { command.readback = 'unavailable'; command.message = this.sanitize(error instanceof Error ? error.message : '状态回读失败。'); }
        return this.sanitize(command);
    }
    private async setProperties(args: Record<string, unknown>, config: PrivateConfig, host: WorkbenchHost, session: Session): Promise<CloudCommand> {
        const params = validateCloudParams(config.model, args.params, 'set');
        if (Buffer.byteLength(JSON.stringify(params)) > 65536) fail('cloudRequest', '下发属性超过 64 KB。');
        const before = await this.query(config, host, session);
        const command: CloudCommand = { id: randomUUID(), productId: config.http.productId, deviceName: config.http.deviceName, requestedAt: this.now(), params,
            platform: 'unknown', device: 'unknown', readback: 'pending', before: before.values, after: [] };
        session.commands.push(command); session.commands.splice(0, Math.max(0, session.commands.length - 50));
        try {
            const response = await this.request('POST', 'set-device-property', config, host, params);
            command.platform = response.code === 0 ? 'accepted' : 'rejected';
            const reply = response.data;
            if (response.code === 0 && object(reply) && typeof reply.code === 'number') {
                command.deviceCode = reply.code;
                if (typeof reply.id === 'string' || typeof reply.id === 'number') command.deviceRequestId = String(reply.id);
                command.device = reply.code === 200 && command.deviceRequestId ? 'accepted' : reply.code !== 200 ? 'rejected' : 'unknown';
            }
            if (command.platform === 'rejected') command.message = `平台拒绝，code ${response.code}。`;
        } catch (error) { command.message = this.sanitize(error instanceof Error ? error.message : '请求结果未知。'); }
        if (command.platform !== 'rejected') {
            for (let attempt = 0; attempt < 3; attempt++) {
                if (host.signal?.aborted) { command.readback = 'unavailable'; command.message = '验证已取消，请稍后只读核对设备状态。'; break; }
                if (attempt) await (this.dependencies.sleep ?? (ms => new Promise(done => setTimeout(done, ms))))(700);
                await this.verify(command, config, host, session);
                if (command.readback === 'matched' || host.signal?.aborted) break;
            }
        }
        this.log(session, 'control', '控制请求已记录，平台接收、设备回执和状态回读分别显示。', undefined, command);
        return this.sanitize(command);
    }
    private async disconnect(session: Session): Promise<void> {
        session.connecting?.abort(); session.connecting = undefined; session.connectionId = undefined;
        if (session.expiry) clearTimeout(session.expiry); session.expiry = undefined;
        const client = session.client; session.client = undefined;
        const deviceIdentity = session.identity;
        session.identity = undefined; session.mqtt.status = 'disconnected'; session.mqtt.subscriptions = [];
        for (const post of session.mqtt.posts) { if (post.platform === 'pending') post.platform = 'unknown'; if (post.transport === 'pending') post.transport = 'unknown'; }
        if (client) await new Promise<void>(done => {
            const timer = setTimeout(done, 2000); timer.unref();
            void client.endAsync(true).catch(() => undefined).finally(() => { clearTimeout(timer); done(); });
        });
        if (deviceIdentity && owners.get(deviceIdentity) === session) owners.delete(deviceIdentity);
    }
    private message(session: Session, connectionId: string, topic: string, payload: Buffer): void {
        if (session.connectionId !== connectionId) return;
        if (payload.length > 65536) { this.log(session, 'mqtt.error', 'MQTT 消息超过 64 KB，已忽略正文。', topic); return; }
        let document: unknown;
        try { document = JSON.parse(payload.toString('utf8')); } catch { this.log(session, 'mqtt.message', '收到非 JSON 消息，未作为回执。', topic); return; }
        this.log(session, 'mqtt.received', '收到 MQTT 消息。', topic, document);
        if (!object(document) || !['string', 'number'].includes(typeof document.id)) return;
        const id = String(document.id), base = `$sys/${session.identity}/thing/`;
        if (topic === base + 'property/post/reply') {
            const post = session.mqtt.posts.find(item => item.id === id);
            if (post && typeof document.code === 'number') { post.code = document.code; post.platform = document.code === 200 ? 'accepted' : 'rejected'; }
        } else if (topic === base + 'property/set') {
            if (session.mqtt.commands.some(command => command.id === id)) return;
            let valid = true, error: string | undefined;
            try { validateCloudParams(session.config?.model, document.params, 'set'); }
            catch (failure) { valid = false; error = failure instanceof Error ? failure.message : '测试命令无效。'; }
            session.mqtt.commands.push({ id, params: object(document.params) ? document.params : {}, receivedAt: this.now(), valid, error, applied: false });
            session.mqtt.commands.splice(0, Math.max(0, session.mqtt.commands.length - 50));
        }
    }
    private async connectMqtt(config: PrivateConfig, host: WorkbenchHost, session: Session): Promise<CloudStatus> {
        validateIdentity(config.mqtt); validateIdentity(config.http);
        if (!config.mqtt.independent) fail('cloudIdentity', '请确认 MQTT 使用独立测试设备身份。');
        if (identity(config.mqtt) === identity(config.http)) fail('cloudIdentity', 'MQTT 测试身份与正在观察的实板相同，会挤掉实板连接，请创建独立测试设备。');
        if (!config.mqtt.deviceKey) fail('cloudCredential', 'MQTT 连接需要测试设备密钥 device_key。');
        if (session.client || session.mqtt.status === 'connecting') fail('cloudBusy', 'MQTT 已连接或正在连接，请先断开。');
        const deviceIdentity = identity(config.mqtt);
        if (owners.has(deviceIdentity)) fail('cloudBusy', '另一工作台已连接这个测试设备。');
        const connectionId = randomUUID(), controller = new AbortController();
        session.identity = deviceIdentity; session.connectionId = connectionId; session.connecting = controller; session.config = config;
        session.mqtt = { status: 'connecting', identity: deviceIdentity, subscriptions: [], posts: [], commands: [], testValues: {} };
        owners.set(deviceIdentity, session);
        const token = cloudToken(config.mqtt.deviceKey!, `products/${config.mqtt.productId}/devices/${config.mqtt.deviceName}`, '2018-10-31', Math.floor(this.now() / 1000) + 3600);
        this.credentials.add(token);
        const hostname = config.mqtt.endpoint === 'product' ? `${config.mqtt.productId}.mqttstls.acc.cmcconenet.cn` : 'mqttstls.heclouds.com';
        const abort = (): void => controller.abort(); host.signal?.addEventListener('abort', abort, { once: true });
        try {
            const client = (this.dependencies.createMqtt ?? connect)(`mqtts://${hostname}:8883`, {
                protocolVersion: 4, clientId: config.mqtt.deviceName, username: config.mqtt.productId, password: token,
                clean: true, keepalive: 30, reconnectPeriod: 0, connectTimeout: 10000, rejectUnauthorized: true,
                ...(config.mqtt.certificate ? { ca: config.mqtt.certificate } : {})
            });
            session.client = client;
            client.on('error', error => this.log(session, 'mqtt.error', this.sanitize(error.message)));
            client.on('message', (topic, payload) => this.message(session, connectionId, topic, payload));
            client.on('close', () => {
                if (session.connectionId !== connectionId) return;
                session.mqtt.status = 'disconnected'; session.client = undefined; session.mqtt.subscriptions = [];
                if (session.expiry) clearTimeout(session.expiry); session.expiry = undefined;
                if (owners.get(deviceIdentity) === session) owners.delete(deviceIdentity);
                for (const post of session.mqtt.posts) { if (post.platform === 'pending') post.platform = 'unknown'; if (post.transport === 'pending') post.transport = 'unknown'; }
                this.log(session, 'mqtt.disconnected', '测试设备 MQTT 已断开。');
            });
            await new Promise<void>((done, reject) => {
                const finish = (error?: Error): void => { clearTimeout(timer); client.off('connect', ready); client.off('error', failed); client.off('close', closed); controller.signal.removeEventListener('abort', cancelled); error ? reject(error) : done(); };
                const ready = (): void => finish(); const failed = (error: Error): void => finish(error);
                const closed = (): void => finish(new Error('MQTT 在连接确认前已断开。'));
                const cancelled = (): void => finish(new Error('MQTT 连接已取消。'));
                const timer = setTimeout(() => finish(new Error('MQTT 连接确认超时。')), 12000);
                client.once('connect', ready); client.once('error', failed); client.once('close', closed); controller.signal.addEventListener('abort', cancelled, { once: true });
                if (client.connected) ready(); else if (controller.signal.aborted || host.signal?.aborted) cancelled();
            });
            const topics = ['property/post/reply', 'property/set'].map(suffix => `$sys/${deviceIdentity}/thing/${suffix}`);
            const grants = await this.mqttWait(client.subscribeAsync(topics, { qos: 1 }), controller.signal, 'MQTT 订阅确认超时。');
            if (grants.length !== topics.length || topics.some(topic => !grants.some(grant => grant.topic === topic && (grant.qos === 0 || grant.qos === 1)))) fail('cloudMqtt', '平台拒绝了必要的 MQTT 订阅。');
            if (session.connectionId !== connectionId || controller.signal.aborted) fail('cancelled', 'MQTT 连接已取消。');
            session.mqtt.status = 'ready'; session.mqtt.subscriptions = topics; session.connecting = undefined;
            session.expiry = setTimeout(() => { this.log(session, 'mqtt.expired', '测试会话即将到达令牌有效期，已断开，可手动重新连接。'); void this.disconnect(session); }, 3500 * 1000); session.expiry.unref();
            this.log(session, 'mqtt.connected', '独立测试设备已通过 CONNACK 与全部 SUBACK。');
            return this.status(config, session);
        } catch (error) {
            await this.disconnect(session); session.mqtt.status = 'error';
            throw new Error(this.sanitize(error instanceof Error ? error.message : 'MQTT 连接失败。'));
        } finally { host.signal?.removeEventListener('abort', abort); }
    }
    private async mqttWait<T>(promise: Promise<T>, signal: AbortSignal | undefined, message: string): Promise<T> {
        let timer: ReturnType<typeof setTimeout> | undefined, abort: (() => void) | undefined;
        try {
            return await Promise.race([promise, new Promise<T>((_resolve, reject) => {
                timer = setTimeout(() => reject(new Error(message)), this.dependencies.requestTimeoutMs ?? 12000);
                abort = () => reject(new Error('MQTT 操作已取消。')); signal?.addEventListener('abort', abort, { once: true }); if (signal?.aborted) abort();
            })]);
        } finally { if (timer) clearTimeout(timer); if (abort) signal?.removeEventListener('abort', abort); }
    }
    private async mqttPost(params: unknown, session: Session, host: WorkbenchHost): Promise<CloudStatus['mqtt']['posts'][number]> {
        if (!session.client || session.mqtt.status !== 'ready' || !session.config) fail('cloudMqtt', '请先连接独立 MQTT 测试设备。');
        const client = session.client!, connectionId = session.connectionId;
        const values = validateCloudParams(session.config!.model, params, 'post'), id = randomUUID();
        const record: CloudStatus['mqtt']['posts'][number] = { id, at: this.now(), transport: 'pending', platform: 'pending' };
        session.mqtt.posts.push(record); session.mqtt.posts.splice(0, Math.max(0, session.mqtt.posts.length - 50));
        const topic = `$sys/${session.identity}/thing/property/post`, payload = { id, version: '1.0', params: Object.fromEntries(Object.entries(values).map(([name, value]) => [name, { value, time: this.now() }])) };
        if (Buffer.byteLength(JSON.stringify(payload)) > 65536) fail('cloudMqtt', '属性上报超过 64 KB。');
        try {
            await this.mqttWait(client.publishAsync(topic, JSON.stringify(payload), { qos: 1, retain: false }), host.signal, 'MQTT PUBACK 超时，不能确认传输结果。');
            if (session.connectionId !== connectionId || session.client !== client || session.mqtt.status !== 'ready' || host.signal?.aborted) fail('cloudMqtt', '上报期间测试连接已改变，请核对原消息的处理结果。');
            record.transport = 'acknowledged'; session.mqtt.testValues = { ...session.mqtt.testValues, ...values };
            this.log(session, 'mqtt.published', '测试属性上报已获得 PUBACK，平台处理回执单独记录。', topic, payload);
        } catch (error) { record.transport = 'unknown'; this.log(session, 'mqtt.error', error instanceof Error ? error.message : 'MQTT 上报结果未知。'); }
        return this.sanitize(record);
    }
    async handle(action: string, args: Record<string, unknown>, host: WorkbenchHost): Promise<unknown> {
        if (this.disposed) fail('cloudDisposed', '云端工作台已关闭。');
        if (!(CLOUD_ACTIONS as readonly string[]).includes(action)) fail('badRequest', '未知云端工作台操作。');
        const session = this.session(host), key = this.key(host);
        if (action === 'cloud.mqtt.disconnect') { await this.disconnect(session); return this.status(await this.readConfig(host), session); }
        if (action === 'cloud.status') return this.status(await this.readConfig(host), session);
        const previous = this.queues.get(key) ?? Promise.resolve();
        const result = previous.catch(() => undefined).then(async () => {
            if (this.disposed) fail('cloudDisposed', '云端工作台已关闭。');
            const config = await this.readConfig(host);
            if (action === 'cloud.save') return this.save(args, host, config, session);
            if (action === 'cloud.model') {
                if (session.client) fail('cloudBusy', '请先断开 MQTT，再更新物模型。');
                let json = args.json;
                if (typeof args.file === 'string' && args.file.trim()) {
                    const stat = await fs.lstat(args.file);
                    if (!stat.isFile() || stat.size > 1024 * 1024) fail('cloudModel', '物模型需要 1 MB 以内的普通 JSON 文件。');
                    json = await fs.readFile(args.file, 'utf8');
                }
                if (typeof json === 'string' && Buffer.byteLength(json) > 1024 * 1024) fail('cloudModel', '物模型超过 1 MB。');
                if (object(json) && Buffer.byteLength(JSON.stringify(json)) > 1024 * 1024) fail('cloudModel', '物模型超过 1 MB。');
                config.model = parseCloudModel(json); await this.writeConfig(host, config);
                session.query = undefined;
                this.log(session, 'model', `已导入 ${config.model.properties.length} 个属性。`); return this.status(config, session);
            }
            if (action === 'cloud.query') return this.query(config, host, session);
            if (action === 'cloud.set') return this.setProperties(args, config, host, session);
            if (action === 'cloud.verify') {
                const command = session.commands.find(item => item.id === args.id);
                if (!command) fail('cloudCommand', '找不到待回读的控制记录。');
                return this.verify(command!, config, host, session);
            }
            if (action === 'cloud.mqtt.connect') return this.connectMqtt(config, host, session);
            if (action === 'cloud.mqtt.post') return this.mqttPost(args.params, session, host);
            if (action === 'cloud.mqtt.apply') {
                const command = session.mqtt.commands.find(item => item.id === args.id);
                if (!command || !command.valid || command.applied || !session.client || session.mqtt.status !== 'ready') fail('cloudCommand', '测试命令不存在、无效、已经应用或连接已关闭。');
                const client = session.client!, connectionId = session.connectionId;
                const pending = command!; pending.applied = true;
                session.mqtt.testValues = { ...session.mqtt.testValues, ...pending.params };
                await this.mqttWait(client.publishAsync(`$sys/${session.identity}/thing/property/set_reply`, JSON.stringify({ id: pending.id, code: 200, msg: 'Nodu independent test client applied' }), { qos: 1, retain: false }), host.signal, '测试回执 PUBACK 未确认，请查看消息日志。');
                if (session.connectionId !== connectionId || session.client !== client || host.signal?.aborted) fail('cloudMqtt', '回执期间测试连接已改变，请核对原命令结果。');
                await this.mqttPost(pending.params, session, host);
                this.log(session, 'mqtt.testApplied', '命令已应用到本机测试状态，并发送测试端回执与属性回读。');
                return this.status(config, session);
            }
            return fail('badRequest', '未知云端工作台操作。');
        });
        this.queues.set(key, result);
        try { return await result; }
        catch (error) { throw Object.assign(new Error(this.sanitize(error instanceof Error ? error.message : String(error))), { code: (error as { code?: string })?.code ?? 'cloudError' }); }
        finally { if (this.queues.get(key) === result) this.queues.delete(key); }
    }
    async dispose(): Promise<void> {
        this.disposed = true;
        for (const request of this.requests) request.abort();
        await Promise.all([...this.sessions.values()].map(session => this.disconnect(session)));
        await Promise.allSettled([...this.queues.values()]);
        this.sessions.clear(); this.credentials.clear();
    }
}
