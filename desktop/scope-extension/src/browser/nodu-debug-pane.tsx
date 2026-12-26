// SPDX-License-Identifier: MIT
import * as React from '@theia/core/shared/react';
import type { NoduSourceDebug } from './nodu-source-debug';
import { WorkbenchPaneProps } from '../common/nodu-workbench';

interface Frame { level?: string; addr?: string; func?: string; file?: string; fullname?: string; line?: string }
interface Variable { name: string; value?: string; type?: string }
interface Watch { expression: string; value?: string; error?: string }
interface Peripheral { name: string; description: string }
interface Register { name: string; address: number; value?: number; error?: string; skipped?: string; decoded?: { name: string; value: number; description: string }[] }
interface Fault { capturedAt: string; explanations: string[]; core: Record<string, number>; stacked?: Record<string, number>; location?: { file: string; line: number; func: string }; cfsr: number; hfsr: number; mmfar: number | null; bfar: number | null; stackAvailable: boolean }
const hex = (value: number): string => `0x${value.toString(16).padStart(8, '0')}`;
const labels: Record<string, string> = { closed: '未连接', starting: '正在连接与核对固件', running: '运行中', stopped: '已暂停', error: '连接失败' };

/** `releaseObservation` closes live observation and RTT, which hold the ST-LINK without halting. */
export function DebugPane({ project, source, reveal, explain, releaseObservation }: WorkbenchPaneProps & { source: NoduSourceDebug; releaseObservation?: () => Promise<void> }): React.ReactElement {
    const [, redraw] = React.useReducer(n => n + 1, 0);
    const { state, call } = source;
    const [error, setError] = React.useState('');
    const [observing, setObserving] = React.useState(false);
    const [busy, setBusy] = React.useState(false);
    const [probe, setProbe] = React.useState('');
    const [breakFile, setBreakFile] = React.useState('Core/Src/main.c');
    const [breakLine, setBreakLine] = React.useState('1');
    const [condition, setCondition] = React.useState('');
    const [frames, setFrames] = React.useState<Frame[]>([]);
    const [frame, setFrame] = React.useState(0);
    const [variables, setVariables] = React.useState<Variable[]>([]);
    const [expression, setExpression] = React.useState('');
    const [watches, setWatches] = React.useState<Watch[]>([]);
    const [address, setAddress] = React.useState('0x20000000');
    const [count, setCount] = React.useState('64');
    const [memory, setMemory] = React.useState<{ address: number; data: string }>();
    const [svdPath, setSvdPath] = React.useState('');
    const [peripherals, setPeripherals] = React.useState<Peripheral[]>([]);
    const [peripheral, setPeripheral] = React.useState(project.chip.id === 'STM32F103C8Tx' ? 'GPIOC' : 'GPIOA');
    const [registers, setRegisters] = React.useState<Register[]>([]);
    const [fault, setFault] = React.useState<Fault>();
    const belongs = ['closed', 'error'].includes(state.state) || !state.path || state.path === project.path;
    const stopped = belongs && state.state === 'stopped' && !!state.verified;
    const connected = belongs && ['running', 'stopped'].includes(state.state);

    React.useEffect(() => {
        const listener = source.onDidChange(() => redraw());
        void source.refresh();
        return () => listener.dispose();
    }, [source, project.path]);

    const run = async (action: () => Promise<void>): Promise<void> => {
        setBusy(true); setError(''); setObserving(false);
        try { await action(); } catch (reason) {
            setError((reason as Error).message);
            setObserving((reason as { code?: string }).code === 'observeBusy');
        } finally { setBusy(false); }
    };
    const connect = (): Promise<void> => source.control('debug.start', probe);
    const refresh = async (selected = frame): Promise<void> => {
        const snapshot = source.state;
        const stack = await call<Frame[]>('debug.stack');
        const locals = await call<Variable[]>('debug.locals', { frame: selected });
        const next: Watch[] = [];
        for (const item of watches) {
            try { next.push(await call<Watch>('debug.watch', { expression: item.expression })); }
            catch (reason) { next.push({ expression: item.expression, error: (reason as Error).message }); }
        }
        if (snapshot !== source.state) return;
        setFrames(stack); setVariables(locals); setWatches(next);
    };
    React.useEffect(() => {
        setFrame(0); setFrames([]); setVariables([]); setRegisters([]); setMemory(undefined); setFault(undefined);
        if (!stopped) { setWatches(previous => previous.map(({ expression }) => ({ expression }))); return; }
        let current = true;
        void Promise.all([refresh(0), call<Peripheral[]>('debug.peripherals')])
            .then(async ([, values]) => {
                if (!current) return;
                setPeripherals(values);
                if (values.some(p => p.name === peripheral) && /^(?:GPIO[ABC]|RCC|EXTI|AFIO)$/.test(peripheral) && !svdPath) {
                    const registers = await call<Register[]>('debug.registers', { peripheral });
                    if (current) setRegisters(registers);
                }
            })
            .catch(reason => { if (current) setError(reason.message); });
        return () => { current = false; };
    }, [stopped, state.pauseId, state.sessionId]);
    const control = (action: string): void => { void run(() => source.control(action)); };
    const showFrame = (item: Frame): void => { if (item.fullname || item.file) void reveal(item.fullname || item.file!, Number(item.line) || 1); };
    return <section className="nodu-workbench-pane nodu-debug-pane">
        <h2>实板在线调试</h2>
        <p>连接后暂停目标并核对当前固件，结束调试后恢复运行。工具包与符号文件来自当前工程。</p>
        <p role="status"><strong>{labels[state.state] || state.state}</strong> {state.reason} {state.bundle && <small>固件 {state.bundle.slice(0, 12)}</small>} {state.receipt && <small>构建 {state.receipt.buildId.slice(0, 8)} · 暂停 {state.pauseId}</small>}</p>
        {!belongs && <p role="alert">另一工程正在调试。请先切换到该工程结束会话。</p>}
        {connected && project.buildStale && <p role="alert">源码已改变，当前调试使用连接时的固件符号。重新构建和烧写后再核对源码位置。</p>}
        {(error || state.error) && <p role="alert" className="nodu-workbench-error">{error || state.error}
            {state.error?.includes('实板固件') && <button disabled={busy} onClick={() => void run(() => source.flashCurrent())}>确认通过正常流程烧写当前固件</button>}
            {observing && releaseObservation && <> <button disabled={busy} onClick={() => void run(async () => { await releaseObservation(); await connect(); })}>关闭观测后连接</button></>}</p>}
        <div className="nodu-workbench-actions">
            <label>ST-LINK 标识<input aria-label="ST-LINK 标识" value={probe} placeholder="仅连接一个探针时可留空" onChange={event => setProbe(event.target.value)} /></label>
            <button disabled={busy || !belongs || !['closed', 'error'].includes(state.state)} onClick={() => void run(connect)}>连接并暂停</button>
            <button disabled={!belongs || state.state === 'closed'} onClick={() => control('debug.stop')}>结束调试</button>
            <button disabled={busy || !connected || state.state !== 'running'} onClick={() => control('debug.pause')}>暂停</button>
            <button disabled={busy || !stopped} onClick={() => control('debug.continue')}>继续</button>
            <button disabled={busy || !stopped} onClick={() => control('debug.stepOver')}>单步越过</button>
            <button disabled={busy || !stopped} onClick={() => control('debug.stepIn')}>单步进入</button>
            <button disabled={busy || !stopped} onClick={() => control('debug.stepOut')}>跳出</button>
            <button disabled={busy || !stopped} onClick={() => void run(refresh)}>刷新现场</button>
        </div>
        {state.frame && <button onClick={() => showFrame(state.frame!)}>{state.frame.func || state.frame.addr} · {state.frame.file}:{state.frame.line}</button>}
        <h3>断点</h3><p>点击编辑器行号栏或按 F9 设断点。F5 连接或继续，F10 越过，F11 进入，Shift+F11 跳出，Shift+F5 结束。运行时的修改在下次暂停时生效。</p>
        <div className="nodu-workbench-actions">
            <label>文件<input aria-label="断点文件" value={breakFile} onChange={event => setBreakFile(event.target.value)} /></label>
            <label>行<input aria-label="断点行" type="number" min="1" value={breakLine} onChange={event => setBreakLine(event.target.value)} /></label>
            <label>条件<input aria-label="断点条件" placeholder="可选只读表达式" value={condition} onChange={event => setCondition(event.target.value)} /></label>
            <button disabled={busy} onClick={() => void run(async () => source.add(breakFile, Number(breakLine), condition))}>添加硬件断点</button>
        </div>
        <ul>{source.points.map(({ bp, id, file, raw, status, enabled }) => <li key={id}>
            <input type="checkbox" aria-label="启用断点" checked={bp.origin.enabled} onChange={e => bp.setEnabled(e.target.checked)} />
            <button onClick={() => void reveal(file, raw.line)}>{file}:{raw.line}</button> {raw.condition && '条件 ' + raw.condition}
            {' · '}{!enabled ? '已禁用' : status?.verified ? '已设置在第 ' + status.actualLine + ' 行' : status?.message || (connected ? '待同步' : '待连接')}
            <button onClick={() => source.remove(id)}>删除</button></li>)}</ul>
        <h3>调用栈与局部变量</h3>
        <ol>{frames.map(item => <li key={item.level}><button disabled={busy || !stopped} onClick={() => void run(async () => { setFrame(Number(item.level) || 0); setVariables(await call<Variable[]>('debug.locals', { frame: Number(item.level) || 0 })); showFrame(item); })}>{item.func || item.addr} · {item.file}:{item.line}</button></li>)}</ol>
        <table><thead><tr><th>变量</th><th>类型</th><th>值</th></tr></thead><tbody>{variables.map(item => <tr key={item.name}><td>{item.name}</td><td>{item.type}</td><td>{item.value ?? '展开值不可用'}</td></tr>)}</tbody></table>
        <h3>Watch</h3>
        <div className="nodu-workbench-actions"><label>表达式<input aria-label="Watch 表达式" value={expression} onChange={event => setExpression(event.target.value)} /></label>
            <button disabled={busy || !stopped || !expression.trim()} onClick={() => void run(async () => { const item = await call<Watch>('debug.watch', { expression }); setWatches(previous => [...previous.filter(row => row.expression !== expression), item]); setExpression(''); })}>监视</button></div>
        <ul>{watches.map(item => <li key={item.expression}><code>{item.expression}</code> = {item.error || item.value} <button onClick={() => setWatches(watches.filter(row => row !== item))}>移除</button></li>)}</ul>
        <h3>内存</h3>
        <div className="nodu-workbench-actions"><label>地址<input aria-label="内存地址" value={address} onChange={event => setAddress(event.target.value)} /></label><label>字节数<input aria-label="内存字节数" type="number" min="1" max="1024" value={count} onChange={event => setCount(event.target.value)} /></label>
            <button disabled={busy || !stopped} onClick={() => void run(async () => setMemory(await call('debug.memory', { address, count: Number(count) })))}>读取内存</button></div>
        {memory && <pre>{Array.from({ length: Math.ceil(memory.data.length / 32) }, (_, row) => `${hex(memory.address + row * 16)}  ${memory.data.slice(row * 32, row * 32 + 32).match(/../g)?.join(' ')}`).join('\n')}</pre>}
        <h3>外设寄存器</h3>
        <div className="nodu-workbench-actions"><label>SVD 文件<input aria-label="SVD 文件" value={svdPath} placeholder="留空使用芯片基础寄存器" onChange={event => setSvdPath(event.target.value)} /></label><button disabled={busy || !connected} onClick={() => void run(async () => { const values = await call<Peripheral[]>('debug.peripherals', { svdPath: svdPath || undefined }); setPeripherals(values); setPeripheral(values[0]?.name || ''); })}>加载寄存器定义</button>
            <label>外设<select aria-label="外设" value={peripheral} onChange={event => setPeripheral(event.target.value)}>{peripherals.map(item => <option key={item.name} value={item.name}>{item.name}</option>)}</select></label><button disabled={busy || !stopped || !peripheral} onClick={() => void run(async () => setRegisters(await call<Register[]>('debug.registers', { peripheral })))}>读取寄存器</button></div>
        <table><thead><tr><th>寄存器</th><th>地址</th><th>值与位域</th></tr></thead><tbody>{registers.map(item => <tr key={item.name}><td>{item.name}</td><td>{hex(item.address)}</td><td>{item.skipped || item.error || (item.value !== undefined ? hex(item.value) : '')}{item.decoded?.length ? <details><summary>位域</summary>{item.decoded.map(field => <div key={field.name}>{field.name} = {field.value}</div>)}</details> : null}</td></tr>)}</tbody></table>
        <h3>HardFault 现场</h3>
        <button disabled={busy || !stopped} onClick={() => void run(async () => setFault(await call<Fault>('debug.fault')))}>捕获故障寄存器</button>
        {fault && <div><p>{fault.capturedAt} · CFSR {hex(fault.cfsr)} · HFSR {hex(fault.hfsr)}</p><ul>{fault.explanations.map(item => <li key={item}>{item}</li>)}</ul><p>{fault.stackAvailable ? '已捕获异常入栈现场' : '当前现场未包含可恢复的异常入栈帧'}</p><pre>{Object.entries(fault.stacked || fault.core).map(([name, value]) => `${name} ${hex(value)}`).join('\n')}</pre>{fault.location && <button onClick={() => void reveal(fault.location!.file, fault.location!.line)}>定位 {fault.location.func} · {fault.location.file}:{fault.location.line}</button>} <button onClick={() => void explain(JSON.stringify(fault, null, 2))}>用 AI 分析此现场</button></div>}
    </section>;
}
