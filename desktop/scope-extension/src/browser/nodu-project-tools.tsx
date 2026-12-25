// SPDX-License-Identifier: MIT
// Project-level dialogs of the field-feedback toolchain: build-file upgrade (contracts §2,
// `upgradeProject`), firmware components (`listComponents` / `addComponent`) and the `nodu`
// command on PATH (`cliStatus` / `cliInstall`). Every write is previewed first and applied
// only after an explicit confirmation; the sidecar never overwrites files the user changed.
import * as React from '@theia/core/shared/react';
import type {
    AddComponentResult, CliShimInstallResult, CliShimStatus, ComponentFileAction, ComponentInfo, ComponentOption, EmbeddedMethod,
    ListComponentsResult, ProjectStatus, UpgradeAction, UpgradeResult
} from '../common/nodu-embedded-protocol';
import { NoduSelect } from './nodu-select';

export interface ToolsCaller { call<T>(method: EmbeddedMethod, args: Record<string, unknown>): Promise<T> }

const message = (error: unknown): string => error instanceof Error ? error.message : String(error);

/** First line of `nodu.json` that matches the field a manifest error names (`build.libraries.items[0].path`). */
export function manifestErrorLine(text: string, failure: string): number | undefined {
    const field = /nodu\.json[：:]\s*([A-Za-z_][\w.[\]]*)/.exec(failure)?.[1];
    if (!field) { return undefined; }
    let at = -1;
    for (const part of field.split('.')) {
        const [name, ...indexes] = part.split('[');
        const next = text.indexOf(`"${name}"`, at + 1);
        if (next < 0) { break; }
        at = next;
        for (const index of indexes.map(value => Number.parseInt(value, 10)).filter(Number.isFinite)) {
            let open = text.indexOf('{', at), item = 0;
            while (open >= 0 && item < index) { open = text.indexOf('{', open + 1); item++; }
            if (open >= 0) { at = open; }
        }
    }
    return at < 0 ? undefined : text.slice(0, at).split('\n').length;
}

/* ---------- 升级构建文件 ---------- */

const UPGRADE_GROUPS: { actions: UpgradeAction[]; title: string }[] = [
    { actions: ['replace', 'create'], title: '将更新' },
    { actions: ['keepModified'], title: '保留你的修改，新版本另存' },
];

