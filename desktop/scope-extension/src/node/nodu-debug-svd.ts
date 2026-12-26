// SPDX-License-Identifier: MIT
import { DOMParser } from '@xmldom/xmldom';

export interface RegisterField { name: string; description: string; offset: number; width: number }
export interface DebugRegister { name: string; description: string; address: number; size: number; access: string; readAction?: string; fields: RegisterField[] }
export interface DebugPeripheral { name: string; description: string; address: number; registers: DebugRegister[] }
type XmlElement = NonNullable<ReturnType<DOMParser['parseFromString']>['documentElement']>;
function children(element: XmlElement, tag?: string): XmlElement[] {
    return Array.from(element.childNodes).filter(node => node.nodeType === 1 && (!tag || node.nodeName === tag)) as XmlElement[];
}
function text(element: XmlElement, name: string, fallback = ''): string { return children(element, name)[0]?.textContent?.trim() || fallback; }
function integer(value: string, label: string): number {
    const normalized = value.replace(/^#/, '0b').replace(/_/g, '');
    const parsed = Number(normalized);
    if (!normalized || !Number.isSafeInteger(parsed) || parsed < 0 || parsed > 0xffffffff) throw new Error(`SVD ${label} 无效。`);
    return parsed;
}

/** CMSIS-SVD peripheral inheritance, clusters and register arrays. */
export function parseSvd(xml: string): DebugPeripheral[] {
    if (xml.length > 8 * 1024 * 1024 || /<!DOCTYPE|<!ENTITY/i.test(xml)) throw new Error('SVD 文件大小或 XML 声明不受支持。');
    const document = new DOMParser({ onError: level => { if (level !== 'warning') throw new Error('SVD XML 无效。'); } }).parseFromString(xml, 'text/xml');
    if (!document.documentElement) throw new Error('SVD 缺少 device。');
    const device: XmlElement = document.documentElement;
    const root = children(device, 'peripherals')[0];
    if (!root) throw new Error('SVD 缺少 peripherals。');
    const nodes = children(root, 'peripheral');
    const byName = new Map(nodes.map(node => [text(node, 'name'), node]));
    let count = 0;
    function registers(parent: XmlElement, base: number, prefix: string, inheritedSize: string, inheritedAccess: string, depth = 0): DebugRegister[] {
        if (depth > 8) throw new Error('SVD cluster 嵌套过深。');
        const output: DebugRegister[] = [];
        for (const node of children(parent)) {
            if (!['register', 'cluster'].includes(node.nodeName)) continue;
            if (node.getAttribute('derivedFrom')) throw new Error('此 SVD 使用寄存器级 derivedFrom，请先展开该定义。');
            const name = text(node, 'name'), offset = integer(text(node, 'addressOffset'), '地址偏移');
            const dim = integer(text(node, 'dim', '1'), '数组长度');
            if (dim < 1 || dim > 256) throw new Error('SVD 数组长度超出范围。');
            const step = integer(text(node, 'dimIncrement', '0'), '数组步进');
            const indices = text(node, 'dimIndex').split(',');
            const range = /^(\d+)-(\d+)$/.exec(indices[0]);
            const size = text(node, 'size', inheritedSize), access = text(node, 'access', inheritedAccess);
            for (let index = 0; index < dim; index++) {
                const suffix = range ? String(Number(range[1]) + index) : indices.length === dim ? indices[index] : String(index);
                const display = prefix + (dim > 1 ? name.includes('%s') ? name.replace('%s', suffix) : `${name}[${suffix}]` : name);
                const address = base + offset + step * index;
                if (!Number.isSafeInteger(address) || address > 0xffffffff) throw new Error('SVD 地址超出 32 位范围。');
                if (node.nodeName === 'cluster') output.push(...registers(node, address, display + '.', size, access, depth + 1));
                else {
                    if (++count > 15000) throw new Error('SVD 寄存器数量超过限制。');
                    const bits = integer(size, '寄存器位宽');
                    if (![8, 16, 32].includes(bits)) throw new Error('支持 8/16/32 位 SVD 寄存器。');
                    const fields = children(node, 'fields')[0];
                    const mapped: RegisterField[] = fields ? children(fields, 'field').map(field => {
                        const bitRange = /^\[(\d+):(\d+)\]$/.exec(text(field, 'bitRange'));
                        const offset = integer(text(field, 'bitOffset', text(field, 'lsb', bitRange?.[2] || '0')), '位偏移');
                        const end = text(field, 'msb', bitRange?.[1] || '');
                        const width = integer(text(field, 'bitWidth', end ? String(integer(end, '最高位') - offset + 1) : '1'), '位宽');
                        if (!width || offset + width > bits) throw new Error('SVD 位域超出寄存器。');
                        return { name: text(field, 'name'), description: text(field, 'description'), offset, width };
                    }) : [];
                    const fieldReadAction = fields && children(fields, 'field').map(field => text(field, 'readAction')).find(Boolean);
                    output.push({ name: display, description: text(node, 'description'), address, size: bits, access, readAction: text(node, 'readAction') || fieldReadAction || undefined, fields: mapped });
                }
            }
        }
        return output;
    }
    function resolve(node: XmlElement, seen = new Set<string>()): { node: XmlElement; size: string; access: string } {
        const name = text(node, 'name');
        if (seen.has(name)) throw new Error('SVD 继承循环。');
        seen.add(name);
        const own = children(node, 'registers')[0];
        const parentName = node.getAttribute('derivedFrom');
        if (own) return { node: own, size: text(node, 'size', text(device, 'size', '32')), access: text(node, 'access', text(device, 'access', 'read-write')) };
        const parent = parentName && byName.get(parentName);
        if (!parent) throw new Error(`SVD ${name} 缺少可用寄存器定义。`);
        return resolve(parent, seen);
    }
    return nodes.map(node => {
        const definition = resolve(node), address = integer(text(node, 'baseAddress'), '外设基地址');
        return { name: text(node, 'name'), description: text(node, 'description'), address, registers: registers(definition.node, address, '', definition.size, definition.access) };
    });
}

/** Register offsets follow the installed ST CMSIS stm32f103xb/stm32f407xx headers. */
export function builtinPeripherals(chip: string): DebugPeripheral[] {
    const f4 = chip === 'STM32F407ZGTx';
    if (!f4 && chip !== 'STM32F103C8Tx') throw new Error('该芯片请提供对应 SVD 文件。');
    const peripherals: DebugPeripheral[] = [];
    function add(name: string, address: number, definitions: [string, number, string, RegisterField[]?][]): void {
        peripherals.push({ name, address, description: 'ST CMSIS 基础寄存器', registers: definitions.map(([name, offset, description, fields]) => ({ name, address: address + offset, description, fields: fields || [], size: 32, access: name === 'BSRR' || name === 'BRR' || name === 'EGR' || name === 'IFCR' ? 'write-only' : 'read-write', readAction: ['DR', 'SR1', 'SR2', 'CCR1', 'CCR2'].includes(name) ? 'modifyExternal' : undefined })) });
    }
    const field = (name: string, offset: number, width = 1): RegisterField => ({ name, offset, width, description: name });
    for (const [index, letter] of ['A', 'B', 'C'].entries()) {
        const pins = Array.from({ length: 16 }, (_, i) => field(`P${letter}${i}`, i));
        add(`GPIO${letter}`, (f4 ? 0x40020000 : 0x40010800) + index * 0x400, f4 ? [
            ['MODER', 0, '引脚模式', Array.from({ length: 16 }, (_, i) => field(`MODE${i}`, i * 2, 2))], ['OTYPER', 4, '输出类型', pins], ['OSPEEDR', 8, '输出速度'], ['PUPDR', 12, '上下拉'], ['IDR', 16, '输入电平', pins], ['ODR', 20, '输出电平', pins], ['BSRR', 24, '置位复位'], ['AFRL', 32, '复用低位'], ['AFRH', 36, '复用高位'],
        ] : [['CRL', 0, '低8引脚模式'], ['CRH', 4, '高8引脚模式'], ['IDR', 8, '输入电平', pins], ['ODR', 12, '输出电平', pins], ['BSRR', 16, '置位复位'], ['BRR', 20, '复位']]);
    }
    for (const [index, address] of [f4 ? 0x40011000 : 0x40013800, 0x40004400, 0x40004800].entries()) add(`USART${index + 1}`, address, [
        ['SR', 0, '状态', ['PE', 'FE', 'NE', 'ORE', 'IDLE', 'RXNE', 'TC', 'TXE', 'LBD', 'CTS'].map((name, bit) => field(name, bit))],
        ['DR', 4, '数据寄存器，读取会改变外设状态'], ['BRR', 8, '波特率'], ['CR1', 12, '控制1', [field('RE', 2), field('TE', 3), field('RXNEIE', 5), field('UE', 13)]], ['CR2', 16, '控制2'], ['CR3', 20, '控制3'],
    ]);
    for (let index = 0; index < 3; index++) add(`TIM${index + 2}`, 0x40000000 + index * 0x400, [
        ['CR1', 0, '控制', [field('CEN', 0), field('UDIS', 1), field('URS', 2), field('OPM', 3), field('DIR', 4), field('CMS', 5, 2), field('ARPE', 7)]], ['DIER', 12, 'DMA/中断使能'], ['SR', 16, '状态'], ['EGR', 20, '事件生成'], ['CCMR1', 24, '捕获比较模式1'], ['CCMR2', 28, '捕获比较模式2'], ['CCER', 32, '捕获比较使能'], ['CNT', 36, '计数器'], ['PSC', 40, '预分频'], ['ARR', 44, '重装载'], ['CCR1', 52, '比较1'], ['CCR2', 56, '比较2'],
    ]);
    if (!f4) {
        add('RCC', 0x40021000, [['CR', 0, '时钟控制'], ['CFGR', 4, '时钟配置', [field('SW', 0, 2), field('SWS', 2, 2), field('HPRE', 4, 4)]], ['APB2ENR', 24, '高速外设时钟'], ['APB1ENR', 28, '低速外设时钟']]);
        add('AFIO', 0x40010000, [['MAPR', 4, '引脚重映射'], ['EXTICR1', 8, '外部中断映射']]);
        add('EXTI', 0x40010400, [['IMR', 0, '中断屏蔽'], ['RTSR', 8, '上升沿'], ['FTSR', 12, '下降沿'], ['PR', 20, '挂起']]);
        add('DMA1', 0x40020000, [['ISR', 0, '中断状态'], ['IFCR', 4, '清除中断'], ['CCR', 8, '通道 1 配置'], ['CNDTR', 12, '通道 1 剩余数量']]);
        add('TIM1', 0x40012c00, [['CR1', 0, '控制'], ['CNT', 36, '计数器'], ['PSC', 40, '预分频'], ['ARR', 44, '自动重装载']]);
        for (const i of [0, 1]) {
            add('ADC' + (i + 1), 0x40012400 + i * 0x400, [['SR', 0, '状态'], ['CR1', 4, '控制 1'], ['CR2', 8, '控制 2'], ['DR', 76, '转换数据']]);
            add('SPI' + (i + 1), i ? 0x40003800 : 0x40013000, [['CR1', 0, '控制'], ['CR2', 4, '中断与 DMA'], ['SR', 8, '状态'], ['DR', 12, '收发数据']]);
            add('I2C' + (i + 1), 0x40005400 + i * 0x400, [['CR1', 0, '控制'], ['CR2', 4, '频率与 DMA'], ['DR', 16, '数据'], ['SR1', 20, '状态 1'], ['SR2', 24, '状态 2']]);
        }
    }
    return peripherals;
}

export function decodeFields(register: DebugRegister, value: number): (RegisterField & { value: number })[] {
    return register.fields.map(field => ({ ...field, value: Math.floor((value >>> 0) / 2 ** field.offset) % 2 ** field.width }));
}
