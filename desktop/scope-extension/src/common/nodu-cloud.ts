// SPDX-License-Identifier: MIT
export interface CloudDataType { type: string; specs?: unknown }
export interface CloudProperty { identifier: string; name: string; accessMode: 'r' | 'rw' | 'w'; dataType: CloudDataType }
export interface CloudModel { properties: CloudProperty[] }
export interface CloudPublicConfig {
    http: { productId: string; deviceName: string; hasProductKey: boolean };
    mqtt: { productId: string; deviceName: string; hasDeviceKey: boolean; endpoint: 'legacy' | 'product'; independent: boolean; hasCertificate: boolean };
    maxAgeSeconds: number;
}
export interface CloudValue { identifier: string; value: unknown; type: string; reportedMs: number | null; ageSeconds: number | null; fresh: boolean; valid: boolean; error?: string }
export interface CloudQuery { productId: string; deviceName: string; queriedAt: number; values: CloudValue[] }
export interface CloudCommand {
    id: string; productId: string; deviceName: string; requestedAt: number; params: Record<string, unknown>;
    platform: 'accepted' | 'rejected' | 'unknown'; device: 'accepted' | 'rejected' | 'unknown';
    deviceRequestId?: string; deviceCode?: number; readback: 'matched' | 'pending' | 'mismatch' | 'unavailable';
    before: CloudValue[]; after: CloudValue[]; message?: string;
}
export interface CloudLog { at: number; kind: string; message: string; topic?: string; payload?: unknown }
export interface CloudMqttPost { id: string; transport: 'pending' | 'acknowledged' | 'unknown'; platform: 'pending' | 'accepted' | 'rejected' | 'unknown'; code?: number; at: number }
export interface CloudMqttCommand { id: string; params: Record<string, unknown>; receivedAt: number; valid: boolean; error?: string; applied: boolean }
export interface CloudStatus {
    config: CloudPublicConfig; model?: CloudModel; query?: CloudQuery; commands: CloudCommand[];
    mqtt: { status: 'disconnected' | 'connecting' | 'ready' | 'error'; identity?: string; subscriptions: string[]; posts: CloudMqttPost[]; commands: CloudMqttCommand[]; testValues: Record<string, unknown> };
    logs: CloudLog[];
}

function object(value: unknown): value is Record<string, unknown> { return !!value && typeof value === 'object' && !Array.isArray(value); }
function fail(message: string): never { throw new Error(message); }
const identifier = (name: unknown): name is string => typeof name === 'string' && /^[A-Za-z_][A-Za-z0-9_]{0,63}$/.test(name) && !['__proto__', 'constructor', 'prototype'].includes(name);