export function UpgradeForm({ model, project, close, openFile, compare, applied }: {
    model: ToolsCaller; project: ProjectStatus; close(): void;
    openFile(relative: string): Promise<void>; compare(relative: string, proposal: string): Promise<void>; applied(): Promise<void>;
}): React.ReactElement {
    const [preview, setPreview] = React.useState<UpgradeResult>();
    const [result, setResult] = React.useState<UpgradeResult>();
    const [error, setError] = React.useState('');
    const [busy, setBusy] = React.useState(true);
    const mounted = React.useRef(true);
    React.useEffect(() => {
        mounted.current = true;
        void model.call<UpgradeResult>('upgradeProject', { path: project.path, apply: false })
            .then(value => { if (mounted.current) { setPreview(value); } })
            .catch(e => { if (mounted.current) { setError(message(e)); } })
            .finally(() => { if (mounted.current) { setBusy(false); } });
        return () => { mounted.current = false; };
    }, [project.path]);
    const apply = async (): Promise<void> => {
        if (busy) { return; }
        setBusy(true); setError('');
        try {
            const value = await model.call<UpgradeResult>('upgradeProject', { path: project.path, apply: true });
            if (!mounted.current) { return; }
            setResult(value); await applied();
        } catch (e) { if (mounted.current) { setError(message(e)); } }
        finally { if (mounted.current) { setBusy(false); } }
    };
    const shown = result ?? preview;
    const changes = shown?.files.filter(file => file.action !== 'current') ?? [];
    const current = shown?.files.filter(file => file.action === 'current') ?? [];
    return <div className="nodu-project-form nodu-upgrade">
        {shown && <p className="nodu-upgrade-version">构建文件 v{shown.from} → v{shown.to}{result ? <strong className="nodu-c-ok-text">　已升级</strong> : null}</p>}
        {busy && !shown && <p role="status" className="nodu-c-muted">正在检查…</p>}
        {shown && !changes.length && !result && <p role="status">构建文件已是最新。</p>}
        {!!shown?.notes.length && <ul className="nodu-upgrade-notes" aria-label="编译行为变化">{shown.notes.map(note => <li key={note}><i className="codicon codicon-warning" aria-hidden="true"/>{note}</li>)}</ul>}
        {shown && UPGRADE_GROUPS.map(group => {
            const files = changes.filter(file => group.actions.includes(file.action));
            return files.length ? <section key={group.title} className="nodu-upgrade-group" aria-label={group.title}>
                <h4>{group.title}</h4>
                <ul className="nodu-file-list">{files.map(file => <li key={file.path}>
                    <code>{file.path}</code>
                    <span className="nodu-file-action">{file.action === 'create' ? '新建' : file.action === 'replace' ? '替换' : '保留'}</span>
                    {result && file.proposal && <span className="nodu-file-buttons">
                        <button className="scope-text-button" onClick={() => void compare(file.path, file.proposal!)}>对比</button>
                        <button className="scope-text-button" onClick={() => void openFile(file.proposal!)}>打开新版本</button>
                    </span>}
                    {!result && file.proposal && <span className="nodu-c-muted nodu-file-note">新版本写到 {file.proposal}</span>}
                </li>)}</ul>
            </section> : null;
        })}
        {current.length > 0 && <details><summary>已是最新 {current.length} 个</summary><ul className="nodu-file-list">{current.map(file => <li key={file.path}><code>{file.path}</code></li>)}</ul></details>}
        {error && <p role="alert" className="nodu-c-error-text">{error}</p>}
        <div className="nodu-project-actions">
            {result || !changes.length ? <button className="theia-button main" autoFocus onClick={close}>关闭</button> : <>
                <button className="theia-button secondary" disabled={busy} onClick={close}>取消</button>
                <button className="theia-button main" disabled={busy} onClick={() => void apply()}>{busy ? '升级中…' : '升级'}</button>
            </>}
        </div>
    </div>;
}

/* ---------- 固件组件 ---------- */

export const COMPONENT_ACTIONS: Record<ComponentFileAction, string> = {
    create: '新建', replace: '更新', current: '不变', keepModified: '保留你的修改', edit: '修改', manual: '需手动处理',
};

export function defaultOptions(component: ComponentInfo | undefined): Record<string, number | boolean | string> {
    return Object.fromEntries((component?.options ?? []).map(option => [option.id, option.default]));
}

function OptionField({ option, value, disabled, change }: { option: ComponentOption; value: number | boolean | string; disabled: boolean; change(value: number | boolean | string): void }): React.ReactElement {
    if (option.type === 'boolean') {
        return <label className="nodu-project-check" title={option.description}><input type="checkbox" checked={value === true} disabled={disabled} onChange={e => change(e.currentTarget.checked)}/>{option.label}</label>;
    }
    if (option.type === 'enum') {
        return <div className="nodu-project-field" title={option.description}><span>{option.label}</span>
            <NoduSelect aria-label={option.label} value={String(value)} disabled={disabled} options={(option.values ?? []).map(item => ({ value: item.value, label: item.label }))} onChange={next => change(next)}/></div>;
    }
    return <label className="nodu-project-field" title={option.description}>{option.label}
        <input type="number" value={Number(value)} min={option.min} max={option.max} disabled={disabled} onChange={e => change(Number(e.currentTarget.value))}/></label>;
}

