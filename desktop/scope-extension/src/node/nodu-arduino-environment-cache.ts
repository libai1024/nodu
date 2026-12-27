// SPDX-License-Identifier: MIT
import { createHash, randomUUID } from 'node:crypto';
import { promises as fs } from 'node:fs';
import { basename, isAbsolute, join, relative } from 'node:path';
import { ArduinoTarget, isArduinoTarget } from './nodu-arduino-target';
import { arduinoResources } from './nodu-arduino-paths';

interface InputStamp { path: string; size: number; mtimeMs: number; ctimeMs: number; directory: boolean }
export type ArduinoEnvironmentScope = 'tools' | 'base';
export interface ArduinoReady { scope: ArduinoEnvironmentScope; targets: ArduinoTarget[] }
const receiptName = '.environment-ready.json';
const local = (name: string): boolean => !!name && !isAbsolute(name) && !name.split(/[\\/]/).includes('..');

/** An installed-environment hint, invalidated by app inputs, moves or missing tools. */
export async function arduinoEnvironmentIdentity(home: string, inputs: string[]): Promise<string | undefined> {
    try {
        const revision = process.platform === 'win32' ? 2 : 1; // Windows slim compiler identities changed.
        const hash = createHash('sha256').update(`nodu-environment-${revision}\0${process.platform}-${process.arch}\0${home}\0`);
        for (const input of inputs) { hash.update(await fs.readFile(input)).update('\0'); }
        return hash.digest('hex');
    } catch { return undefined; }
}

export function bundledEnvironmentIdentity(home: string, root: string): Promise<string | undefined> {
    const resources = arduinoResources();
    return arduinoEnvironmentIdentity(home, [join(root, `${process.platform}-${process.arch}`, 'manifest.json'),
        join(resources, 'libraries/manifest.json'), join(resources, 'cli-manifest.json')]);
}

/** Direct builds prove tool installation, but only bootstrap proves the default library profile. */
export async function arduinoReady(home: string, identity: string): Promise<ArduinoReady | undefined> {
    try {
        const file = join(home, receiptName), stat = await fs.lstat(file);
        if (!stat.isFile() || stat.isSymbolicLink() || stat.size > 4 * 1024 * 1024) { return; }
        const value = JSON.parse(await fs.readFile(file, 'utf8')) as ArduinoReady & {
            schema: number; identity: string; compiler: string; inputs: InputStamp[];
        };
        if (value.schema !== 3 || value.identity !== identity || !['tools', 'base'].includes(value.scope)
            || !Array.isArray(value.targets) || value.targets.length > 2 || !value.targets.every(isArduinoTarget)
            || !Array.isArray(value.inputs) || !value.inputs.length || value.inputs.length > 10000
            || !value.inputs.some(item => !item.directory && item.path === value.compiler)
            || !value.inputs.some(item => !item.directory && basename(item.path) === 'boards.txt')) { return; }
        const files = value.inputs.filter(item => !item.directory).map(item => item.path.replace(/\\/g, '/'));
        for (const chip of value.targets) {
            const compiler = chip === 'esp32c3' ? 'esp-rv32' : 'esp-x32';
            if (!files.some(file => file.startsWith('data/internal/esp32_' + compiler + '_') && /\/bin\/[^/]+-g\+\+(?:\.exe)?$/i.test(file))
                || !files.some(file => file.startsWith('data/internal/esp32_' + chip + '-libs_') && file.endsWith('/flags/cpp_flags'))) { return; }
        }
        const results = await Promise.all(value.inputs.map(async input => {
            if (!input || typeof input.path !== 'string' || !local(input.path)) { return false; }
            const current = await fs.lstat(join(home, input.path));
            return !current.isSymbolicLink() && current.isDirectory() === input.directory && (current.isDirectory() || current.isFile())
                && current.size === input.size && current.mtimeMs === input.mtimeMs && current.ctimeMs === input.ctimeMs;
        }));
        if (results.every(Boolean)) { return { scope: value.scope, targets: value.targets }; }
    } catch { /* Missing or stale receipt: use the offline inputs again. */ }
    return undefined;
}

export async function arduinoEnvironmentScope(home: string, identity: string): Promise<ArduinoEnvironmentScope | undefined> {
    return (await arduinoReady(home, identity))?.scope;
}

export async function hasArduinoEnvironmentReceipt(home: string, identity: string): Promise<boolean> {
    return await arduinoEnvironmentScope(home, identity) === 'base';
}

