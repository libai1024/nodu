// SPDX-License-Identifier: MIT
import * as React from '@theia/core/shared/react';
import { WorkbenchPaneProps } from '../common/nodu-workbench';
import { newPeripheral, PERIPHERAL_CATALOG, PERIPHERAL_VERSION, PeripheralComponent, PeripheralKind, PeripheralPreview, PeripheralStatus, PeripheralTestProject, PeripheralWiring } from '../common/nodu-peripheral';

export function PeripheralsPane(props: WorkbenchPaneProps): React.ReactElement {
    const [status, setStatus] = React.useState<PeripheralStatus>();
    const [wiring, setWiring] = React.useState<PeripheralWiring>({ schema: 1, components: [], reservations: [] });
    const [reservations, setReservations] = React.useState('');
    const [kind, setKind] = React.useState<PeripheralKind>('ssd1306');
    const [preview, setPreview] = React.useState<PeripheralPreview>();
    const [test, setTest] = React.useState<PeripheralTestProject>();
    const [busy, setBusy] = React.useState('');
    const [error, setError] = React.useState('');
    const [notice, setNotice] = React.useState('');
    const request = async (label: string, task: () => Promise<void>): Promise<void> => {
        if (busy) { return; }
        setBusy(label); setError(''); setNotice('');
        try { await task(); } catch (e) { setError(e instanceof Error ? e.message : String(e)); }
        finally { setBusy(''); }
    };
    const accept = (next: PeripheralStatus): void => {
        setStatus(next); setWiring(next.wiring);
        setReservations(next.wiring.reservations.map(r => `${r.resource} ${r.owner}`).join('\n'));
        setPreview(undefined);
    };
    React.useEffect(() => {
        let current = true;
        setBusy('读取接线'); setError(''); setTest(undefined); setPreview(undefined);
        void props.call<PeripheralStatus>('peripherals.status').then(next => { if (current) { accept(next); } })
            .catch(e => { if (current) { setError(e instanceof Error ? e.message : String(e)); } })
            .finally(() => { if (current) { setBusy(''); } });
        return () => { current = false; };
    }, [props.project.path]);
    const change = (index: number, patch: Partial<PeripheralComponent>): void => {
        setWiring(current => ({ ...current, components: current.components.map((c, i) => i === index ? { ...c, ...patch } : c) }));
        setPreview(undefined); setTest(undefined);
    };
    const currentWiring = (): PeripheralWiring => ({ ...wiring, reservations: reservations.split('\n').filter(line => line.trim()).map(line => {
        const match = /^(\S+)\s+(.+)$/.exec(line.trim());
        if (!match) { throw new Error('每行填写资源及用途，例如 TIMER:TIM2 电机 PWM。'); }
        return { resource: match[1].toUpperCase(), owner: match[2] };
    }) });
    const saved = !!status && JSON.stringify(wiring.components) === JSON.stringify(status.wiring.components)
        && reservations === status.wiring.reservations.map(r => `${r.resource} ${r.owner}`).join('\n');
    const prepare = (component: string): void => {
        void request('创建并编译测试工程', async () => {
            const result = await props.call<PeripheralTestProject>('peripherals.prepareTest', { component });
            setTest(result);
            setNotice('测试工程已生成。打开后使用现有运行按钮烧录，串口会报告该模块的测试结果。');
        });
    };
    return <section className="nodu-project-form nodu-peripherals" aria-label="外设组件与实际接线">
        <div><h3>外设组件与接线</h3><p>为当前芯片保存实际接线，生成 HAL 驱动与初始化。更新前会检查 GPIO、串口和定时器占用，并展示源码变更。</p></div>
        <div className="nodu-project-actions">
            <label>组件<select value={kind} disabled={!!busy} onChange={e => setKind(e.currentTarget.value as PeripheralKind)}>{PERIPHERAL_CATALOG.map(c => <option key={c.kind} value={c.kind}>{c.name}</option>)}</select></label>
            <button className="theia-button secondary" disabled={!!busy || wiring.components.length >= 12} onClick={() => {
                let count = 1;
                while (wiring.components.some(c => c.id === `${kind}_${count}`)) { count++; }
                setWiring({ ...wiring, components: [...wiring.components, newPeripheral(kind, count)] }); setPreview(undefined);
            }}>添加组件</button>
        </div>
        {wiring.components.map((c, index) => <fieldset key={index} disabled={!!busy}>
            <legend>{PERIPHERAL_CATALOG.find(item => item.kind === c.kind)?.name} · {c.version}</legend>
            {c.version !== PERIPHERAL_VERSION && <button className="theia-button secondary" onClick={() => change(index, { version: PERIPHERAL_VERSION })}>更新到 {PERIPHERAL_VERSION}</button>}
            <label className="nodu-project-field">名称<input value={c.id} onChange={e => change(index, { id: e.currentTarget.value })} maxLength={32}/></label>
            {c.kind === 'ssd1306' || c.kind === 'bh1750' ? <>
                <label className="nodu-project-field">软件 I²C 总线名称<input value={c.bus} onChange={e => change(index, { bus: e.currentTarget.value })}/></label>
                <label className="nodu-project-field">SCL<input value={c.scl} onChange={e => change(index, { scl: e.currentTarget.value.toUpperCase() })} placeholder="PB6"/></label>
                <label className="nodu-project-field">SDA<input value={c.sda} onChange={e => change(index, { sda: e.currentTarget.value.toUpperCase() })} placeholder="PB7"/></label>
                <label className="nodu-project-field">7 位地址<select value={c.address} onChange={e => change(index, { address: Number(e.currentTarget.value) })}>{(c.kind === 'ssd1306' ? [0x3c, 0x3d] : [0x23, 0x5c]).map(address => <option key={address} value={address}>0x{address.toString(16)}</option>)}</select></label>
                {c.kind === 'ssd1306' && <label className="nodu-project-field">分辨率<select value={c.height} onChange={e => change(index, { height: Number(e.currentTarget.value) as 32 | 64 })}><option value={64}>128 × 64</option><option value={32}>128 × 32</option></select></label>}
            </> : <label className="nodu-project-field">{c.kind === 'dht11' ? 'DATA' : '控制引脚'}<input value={c.pin} onChange={e => change(index, { pin: e.currentTarget.value.toUpperCase() })} placeholder="PB8"/></label>}
            {(c.kind === 'relay' || c.kind === 'buzzer') && <label className="nodu-project-field">有效电平<select value={String(!!c.activeLow)} onChange={e => change(index, { activeLow: e.currentTarget.value === 'true' })}><option value="false">高电平有效</option><option value="true">低电平有效</option></select></label>}
            {c.kind === 'buzzer' && <>
                <label className="nodu-project-field">类型<select value={c.buzzerMode} onChange={e => change(index, { buzzerMode: e.currentTarget.value as 'active' | 'passive' })}><option value="active">有源模块</option><option value="passive">无源模块</option></select></label>
                {c.buzzerMode === 'passive' && <label className="nodu-project-field">测试频率 Hz<input type="number" min={500} max={5000} value={c.frequencyHz} onChange={e => change(index, { frequencyHz: Number(e.currentTarget.value) })}/></label>}
            </>}
            <label className="nodu-project-field">模块电源<select value={c.power} onChange={e => change(index, { power: e.currentTarget.value as '3.3V' | '5V' })}><option>3.3V</option><option>5V</option></select></label>
            <label className="nodu-project-check"><input type="checkbox" checked={c.signal3v3} onChange={e => change(index, { signal3v3: e.currentTarget.checked })}/>已核对信号电平为 3.3V，模块与 MCU 共地</label>
            {c.kind === 'relay' && <p>使用带驱动电路的继电器模块。单模块测试动作 200 ms，随后恢复原输出电平。</p>}
            {c.kind === 'buzzer' && <p>使用带驱动电路的蜂鸣器模块。测试发声 200 ms，随后恢复原输出电平。</p>}
            <div className="nodu-project-actions"><button className="theia-button secondary" disabled={!saved} onClick={() => prepare(c.id)}>创建单模块测试工程</button>
                <button className="scope-text-button" onClick={() => { setWiring({ ...wiring, components: wiring.components.filter((_, i) => i !== index) }); setPreview(undefined); }}>移除</button></div>
        </fieldset>)}
        <details><summary>已有资源与手动保留</summary>
            <p>自动扫描标准 HAL 初始化。宏间接配置与自定义驱动使用的资源可在下方补充，每行一个资源及用途。</p>
            <pre>{status?.detected.map(r => `${r.resource}  ${r.owner}`).join('\n') || '未扫描到显式资源占用'}</pre>
            <label className="nodu-project-field">手动保留资源<textarea rows={4} value={reservations} disabled={!!busy} placeholder={'GPIO:PA0 按键\nUART:USART2 模块通信\nTIMER:TIM2 电机 PWM'} onChange={e => { setReservations(e.currentTarget.value); setPreview(undefined); }}/></label>
        </details>
        {status?.modifiedFiles.length ? <p role="alert">生成文件有用户修改，自动更新将保留这些修改并等待合并。{status.modifiedFiles.join('、')}</p> : null}
        <div className="nodu-project-actions"><button className="theia-button secondary" disabled={!!busy || !status} onClick={() => void request('检查资源与生成预览', async () => {
            setPreview(await props.call<PeripheralPreview>('peripherals.preview', { wiring: currentWiring() }));
        })}>检查并预览</button>
            <button className="theia-button main" disabled={!!busy || !preview || !!preview.errors.length || !preview.files.length} onClick={() => void request('应用外设配置', async () => {
                accept(await props.call<PeripheralStatus>('peripherals.apply', { wiring: currentWiring(), token: preview!.token }));
                await props.refresh(); setNotice('接线与版本已保存，驱动和 main.c 初始化已更新。');
            })}>应用变更</button></div>
        {preview && <div aria-label="外设更新预览">
            {preview.errors.map((issue, index) => <p key={`e${index}`} role="alert">{issue.component && `${issue.component} `}{issue.message}</p>)}
            {preview.warnings.map((issue, index) => <p key={`w${index}`}>{issue.component && `${issue.component} `}{issue.message}</p>)}
            {preview.files.map(file => <details key={file.path} open={file.path === 'Core/Src/main.c'}><summary>{file.path}</summary><h4>当前内容</h4><pre tabIndex={0}>{file.before || '新文件'}</pre><h4>应用后</h4><pre tabIndex={0}>{file.after}</pre></details>)}
            {!preview.files.length && !preview.errors.length && <p>当前驱动和接线已是此版本。</p>}
        </div>}
        {test && <div role="status"><h4>单模块测试工程</h4><p>{test.path}</p><p>打开此工程后烧录测试固件，串口使用 {test.baud} 波特率。测试启动后最多约 {test.maxDurationMs / 1000} 秒，声光和继电器测试结束会恢复输出。完成后回到原工程重新烧录业务固件。</p>
            <p>返回码 0 为通信成功，1 超时，2 无应答，3 校验错误，4 采样间隔不足，5 已停止，6 参数错误。显示图案、声音和继电器动作还需现场观察。</p>
            {(test.build as { ok?: boolean })?.ok !== true && <pre>{JSON.stringify(test.build, null, 2)}</pre>}
            <button className="theia-button" disabled={!!busy || !props.openProject} onClick={() => void request('打开测试工程', async () => { await props.openProject?.(test.path); })}>打开测试工程</button>
            <button className="theia-button secondary" disabled={!!busy} onClick={() => void props.reveal(`${test.path}/Core/Src/main.c`)}>查看测试程序</button>
        </div>}
        {busy && <p role="status">{busy}…</p>}{notice && <p role="status">{notice}</p>}{error && <p role="alert" className="nodu-c-error-text">{error}</p>}
    </section>;
}
