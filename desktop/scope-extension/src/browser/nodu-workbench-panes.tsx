// SPDX-License-Identifier: MIT
import * as React from '@theia/core/shared/react';
import { WorkbenchPaneProps } from '../common/nodu-workbench';
import type { BuildProfile } from '../node/nodu-build-profiles';

function useOperation(): { busy: boolean; error: string; run: (fn: () => Promise<void>) => Promise<void> } {
    const [busy, setBusy] = React.useState(false), [error, setError] = React.useState('');
    const pending = React.useRef(false);
    const run = async (fn: () => Promise<void>): Promise<void> => {
        if (pending.current) return;
        pending.current = true; setBusy(true); setError('');
        try { await fn(); } catch (e) { setError((e as Error).message); }
        finally { pending.current = false; setBusy(false); }
    };
    return { busy, error, run };
}
function ErrorMessage({ text }: { text: string }): React.ReactElement | null {
    return text ? <p className="nodu-workbench-error" role="alert">{text}</p> : null;
}
const lines = (text: string): string[] => text.split(/\r?\n/).map(value => value.trim()).filter(Boolean);
const newProfile = (): BuildProfile => ({ id: 'delivery', name: '交付版', type: 'Release', optimization: 's', defines: [], includes: [], sources: [], exclude: [], printfFloat: false });
interface CompilerVerification { supported?: boolean; compilation: 'passed' | 'unavailable' | 'not-applicable'; targets?: { name: string }[] }
function compilerSummary(keil?: CompilerVerification): string {
    if (!keil || keil.supported === false || keil.compilation === 'not-applicable') return 'GCC 编译通过';
    if (keil.compilation === 'passed') return `GCC 与 ${keil.targets?.map(target => target.name).join('、') || 'Keil'} 实编通过`;
    return 'GCC 编译与 Keil 兼容检查通过，Keil 实编待验证';
}