function validateType(type: unknown, depth: number): CloudDataType {
    if (depth > 8 || !object(type) || typeof type.type !== 'string') return fail('物模型类型无效或嵌套超过 8 层。');
    const name = type.type;
    if (!['int32', 'int64', 'float', 'double', 'bool', 'enum', 'bitMap', 'string', 'date', 'struct', 'array'].includes(name)) return fail(`尚未支持物模型类型 ${name}。`);
    if (name === 'struct') {
        if (!Array.isArray(type.specs) || !type.specs.length || type.specs.length > 100) return fail('结构体需要 1 至 100 个字段。');
        const names = new Set<string>();
        return { type: name, specs: type.specs.map(field => {
            if (!object(field) || !identifier(field.identifier) || names.has(field.identifier)) return fail('结构体字段标识缺失或重复。');
            names.add(field.identifier);
            return { identifier: field.identifier, name: String(field.name ?? field.identifier).slice(0, 100), dataType: validateType(field.dataType, depth + 1) };
        }) };
    }
    const specs = object(type.specs) ? type.specs : {};
    if (name === 'array') {
        const size = Number(specs.size ?? specs.length);
        if (!Number.isSafeInteger(size) || size < 1 || size > 1000) return fail('数组长度需为 1 至 1000。');
        const item = specs.item ?? specs.itemType;
        return { type: name, specs: { size, item: validateType(item, depth + 1) } };
    }
    if (['int32', 'int64', 'float', 'double'].includes(name)) {
        const min = specs.min === undefined ? undefined : String(specs.min), max = specs.max === undefined ? undefined : String(specs.max), step = specs.step === undefined ? undefined : String(specs.step);
        for (const number of [min, max, step]) if (number !== undefined) decimal(number);
        if (min !== undefined && max !== undefined && compareDecimal(min, max) > 0) return fail('物模型最小值不能大于最大值。');
        if (step !== undefined && compareDecimal(step, '0') <= 0) return fail('物模型步进必须大于零。');
        return { type: name, specs: { ...(min !== undefined ? { min } : {}), ...(max !== undefined ? { max } : {}), ...(step !== undefined ? { step } : {}), unit: String(specs.unit ?? '').slice(0, 30) } };
    }
    if (name === 'enum') {
        const keys = Object.keys(specs);
        if (!keys.length || keys.length > 1000 || keys.some(key => !/^-?\d+$/.test(key) || !Number.isSafeInteger(Number(key)))) return fail('枚举需要有效整数键。');
        return { type: name, specs: Object.fromEntries(keys.map(key => [key, String(specs[key]).slice(0, 100)])) };
    }
    if (name === 'bitMap') {
        const length = Number(specs.length);
        if (!Number.isSafeInteger(length) || length < 1 || length > 32) return fail('位图长度需为 1 至 32。');
        return { type: name, specs: { length } };
    }
    if (name === 'string') {
        const length = Number(specs.length ?? 1024);
        if (!Number.isSafeInteger(length) || length < 1 || length > 65536) return fail('字符串长度需为 1 至 65536 字节。');
        return { type: name, specs: { length } };
    }
    return { type: name, specs: {} };
}

export function parseCloudModel(input: unknown): CloudModel {
    const document = typeof input === 'string' ? JSON.parse(input) as unknown : input;
    if (!object(document) || !Array.isArray(document.properties) || !document.properties.length || document.properties.length > 1000) return fail('物模型需要 properties 数组，数量为 1 至 1000。');
    const names = new Set<string>();
    return { properties: document.properties.map(property => {
        if (!object(property) || !identifier(property.identifier) || names.has(property.identifier)) return fail('属性标识缺失、重复或无效。');
        names.add(property.identifier);
        if (!['r', 'rw', 'w'].includes(String(property.accessMode))) return fail(`${property.identifier} 缺少明确的读写权限。`);
        return { identifier: property.identifier, name: String(property.name ?? property.identifier).slice(0, 100), accessMode: property.accessMode as CloudProperty['accessMode'], dataType: validateType(property.dataType, 0) };
    }) };
}

/** Exact decimal arithmetic avoids false step failures at values such as 0.3. */
function decimal(value: string): { coefficient: bigint; scale: number } {
    if (value.length > 100) return fail('数值精度超出支持范围。');
    const parts = /^([+-]?)(\d+)(?:\.(\d+))?(?:e([+-]?\d+))?$/i.exec(value);
    if (!parts) return fail('数值格式无效。');
    const exponent = Number(parts[4] ?? 0), fraction = parts[3] ?? '';
    if (Math.abs(exponent) > 24 || fraction.length > 24) return fail('数值精度超出 24 位范围。');
    let coefficient = BigInt(parts[2] + fraction) * (parts[1] === '-' ? -1n : 1n), scale = fraction.length - exponent;
    if (scale < 0) { coefficient *= 10n ** BigInt(-scale); scale = 0; }
    return { coefficient, scale };
}
function aligned(values: string[]): bigint[] {
    const numbers = values.map(decimal), scale = Math.max(...numbers.map(number => number.scale));
    return numbers.map(number => number.coefficient * 10n ** BigInt(scale - number.scale));
}
function compareDecimal(a: string, b: string): number { const [first, second] = aligned([a, b]); return first < second ? -1 : first > second ? 1 : 0; }

