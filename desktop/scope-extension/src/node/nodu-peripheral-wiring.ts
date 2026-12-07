// SPDX-License-Identifier: MIT
import { promises as fs } from 'fs';
import { join } from 'path';
import { PERIPHERAL_CATALOG, PERIPHERAL_VERSION, PeripheralComponent, PeripheralIssue, PeripheralReservation, PeripheralWiring } from '../common/nodu-peripheral';

const identifier = /^[a-zA-Z][a-zA-Z0-9_]{0,31}$/;
const pinPattern = /^P[A-H](?:[0-9]|1[0-5])$/;
export function parseWiring(value: unknown, allowPreviousVersion = false): PeripheralWiring {
    const wiring = value as PeripheralWiring;
    if (!wiring || wiring.schema !== 1 || !Array.isArray(wiring.components) || wiring.components.length > 12
        || !Array.isArray(wiring.reservations) || wiring.reservations.length > 128) { throw new Error('接线档案格式无效，每个工程最多 12 个组件。'); }
    for (const c of wiring.components) {
        if (!c || !identifier.test(c.id) || !PERIPHERAL_CATALOG.some(item => item.kind === c.kind)
            || !(allowPreviousVersion ? /^\d+\.\d+\.\d+$/.test(c.version) : c.version === PERIPHERAL_VERSION)
            || !['3.3V', '5V'].includes(c.power) || typeof c.signal3v3 !== 'boolean') { throw new Error('组件名称、版本或电源配置无效。'); }
        if (c.kind === 'ssd1306' || c.kind === 'bh1750') {
            if (!identifier.test(c.bus ?? '') || !pinPattern.test(c.scl ?? '') || !pinPattern.test(c.sda ?? '')
                || !(c.kind === 'ssd1306' ? [0x3c, 0x3d] : [0x23, 0x5c]).includes(c.address ?? -1)
                || (c.kind === 'ssd1306' && ![32, 64].includes(c.height ?? 0))) { throw new Error(`${c.id} 的 I²C 总线、引脚、地址或屏幕高度无效。`); }
        } else if (!pinPattern.test(c.pin ?? '') || (c.kind !== 'dht11' && typeof c.activeLow !== 'boolean')) {
            throw new Error(`${c.id} 的 GPIO 或极性无效。`);
        }
        if (c.kind === 'buzzer' && (!['active', 'passive'].includes(c.buzzerMode ?? '') || !Number.isInteger(c.frequencyHz)
            || c.frequencyHz! < 500 || c.frequencyHz! > 5000)) { throw new Error('蜂鸣器频率范围为 500–5000 Hz。'); }
    }
    for (const r of wiring.reservations) {
        if (!r || !/^(GPIO:P[A-H](?:[0-9]|1[0-5])|UART:(?:USART[1-6]|UART[4-8])|TIMER:TIM(?:[1-9]|1[0-4])|I2C:I2C[1-3])$/.test(r.resource)
            || typeof r.owner !== 'string' || !r.owner.trim() || r.owner.length > 100 || /[\x00-\x1f]/.test(r.owner)) { throw new Error('保留资源格式应为 GPIO:PA0、UART:USART1 或 TIMER:TIM2。'); }
    }
    return { schema: 1, reservations: wiring.reservations.map(r => ({ resource: r.resource, owner: r.owner.trim() })), components: wiring.components.map(c => {
        const base: PeripheralComponent = { id: c.id, kind: c.kind, version: c.version, power: c.power, signal3v3: c.signal3v3 };
        if (c.kind === 'ssd1306' || c.kind === 'bh1750') {
            return { ...base, bus: c.bus, scl: c.scl, sda: c.sda, address: c.address, ...(c.kind === 'ssd1306' ? { height: c.height } : {}) };
        }
        return { ...base, pin: c.pin, ...(c.kind !== 'dht11' ? { activeLow: c.activeLow } : {}),
            ...(c.kind === 'buzzer' ? { buzzerMode: c.buzzerMode, frequencyHz: c.frequencyHz } : {}) };
    }) };
}