export function BuildProfilesPane({ call, refresh }: WorkbenchPaneProps): React.ReactElement {
    const [state, setState] = React.useState<{ revision: number; active?: string; profiles: BuildProfile[] }>({ revision: 0, profiles: [] });
    const [profile, setProfile] = React.useState(newProfile);
    const [results, setResults] = React.useState<{ id: string; ok: boolean; error?: string; build?: { keil?: CompilerVerification } }[]>([]);
    const [batchStatus, setBatchStatus] = React.useState('');
    const operation = useOperation();
    const reload = async () => { setState(await call('profiles.list')); };
    React.useEffect(() => { void operation.run(reload); }, []);
    const update = (value: Partial<BuildProfile>) => setProfile(previous => ({ ...previous, ...value }));
    return <section className="nodu-workbench-pane">
        <header><h2>构建配置</h2><p>保存不同交付版本的编译参数，并通过正常构建链路逐项验收。</p></header>
        <div className="nodu-workbench-actions">
            <button disabled={operation.busy} onClick={() => void operation.run(reload)}>刷新</button>
            <button disabled={operation.busy || !state.active} onClick={() => void operation.run(async () => { await call('profiles.activate', { revision: state.revision }); await reload(); await refresh(); })}>停用当前配置</button>
            <button disabled={operation.busy || !state.profiles.length} onClick={() => void operation.run(async () => {
                setBatchStatus('');
                const result = await call<{ results: typeof results; cancelled?: boolean; restored?: boolean; restoreError?: string }>('profiles.batch', { ids: state.profiles.map(p => p.id) });
                setResults(result.results);
                setBatchStatus([result.cancelled ? '本批次已取消' : '本批次已结束', result.restored ? '已恢复之前的配置' : result.restoreError || '请核对当前活动配置'].join('，'));
                await reload(); await refresh();
            })}>批量编译验收</button>
            {operation.busy && <button onClick={() => void call('workbench.cancel')}>停止</button>}
        </div>
        <ErrorMessage text={operation.error}/>
        {state.profiles.some(saved => saved.linkerScript) && <p role="status">旧配置包含链接脚本覆盖。请先停用该配置，再编辑并选择沿用工程布局后保存。</p>}
        {batchStatus && <p role="status">{batchStatus}</p>}
        <table><thead><tr><th>配置</th><th>类型</th><th>状态</th><th>操作</th></tr></thead><tbody>{state.profiles.map(p => <tr key={p.id}>
            <td>{p.name}</td><td>{p.type} · -O{p.optimization}</td><td>{state.active === p.id ? '当前使用' : '已保存'}</td>
            <td><button disabled={operation.busy} onClick={() => setProfile(p)}>编辑</button> <button disabled={operation.busy || state.active === p.id} onClick={() => void operation.run(async () => { await call('profiles.activate', { id: p.id, revision: state.revision }); await reload(); await refresh(); })}>使用</button></td>
        </tr>)}</tbody></table>
        {!state.profiles.length && <p>尚未保存构建配置。</p>}
        <form onSubmit={event => { event.preventDefault(); void operation.run(async () => { await call('profiles.save', { profile, revision: state.revision }); await reload(); }); }}>
            <div className="nodu-workbench-fields">
                <label>配置名称<input value={profile.name} onChange={e => update({ name: e.target.value })}/></label>
                <label>配置 ID<input value={profile.id} onChange={e => update({ id: e.target.value })}/></label>
                <label>构建类型<select value={profile.type} onChange={e => update({ type: e.target.value as BuildProfile['type'] })}><option>Debug</option><option>Release</option></select></label>
                <label>优化等级<select value={profile.optimization} onChange={e => update({ optimization: e.target.value as BuildProfile['optimization'] })}>{['0', 'g', '1', '2', '3', 's'].map(value => <option key={value} value={value}>-O{value}</option>)}</select></label>
                <label>宏定义，每行一项<textarea value={profile.defines.join('\n')} onChange={e => update({ defines: lines(e.target.value) })} placeholder={'PRODUCT_VERSION=2\nENABLE_NETWORK=1'}/></label>
                <label>头文件目录，每行一项<textarea value={profile.includes.join('\n')} onChange={e => update({ includes: lines(e.target.value) })} placeholder="工程内相对路径"/></label>
                <label>额外源码，每行一项<textarea value={profile.sources.join('\n')} onChange={e => update({ sources: lines(e.target.value) })}/></label>
                <label>排除源码，每行一项<textarea value={profile.exclude.join('\n')} onChange={e => update({ exclude: lines(e.target.value) })}/></label>
                {profile.linkerScript && <div><p>旧链接脚本覆盖 {profile.linkerScript}</p><button type="button" disabled={operation.busy || state.active === profile.id} onClick={() => update({ linkerScript: undefined })}>沿用工程布局</button></div>}
                <label className="nodu-workbench-check"><input type="checkbox" checked={profile.printfFloat} onChange={e => update({ printfFloat: e.target.checked })}/>printf 浮点输出</label>
            </div>
            <button type="submit" disabled={operation.busy || state.active === profile.id}>保存配置</button>
        </form>
        {!!results.length && <div role="status"><h3>批量验收结果</h3>{results.map(result => <p key={result.id}>{result.id} · {result.ok ? compilerSummary(result.build?.keil) : '失败'} {result.error}</p>)}</div>}
    </section>;
}

export function DeliveryPane({ project, call, reveal }: WorkbenchPaneProps): React.ReactElement {
    const [destination, setDestination] = React.useState(project.path + '-delivery');
    const [result, setResult] = React.useState<{ path: string; report: { files: unknown[]; buildLog: string; createdAt: string; keil?: CompilerVerification } }>();
    const operation = useOperation();
    return <section className="nodu-workbench-pane"><header><h2>工程交付</h2><p>复制源码和依赖，在独立目录重新编译，通过后生成固件、编译报告和文件校验清单。</p></header>
        <form onSubmit={e => { e.preventDefault(); void operation.run(async () => { setResult(undefined); setResult(await call('delivery.export', { destination })); }); }}>
            <label>交付目录<input value={destination} onChange={e => setDestination(e.target.value)}/></label>
            <div className="nodu-workbench-actions"><button disabled={operation.busy}>生成并验收交付包</button>{operation.busy && <button type="button" onClick={() => void call('workbench.cancel')}>停止</button>}</div>
        </form><ErrorMessage text={operation.error}/>
        {result && <div role="status"><h3>独立编译验收通过</h3><p>{result.path}</p><p>已收集 {result.report.files.length} 个文件 · {new Date(result.report.createdAt).toLocaleString()}</p>
            <p>{compilerSummary(result.report.keil)}</p>
            <button onClick={() => void reveal(result.path + '/交付说明.md')}>查看交付说明</button> <button onClick={() => void reveal(result.path + '/Nodu-Delivery.json')}>查看验收报告</button>
            <details><summary>编译日志</summary><pre>{result.report.buildLog}</pre></details></div>}
    </section>;
}