export function validateCloudValue(dataType: CloudDataType, value: unknown, name: string): void {
    const type = dataType.type, specs = object(dataType.specs) ? dataType.specs : {};
    if (type === 'struct') {
        const fields = dataType.specs as { identifier: string; dataType: CloudDataType }[];
        if (!object(value) || Object.keys(value).length !== fields.length || fields.some(field => !Object.hasOwn(value, field.identifier))) return fail(`${name} 需要完整结构体，不能遗漏或新增字段。`);
        for (const field of fields) validateCloudValue(field.dataType, value[field.identifier], `${name}.${field.identifier}`);
    } else if (type === 'array') {
        if (!Array.isArray(value) || value.length !== specs.size) return fail(`${name} 的数组长度应为 ${specs.size}。`);
        value.forEach((entry, index) => validateCloudValue(specs.item as CloudDataType, entry, `${name}[${index}]`));
    } else if (type === 'bool') {
        if (typeof value !== 'boolean') return fail(`${name} 需要 JSON true 或 false。`);
    } else if (type === 'string' || type === 'date') {
        if (type === 'string' && (typeof value !== 'string' || new TextEncoder().encode(value).length > Number(specs.length))) return fail(`${name} 超出字符串长度或类型不符。`);
        if (type === 'date' && (typeof value !== 'number' || !Number.isSafeInteger(value) || value < 0)) return fail(`${name} 需要非负毫秒时间戳。`);
    } else if (type === 'enum') {
        if (typeof value !== 'number' || !Number.isSafeInteger(value) || !Object.hasOwn(specs, String(value))) return fail(`${name} 的枚举值不在物模型中。`);
    } else if (type === 'bitMap') {
        if (typeof value !== 'number' || !Number.isSafeInteger(value) || value < 0 || value >= 2 ** Number(specs.length)) return fail(`${name} 超出位图范围。`);
    } else {
        if (typeof value !== 'number' || !Number.isFinite(value)) return fail(`${name} 需要有限数值。`);
        if (type === 'float' && !Number.isFinite(Math.fround(value))) return fail(`${name} 超出 float32 范围。`);
        if (type.startsWith('int') && !Number.isSafeInteger(value)) return fail(`${name} 需要 JavaScript 安全整数范围内的整数。`);
        if (type === 'int32' && (value < -2147483648 || value > 2147483647)) return fail(`${name} 超出 int32 范围。`);
        const number = String(value);
        if (specs.min !== undefined && compareDecimal(number, String(specs.min)) < 0 || specs.max !== undefined && compareDecimal(number, String(specs.max)) > 0) return fail(`${name} 超出物模型范围。`);
        if (specs.step !== undefined) {
            const [actual, origin, step] = aligned([number, String(specs.min ?? 0), String(specs.step)]);
            if ((actual - origin) % step !== 0n) return fail(`${name} 不符合从 ${specs.min ?? 0} 起算的步进 ${specs.step}。`);
        }
    }
}

export function validateCloudParams(model: CloudModel | undefined, input: unknown, mode: 'set' | 'post'): Record<string, unknown> {
    if (!model) return fail('请先导入物模型。');
    if (!object(input) || !Object.keys(input).length || Object.keys(input).length > 100) return fail('属性参数需要包含 1 至 100 个字段的 JSON 对象。');
    for (const [name, value] of Object.entries(input)) {
        const property = model.properties.find(item => item.identifier === name);
        if (!property) return fail(`物模型中没有属性 ${name}。`);
        if (mode === 'set' && property.accessMode === 'r') return fail(`${name} 为只读属性。`);
        validateCloudValue(property.dataType, value, name);
    }
    return input;
}

export function sameCloudValue(first: unknown, second: unknown): boolean {
    if (Array.isArray(first) && Array.isArray(second)) return first.length === second.length && first.every((value, index) => sameCloudValue(value, second[index]));
    if (object(first) && object(second)) return Object.keys(first).length === Object.keys(second).length && Object.keys(first).every(key => Object.hasOwn(second, key) && sameCloudValue(first[key], second[key]));
    return first === second;
}
