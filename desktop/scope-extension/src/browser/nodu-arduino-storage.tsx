// SPDX-License-Identifier: MIT
import * as React from '@theia/core/shared/react';
import type { ArduinoMaintenance, ArduinoStorage, ArduinoStorageChip } from '../common/nodu-arduino-storage-protocol';
import type { NoduArduinoModel } from './nodu-arduino-model';
import '../../style/arduino-storage.css';

interface Props { model: Pick<NoduArduinoModel, 'service' | 'onDidOutput' | 'maintenanceCompleted'>; visible: boolean; choosePack(): Promise<string | undefined> }
const chipNames = { esp32c3: 'ESP32-C3', esp32s3: 'ESP32-S3' };
const stateNames = { ready: '已就绪', unverified: '待校验', absent: '未安装' };
const resources = {
    available: '离线资源可用',
    import: 'ESP32 为可选组件。使用 K210 和 STM32 无需安装。',
    missing: '未找到本机离线资源，请安装包含 ESP32 的版本。',
    invalid: '离线资源缺失或损坏，请修复 Nodu 安装。',
    external: '当前使用外部 Arduino CLI，请在外部管理工具链。'
};
export function storageBytes(bytes: number): string {
    if (bytes < 1024) { return bytes + ' B'; }
    if (bytes < 1024 ** 2) { return (bytes / 1024).toFixed(1) + ' KiB'; }
    if (bytes < 1024 ** 3) { return (bytes / 1024 ** 2).toFixed(1) + ' MiB'; }
    return (bytes / 1024 ** 3).toFixed(2) + ' GiB';
}

function describe(action: ArduinoMaintenance): string {
    if (action.kind === 'download') { return '下载并安装 ESP32'; }
    if (action.kind === 'import') { return '导入 ESP32 离线包'; }
    if (action.kind === 'clean') { return '清理编译缓存'; }
    return (action.kind === 'prepare' ? '准备 ' : '校验并修复 ') + chipNames[action.chip];
}

