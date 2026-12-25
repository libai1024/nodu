// SPDX-License-Identifier: MIT
import { existsSync, readFileSync } from 'fs';
import { createRequire } from 'module';
import { basename, dirname, join } from 'path';

function readJson(file: string): { name?: string; version?: string; productName?: string } | undefined {
    try { return JSON.parse(readFileSync(file, 'utf8')); } catch { return undefined; }
}

/**
 * The `@scope/studio-extension` root: two levels above the bundled CLI
 * (`resources/cli/`), three above the development entry (`lib/node/cli/`).
 */
export function extensionRoot(): string {
    const candidates = [join(__dirname, '../..'), join(__dirname, '../../..')];
    try { candidates.push(dirname(createRequire(__filename).resolve('@scope/studio-extension/package.json'))); } catch { /* Not resolvable from here. */ }
    return candidates.find(path => readJson(join(path, 'package.json'))?.name === '@scope/studio-extension') ?? candidates[0];
}

/** Directory holding the `nodu` / `nodu.cmd` launchers and the bundled CLI. */
export function cliDirectory(root = extensionRoot()): string {
    if (basename(__dirname) === 'cli' && existsSync(join(__dirname, 'nodu')) && basename(dirname(__dirname)) === 'resources') return __dirname;
    return join(root, 'resources', 'cli');
}

export function cliVersion(root = extensionRoot()): { version: string; app?: { name: string; version: string } } {
    const own = readJson(join(root, 'package.json'));
    const appPackage = readJson(join(root, '..', '..', '..', 'package.json'));
    return { version: own?.version ?? '0.0.0', ...(appPackage?.name === 'nodu-ide' && appPackage.version ? { app: { name: appPackage.productName ?? 'Nodu', version: appPackage.version } } : {}) };
}
