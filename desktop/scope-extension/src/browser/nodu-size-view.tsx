// SPDX-License-Identifier: MIT
// Capacity meters with the Flash tail reserve, and the largest symbols and files of a build
// (contracts §3.1 `capacity`, `build.size`, `sizeReport`).
import * as React from '@theia/core/shared/react';
import type { Capacity, SizeGroupKind, SizeReport } from '../common/nodu-embedded-protocol';
import { formatBytes } from './nodu-embedded-model';

/** A build at this Flash share carries its size report; the list then opens by itself. */
export const SIZE_ATTENTION_PERCENT = 80;

type Region = Capacity[string];

/** Bar widths against the whole chip region, so used, free and reserved read as three parts. */
export function capacitySegments(region: Region): { used: number; reserved: number } {
    const total = Math.max(region.total ?? region.size, 1);
    const reserved = Math.min(Math.max(region.reserved ?? 0, 0), total);
    return { used: Math.min(region.used, total - reserved) / total * 100, reserved: reserved / total * 100 };
}

const NOT_PROJECT: SizeGroupKind[] = ['hal', 'toolchain', 'linker', 'other'];

/** Project-relative source of a size row, or undefined for SDK, archive members and linker fill. */
export function sourceFile(file: string | null | undefined, report?: SizeReport): string | undefined {
    if (!file || file.includes('(') || /^(?:\/|[A-Za-z]:|\.\.)/.test(file) || !/\.(?:c|cc|cpp|cxx|s|h|hpp)$/i.test(file)) { return undefined; }
    const entry = report?.topFiles.find(row => row.file === file);
    const kind = entry ? report?.libraries.find(library => library.name === entry.library)?.kind : undefined;
    if (kind ? NOT_PROJECT.includes(kind) : /^Drivers\//.test(file)) { return undefined; }
    return file;
}

const baseName = (file: string): string => file.slice(file.lastIndexOf('/') + 1);

function Meter({ name, region }: { name: string; region: Region }): React.ReactElement {
    const { used, reserved } = capacitySegments(region);
    const kept = region.reserved ? formatBytes(region.reserved) : '';
    return <div className={`nodu-c-meter${region.percent > 90 ? ' nodu-c-meter-high' : ''}`}>
        <span>{name}</span>
        <span className="nodu-c-meter-bar" role="meter" aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(region.percent)}
            aria-label={`${name} 已用 ${region.percent.toFixed(1)}%${kept ? `，末尾 ${kept} 保留` : ''}`}>
            <span style={{ width: `${used}%` }}/>
            {reserved > 0 && <span className="nodu-c-meter-reserved" style={{ width: `${reserved}%` }}/>}
        </span>
        <span>{formatBytes(region.used)} / {formatBytes(region.size)}（{region.percent.toFixed(1)}%）</span>
        {kept && <span className="nodu-c-meter-kept" title={`程序与烧写不使用 Flash 末尾 ${kept}`}>保留 {kept}</span>}
    </div>;
}

export function CapacityMeters({ capacity }: { capacity: Capacity | undefined }): React.ReactElement | null {
    const flash = capacity?.FLASH, ram = capacity?.RAM;
    if (!flash || !ram) { return null; }
    return <div className="nodu-c-capacity" aria-label="容量"><Meter name="Flash" region={flash}/><Meter name="RAM" region={ram}/></div>;
}

function FileButton({ file, report, reveal }: { file: string | null; report: SizeReport; reveal(file: string): void }): React.ReactElement | null {
    if (!file) { return <span className="nodu-size-file nodu-c-muted">链接脚本</span>; }
    const source = sourceFile(file, report);
    return source
        ? <button className="scope-text-button nodu-size-file" title={source} aria-label={`打开 ${source}`} onClick={() => reveal(source)}>{baseName(source)}</button>
        : <span className="nodu-size-file nodu-c-muted" title={file}>{baseName(file)}</span>;
}

export function SizeDetails({ report, reveal, top = 10 }: { report: SizeReport; reveal(file: string): void; top?: number }): React.ReactElement {
    const symbols = report.topSymbols.slice(0, top), files = report.topFiles.slice(0, top);
    return <div className="nodu-size" aria-label="体积明细">
        <section aria-labelledby="nodu-size-symbols">
            <h4 id="nodu-size-symbols">最大符号</h4>
            {symbols.length ? <ol className="nodu-size-list">{symbols.map(symbol => <li key={`${symbol.name}@${symbol.address}`}>
                <span className="nodu-size-bytes">{formatBytes(symbol.bytes)}</span>
                <code className="nodu-size-name" title={[symbol.name, ...symbol.aliases].join('\n')}>{symbol.name}</code>
                {symbol.region === 'RAM' && <span className="nodu-size-tag">RAM</span>}
                <FileButton file={symbol.file} report={report} reveal={reveal}/>
            </li>)}</ol> : <p className="nodu-c-muted">无</p>}
        </section>
        <section aria-labelledby="nodu-size-files">
            <h4 id="nodu-size-files">最大文件</h4>
            {files.length ? <ol className="nodu-size-list">{files.map(file => <li key={file.file}>
                <span className="nodu-size-bytes">{formatBytes(file.flash)}</span>
                <FileButton file={file.file} report={report} reveal={reveal}/>
                <span className="nodu-size-detail">{file.ram ? `RAM ${formatBytes(file.ram)}` : ''}{file.library && file.library !== '工程代码' ? ` · ${file.library}` : ''}</span>
            </li>)}</ol> : <p className="nodu-c-muted">无</p>}
        </section>
    </div>;
}

export interface SizeSectionProps {
    capacity: Capacity | undefined;
    report: SizeReport | undefined;
    loading: boolean;
    error: string;
    /** `undefined` follows the Flash share; the user's toggle wins afterwards. */
    open: boolean | undefined;
    toggle(open: boolean): void;
    reveal(file: string): void;
}

/** Capacity first; the size list opens at ≥ 80 % Flash or on request. */
export function SizeSection(props: SizeSectionProps): React.ReactElement | null {
    const { capacity, report } = props;
    if (!capacity?.FLASH || !capacity.RAM) { return null; }
    const open = props.open ?? (capacity.FLASH.percent >= SIZE_ATTENTION_PERCENT);
    return <div className="nodu-size-section">
        <div className="nodu-size-head">
            <CapacityMeters capacity={capacity}/>
            <button className="scope-text-button nodu-size-toggle" aria-expanded={open} aria-controls="nodu-size-details" aria-busy={props.loading || undefined}
                onClick={() => props.toggle(!open)}>
                <i className={`codicon codicon-chevron-${open ? 'down' : 'right'}`} aria-hidden="true"/>体积明细
            </button>
        </div>
        {open && <div id="nodu-size-details">
            {props.error ? <p role="alert" className="nodu-c-error-text">{props.error}</p>
                : report ? <SizeDetails report={report} reveal={props.reveal}/>
                : <p role="status" className="nodu-c-muted">{props.loading ? '正在统计…' : ''}</p>}
        </div>}
    </div>;
}