function availablePin(chip: string, pin: string): boolean {
    if (chip === 'STM32F103C8Tx') { return /^P[AB](?:[0-9]|1[0-5])$|^PC1[3-5]$|^PD[01]$/.test(pin); }
    return /^P[A-G](?:[0-9]|1[0-5])$|^PH[01]$/.test(pin);
}
export function validateWiring(chip: string, wiring: PeripheralWiring, detected: PeripheralReservation[] = []): {
    errors: PeripheralIssue[]; warnings: PeripheralIssue[]; resources: PeripheralReservation[];
} {
    const errors: PeripheralIssue[] = [], warnings: PeripheralIssue[] = [], resources: PeripheralReservation[] = [];
    const uses = new Map<string, string>(), buses = new Map<string, string>(), addresses = new Set<string>(), ids = new Set<string>();
    const claim = (resource: string, owner: string, component?: string): void => {
        const previous = uses.get(resource);
        if (previous && previous !== owner) { errors.push({ component, message: `${resource} 已由 ${previous} 使用，与 ${owner} 冲突。` }); }
        else if (!previous) { uses.set(resource, owner); resources.push({ resource, owner }); }
    };
    for (const pin of chip === 'STM32F103C8Tx' ? ['PA13', 'PA14', 'PA15', 'PB3', 'PB4', 'PC14', 'PC15', 'PD0', 'PD1'] : ['PA13', 'PA14', 'PC14', 'PC15', 'PH0', 'PH1']) {
        claim(`GPIO:${pin}`, '调试 / 晶振');
    }
    for (const r of [...detected, ...wiring.reservations]) { claim(r.resource, r.owner); }
    for (const c of wiring.components) {
        if (ids.has(c.id)) { errors.push({ component: c.id, message: '组件名称重复。' }); }
        ids.add(c.id);
        if (!c.signal3v3) { errors.push({ component: c.id, message: '请核对信号为 3.3V，或接入电平转换后确认。' }); }
        if (c.power === '5V') { warnings.push({ component: c.id, message: '电源为 5V，信号端需要与 3.3V MCU 电平兼容。' }); }
        const pins = c.kind === 'ssd1306' || c.kind === 'bh1750' ? [c.scl!, c.sda!] : [c.pin!];
        for (const pin of pins) { if (!availablePin(chip, pin)) { errors.push({ component: c.id, message: `${pin} 不在当前芯片封装引脚范围。` }); } }
        if (c.bus) {
            const layout = `${c.scl}/${c.sda}`;
            if (c.scl === c.sda) { errors.push({ component: c.id, message: 'SCL 与 SDA 必须使用不同引脚。' }); }
            if (buses.has(c.bus) && buses.get(c.bus) !== layout) { errors.push({ component: c.id, message: `总线 ${c.bus} 的 SCL/SDA 与已有组件不一致。` }); }
            buses.set(c.bus, layout);
            claim(`GPIO:${c.scl}`, `I²C ${c.bus} SCL`, c.id); claim(`GPIO:${c.sda}`, `I²C ${c.bus} SDA`, c.id);
            const address = `${c.bus}/${c.address}`;
            if (addresses.has(address)) { errors.push({ component: c.id, message: `总线 ${c.bus} 上的地址 0x${c.address!.toString(16)} 重复。` }); }
            addresses.add(address);
        } else { claim(`GPIO:${c.pin}`, c.id, c.id); }
    }
    if (buses.size) { warnings.push({ message: '软件 I²C 的 SDA/SCL 需要外部上拉至 3.3V。总线速率约 100 kHz，不占用硬件 I²C 或定时器。' }); }
    if (wiring.components.some(c => c.kind === 'dht11')) { warnings.push({ message: 'DHT11 数据线需要外部上拉，采样间隔至少 2 秒。接收 40 位期间短暂屏蔽中断。' }); }
    return { errors, warnings, resources };
}

