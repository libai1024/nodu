// SPDX-License-Identifier: MIT
/** The JSON Schema subset used by tool `inputSchema`s, with a matching validator. */
export type PropertyType = 'string' | 'boolean' | 'integer' | 'number' | 'array';

export interface PropertySchema {
    /** One type, or a list of accepted types (`["string", "integer"]`). */
    type: PropertyType | readonly PropertyType[];
    description?: string;
    enum?: readonly string[];
    minimum?: number;
    maximum?: number;
    maxLength?: number;
    minLength?: number;
    items?: PropertySchema;
    maxItems?: number;
    minItems?: number;
    default?: unknown;
}

export interface ObjectSchema {
    type: 'object';
    properties: Record<string, PropertySchema>;
    required?: readonly string[];
    additionalProperties: false;
}

function check(name: string, schema: PropertySchema, value: unknown): string | undefined {
    if (Array.isArray(schema.type)) {
        const types = schema.type as readonly PropertyType[];
        const matching = types.find(type => check(name, { ...schema, type }, value) === undefined);
        if (matching) return undefined;
        const fitting = types.find(type => typeMatches(type, value));
        return fitting ? check(name, { ...schema, type: fitting }, value) : `${name} 的类型必须是 ${types.map(type => TYPE_NAMES[type]).join('或')}。`;
    }
    switch (schema.type) {
        case 'string':
            if (typeof value !== 'string') return `${name} 必须是字符串。`;
            if (schema.enum && !schema.enum.includes(value)) return `${name} 只能是 ${schema.enum.join(' / ')}。`;
            if (schema.maxLength !== undefined && value.length > schema.maxLength) return `${name} 最长 ${schema.maxLength} 个字符。`;
            if (schema.minLength !== undefined && value.length < schema.minLength) return `${name} 至少 ${schema.minLength} 个字符。`;
            return undefined;
        case 'boolean': return typeof value === 'boolean' ? undefined : `${name} 必须是 true 或 false。`;
        case 'integer': case 'number':
            if (typeof value !== 'number' || !Number.isFinite(value) || (schema.type === 'integer' && !Number.isInteger(value))) return `${name} 必须是${schema.type === 'integer' ? '整数' : '数字'}。`;
            if (schema.minimum !== undefined && value < schema.minimum) return `${name} 不能小于 ${schema.minimum}。`;
            if (schema.maximum !== undefined && value > schema.maximum) return `${name} 不能大于 ${schema.maximum}。`;
            return undefined;
        case 'array': {
            if (!Array.isArray(value)) return `${name} 必须是数组。`;
            if (schema.maxItems !== undefined && value.length > schema.maxItems) return `${name} 最多 ${schema.maxItems} 项。`;
            if (schema.minItems !== undefined && value.length < schema.minItems) return `${name} 至少 ${schema.minItems} 项。`;
            for (const [index, item] of value.entries()) {
                const problem = schema.items && check(`${name}[${index}]`, schema.items, item);
                if (problem) return problem;
            }
            return undefined;
        }
        default: return `${name} 的类型不受支持。`;
    }
}

const TYPE_NAMES: Record<PropertyType, string> = { string: '字符串', boolean: '布尔值', integer: '整数', number: '数字', array: '数组' };

function typeMatches(type: PropertyType, value: unknown): boolean {
    if (type === 'array') return Array.isArray(value);
    if (type === 'integer') return typeof value === 'number' && Number.isInteger(value);
    return typeof value === type;
}

export function validateArguments(schema: ObjectSchema, value: unknown): string | undefined {
    if (!value || typeof value !== 'object' || Array.isArray(value)) return 'arguments 必须是对象。';
    const record = value as Record<string, unknown>;
    for (const key of schema.required ?? []) if (record[key] === undefined) return `缺少参数 ${key}。`;
    for (const [key, item] of Object.entries(record)) {
        const property = Object.prototype.hasOwnProperty.call(schema.properties, key) ? schema.properties[key] : undefined;
        if (!property) return `不支持的参数 ${key}。`;
        if (item === undefined) continue;
        const problem = check(key, property, item);
        if (problem) return problem;
    }
    return undefined;
}
