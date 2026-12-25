// SPDX-License-Identifier: MIT
// Rules the project settings dialog shares with the sidecar (contracts §1): Flash reserve
// sizes per erase unit (`reserve.rs::options_kib`), library discovery under the convention
// directories (`manifest.rs::libraries`) and the minimal `build.libraries` edit.
import type { HookConfig, LibrariesConfig, LibraryItem, ProjectStatus } from '../common/nodu-embedded-protocol';

export const CONVENTION_LIBRARY_DIRS = ['ThirdParty', 'Lib'];
export const LIBRARY_OPTIMIZE = ['default', 's', '2', 'g'] as const;
export type LibraryOptimize = typeof LIBRARY_OPTIMIZE[number];

/** Chip Flash as the sidecar reports it; `pageSize` (F1) and `sectors` (F4) come from the chip pack. */
export interface FlashLayout { size: number; base?: number; pageSize?: number; sectors?: number[] }

export const flashLayout = (project: ProjectStatus): FlashLayout => project.chip.flash as FlashLayout;

/** Reserve sizes (KiB) covering whole erase units at the end of Flash and leaving the first unit free. */
export function reserveOptions(flash: FlashLayout): number[] {
    if (flash.sectors?.length) {
        let total = 0;
        return flash.sectors.slice(1).reverse().map(size => (total += size) / 1024);
    }
    const step = Math.max(1, Math.ceil(Math.max(flash.pageSize ?? 1, 1) / 1024));
    const out: number[] = [];
    for (let n = 1; n < Math.ceil(flash.size / (1024 * step)); n++) { out.push(n * step); }
    return out;
}

export const hex32 = (value: number): string => `0x${value.toString(16).toUpperCase().padStart(8, '0')}`;

/** First reserved address for `kib` KiB at the end of Flash. */
export function reserveStart(flash: FlashLayout, kib: number): number {
    return (flash.base ?? 0x0800_0000) + flash.size - kib * 1024;
}

export interface LibraryRow {
    path: string;
    name: string;
    /** Found under a `scan` directory (not only declared in `items`). */
    scanned: boolean;
    warnings: 'off' | 'on';
    optimize: LibraryOptimize;
}

/** Libraries in the order CMake resolves them: scanned directories (sorted), then `items`. */
export async function scanLibraries(config: LibrariesConfig | undefined, scan: readonly string[], listDirs: (dir: string) => Promise<string[]>): Promise<LibraryRow[]> {
    const rows: LibraryRow[] = [];
    const items = config?.items ?? [];
    const row = (path: string, scanned: boolean): LibraryRow => {
        const item = items.find(entry => entry.path === path);
        return { path, name: path.slice(path.lastIndexOf('/') + 1), scanned, warnings: item?.warnings ?? 'off', optimize: item?.optimize ?? 'default' };
    };
    for (const dir of scan) {
        const children = (await listDirs(dir).catch(() => [] as string[])).filter(name => !name.startsWith('.')).sort();
        for (const child of children) { rows.push(row(`${dir}/${child}`, true)); }
    }
    for (const item of items) { if (!rows.some(entry => entry.path === item.path)) { rows.push(row(item.path, false)); } }
    return rows;
}

/** `scan` as the sidecar reads it: a missing `libraries` scans nothing, a missing `scan` is `[]`. */
export const scanDirs = (config: LibrariesConfig | undefined): string[] => config?.scan ?? [];

/**
 * `build.libraries` after the dialog's edits. Other item fields (sources, defines, …) are kept;
 * a scanned library returns to having no item once its settings are back to the defaults.
 */
export function nextLibraries(config: LibrariesConfig | undefined, scan: readonly string[], rows: readonly LibraryRow[]): LibrariesConfig | undefined {
    const original = config?.items ?? [];
    const items: LibraryItem[] = original.map(item => ({ ...item }));
    for (const row of rows) {
        const index = items.findIndex(item => item.path === row.path);
        const item: LibraryItem = index >= 0 ? items[index] : { path: row.path };
        if (row.warnings === 'off') { delete item.warnings; } else { item.warnings = row.warnings; }
        if (row.optimize === 'default') { delete item.optimize; } else { item.optimize = row.optimize; }
        const bare = Object.keys(item).length === 1;
        const wasSet = index >= 0 && (original[index].warnings !== undefined || original[index].optimize !== undefined);
        if (index < 0 && !bare) { items.push(item); }
        else if (index >= 0 && bare && row.scanned && wasSet) { items.splice(index, 1); }
    }
    if (!config && !scan.length && !items.length) { return undefined; }
    const next: LibrariesConfig = { ...config, scan: [...scan] };
    if (items.length || config?.items) { next.items = items; }
    return next;
}

/** True when saving would change `build.libraries` (unchanged fields are never sent: v1 build files reject v2 fields). */
export function librariesChanged(config: LibrariesConfig | undefined, next: LibrariesConfig | undefined): boolean {
    const normal = (value: LibrariesConfig | undefined): string => JSON.stringify(value ? { scan: value.scan ?? [], items: value.items ?? [] } : { scan: [], items: [] });
    return normal(config) !== normal(next);
}

export const preBuildHooks = (project: ProjectStatus): HookConfig[] => project.manifest.build?.hooks?.preBuild ?? [];

/** argv as one readable line; arguments with spaces are quoted. */
export const commandLine = (run: readonly string[]): string => run.map(arg => /[\s"']/.test(arg) ? JSON.stringify(arg) : arg).join(' ');

/** Board-pack facts worth showing (clock, BOOT, sources); fields are optional in older packs. */
export interface BoardFacts {
    clock?: { source?: string; note?: string; verified?: string | null; sysclk?: number };
    boot?: { note?: string; verified?: string | null; boot0?: string };
    sources?: { title: string; url?: string; checked?: string; note?: string }[];
}
export const boardFacts = (project: ProjectStatus): BoardFacts => project.board as BoardFacts;