interface ToolkitEntry { id: string; root: string; version?: string; bytes?: number; error?: string; digest?: string }
export function ToolkitsPane({ call, refresh }: WorkbenchPaneProps): React.ReactElement {
    const [state, setState] = React.useState<{ entries: ToolkitEntry[]; selection?: { digest: string; history: string[] } }>({ entries: [] });
    const [source, setSource] = React.useState(''), [sha256, setSha] = React.useState(''), [message, setMessage] = React.useState('');
    const operation = useOperation();
    const reload = async () => setState(await call('toolkits.list'));
    React.useEffect(() => { void operation.run(reload); }, []);
    const check = async (entry: ToolkitEntry) => {
        const report = await call<{ damaged: string[] }>('toolkits.check', { id: entry.id });
        setMessage(report.damaged.length ? `发现 ${report.damaged.length} 个缺失或损坏文件\n${report.damaged.slice(0, 30).join('\n')}` : `${entry.version} 完整性检查通过`);
    };
    return <section className="nodu-workbench-pane"><header><h2>工具包管理</h2><p>按摘要保存编译器与 SDK，工程选择固定版本。下载支持发布方的 HTTPS 清单和相邻文件，也可从本地工具包目录安装。</p></header>
        <div className="nodu-workbench-actions"><button disabled={operation.busy} onClick={() => void operation.run(reload)}>刷新</button>
            <button disabled={operation.busy || !state.selection?.history.length} onClick={() => void operation.run(async () => { await call('toolkits.rollback'); await reload(); await refresh(); })}>回退上一版本</button>
            {operation.busy && <button onClick={() => void call('workbench.cancel')}>停止</button>}</div>
        <ErrorMessage text={operation.error}/><p role="status" className="nodu-workbench-message">{message}</p>
        <table><thead><tr><th>工具包</th><th>大小</th><th>状态</th><th>操作</th></tr></thead><tbody>{state.entries.map(entry => <tr key={entry.id}>
            <td title={entry.root}>{entry.version || entry.id}{entry.id === 'builtin' && ' · 随程序提供'}</td><td>{entry.bytes === undefined ? '—' : `${Math.round(entry.bytes / 1024 ** 2)} MiB`}</td>
            <td>{entry.error || ((state.selection?.digest || 'builtin') === entry.id ? '当前工程使用' : '可用')}</td>
            <td><button disabled={operation.busy} onClick={() => void operation.run(() => check(entry))}>检查</button> <button disabled={operation.busy || !!entry.error} onClick={() => void operation.run(async () => { await call('toolkits.select', { id: entry.id }); await reload(); await refresh(); })}>使用</button>
                <button disabled={operation.busy || !source} onClick={() => void operation.run(async () => { await call('toolkits.repair', { id: entry.id, source, sha256: sha256 || undefined }); setMessage('修复并校验完成'); await reload(); await refresh(); })}>从下方来源修复</button></td>
        </tr>)}</tbody></table>
        <form onSubmit={e => { e.preventDefault(); void operation.run(async () => { await call('toolkits.install', { source, sha256: sha256 || undefined }); setMessage('安装并校验完成'); await reload(); }); }}>
            <label>安装或修复来源<input value={source} onChange={e => setSource(e.target.value)} placeholder="本地绝对目录，或 https://…/toolkit.json"/></label>
            <label>清单 SHA-256<input value={sha256} onChange={e => setSha(e.target.value.trim())} placeholder="HTTPS 下载时填写发布方提供的摘要"/></label>
            <button disabled={operation.busy || !source}>安装独立工具包</button>
        </form>
    </section>;
}

