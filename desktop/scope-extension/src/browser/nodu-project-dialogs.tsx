// SPDX-License-Identifier: MIT
import * as React from '@theia/core/shared/react';
import { ReactDialog } from '@theia/core/lib/browser/dialogs/react-dialog';
import { NoduEmbeddedModel, formatBytes } from './nodu-embedded-model';
import { ProjectStatus } from '../common/nodu-embedded-protocol';
import { supportsKeil } from '../common/nodu-keil';
import { PROJECT_CHIPS, ProjectFamily } from '../common/nodu-project-catalog';
import { NoduSelect } from './nodu-select';
import { renderProjectFamilyNavigation } from './nodu-project-target';
import {
    CONVENTION_LIBRARY_DIRS, LibraryRow, boardFacts, commandLine, flashLayout, hex32, librariesChanged, nextLibraries as nextLibrariesConfig,
    preBuildHooks, reserveOptions, reserveStart, scanDirs, scanLibraries
} from './nodu-settings-rules';

export class NoduProjectDialog extends ReactDialog<void> {
    constructor(title: string, private readonly view: (close: () => void) => React.ReactNode, wide = false) {
        super({ title }); this.addClass('nodu-project-dialog'); if (wide) { this.addClass('nodu-project-dialog-wide'); }
        this.node.setAttribute('role', 'dialog'); this.node.setAttribute('aria-modal', 'true'); this.node.setAttribute('aria-label', title);
        this.closeCrossNode.setAttribute('role', 'button'); this.closeCrossNode.setAttribute('aria-label', '关闭'); this.closeCrossNode.tabIndex = 0;
        this.node.addEventListener('keydown', event => {
            if (event.key !== 'Tab') { return; }
            const targets = Array.from(this.node.querySelectorAll<HTMLElement>('button:not(:disabled), input:not(:disabled), select:not(:disabled), [tabindex="0"]')).filter(n => n.offsetParent !== null);
            const first = targets[0], last = targets[targets.length - 1];
            if (event.shiftKey && document.activeElement === first) { event.preventDefault(); last?.focus(); }
            else if (!event.shiftKey && document.activeElement === last) { event.preventDefault(); first?.focus(); }
        });
        this.closeCrossNode.onkeydown = event => { if (event.key === 'Enter' || event.key === ' ') { event.preventDefault(); this.close(); } };
    }
    get value(): void { return; }
    protected render(): React.ReactNode { return this.view(() => this.close()); }
    protected handleEnter(): boolean { return false; }
}

export function ModuleForm({ model, close, open }: { model: NoduEmbeddedModel; close(): void; open(path: string): Promise<unknown> }): React.ReactElement {
    const [name, setName] = React.useState(''); const [error, setError] = React.useState(''); const [busy, setBusy] = React.useState(false);
    const valid = /^[A-Za-z][A-Za-z0-9_]{0,63}$/.test(name);
    const create = async (event: React.FormEvent): Promise<void> => {
        event.preventDefault(); if (!valid || busy || !model.project) { return; }
        setBusy(true); setError('');
        try { const result = await model.call<{ source: string }>('createModule', { path: model.project.path, name }); model.sourceChanged(result.source); await open(result.source); close(); }
        catch (e) { setError(e instanceof Error ? e.message : String(e)); } finally { setBusy(false); }
    };
    return <form className="nodu-project-form" onSubmit={event => void create(event)}>
        <label className="nodu-project-field">模块名称<input autoFocus value={name} onChange={e => setName(e.currentTarget.value)} aria-label="模块名称" disabled={busy} /></label>
        {valid && <div className="nodu-module-paths"><span>App/{name}.c</span><span>App/{name}.h</span></div>}
        {error && <p role="alert" className="nodu-c-error-text">{error}</p>}
        <div className="nodu-project-actions"><button type="button" className="theia-button secondary" disabled={busy} onClick={close}>取消</button><button className="theia-button main" disabled={!valid || busy}>{busy ? '创建中…' : '创建'}</button></div>
    </form>;
}

export interface ProjectSettingsProps {
    model: NoduEmbeddedModel;
    close(): void;
    /** Open `nodu.json` (hooks and advanced library fields are edited there). */
    openManifest(): Promise<void>;
    /** Subdirectory names of a project-relative directory; missing directories list nothing. */
    listDirs(relative: string): Promise<string[]>;
    openExternal(url: string): void;
    /** Close settings and open the build-file upgrade. */
    upgradeBuildFiles(): Promise<void>;
}

