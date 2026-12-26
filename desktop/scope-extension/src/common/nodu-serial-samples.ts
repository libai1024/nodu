// SPDX-License-Identifier: MIT
import type { LogLine } from './nodu-monitor-log';

export interface Sample { at?: number; segment: number; values: Map<string, number> }

/** Keep gaps at disconnects and never interpret local echo or device events as samples. */
export function serialSamples(lines: LogLine[]) {
    const rows: Sample[] = [], channels = new Set<string>();
    let segment = 0;
    for (const line of lines.slice(-1200)) {
        if (line.kind !== 'data') { if (line.kind !== 'sent') segment++; continue; }
        const values = new Map<string, number>();
        for (const m of line.text.slice(0, 4096).matchAll(/(?:^|[\s,;])([a-zA-Z_\u4e00-\u9fff][\w.\u4e00-\u9fff-]{0,31})\s*[:=]\s*([-+]?(?:\d+\.?\d*|\.\d+)(?:e[-+]?\d+)?)(?=$|[\s,;])/gi)) {
            if (channels.size >= 12 && !channels.has(m[1])) continue;
            if (Number.isFinite(Number(m[2]))) { channels.add(m[1]); values.set(m[1], Number(m[2])); }
        }
        if (values.size) rows.push({ at: line.at, segment, values });
    }
    return { rows, names: [...channels] };
}
export function serialCsv({ rows, names }: ReturnType<typeof serialSamples>): string {
    return [['time_ms', 'segment', ...names], ...rows.map(row => [row.at, row.segment, ...names.map(name => row.values.get(name))])]
        .map(line => line.join(',')).join('\r\n') + '\r\n';
}

/** Only the latest consecutive lines of a live serial connection count as runtime evidence. */
export function espRuntime(lines: LogLine[], after: number, expected: string) {
    let memory: { flash: number; psram: number; heap: number; uptime: number } | undefined;
    for (let i = lines.length - 1; i >= Math.max(0, lines.length - 100); i--) {
        const line = lines[i];
        if (!line.at || line.at <= after || line.kind !== 'data') break;
        const values = /^flash=(\d+) psram=(\d+) heap=(\d+) uptime=(\d+)$/.exec(line.text.trim());
        if (values) memory = { flash: Number(values[1]), psram: Number(values[2]), heap: Number(values[3]), uptime: Number(values[4]) };
        const sha = /^ELF file SHA256:\s*([a-f0-9]{64})$/i.exec(line.text.trim());
        if (sha) return { matches: sha[1].toLowerCase() === expected, memory };
    }
    return undefined;
}