/** Keep metadata for the installed closure and executables, not a boolean 'ready'. */
export async function rememberArduinoEnvironment(home: string, identity: string, database: unknown,
    scope: ArduinoEnvironmentScope = 'base', targets: ArduinoTarget[] = []): Promise<boolean> {
    if (!Array.isArray(database) || !database.length) { return false; }
    const inputs = new Map<string, InputStamp>();
    const add = async (file: string): Promise<void> => {
        const name = relative(home, file);
        if (!local(name)) { throw new Error('Arduino environment input is outside its home'); }
        if (inputs.has(name)) { return; }
        const stat = await fs.lstat(file);
        if (stat.isSymbolicLink() || !stat.isFile() && !stat.isDirectory()) { throw new Error('Unsupported Arduino environment input'); }
        inputs.set(name, { path: name, size: stat.size, mtimeMs: stat.mtimeMs, ctimeMs: stat.ctimeMs, directory: stat.isDirectory() });
    };
    const scanTools = async (directory: string, allFiles = false): Promise<void> => {
        await add(directory);
        for (const item of await fs.readdir(directory, { withFileTypes: true })) {
            const file = join(directory, item.name);
            if (item.isDirectory()) { await scanTools(file, allFiles); }
            else if (item.isSymbolicLink()) {
                // Bundled GCC has *-cc -> *-gcc aliases. Track the directory and regular
                // sibling, never traverse redirected directories or chains of links.
                const target = await fs.readlink(file);
                if (!target || /[\\/:]/.test(target) || target === '.' || target === '..') { throw new Error('Unsafe tool alias'); }
                await add(join(directory, target));
            } else if (allFiles || /\.(exe|dll|so|dylib)$/.test(item.name) || (await fs.lstat(file)).mode & 0o111) { await add(file); }
        }
    };
    try {
        const internal = join(home, 'data/internal');
        let compiler: string | undefined, core = false;
        for (const command of database) {
            const executable = command?.arguments?.[0];
            if (typeof executable !== 'string' || !isAbsolute(executable) || !local(relative(internal, executable))) { continue; }
            const file = process.platform === 'win32' && !/\.exe$/i.test(executable) ? `${executable}.exe` : executable;
            await add(file);
            compiler ??= relative(home, file);
        }
        if (!compiler || inputs.get(compiler)?.directory) { return false; }
        // The CLI also needs builtin discovery tools and its own managed executable.
        for (const directory of [join(home, 'data/packages/builtin/tools'), join(home, 'bin')]) {
            if (await fs.lstat(directory).catch(error => { if (error.code !== 'ENOENT') { throw error; } })) {
                await scanTools(directory, true);
            }
        }
        for (const item of await fs.readdir(internal, { withFileTypes: true })) {
            if (!item.isDirectory()) { continue; }
            const directory = join(internal, item.name); await add(directory);
            for (const child of await fs.readdir(directory, { withFileTypes: true })) {
                const file = join(directory, child.name);
                if (child.isFile() && /^(?:package\.json|installed\.json|library\.properties|boards\.txt|platform(?:\.local)?\.txt|(?:esptool|mkspiffs|mklittlefs)(?:\.exe)?)$/.test(child.name)) {
                    await add(file); if (child.name === 'boards.txt') { core = true; }
                } else if (child.isDirectory() && ['bin', 'libexec', 'flags'].includes(child.name)) { await scanTools(file, child.name === 'flags'); }
                else if (child.isDirectory()) {
                    // Profile libraries have one archive-root directory below the install directory.
                    const properties = join(file, 'library.properties');
                    if (await fs.lstat(properties).then(s => s.isFile()).catch(() => false)) { await add(file); await add(properties); }
                }
            }
        }
        if (!core || inputs.size > 10000) { return false; }
        const file = join(home, receiptName), temporary = `${file}.${randomUUID()}.tmp`;
        try {
            await fs.writeFile(temporary, JSON.stringify({ schema: 3, identity, scope, targets, compiler, inputs: [...inputs.values()] }), { flag: 'wx' });
            await fs.rename(temporary, file);
        } finally { await fs.rm(temporary, { force: true }); }
        return await arduinoEnvironmentScope(home, identity) === scope;
    } catch { return false; /* An unusual/moving installation uses the normal bootstrap next time. */ }
}