type SettingsPage = 'general' | 'build' | 'flash';
const SETTINGS_PAGES: [SettingsPage, string][] = [['general', '常规'], ['build', '构建'], ['flash', '下载与调试']];
export const PRESET_OPTIONS = [
    { value: 'debug', label: 'Debug' },
    { value: 'size-debug', label: '体积优先调试', detail: '-Os -g3' },
    { value: 'release', label: 'Release' },
];
const WARNING_OPTIONS = [{ value: 'off', label: '关闭' }, { value: 'on', label: '开启' }];
const OPTIMIZE_OPTIONS = [{ value: 'default', label: '跟随工程' }, { value: 's', label: '-Os' }, { value: '2', label: '-O2' }, { value: 'g', label: '-Og' }];

export function ProjectSettings({ model, close, openManifest, listDirs, openExternal, upgradeBuildFiles }: ProjectSettingsProps): React.ReactElement {
    const project = model.project!;
    const manifest = project.manifest;
    const [page, setPage] = React.useState<SettingsPage>('general');
    const [preset, setPreset] = React.useState(project.preset);
    const [printfFloat, setFloat] = React.useState(!!manifest.build?.printfFloat);
    const [keilAutoSync, setKeilAutoSync] = React.useState(manifest.keil?.autoSync === true);
    const supportsPrintfFloat = manifest.build?.adapter !== 'dacir-directory-v1';
    const [chipVendor, setVendor] = React.useState(manifest.target.vendor ?? 'st');
    const [autoBoot, setAutoBoot] = React.useState(manifest.flash?.autoBoot ?? { enabled: false, confirmed: false, boot0HighDtr: false, resetActiveRts: true });
    const autoSupported = project.chip.id === 'STM32F103C8Tx';
    const savedReserve = manifest.flash?.reserveTailKiB ?? 0;
    const [reserve, setReserve] = React.useState(savedReserve);
    const savedLibraries = manifest.build?.libraries;
    const [scan, setScan] = React.useState<string[]>(scanDirs(savedLibraries));
    const [libraries, setLibraries] = React.useState<LibraryRow[]>();
    const [busy, setBusy] = React.useState(false); const [error, setError] = React.useState('');
    const layout = flashLayout(project);
    const reserveChoices = reserveOptions(layout);
    const hooks = preBuildHooks(project);
    const facts = boardFacts(project);
    const external = !!manifest.build?.external;
    React.useEffect(() => {
        let current = true;
        void scanLibraries(savedLibraries, scan, listDirs).then(rows => {
            if (current) setLibraries(previous => rows.map(row => previous?.find(old => old.path === row.path) ?? row));
        });
        return () => { current = false; };
    }, [scan.join('\n')]);
    const save = async (event: React.FormEvent): Promise<void> => {
        event.preventDefault(); if (busy || model.busy) { return; } setBusy(true); setError('');
        try {
            // v2 fields are sent only when they change: v1 build files reject them (buildFilesOutdated).
            const nextLibraries = libraries ? nextLibrariesConfig(savedLibraries, scan, libraries) : savedLibraries;
            const options = { preset, ...(supportsPrintfFloat ? { printfFloat } : {}), ...(supportsKeil(project) ? { keilAutoSync } : {}), chipVendor, autoBoot,
                ...(reserve !== savedReserve ? { reserveTailKiB: reserve || null } : {}),
                ...(librariesChanged(savedLibraries, nextLibraries) ? { libraries: nextLibraries ?? null } : {}) };
            const next = await model.call<ProjectStatus>('setProjectOptions', { path: project.path, options });
            model.settingsChanged(next); close();
        } catch (e) { setError(e instanceof Error ? e.message : String(e)); } finally { setBusy(false); }
    };
    const updateLibrary = (path: string, patch: Partial<LibraryRow>): void => setLibraries(rows => rows?.map(row => row.path === path ? { ...row, ...patch } : row));
    const conventional = scan.length > 0;
    const general = <>
        {supportsPrintfFloat && <label className="nodu-project-check"><input type="checkbox" checked={printfFloat} disabled={busy} onChange={e => setFloat(e.currentTarget.checked)} />printf 浮点支持（%f）</label>}
        <label className="nodu-project-field">芯片来源<select value={chipVendor} disabled={busy} onChange={e => setVendor(e.currentTarget.value as 'st' | 'compatible')}><option value="st">ST</option><option value="compatible">兼容芯片</option></select></label>
        {supportsKeil(project) && <div className="nodu-auto-boot-settings">
            <label className="nodu-project-check"><input type="checkbox" checked={keilAutoSync} disabled={busy} onChange={e => setKeilAutoSync(e.currentTarget.checked)} />自动维护 Keil 工程</label>
            <p>编译时始终检查并更新 Keil 工程。此选项控制编辑后的后台维护，仅对此项目生效。</p>
            {model.keilError && <p role="alert" className="nodu-c-error-text">{model.keilError}</p>}
        </div>}
        <section className="nodu-settings-section" aria-labelledby="nodu-settings-board">
            <h4 id="nodu-settings-board">开发板</h4>
            <dl className="nodu-settings-facts">
                <dt>型号</dt><dd>{project.board.name}</dd>
                {facts.clock?.source && <><dt>时钟</dt><dd>{facts.clock.source}<Verified value={facts.clock.verified}/>{facts.clock.note && <p className="nodu-c-muted">{facts.clock.note}</p>}</dd></>}
                {facts.boot?.note && <><dt>BOOT</dt><dd>{facts.boot.note}<Verified value={facts.boot.verified}/></dd></>}
                {!!facts.sources?.length && <><dt>资料</dt><dd><ul className="nodu-settings-sources">{facts.sources.map(source => <li key={source.title}>
                    {source.url ? <button type="button" className="scope-text-button" title={source.url} onClick={() => openExternal(source.url!)}>{source.title}</button> : <span>{source.title}</span>}
                    {source.checked && <span className="nodu-c-muted"> · {source.checked} 核对</span>}
                </li>)}</ul></dd></>}
            </dl>
        </section>
    </>;
    const buildFiles = project.buildFiles;
    const build = <>
        {buildFiles?.upgradable && <div className="nodu-settings-upgrade" role="status">
            <span>构建文件 v{buildFiles.version}，可升级到 v{buildFiles.latest}</span>
            <button type="button" className="scope-text-button" onClick={() => void upgradeBuildFiles()}>升级构建文件…</button>
        </div>}
        <div className="nodu-project-field"><span id="nodu-settings-preset">构建配置</span>
            <NoduSelect aria-label="构建配置" value={preset} disabled={busy} options={PRESET_OPTIONS} onChange={value => setPreset(value)}/></div>
        <section className="nodu-settings-section" aria-labelledby="nodu-settings-libraries">
            <h4 id="nodu-settings-libraries">第三方库</h4>
            {!external && <label className="nodu-project-check"><input type="checkbox" checked={conventional} disabled={busy}
                onChange={e => setScan(e.currentTarget.checked ? (scanDirs(savedLibraries).length ? scanDirs(savedLibraries) : CONVENTION_LIBRARY_DIRS) : [])}/>
                自动识别 {(conventional ? scan : CONVENTION_LIBRARY_DIRS).map(dir => `${dir}/`).join('、')} 下的库</label>}
            {libraries === undefined ? <p className="nodu-c-muted" role="status">正在查找…</p>
                : libraries.length ? <table className="nodu-settings-table"><thead><tr><th scope="col">库</th><th scope="col">编译警告</th><th scope="col">优化</th></tr></thead>
                    <tbody>{libraries.map(row => <tr key={row.path}>
                        <th scope="row" title={row.path}>{row.name}<span className="nodu-c-muted"> {row.path}</span></th>
                        <td><NoduSelect aria-label={`${row.name} 编译警告`} value={row.warnings} disabled={busy} options={WARNING_OPTIONS} onChange={value => updateLibrary(row.path, { warnings: value as 'off' | 'on' })}/></td>
                        <td><NoduSelect aria-label={`${row.name} 优化`} value={row.optimize} disabled={busy} options={OPTIMIZE_OPTIONS} onChange={value => updateLibrary(row.path, { optimize: value as LibraryRow['optimize'] })}/></td>
                    </tr>)}</tbody></table>
                : <p className="nodu-c-muted">{conventional ? `${scan.join('/、')}/ 下没有库目录` : '未启用'}</p>}
        </section>
        <section className="nodu-settings-section" aria-labelledby="nodu-settings-hooks">
            <div className="nodu-settings-section-head"><h4 id="nodu-settings-hooks">构建前钩子</h4>
                <button type="button" className="scope-text-button" onClick={() => void openManifest()}>在 nodu.json 中编辑</button></div>
            {hooks.length ? <ol className="nodu-settings-hooks">{hooks.map(hook => <li key={hook.name}>
                <strong>{hook.name}</strong><code>{commandLine(hook.run)}</code>
                {hook.timeoutSec ? <span className="nodu-c-muted">{hook.timeoutSec} 秒超时</span> : null}
            </li>)}</ol> : <p className="nodu-c-muted">未配置</p>}
        </section>
    </>;
    const start = reserve ? reserveStart(layout, reserve) : 0;
    const flash = <>
        <section className="nodu-settings-section" aria-labelledby="nodu-settings-reserve">
            <h4 id="nodu-settings-reserve">Flash 末尾保留区</h4>
            <div className="nodu-project-field"><span>大小</span>
                <NoduSelect aria-label="Flash 末尾保留区" value={reserve} disabled={busy}
                    options={[{ value: 0, label: '不保留' }, ...(reserveChoices.includes(reserve) || !reserve ? [] : [{ value: reserve, label: `${reserve} KB（不在擦除边界）`, disabled: true }]),
                        ...reserveChoices.map(kib => ({ value: kib, label: `${kib} KB`, detail: hex32(reserveStart(layout, kib)) }))]}
                    onChange={value => setReserve(Number(value))}/></div>
            {reserve > 0 && <p className="nodu-settings-reserve" role="status"><code>{hex32(start)} – {hex32(start + reserve * 1024 - 1)}</code>
                <span className="nodu-c-muted">程序可用 {formatBytes(layout.size - reserve * 1024)} · {project.chip.flash.eraseUnit}</span></p>}
        </section>
        {autoSupported && <section className="nodu-settings-section" aria-labelledby="nodu-settings-isp">
            <h4 id="nodu-settings-isp">串口下载</h4>
            <label className="nodu-project-check"><input type="checkbox" checked={autoBoot.enabled} disabled={busy} onChange={e => setAutoBoot({ ...autoBoot, enabled: e.currentTarget.checked, confirmed: false })} />DTR/RTS 自动下载</label>
            {autoBoot.enabled && <div className="nodu-auto-boot-settings">
                <p>仅适用 STM32F103C8T6，尚待实物验证。DTR 控制 BOOT0，RTS 控制 NRST，BOOT1=0。需 3.3V 电平，BOOT0 不可同时固定接电源或地。</p>
                <label className="nodu-project-field">BOOT0=1 时 DTR<select value={String(autoBoot.boot0HighDtr)} onChange={e => setAutoBoot({ ...autoBoot, boot0HighDtr: e.currentTarget.value === 'true', confirmed: false })}><option value="false">未断言（false）</option><option value="true">已断言（true）</option></select></label>
                <label className="nodu-project-field">复位时 RTS<select value={String(autoBoot.resetActiveRts)} onChange={e => setAutoBoot({ ...autoBoot, resetActiveRts: e.currentTarget.value === 'true', confirmed: false })}><option value="true">已断言（true）</option><option value="false">未断言（false）</option></select></label>
                <label className="nodu-project-check"><input type="checkbox" checked={autoBoot.confirmed} onChange={e => setAutoBoot({ ...autoBoot, confirmed: e.currentTarget.checked })} />已按电路核对接线和信号极性</label>
            </div>}
        </section>}
    </>;
    return <form className="nodu-project-form nodu-settings" onSubmit={event => void save(event)}>
        <div className="nodu-settings-body">
            <div className="nodu-settings-nav" role="tablist" aria-label="工程设置" aria-orientation="vertical">
                {SETTINGS_PAGES.map(([id, label], index) => <button type="button" key={id} id={`nodu-settings-tab-${id}`} role="tab" aria-selected={page === id} aria-controls="nodu-settings-page"
                    tabIndex={page === id ? 0 : -1} autoFocus={index === 0} onClick={() => setPage(id)}
                    onKeyDown={event => {
                        const step = event.key === 'ArrowDown' || event.key === 'ArrowRight' ? 1 : event.key === 'ArrowUp' || event.key === 'ArrowLeft' ? -1 : 0;
                        if (!step) return;
                        event.preventDefault();
                        const next = SETTINGS_PAGES[(index + step + SETTINGS_PAGES.length) % SETTINGS_PAGES.length][0];
                        setPage(next);
                        (event.currentTarget.parentElement?.querySelector(`#nodu-settings-tab-${next}`) as HTMLElement | null)?.focus();
                    }}>{label}</button>)}
            </div>
            <div className="nodu-settings-page" id="nodu-settings-page" role="tabpanel" aria-labelledby={`nodu-settings-tab-${page}`}>
                {page === 'general' ? general : page === 'build' ? build : flash}
            </div>
        </div>
        {project.manifestError && !error && <p role="alert" className="nodu-c-error-text">{project.manifestError.message}</p>}
        {error && <p role="alert" className="nodu-c-error-text">{error}</p>}
        <div className="nodu-project-actions"><button type="button" className="theia-button secondary" disabled={busy} onClick={close}>取消</button><button className="theia-button main" disabled={busy || model.busy || (autoBoot.enabled && !autoBoot.confirmed)}>{busy ? '保存中…' : '保存'}</button></div>
    </form>;
}