export function ComponentsForm({ model, project, close, openFile, applied }: {
    model: ToolsCaller; project: ProjectStatus; close(): void; openFile(relative: string): Promise<void>; applied(): Promise<void>;
}): React.ReactElement {
    const [components, setComponents] = React.useState<ComponentInfo[]>();
    const [selected, setSelected] = React.useState('');
    const [options, setOptions] = React.useState<Record<string, number | boolean | string>>({});
    const [preview, setPreview] = React.useState<AddComponentResult>();
    const [result, setResult] = React.useState<AddComponentResult>();
    const [error, setError] = React.useState('');
    const [busy, setBusy] = React.useState(true);
    const mounted = React.useRef(true);
    const load = async (): Promise<void> => {
        const list = await model.call<ListComponentsResult>('listComponents', { path: project.path });
        if (!mounted.current) { return; }
        setComponents(list.components);
        const first = list.components.find(item => item.available && !item.installed) ?? list.components[0];
        setSelected(previous => previous || first?.id || '');
        setOptions(previous => Object.keys(previous).length ? previous : defaultOptions(first));
    };
    React.useEffect(() => {
        mounted.current = true;
        void load().catch(e => { if (mounted.current) { setError(message(e)); } }).finally(() => { if (mounted.current) { setBusy(false); } });
        return () => { mounted.current = false; };
    }, [project.path]);
    const component = components?.find(item => item.id === selected);
    const run = async (task: () => Promise<void>): Promise<void> => {
        if (busy) { return; }
        setBusy(true); setError('');
        try { await task(); } catch (e) { if (mounted.current) { setError(message(e)); } }
        finally { if (mounted.current) { setBusy(false); } }
    };
    const choose = (id: string): void => {
        if (busy || id === selected) { return; }
        setSelected(id); setOptions(defaultOptions(components?.find(item => item.id === id))); setPreview(undefined); setResult(undefined); setError('');
    };
    const request = (apply: boolean): Promise<AddComponentResult> => model.call<AddComponentResult>('addComponent', { path: project.path, id: selected, options, apply });
    if (result) {
        return <div className="nodu-project-form nodu-components">
            <p className="nodu-c-ok-text"><i className="codicon codicon-pass" aria-hidden="true"/>已添加 {component?.name ?? result.id} v{result.version}</p>
            {result.notes.length > 0 && <ol className="nodu-component-steps" aria-label="下一步">{result.notes.map(note => <li key={note}>{note}</li>)}</ol>}
            <ul className="nodu-file-list">{result.files.filter(file => file.action !== 'current').map(file => <li key={file.path}>
                <button className="scope-text-button" onClick={() => void openFile(file.proposal ?? file.path)}><code>{file.path}</code></button>
                <span className="nodu-file-action">{COMPONENT_ACTIONS[file.action] ?? file.action}</span>
            </li>)}</ul>
            <div className="nodu-project-actions"><button className="theia-button main" autoFocus onClick={close}>关闭</button></div>
        </div>;
    }
    return <div className="nodu-project-form nodu-components">
        <div className="nodu-components-body">
            <ul className="nodu-component-list" role="listbox" aria-label="固件组件" aria-busy={busy && !components}>
                {components?.map(item => <li key={item.id} role="option" aria-selected={item.id === selected}>
                    <button className={item.id === selected ? 'nodu-component-on' : ''} disabled={busy} onClick={() => choose(item.id)}>
                        <span className="nodu-component-name">{item.name}</span>
                        <span className={`nodu-component-tag${!item.available ? ' nodu-c-muted' : item.modified ? ' nodu-c-warn-text' : item.installed ? ' nodu-c-ok-text' : ''}`}>
                            {!item.available ? '不适用' : item.installed ? `已添加 v${item.installedVersion ?? item.version}${item.modified ? ' · 有修改' : ''}` : `v${item.version}`}
                        </span>
                    </button>
                </li>)}
            </ul>
            <div className="nodu-component-detail">
                {component ? <>
                    <h4>{component.name}</h4>
                    <p>{component.description}</p>
                    {!component.available && <p className="nodu-c-error-text">{component.reason}</p>}
                    {component.requires.length > 0 && <p className="nodu-c-muted">同时添加：{component.requires.map(id => components?.find(item => item.id === id)?.name ?? id).join('、')}</p>}
                    {component.options.map(option => <OptionField key={option.id} option={option} value={options[option.id] ?? option.default} disabled={busy || !component.available}
                        change={value => { setOptions({ ...options, [option.id]: value }); setPreview(undefined); }}/>)}
                    {preview && <section className="nodu-upgrade-group" aria-label="将写入的文件">
                        <h4>将写入</h4>
                        <ul className="nodu-file-list">{preview.files.map(file => <li key={file.path}>
                            <code>{file.path}</code><span className="nodu-file-action">{COMPONENT_ACTIONS[file.action] ?? file.action}</span>
                            {(file.note || file.proposal) && <span className="nodu-c-muted nodu-file-note">{file.note ?? `新版本写到 ${file.proposal}`}</span>}
                        </li>)}</ul>
                    </section>}
                </> : !busy && <p className="nodu-c-muted">没有可添加的组件。</p>}
            </div>
        </div>
        {error && <p role="alert" className="nodu-c-error-text">{error}</p>}
        <div className="nodu-project-actions">
            <button className="theia-button secondary" disabled={busy && !!components} onClick={close}>取消</button>
            {preview
                ? <button className="theia-button main" disabled={busy || !project.trusted} title={project.trusted ? undefined : '先信任此工程'} onClick={() => void run(async () => {
                    const value = await request(true);
                    if (mounted.current) { setResult(value); await applied(); }
                })}>添加</button>
                : <button className="theia-button main" disabled={busy || !component?.available} onClick={() => void run(async () => { const value = await request(false); if (mounted.current) { setPreview(value); } })}>预览变更</button>}
        </div>
    </div>;
}