interface Observation { active: boolean; id?: string; port?: string; startedAt?: number; bundle?: string; error?: string; samples: { time: number; values: Record<string, number> }[]; series: { name: string; latest: number | null; min: number | null; max: number | null; count: number; abnormal: number; timedOut: boolean }[] }
export function TelemetryPane({ call, explain, reveal }: WorkbenchPaneProps): React.ReactElement {
    const [state, setState] = React.useState<Observation>({ active: false, samples: [], series: [] });
    const [limits, setLimits] = React.useState('{}'), [field, setField] = React.useState('');
    const operation = useOperation();
    React.useEffect(() => {
        let disposed = false, pending = false;
        const refresh = async () => {
            if (pending) return; pending = true;
            try { const value = await call<Observation>('telemetry.status'); if (!disposed) setState(value); } catch { /* The next explicit action displays a service error. */ }
            finally { pending = false; }
        };
        void refresh(); const timer = setInterval(() => void refresh(), 1000);
        return () => { disposed = true; clearInterval(timer); };
    }, []);
    const selected = state.series.some(series => series.name === field) ? field : state.series[0]?.name;
    const points = state.samples.filter(sample => selected in sample.values).slice(-300);
    const values = points.map(point => point.values[selected]), min = Math.min(...values), max = Math.max(...values);
    const plot = points.map((point, index) => `${20 + index / Math.max(1, points.length - 1) * 760},${180 - (point.values[selected] - min) / (max - min || 1) * 150}`).join(' ');
    return <section className="nodu-workbench-pane"><header><h2>运行观测</h2><p>从当前串口会话采集数值，支持 JSON 行和 temperature=25.3 格式。采集记录保留端口、时间及关联构建。</p></header>
        <label>阈值与超时配置<textarea value={limits} onChange={e => setLimits(e.target.value)} placeholder={'{"temperature":{"min":0,"max":50,"timeoutMs":5000}}'}/></label>
        <div className="nodu-workbench-actions"><button disabled={operation.busy || state.active} onClick={() => void operation.run(async () => setState(await call('telemetry.start', { limits: JSON.parse(limits) })))}>开始采集</button>
            <button disabled={operation.busy || !state.active} onClick={() => void operation.run(async () => setState(await call('telemetry.stop')))}>结束采集</button>
            <button disabled={operation.busy || !state.samples.length} onClick={() => void operation.run(async () => { const result = await call<{ path: string }>('telemetry.export'); await reveal(result.path); })}>保存运行报告</button>
            <button disabled={!state.samples.length} onClick={() => void explain('请根据以下串口数值观测分析异常。关联构建尚需与实板固件核对。\n' + JSON.stringify({ ...state, samples: state.samples.slice(-20) }, null, 2))}>交给 AI 分析</button></div>
        <ErrorMessage text={operation.error || state.error || ''}/><p role="status">{state.active ? '正在采集' : '采集已停止'} · {state.port || '未选择串口'} · {state.samples.length} 条样本</p>
        {!!state.series.length && <><label>曲线字段<select value={selected} onChange={e => setField(e.target.value)}>{state.series.map(series => <option key={series.name}>{series.name}</option>)}</select></label>
            <svg className="nodu-workbench-plot" viewBox="0 0 800 210" role="img" aria-label={`${selected} 最近 ${points.length} 个样本曲线`}><path d="M20 20V180H780" fill="none" stroke="currentColor" opacity="0.3"/><polyline points={plot} fill="none" stroke="var(--theia-focusBorder)" strokeWidth="2"/><text x="20" y="205" fill="currentColor">{selected} · {Number.isFinite(min) ? min : '—'} ～ {Number.isFinite(max) ? max : '—'}</text></svg></>}
        <table><thead><tr><th>字段</th><th>最新值</th><th>范围</th><th>异常次数</th><th>状态</th></tr></thead><tbody>{state.series.map(series => <tr key={series.name}><td>{series.name}</td><td>{series.latest ?? '—'}</td><td>{series.min ?? '—'} ～ {series.max ?? '—'}</td><td>{series.abnormal}</td><td>{series.timedOut ? '数据超时' : series.count ? '有近期数据' : '等待首个样本'}</td></tr>)}</tbody></table>
    </section>;
}
