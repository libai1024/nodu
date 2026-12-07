// SPDX-License-Identifier: MIT
import * as React from 'react';
import type { WorkbenchPaneProps } from '../common/nodu-workbench';
import type { ImportInspection } from '../node/nodu-keil-import-model';

interface ImportedProject extends ImportInspection { destination: string; build: { status: string; firmwareBytes: number; sha256: string } }

export function KeilImportPane(props: WorkbenchPaneProps): React.ReactElement {
    const [file, setFile] = React.useState('');
    const [sourceRoot, setSourceRoot] = React.useState('');
    const [destination, setDestination] = React.useState('');
    const [inspection, setInspection] = React.useState<ImportInspection>();
    const [result, setResult] = React.useState<ImportedProject>();
    const [busy, setBusy] = React.useState<'inspect' | 'import' | undefined>();
    const [error, setError] = React.useState('');
    const [buildLog, setBuildLog] = React.useState('');
    const operation = React.useRef<string | undefined>(undefined);
    const current = React.useRef(true);
    const call = React.useRef(props.call); call.current = props.call;
    React.useEffect(() => {
        current.current = true;
        return () => { current.current = false; if (operation.current) void call.current('keilImport.cancel', { operationId: operation.current }).catch(() => undefined); };
    }, []);

    const inspect = async (target?: string): Promise<void> => {
        setBusy('inspect'); setError(''); setBuildLog(''); setResult(undefined);
        try {
            const next = await props.call<ImportInspection>('keilImport.inspect', { file, sourceRoot, ...(target ? { target } : {}) });
            if (current.current) setInspection(next);
        } catch (failure) { if (current.current) { setInspection(undefined); setError(failure instanceof Error ? failure.message : String(failure)); } }
        finally { if (current.current) setBusy(undefined); }
    };
    const importProject = async (): Promise<void> => {
        if (!inspection?.ready || !destination.trim()) return;
        const operationId = `keil-${Date.now()}-${Math.random().toString(36).slice(2)}`;
        operation.current = operationId; setBusy('import'); setError(''); setBuildLog('');
        try {
            const imported = await props.call<ImportedProject>('keilImport.import', {
                file: inspection.file, sourceRoot: inspection.sourceRoot, target: inspection.selected.name,
                destination: destination.trim(), fingerprint: inspection.fingerprint, operationId
            });
            if (current.current) setResult(imported);
        } catch (failure) {
            if (current.current) {
                setError(failure instanceof Error ? failure.message : String(failure));
                const details = (failure as { detail?: { log?: unknown } })?.detail;
                if (typeof details?.log === 'string') setBuildLog(details.log);
            }
        } finally { operation.current = undefined; if (current.current) setBusy(undefined); }
    };
    const cancel = async (): Promise<void> => {
        if (!operation.current) return;
        try { await props.call('keilImport.cancel', { operationId: operation.current }); }
        catch (failure) { setError(failure instanceof Error ? failure.message : String(failure)); }
    };
    const change = (setter: (text: string) => void, text: string): void => { setter(text); setInspection(undefined); setResult(undefined); setError(''); };
    const target = inspection?.selected;
    return <section className="nodu-workbench-pane nodu-keil-import-pane" aria-label="Keil 工程导入">
        <h3>Keil 工程导入</h3>
        <p>选择 Target，审阅源码和编译设置映射。在新目录生成 CMake 工程，并以真实 GCC 编译结果完成导入。</p>
        <div className="nodu-project-form">
            <label className="nodu-project-field">Keil 工程文件<input value={file} disabled={!!busy} placeholder=".uvproj 或 .uvprojx 的完整路径" onChange={event => change(setFile, event.currentTarget.value)} /></label>
            <label className="nodu-project-field">源工程根目录<input value={sourceRoot} disabled={!!busy} placeholder="可选，包含源码和全部依赖的目录" onChange={event => change(setSourceRoot, event.currentTarget.value)} /></label>
            <label className="nodu-project-field">新工程目录<input value={destination} disabled={!!busy} placeholder="尚不存在的完整目录路径" onChange={event => { setDestination(event.currentTarget.value); setResult(undefined); }} /></label>
            <div className="nodu-project-actions"><button type="button" className="theia-button secondary" disabled={!!busy || !file.trim()} onClick={() => void inspect()}>{busy === 'inspect' ? '预检中…' : '预检工程'}</button></div>
        </div>
        {inspection && target && <>
            <label className="nodu-project-field">构建目标<select value={target.name} disabled={!!busy} onChange={event => void inspect(event.currentTarget.value)}>{inspection.targets.map(item => <option key={item.name} value={item.name}>{item.name} · {item.device} · {item.compiler}</option>)}</select></label>
            <p>{target.device} · {target.units.filter(unit => unit.enabled).length} 个启用文件 · {inspection.fileCount} 个归档文件 · {(inspection.bytes / 1024 / 1024).toFixed(1)} MB</p>
            <h4>转换报告</h4>
            <ul>{target.issues.map((item, index) => <li key={`${item.code}-${index}`} className={item.severity === 'error' ? 'nodu-c-error-text' : undefined}>
                <strong>{item.severity === 'error' ? '需处理' : item.severity === 'warning' ? '需验收' : '已映射'}</strong>　{item.message}{item.file && <span>（{item.file}）</span>}
            </li>)}</ul>
            {target.memory && <p>Flash {`0x${target.memory.flashBase.toString(16)}`} / {target.memory.flashSize} 字节，RAM {`0x${target.memory.ramBase.toString(16)}`} / {target.memory.ramSize} 字节，栈 {target.memory.stack} 字节，堆 {target.memory.heap} 字节。</p>}
            <details><summary>源码、宏和包含路径</summary><table><thead><tr><th>分组 / 文件</th><th>编译设置</th></tr></thead><tbody>{target.units.map((unit, index) => <tr key={`${unit.file}-${index}`}>
                <td>{unit.group}<br />{unit.file}{!unit.enabled && '（已排除）'}</td><td><div>{unit.defines.join(', ')}</div><div>{unit.includes.join(' · ')}</div><code>{unit.flags.join(' ')}</code></td>
            </tr>)}</tbody></table></details>
            <div className="nodu-project-actions"><button type="button" className="theia-button main" disabled={!!busy || !inspection.ready || !destination.trim() || !!result} onClick={() => void importProject()}>{busy === 'import' ? '编译并导入中…' : '编译并导入新目录'}</button>
                {busy === 'import' && <button type="button" className="theia-button secondary" onClick={() => void cancel()}>取消导入</button>}</div>
        </>}
        {error && <p role="alert" className="nodu-c-error-text">{error}</p>}
        {buildLog && <details open><summary>编译日志</summary><pre tabIndex={0}>{buildLog}</pre></details>}
        {result && <div role="status"><h4>导入与 GCC 编译已通过</h4><p>{result.destination}</p><p>固件 {result.build.firmwareBytes} 字节。通过“文件 → 打开项目”打开此目录，正常编译后可继续实板验收。</p>
            {props.openProject && <button type="button" className="theia-button main" onClick={() => void props.openProject!(result.destination)}>打开导入工程</button>}
            <button type="button" className="theia-button secondary" onClick={() => void props.reveal(`${result.destination}/keil-import-report.json`)}>查看完整报告</button></div>}
    </section>;
}