/* ---------- nodu 命令 ---------- */

const quote = (value: string): string => /^[\w@%+=:,./-]+$/.test(value) ? value : `"${value.replace(/(["\\$`])/g, '\\$1')}"`;

/** The single command a user can run when the automatic link fails without a conflict. */
export function manualCliStep(status: CliShimStatus | undefined): string | undefined {
    if (!status || status.platform === 'win32' || status.conflict || status.launcherReady === false) { return undefined; }
    if ('action' in status && (status as CliShimInstallResult).action === 'conflict') { return undefined; }
    const target = status.target;
    return target ? `ln -s ${quote(status.launcher)} ${quote(target)}` : undefined;
}

export function CliInstallForm({ model, close, copy }: { model: ToolsCaller; close(): void; copy(text: string): Promise<void> }): React.ReactElement {
    const [status, setStatus] = React.useState<CliShimStatus>();
    const [result, setResult] = React.useState<CliShimInstallResult>();
    const [error, setError] = React.useState('');
    const [busy, setBusy] = React.useState(true);
    const [copied, setCopied] = React.useState('');
    const mounted = React.useRef(true);
    const check = async (): Promise<void> => { const value = await model.call<CliShimStatus>('cliStatus', {}); if (mounted.current) { setStatus(value); } };
    React.useEffect(() => {
        mounted.current = true;
        void check().catch(e => { if (mounted.current) { setError(message(e)); } }).finally(() => { if (mounted.current) { setBusy(false); } });
        return () => { mounted.current = false; };
    }, []);
    const install = async (): Promise<void> => {
        if (busy) { return; }
        setBusy(true); setError(''); setResult(undefined);
        try { const value = await model.call<CliShimInstallResult>('cliInstall', {}); if (mounted.current) { setResult(value); setStatus(value); } }
        catch (e) { if (mounted.current) { setError(message(e)); } }
        finally { if (mounted.current) { setBusy(false); } }
    };
    const shown = result ?? status;
    const conflicted = Boolean(shown?.conflict || status?.conflict || result?.action === 'conflict');
    const conflictTarget = shown?.conflict ?? (result?.action === 'conflict' ? result.link : undefined);
    const manual = !conflicted && result?.action === 'manual' ? result.manual ?? [] : [];
    const step = !conflicted && (result?.action === 'manual' || Boolean(error)) ? manualCliStep(shown) : undefined;
    const copyText = async (text: string): Promise<void> => { await copy(text); if (mounted.current) { setCopied(text); } };
    const ok = !!shown?.installed && !conflicted;
    return <div className="nodu-project-form nodu-cli">
        <div className="nodu-cli-state" role="status">
            {!shown ? <span className="nodu-c-muted">{busy ? '正在检查…' : '状态未知'}</span>
                : ok ? <span className="nodu-c-ok-text"><i className="codicon codicon-pass" aria-hidden="true"/>已安装</span>
                : conflicted ? <span className="nodu-c-warn-text"><i className="codicon codicon-warning" aria-hidden="true"/>PATH 中已有其他 nodu</span>
                : <span className="nodu-c-muted"><i className="codicon codicon-circle-large-outline" aria-hidden="true"/>未安装</span>}
            {result && ['created', 'replaced', 'unchanged'].includes(result.action) && <span className="nodu-c-muted">{result.link ?? result.target}</span>}
        </div>
        {shown && <dl className="nodu-cli-facts">
            {shown.found && <><dt>当前 nodu</dt><dd><code>{shown.found}</code></dd></>}
            {conflictTarget && <><dt>冲突</dt><dd><code>{conflictTarget}</code></dd></>}
            <dt>{shown.platform === 'win32' ? '加入 PATH 的目录' : '链接位置'}</dt><dd><code>{shown.platform === 'win32' ? shown.directory : shown.target ?? shown.directory}</code></dd>
        </dl>}
        {shown?.message && <p className="nodu-cli-message">{shown.message}</p>}
        {conflicted && <p className="nodu-cli-message" aria-label="冲突处理建议">{shown?.platform === 'win32'
            ? '请先核实或移走冲突路径上的已有命令，或在用户 Path 中将 Nodu 命令目录置于更前位置；Nodu 不会覆盖已有同名命令。'
            : '请先核实或移走冲突路径上的已有命令，或将 ~/.local/bin 置于 PATH 更前位置；Nodu 不会覆盖已有同名命令。'}</p>}
        {manual.length > 0 && <ol className="nodu-cli-manual" aria-label="手动步骤">{manual.map(item => <li key={item}>{item}</li>)}</ol>}
        {!conflicted && result?.action === 'manual' && result.platform === 'win32' && <div className="nodu-cli-command"><code>{result.directory}</code>
            <button className="scope-text-button" onClick={() => void copyText(result.directory)}>{copied === result.directory ? '已复制' : '复制目录'}</button></div>}
        {step && <div className="nodu-cli-command" aria-label="手动执行"><code>{step}</code>
            <button className="scope-text-button" onClick={() => void copyText(step)}>{copied === step ? '已复制' : '复制命令'}</button></div>}
        {error && <p role="alert" className="nodu-c-error-text">{error}</p>}
        <div className="nodu-project-actions">
            <button className="theia-button secondary" disabled={busy} onClick={() => void (async () => { setBusy(true); setError(''); setResult(undefined); try { await check(); } catch (e) { setError(message(e)); } finally { if (mounted.current) { setBusy(false); } } })()}>重新检查</button>
            {ok ? <button className="theia-button main" autoFocus onClick={close}>关闭</button>
                : <button className="theia-button main" disabled={busy || !status?.launcherReady} onClick={() => void install()}>{busy && status ? '安装中…' : shown?.platform === 'win32' ? '检查并给出步骤' : '安装到 PATH'}</button>}
        </div>
    </div>;
}