export function ArduinoStoragePanel({ model, visible, choosePack }: Props): React.ReactElement {
    const [data, setData] = React.useState<ArduinoStorage>();
    const [confirm, setConfirm] = React.useState<ArduinoMaintenance>();
    const [error, setError] = React.useState('');
    const [message, setMessage] = React.useState('');
    const [busy, setBusy] = React.useState(false);
    const [stopping, setStopping] = React.useState(false);
    const owner = React.useRef(0), active = React.useRef<string | undefined>(undefined);
    const previous = React.useRef<HTMLButtonElement | null>(null);
    const confirmBox = React.useRef<HTMLDivElement>(null);
    const reload = React.useRef<HTMLButtonElement>(null);
    const refresh = async (action?: ArduinoMaintenance): Promise<void> => {
        if (active.current) { return; }
        const token = ++owner.current;
        setBusy(true); setError(''); setConfirm(undefined); setStopping(false);
        setMessage(action ? '正在' + describe(action) + '…' : '正在计算存储占用…');
        let summary = '', failure = '';
        if (action) {
            active.current = action.operationId;
            try {
                const result = await model.service.maintain(action);
                if (owner.current === token) { await model.maintenanceCompleted(action); }
                summary = action.kind === 'download' ? 'ESP32 离线包已安装，可以准备所需芯片。'
                    : action.kind === 'import' ? '离线包已导入，可以准备所需芯片。'
                    : action.kind === 'clean' ? '已清理 ' + storageBytes(result.removed) + ' 编译缓存。'
                    : chipNames[action.chip] + ' 已就绪。' + (result.repaired ? '已修复 ' + result.repaired + ' 个文件。' : '');
            } catch (reason) { failure = reason instanceof Error ? reason.message : String(reason); }
            finally { active.current = undefined; }
        }
        if (owner.current !== token) { return; }
        // Refresh even after cancellation. Some files may already have been removed.
        try {
            const latest = await model.service.storage();
            if (owner.current === token) { setData(latest); }
        } catch (reason) {
            if (owner.current !== token) { return; }
            setData(undefined);
            failure = failure || (reason instanceof Error ? reason.message : String(reason));
        }
        if (owner.current === token) {
            setBusy(false); setMessage(summary); setError(failure); setStopping(false);
        }
    };
    React.useEffect(() => {
        const output = model.onDidOutput(event => {
            if (event.operationId === active.current && event.phase === 'preparing') { setMessage(event.line); }
        });
        return () => {
            ++owner.current; output.dispose();
            const id = active.current; active.current = undefined;
            if (id) { void model.service.cancel(id).catch(() => {}); }
        };
    }, [model]);
    React.useEffect(() => {
        if (visible) { void refresh(); }
        else { setConfirm(undefined); }
    }, [visible, model]);
    React.useLayoutEffect(() => {
        if (confirm) { confirmBox.current?.querySelector('button')?.focus(); }
        else if (!busy && previous.current && visible) {
            (previous.current.disabled ? reload.current : previous.current)?.focus({ preventScroll: true }); previous.current = null;
        }
    }, [confirm, busy, visible]);
    const ask = (event: React.MouseEvent<HTMLButtonElement>, action: ArduinoMaintenance): void => {
        if (busy || active.current) { return; }
        previous.current = event.currentTarget; setMessage(''); setError(''); setConfirm(action);
    };
    const choose = async (event: React.MouseEvent<HTMLButtonElement>): Promise<void> => {
        const anchor = event.currentTarget, token = owner.current;
        try {
            const file = await choosePack();
            if (token === owner.current && file && !active.current) {
                previous.current = anchor; setError(''); setMessage('');
                setConfirm({ kind: 'import', file, operationId: crypto.randomUUID() });
            }
        } catch { if (token === owner.current) { setError('无法选择文件，请重试。'); } }
    };
    const stop = async (): Promise<void> => {
        const id = active.current;
        if (!id || stopping) { return; }
        setStopping(true);
        try { await model.service.cancel(id); }
        catch { if (active.current === id) { setError('未能停止，请等待操作完成。'); setStopping(false); } }
    };
    const chipRow = (chip: ArduinoStorageChip): React.ReactElement => {
        const info = data!.chips[chip], kind = info.state === 'absent' ? 'prepare' : 'repair';
        const label = kind === 'prepare' ? '准备' : '校验与修复';
        return <div className="nodu-storage-row" key={chip}>
            <div><strong>{chipNames[chip]}</strong><small>{stateNames[info.state]}</small></div>
            <span className="nodu-storage-size">{storageBytes(info.bytes)}</span>
            <button type="button" disabled={busy || !!confirm || data!.bundle !== 'available'} aria-label={label + ' ' + chipNames[chip]}
                onClick={event => ask(event, { kind, chip, operationId: crypto.randomUUID() })}>{label}</button>
        </div>;
    };
    const hasPack = !!data?.pack && (data.pack.installed || data.pack.bytes > 0);
    const damaged = hasPack && !data?.pack?.installed;
    const history = data?.historyBytes ?? 0;
    return <div className="nodu-storage">
        <div className="nodu-storage-header">
            <div><h3>Arduino 工作目录</h3>{data && <small>{damaged
                ? 'ESP32 资源不完整或已变化，请' + (data.pack?.canDownload ? '重新下载或' : '') + '重新导入离线包。'
                : resources[data.bundle]}</small>}</div>
            <button type="button" ref={reload} disabled={busy || !!confirm} onClick={() => void refresh()}>
                <i className="codicon codicon-refresh" aria-hidden="true"/>{error ? '重试' : '刷新'}</button>
        </div>
        {data && <>
            <div className="nodu-storage-total">共占用 <strong>{storageBytes(data.bytes)}</strong></div>
            {data.pack && <div className="nodu-storage-row">
                <div><strong>ESP32 离线包</strong><small>{data.pack.name}</small>
                    {data.pack.canDownload && !data.pack.installed && <small>下载大小 {storageBytes(data.pack.size)}</small>}</div>
                <span className="nodu-storage-size">{storageBytes(data.pack.bytes)}</span>
                <div className="nodu-storage-sources">
                    {data.pack.canDownload && <button type="button" disabled={busy || !!confirm}
                        className={data.pack.installed ? undefined : 'nodu-storage-primary'}
                        onClick={event => ask(event, { kind: 'download', operationId: crypto.randomUUID() })}>
                        {hasPack ? '重新下载…' : '下载并安装…'}</button>}
                    <button type="button" disabled={busy || !!confirm} onClick={event => void choose(event)}>
                        {hasPack ? '重新导入…' : '选择文件…'}</button>
                </div>
            </div>}
            {chipRow('esp32c3')}{chipRow('esp32s3')}
            <div className="nodu-storage-row"><div>共享工具和库<small>包含 Core、索引与命令行工具</small></div>
                <span className="nodu-storage-size">{storageBytes(data.shared)}</span></div>
            {history > 0 && <div className="nodu-storage-row">
                <div>构建历史<small>含固件和上传记录。清理编译缓存时保留。</small></div>
                <span className="nodu-storage-size">{storageBytes(history)}</span></div>}
            <div className="nodu-storage-row"><div>其他保留文件<small>{data.historyBytes === undefined
                ? '包含构建记录、下载和用户文件' : '包含下载和用户文件'}</small></div>
                <span className="nodu-storage-size">{storageBytes(data.retained - history)}</span></div>
            <div className="nodu-storage-row"><div>编译缓存<small>{data.cache.files ? data.cache.files + ' 个文件可重新生成' : '暂无可清理的缓存'}</small></div>
                <span className="nodu-storage-size">{storageBytes(data.cache.bytes)}</span>
                <button type="button" disabled={!data.cache.files || busy || !!confirm} aria-label="清理编译缓存"
                    onClick={event => ask(event, { kind: 'clean', preview: data.cache.preview, operationId: crypto.randomUUID() })}>清理…</button></div>
            {confirm && <div className="nodu-storage-confirm" ref={confirmBox} role="group" aria-label={describe(confirm)}
                onKeyDown={event => { if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); setConfirm(undefined); } }}>
                <strong>{describe(confirm)}？</strong>
                <p>{confirm.kind === 'download' && data.pack
                    ? '从 GitHub 下载 ' + data.pack.name + '（' + storageBytes(data.pack.size) + '），校验后安装。请预留 '
                        + storageBytes(data.pack.size + data.pack.installedSize) + '，其中安装后保留 ' + storageBytes(data.pack.installedSize)
                        + '。首次编译时另需空间展开所选芯片的工具。'
                    : confirm.kind === 'import' && data.pack
                    ? '将校验 ' + confirm.file.split(/[\\/]/).at(-1) + ' 并在工作目录保存离线资源。请预留 ' + storageBytes(data.pack.installedSize) + ' 空间。'
                    : confirm.kind === 'clean'
                    ? '将移除 ' + storageBytes(data.cache.bytes) + ' 可再生成文件。保留工程、库、构建记录和上传固件。下次编译可能耗时更长。'
                    : confirm.kind === 'prepare' ? '将从本机离线包安装所选芯片的编译器和 SDK。' :
                        '将从离线包临时展开一套工具，校验并修复受管文件。请预留额外磁盘空间。'}</p>
                <div><button type="button" onClick={() => setConfirm(undefined)}>取消</button>
                    <button type="button" className="nodu-storage-primary" onClick={() => void refresh(confirm)}>确认{describe(confirm)}</button></div>
            </div>}
            {!confirm && <p className="nodu-storage-note">按文件逻辑大小统计，不含应用内的离线安装包。实际可用空间以系统显示为准。</p>}
        </>}
        <div className="nodu-storage-progress">
            <span role="status">{stopping ? '正在停止…' : message}</span>
            {busy && active.current && <button type="button" disabled={stopping} onClick={() => void stop()}>停止</button>}
        </div>
        {error && <p className="nodu-storage-error" role="alert">{error}</p>}
    </div>;
}