/** Conservative HAL initialization scan. Explicit reservations cover indirect/generated pin setup. */
export async function detectPeripheralResources(root: string): Promise<PeripheralReservation[]> {
    const files: { name: string; text: string }[] = [];
    const walk = async (relative: string, depth: number): Promise<void> => {
        if (depth > 6 || files.length > 400) { throw new Error('工程源文件过多，资源扫描已停止。'); }
        const path = join(root, relative);
        const stat = await fs.lstat(path).catch(() => undefined);
        if (!stat || stat.isSymbolicLink()) { return; }
        if (stat.isDirectory()) {
            for (const entry of await fs.readdir(path)) {
                if (entry !== 'NoduPeripherals') { await walk(`${relative}/${entry}`, depth + 1); }
            }
        } else if (/\.[ch]$/i.test(relative) && stat.size <= 512000 && !relative.endsWith('/nodu_peripherals.h')) {
            files.push({ name: relative, text: (await fs.readFile(path, 'utf8')).replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*/g, '') });
        }
    };
    for (const dir of ['Core', 'Board', 'App']) { await walk(dir, 0); }
    const macros = new Map<string, string>();
    for (const file of files) {
        for (const match of file.text.matchAll(/^\s*#define\s+(\w+)\s+(GPIO[A-H]|GPIO_PIN_\d+|(?:GPIO_PIN_\d+\s*\|\s*)+GPIO_PIN_\d+)\s*$/gm)) { macros.set(match[1], match[2]); }
    }
    const expand = (text: string): string => text.replace(/\b\w+\b/g, word => macros.get(word) ?? word);
    const resources = new Map<string, PeripheralReservation>();
    const add = (resource: string, owner: string): void => { if (!resources.has(resource)) { resources.set(resource, { resource, owner }); } };
    for (const file of files) {
        const text = expand(file.text);
        for (const match of text.matchAll(/\.Instance\s*=\s*((?:USART|UART)\d+|TIM\d+|I2C\d+)\s*;/g)) {
            add(`${match[1].startsWith('TIM') ? 'TIMER' : match[1].startsWith('I2C') ? 'I2C' : 'UART'}:${match[1]}`, file.name);
        }
        for (const match of text.matchAll(/HAL_GPIO_Init\s*\(\s*GPIO([A-H])\s*,\s*&([a-zA-Z_][\w]*)\s*\)/g)) {
            const before = text.slice(0, match.index);
            const assignments = [...before.matchAll(new RegExp(`\\b${match[2]}\\.Pin\\s*=([^;]+);`, 'g'))];
            const expression = assignments.at(-1)?.[1] ?? '';
            for (const pin of expression.matchAll(/GPIO_PIN_(\d+)/g)) { add(`GPIO:P${match[1]}${pin[1]}`, file.name); }
        }
    }
    return [...resources.values()];
}

export function generatePeripheralConfig(components: PeripheralComponent[]): string {
    const pins = components.flatMap(c => c.bus ? [c.scl!, c.sda!] : [c.pin!]);
    const ports = [...new Set(pins.map(pin => pin[1]))].sort();
    const pinValue = (pin?: string): string => pin ? `{ GPIO${pin[1]}, GPIO_PIN_${pin.slice(2)} }` : '{ NULL, 0 }';
    const kind = { ssd1306: 'SSD1306', bh1750: 'BH1750', dht11: 'DHT11', relay: 'RELAY', buzzer: 'BUZZER' };
    const frames = components.filter(c => c.kind === 'ssd1306').map(c => `static uint8_t frame_${c.id}[${c.height! * 16}];`).join('\n');
    const entries = components.map(c => `    { "${c.id}", NODU_${kind[c.kind]}, ${pinValue(c.pin)}, ${pinValue(c.scl)}, ${pinValue(c.sda)}, ${c.address ?? 0}, ${c.height ?? 0}, ${c.activeLow ? 1 : 0}, ${c.buzzerMode === 'passive' ? 1 : 0}, ${c.frequencyHz ?? 2000}, ${c.kind === 'ssd1306' ? `frame_${c.id}` : 'NULL'} }`).join(',\n');
    return `/* SPDX-License-Identifier: MIT\n * Generated from nodu-peripherals.json. Driver ${PERIPHERAL_VERSION}. */\n#include "nodu_peripherals.h"\n\n${frames}\nconst NoduPeripheralConfig nodu_peripherals[] = {\n${entries || '    {0}'}\n};\nconst size_t nodu_peripheral_count = ${components.length};\nvoid Nodu_PeripheralClockEnable(void)\n{\n${ports.map(port => `    __HAL_RCC_GPIO${port}_CLK_ENABLE();`).join('\n')}\n}\n`;
}
