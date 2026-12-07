// SPDX-License-Identifier: MIT
export const PERIPHERAL_VERSION = '1.0.0';
export const PERIPHERAL_CATALOG = [
    { kind: 'ssd1306', name: 'SSD1306 OLED', description: '128×64 / 128×32，软件 I²C，图案与像素显示' },
    { kind: 'dht11', name: 'DHT11 温湿度', description: '单总线，校验和与响应超时' },
    { kind: 'bh1750', name: 'BH1750 光照', description: '软件 I²C，单次高分辨率采样' },
    { kind: 'relay', name: '继电器模块', description: '可选高/低有效，200 ms 单次动作' },
    { kind: 'buzzer', name: '蜂鸣器模块', description: '有源 / 无源，200 ms 提示音' },
] as const;
export type PeripheralKind = typeof PERIPHERAL_CATALOG[number]['kind'];
export interface PeripheralComponent {
    id: string;
    kind: PeripheralKind;
    version: string;
    pin?: string;
    bus?: string;
    scl?: string;
    sda?: string;
    address?: number;
    height?: 32 | 64;
    activeLow?: boolean;
    buzzerMode?: 'active' | 'passive';
    frequencyHz?: number;
    power: '3.3V' | '5V';
    signal3v3: boolean;
}
export interface PeripheralReservation { resource: string; owner: string }
export interface PeripheralWiring {
    schema: 1;
    components: PeripheralComponent[];
    reservations: PeripheralReservation[];
}
export interface PeripheralIssue { component?: string; message: string }
export interface PeripheralStatus {
    wiring: PeripheralWiring;
    revision: string;
    catalog: typeof PERIPHERAL_CATALOG;
    detected: PeripheralReservation[];
    modifiedFiles: string[];
    integrated: boolean;
}
export interface PeripheralPreview {
    token: string;
    errors: PeripheralIssue[];
    warnings: PeripheralIssue[];
    resources: PeripheralReservation[];
    files: { path: string; before: string; after: string }[];
}
export interface PeripheralTestProject {
    path: string;
    component: string;
    build: unknown;
    baud: number;
    maxDurationMs: number;
}
export function newPeripheral(kind: PeripheralKind, count: number): PeripheralComponent {
    const base = { id: `${kind}_${count}`, kind, version: PERIPHERAL_VERSION, power: '3.3V' as const, signal3v3: true };
    if (kind === 'ssd1306' || kind === 'bh1750') {
        return { ...base, bus: 'sensor_bus', scl: 'PB6', sda: 'PB7', address: kind === 'ssd1306' ? 0x3c : 0x23, height: 64 };
    }
    return { ...base, pin: kind === 'dht11' ? 'PB8' : kind === 'relay' ? 'PB9' : 'PB0', activeLow: kind === 'relay', buzzerMode: 'active', frequencyHz: 2000 };
}