function Verified({ value }: { value: string | null | undefined }): React.ReactElement | null {
    if (value === undefined) { return null; }
    return value ? <span className="nodu-settings-verified nodu-c-ok-text" title={value}>已核对</span> : <span className="nodu-settings-verified nodu-c-warn-text">未核对</span>;
}

interface ToolkitReport { ok: boolean; version: string; checkedAt: string; full?: boolean; problemCount: number; totalBytes: number; inventory: { id: string; version: string; license?: string; bytes: number; licenses: string[] }[]; missing: string[]; damaged: string[] }
export function ToolkitInfo({ model, close }: { model: NoduEmbeddedModel; close(): void }): React.ReactElement {
    const [report, setReport] = React.useState<ToolkitReport>(); const [busy, setBusy] = React.useState(false); const [error, setError] = React.useState('');
    const [license, setLicense] = React.useState<{ file: string; text: string }>();
    const check = async (full: boolean): Promise<void> => {
        setBusy(true); setError('');
        try { setReport(await model.call<ToolkitReport>('checkToolkit', { full })); await model.reload(); }
        catch (e) { setError(e instanceof Error ? e.message : String(e)); } finally { setBusy(false); }
    };
    React.useEffect(() => { void check(false); }, []);
    const readLicense = async (file: string): Promise<void> => {
        setBusy(true); setError('');
        try { setLicense({ file, ...(await model.call<{ text: string }>('readToolkitLicense', { file })) }); }
        catch (e) { setError(e instanceof Error ? e.message : String(e)); } finally { setBusy(false); }
    };
    return <div className="nodu-project-form nodu-toolkit-info">
        {license ? <><button className="scope-text-button" onClick={() => setLicense(undefined)}>返回组件列表</button><p>{license.file}</p><pre tabIndex={0} aria-label="许可正文">{license.text}</pre></> : <>
            <div className="nodu-toolkit-summary"><span>{report?.version ?? 'STM32 工具包'}</span><span>{report ? formatBytes(report.inventory.reduce((sum, c) => sum + c.bytes, 0)) : ''}</span><span role="status">{busy ? '检查中…' : report ? report.ok ? '检查通过' : `${report.problemCount} 个异常` : ''}</span></div>
            {report && <table><thead><tr><th>组件</th><th>版本</th><th>占用</th><th>许可</th></tr></thead><tbody>{report.inventory.map(c => <tr key={c.id}><th scope="row">{c.id}</th><td>{c.version}</td><td>{formatBytes(c.bytes)}</td><td>{c.license && <span>{c.license}</span>}{c.licenses.length ? <select aria-label={`${c.id} 许可`} value="" disabled={busy} onChange={e => void readLicense(e.currentTarget.value)}><option value="">查看许可</option>{c.licenses.map(path => <option key={path} value={path}>{path}</option>)}</select> : !c.license && '未提供'}</td></tr>)}</tbody></table>}
            {report && !report.ok && <pre tabIndex={0}>{[...report.missing.map(f => `缺失 ${f}`), ...report.damaged.map(f => `损坏 ${f}`)].join('\n')}</pre>}
        </>}
        {error && <p role="alert" className="nodu-c-error-text">{error}</p>}
        <div className="nodu-project-actions">{!license && <button type="button" className="theia-button secondary" disabled={busy || model.busy} onClick={() => void check(true)}>完整检查</button>}<button autoFocus type="button" className="theia-button main" onClick={close}>关闭</button></div>
    </div>;
}

