// SPDX-License-Identifier: MIT
import * as React from '@theia/core/shared/react';
import type { MonitorSnapshot } from '../common/nodu-monitor-log';
import type { CrashReport } from '../common/nodu-records';
import { serialCsv, serialSamples } from '../common/nodu-serial-samples';
import type { NoduArduinoModel } from './nodu-arduino-model';

interface Props {
    snapshot: MonitorSnapshot;
    model: NoduArduinoModel;
    mode: 'plot' | 'crash';
    save(text: string): Promise<void>;
    reveal(file: string, line: number): Promise<void>;
}
export function EspInspector({ snapshot, model, mode, save, reveal }: Props): React.ReactElement {
    const current = () => [...snapshot.lines.filter(row => row.kind === 'data').map(row => row.text), snapshot.partial].join('\n').slice(-131072);
    const [log, setLog] = React.useState(current);
    const [result, setResult] = React.useState<CrashReport>();
    const [error, setError] = React.useState('');
    const [busy, setBusy] = React.useState(false);
    const [hidden, setHidden] = React.useState<string[]>([]);
    const run = async (fn: () => Promise<void>) => {
        setBusy(true); setError('');
        try { await fn(); } catch (e) { setError((e as Error).message); } finally { setBusy(false); }
    };
    const change = (text: string) => { setError(''); setResult(undefined); setLog(text); };
    if (mode === 'crash') return <section className="nodu-esp-inspector">
        <div><button disabled={busy} onClick={() => change(current())}>取当前串口日志</button>
            <button disabled={busy || !log.trim()} onClick={() => void run(async () => {
                setResult(undefined); setResult(await model.service.decodeCrash(model.path, log));
            })}>核对 ELF 并定位</button> 保留一次崩溃的 ELF file SHA256 与 MEPC / RA 或 Backtrace。</div>
        <textarea aria-label="崩溃日志" value={log} disabled={busy} maxLength={131072} rows={4} onChange={e => change(e.target.value)}/>
        {error && <p role="alert">{error}</p>}
        {result && <div>构建 {result.receipt.buildId.slice(0, 8)} · {result.receipt.target}
            {result.sourceChanged && <strong>　源码已变化，仅显示原固件位置，已禁用跳转。</strong>}
            {result.locations.map((row, i) => <div key={i}><button disabled={result.sourceChanged || model.embedded.hasUnsavedSources(model.path)}
                onClick={() => void run(() => reveal(row.file, row.line))}>{row.role}　{row.address}　{row.func}　{row.file.slice(model.path.length + 1)}:{row.line}</button></div>)}</div>}
    </section>;
    const data = serialSamples(snapshot.lines);
    return <section className="nodu-esp-inspector">
        <button disabled={busy || !data.rows.length} onClick={() => void run(() => save(serialCsv(data)))}>导出 CSV</button>
        {!data.rows.length ? ' 请发送温度=23.8 或 value:123，每行一组。' : ' 按采样顺序显示，各通道独立缩放。'}
        {error && <p role="alert">{error}</p>}
        {data.names.map((name, index) => {
            const values = data.rows.map(r => r.values.get(name)).filter((v): v is number => v !== undefined);
            const lo = Math.min(...values), hi = Math.max(...values), color = 'hsl(' + ((index * 137 + 185) % 360) + ' 68% 54%)';
            let segment = -1, d = '';
            data.rows.forEach((row, i) => {
                const value = row.values.get(name);
                if (value === undefined) return;
                const y = hi === lo ? 50 : 95 - 90 * (value - lo) / (hi - lo);
                d += (segment === row.segment ? 'L' : 'M') + (1000 * i / Math.max(1, data.rows.length - 1)).toFixed(2) + ' ' + y.toFixed(2);
                segment = row.segment;
            });
            return <div key={name}>
                <label><input type="checkbox" checked={!hidden.includes(name)} onChange={e => setHidden(e.target.checked ? hidden.filter(n => n !== name) : [...hidden, name])}/>
                    {name}　{values.at(-1)}　范围 {lo} ~ {hi}</label>
                {!hidden.includes(name) && <svg viewBox="0 0 1000 100" preserveAspectRatio="none" role="img" aria-label={name}>
                    <path d={d} stroke={color} fill="none" strokeWidth="1.5" vectorEffect="non-scaling-stroke"/></svg>}
            </div>;
        })}
    </section>;
}
