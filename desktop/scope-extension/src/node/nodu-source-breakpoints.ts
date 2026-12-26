// SPDX-License-Identifier: MIT
import { promises as fs } from 'node:fs';
import { isAbsolute, relative, resolve, sep } from 'node:path';
import type { SourcePoint, PointStatus } from '../common/nodu-records';
import { MiProcess, miQuote } from './nodu-debug-mi';

/** Keep ownership of MI numbers per file. An empty replacement removes the last editor breakpoint. */
export class SourceBreakpoints {
    private readonly installed = new Map<string, Map<string, { key: string; status: PointStatus }>>();
    async replace(gdb: MiProcess, root: string, file: string, points: SourcePoint[], expression: (text: string) => string): Promise<PointStatus[]> {
        if (!Array.isArray(points) || points.length > 256 || points.some(p => !p || typeof p.id !== 'string' || !Number.isInteger(p.line) || p.line < 1 || p.line > 10000000)
            || new Set(points.map(p => p.id)).size !== points.length) throw new Error('断点列表无效。');
        const path = resolve(root, file), realRoot = await fs.realpath(root);
        const inside = (path: string, base = root): boolean => {
            const name = relative(base, path);
            return !isAbsolute(name) && name !== '..' && !name.startsWith('..' + sep);
        };
        if (!inside(path)) throw new Error('断点必须位于当前工程。');
        const existing = this.installed.get(path) || new Map<string, { key: string; status: PointStatus }>();
        this.installed.set(path, existing);
        const desired = new Map(points.map(p => [p.id, JSON.stringify(p)]));
        for (const [id, previous] of existing) {
            if (previous.key === desired.get(id)) continue;
            await gdb.command('-break-delete ' + previous.status.number);
            existing.delete(id);
        }
        const results: PointStatus[] = [];
        for (const point of points) {
            const previous = existing.get(point.id);
            if (previous) { results.push(previous.status); continue; }
            try {
                if (point.logMessage || point.hitCondition) throw new Error('只支持普通断点和只读条件断点。');
                if (!inside(await fs.realpath(path), realRoot) || !(await fs.stat(path)).isFile()) throw new Error('未找到工程内的源码。');
                const condition = point.condition ? '-c ' + miQuote(expression(point.condition)) + ' ' : '';
                const result = await gdb.command('-break-insert -h ' + condition + miQuote(path + ':' + point.line));
                const bkpt = result.results.bkpt;
                if (!bkpt || typeof bkpt !== 'object' || Array.isArray(bkpt) || !/^\d+$/.test(String(bkpt.number))) throw new Error('GDB 未确认断点。');
                const number = String(bkpt.number);
                if (bkpt.pending || bkpt.addr === '<PENDING>') {
                    await gdb.command('-break-delete ' + number);
                    throw new Error('没有可执行代码。请检查行号和优化级别。');
                }
                const status = { id: point.id, verified: true, number, actualLine: Number(bkpt.line) || point.line };
                existing.set(point.id, { key: desired.get(point.id)!, status });
                results.push(status);
            } catch (error) { results.push({ id: point.id, verified: false, message: (error as Error).message }); }
        }
        return results;
    }
}
