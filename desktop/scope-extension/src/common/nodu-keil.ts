// SPDX-License-Identifier: MIT
import type { ProjectStatus } from './nodu-embedded-protocol';

export interface KeilStatus {
    supported: boolean;
    generated: boolean;
    autoSync: boolean;
    canOpen: boolean;
    projectFile?: string;
    reason?: string;
}
export interface KeilResult { path: string; changed: boolean; created: boolean }

export function supportsKeil(project: ProjectStatus | undefined): boolean {
    return !!project && ['STM32F103C8Tx', 'STM32F407ZGTx'].includes(project.chip?.id ?? '') && !project.manifest?.build?.sourceOnly && !project.manifest?.build?.external && (!project.manifest?.build?.adapter || project.manifest.build.adapter === 'nodu-hal-f103-72mhz-v1');
}

/** `scan` directories hold one library per first-level subdirectory; `items` are library roots. */
export interface KeilLibraryRoots { scan: string[]; items: string[] }
const conventionLibraryDirs = ['ThirdParty', 'Lib'];

function projectPath(value: unknown): string | undefined {
    if (typeof value !== 'string') return undefined;
    const path = value.replace(/^(?:\.\/)+/, '').replace(/\/+$/, '');
    if (!path || /^[A-Za-z]:|[\\\r\n;]|\$</.test(path) || path.split('/').some(part => !part || part === '.' || part === '..')) return undefined;
    return path;
}

/** Library locations from nodu.json `build.libraries`; projects without it have none. */
export function keilLibraryRoots(manifest: unknown): KeilLibraryRoots {
    const libraries = (manifest as { build?: { libraries?: { scan?: unknown; items?: unknown } } } | undefined)?.build?.libraries;
    if (!libraries || typeof libraries !== 'object') return { scan: [], items: [] };
    const paths = (values: unknown[]) => [...new Set(values.map(projectPath).filter((path): path is string => !!path))];
    return {
        scan: paths(Array.isArray(libraries.scan) ? libraries.scan : []),
        items: paths(Array.isArray(libraries.items) ? libraries.items.map(item => (item as { path?: unknown } | null)?.path) : []),
    };
}

const under = (path: string, dir: string) => path.toLowerCase().startsWith(dir.toLowerCase() + '/');

/** The deepest declared root containing a project-relative file wins; the root keeps the on-disk spelling. */
export function keilLibraryOf(file: string, roots: KeilLibraryRoots): string | undefined {
    const path = file.replace(/\\/g, '/'), parts = path.split('/');
    let depth = 0;
    for (const item of roots.items) if (under(path, item)) depth = Math.max(depth, item.split('/').length);
    for (const dir of roots.scan) if (under(path, dir)) depth = Math.max(depth, dir.split('/').length + 1);
    return depth && depth < parts.length ? parts.slice(0, depth).join('/') : undefined;
}

/** Source edits also rerun the C99 compatibility gate; unchanged output remains a no-op. */
export function affectsKeil(relative: string, structureChanged: boolean, manifest?: unknown): boolean {
    const path = relative.replace(/\\/g, '/');
    if (/^(MDK-ARM|build|\.nodu|\.git|\.cache|\.theia|\.vscode)(\/|$)/i.test(path)) { return false; }
    if (/\.ld$/i.test(path) || /(^|\/)(nodu\.json|CMakeLists\.txt|CMakePresets\.json|stm32f[14]xx_hal_conf\.h)$|\.cmake$/i.test(path)
        || /\.(?:c|h|s)$/i.test(path)) return true;
    if (!structureChanged) return false;
    // Without the manifest, assume the convention directories may hold libraries.
    const roots = manifest === undefined ? { scan: conventionLibraryDirs, items: [] } : keilLibraryRoots(manifest);
    return [...roots.scan, ...roots.items].some(dir => path.toLowerCase() === dir.toLowerCase() || under(path, dir) || under(dir, path));
}