/** Silicon selection reuses the new-project tree, controls and layout. */
export function ProjectChipForm({ model, path, close, applied }: { model: NoduEmbeddedModel; path: string; close(): void; applied(): Promise<void> }): React.ReactElement {
    const supported = PROJECT_CHIPS.filter(c => !!c.pack);
    const initial = supported.find(c => c.id === model.project?.chip.id);
    const [boards, setBoards] = React.useState<import('../common/nodu-embedded-protocol').CatalogBoard[]>([]);
    const [family, setFamily] = React.useState<ProjectFamily | undefined>(initial?.family);
    const [chip, setChip] = React.useState(initial?.id ?? '');
    const [expanded, setExpanded] = React.useState({ stm32: true, esp32: false });
    const [error, setError] = React.useState('');
    const [busy, setBusy] = React.useState(false);
    const [loading, setLoading] = React.useState(true);
    const [catalogAttempt, retryCatalog] = React.useState(0);
    const pending = React.useRef(false);
    const mounted = React.useRef(true);
    React.useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
    React.useEffect(() => {
        let current = true;
        setLoading(true); setError('');
        void model.catalog().then(c => {
            if (current) setBoards(c.boards.filter(b => supported.some(chip => chip.id === b.mcu)));
        }).catch(e => { if (current) setError(e instanceof Error ? e.message : String(e)); })
            .finally(() => { if (current) setLoading(false); });
        return () => { current = false; };
    }, [model, catalogAttempt]);
    const chips = supported.filter(c => c.family === family);
    const board = boards.find(b => b.mcu === chip);
    const save = async (event: React.FormEvent): Promise<void> => {
        event.preventDefault();
        if (!board || loading || pending.current || model.busy) return;
        pending.current = true; setBusy(true); setError('');
        try {
            await model.call('selectProjectChip', { path, chip });
            if (mounted.current) { await applied(); if (mounted.current) close(); }
        } catch (e) { if (mounted.current) setError(e instanceof Error ? e.message : String(e)); }
        finally { pending.current = false; if (mounted.current) setBusy(false); }
    };
    return <form className="nodu-new-project" onSubmit={event => void save(event)} aria-busy={busy || loading}>
        <div className="nodu-np-body">
            {renderProjectFamilyNavigation({ id: 'nodu-select-chip', family, chipId: chip, expanded, busy,
                families: [...new Set(supported.map(c => c.family))],
                onSelect: next => { setFamily(next); setChip(supported.find(c => c.family === next)!.id); setError(''); },
                onExpand: group => setExpanded(value => ({ ...value, [group]: !value[group] })) })}
            <div className="nodu-np-fields">
                <div className="nodu-np-control">
                    <label className="nodu-np-label" htmlFor="nodu-current-project">当前项目</label>
                    <input id="nodu-current-project" value={path} readOnly title={path}/>
                </div>
                <div className="nodu-np-control">
                    <label className="nodu-np-label" htmlFor="nodu-selected-chip">型号</label>
                    <NoduSelect id="nodu-selected-chip" aria-label="项目芯片型号" value={chip} disabled={busy || loading || !family}
                        onChange={value => { setChip(value); setError(''); }} options={chips.length ? chips.map(c => ({ value: c.id, label: c.name })) : [{ value: '', label: '请先选择芯片系列' }]}/>
                    {board && <p className="nodu-np-note">{board.flashKiB} KB Flash · {board.ramKiB} KB RAM</p>}
                </div>
                <p className="nodu-np-note">请选择硬件上的完整型号。芯片配置保存到当前项目，已有配置会先备份。</p>
                <p className="nodu-np-note">缺少构建配置时可查看源码，补充后即可编译和烧写。</p>
                {loading && <p role="status" className="nodu-np-note">正在加载芯片目录…</p>}
                {error && <p className="nodu-np-error scope-error" role="alert">{error}</p>}
                {!loading && !boards.length && <button type="button" className="scope-text-button" disabled={busy} onClick={() => retryCatalog(value => value + 1)}>重新加载芯片目录</button>}
            </div>
        </div>
        <div className="nodu-np-actions">
            <button type="button" className="theia-button secondary" disabled={busy} onClick={close}>取消</button>
            <button type="submit" className="theia-button main" disabled={!board || loading || busy || model.busy}>{busy ? '保存中…' : '保存芯片配置'}</button>
        </div>
    </form>;
}
