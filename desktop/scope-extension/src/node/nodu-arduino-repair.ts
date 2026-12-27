// SPDX-License-Identifier: MIT
import { randomUUID } from 'node:crypto';
import { constants, promises as fs } from 'node:fs';
import { dirname, join } from 'node:path';
import type { ArduinoOfflineManifest } from './nodu-arduino-offline';
import { checkedArduinoFile, digest } from './nodu-arduino-files';
import { ArduinoTarget, arduinoProfileToolVersion } from './nodu-arduino-target';

const exe = process.platform === 'win32' ? '.exe' : '';
const optional = (error: NodeJS.ErrnoException): undefined => { if (error.code !== 'ENOENT') { throw error; } };

/** A directory is enough for CLI profile resolution, even when an executable is missing.
 * Only probe the tools declared by this bundle. Let CLI install entirely absent packages. */
export async function damagedArduinoTools(home: string, manifest: ArduinoOfflineManifest, chip: ArduinoTarget): Promise<string[]> {
    const required = new Map<string, string[]>();
    const compiler = chip === 'esp32c3' ? 'riscv32-esp-elf' : 'xtensa-esp32s3-elf';
    required.set(chip === 'esp32c3' ? 'esp-rv32' : 'esp-x32',
        ['g++', 'gcc', 'addr2line', 'objcopy', 'size'].map(tool => 'bin/' + compiler + '-' + tool + exe));
    required.set(chip + '-libs', ['flags/cpp_flags', 'flags/c_flags', 'flags/ld_flags']);
    for (const name of ['esptool', 'mkspiffs', 'mklittlefs']) {
        required.set(name === 'esptool' ? 'esptool_py' : name, [name + exe]);
    }
    const paths: string[] = [];
    const internal = await fs.readdir(join(home, 'data/internal')).catch(optional) ?? [];
    for (const { id } of manifest.components ?? []) {
        const match = /^(builtin|esp32):([a-z0-9_-]+)@([\w.-]+)$/.exec(id);
        if (!match) { continue; }
        const [, packager, name, version] = match;
        if (packager === 'builtin') {
            const dir = 'data/packages/builtin/tools/' + name + '/' + version;
            const stat = await fs.lstat(join(home, dir)).catch(optional);
            if (stat) { paths.push(dir + '/' + name + exe); }
            continue;
        }
        const files = required.get(name); if (!files) { continue; }
        const prefix = 'esp32_' + name + '_' + arduinoProfileToolVersion(manifest, name, version) + '_';
        for (const folder of internal) {
            if (folder.startsWith(prefix) && /^[a-f0-9]{16}$/.test(folder.slice(prefix.length))) {
                paths.push(...files.map(file => 'data/internal/' + folder + '/' + file));
            }
        }
    }
    const damaged: string[] = [];
    for (const path of paths) {
        const file = await checkedArduinoFile(home, path, false).catch(optional);
        const stat = file && await fs.lstat(file).catch(optional);
        if (!stat || stat.size === 0 || (!exe && !path.includes('/flags/') && !(stat.mode & 0o111))) { damaged.push(path); }
    }
    return damaged;
}

/** Only copy regular files from a clean, successful CLI install. Never move or remove
 * a directory in a user's existing profile. A cancelled repair can be retried. */
export async function restoreArduinoTools(home: string, clean: string, files: readonly string[], signal: AbortSignal): Promise<void> {
    for (const name of files) {
        signal.throwIfAborted();
        const source = await checkedArduinoFile(clean, name, false);
        const stat = await fs.lstat(source).catch(optional);
        if (!stat?.isFile()) { throw new Error('离线工具修复失败，未找到 ' + name); }
        const target = await checkedArduinoFile(home, name, true);
        const temporary = join(dirname(target), '.nodu-' + randomUUID() + '.tmp');
        try {
            await fs.copyFile(source, temporary, constants.COPYFILE_EXCL | constants.COPYFILE_FICLONE);
            signal.throwIfAborted();
            await checkedArduinoFile(home, name, false);
            await fs.rename(temporary, target);
        } finally { await fs.rm(temporary, { force: true }); }
    }
}

/** A user-requested verification compares a clean CLI expansion, including SDK headers
 * and static libraries, against the installed regular files. Never enumerate the user's
 * extra files and never treat alias destinations as writable. CLI owns new packages. */
export async function changedArduinoTools(home: string, clean: string, signal: AbortSignal): Promise<string[]> {
    const changed: string[] = [];
    const visit = async (name: string): Promise<void> => {
        signal.throwIfAborted();
        const source = join(clean, name), target = join(home, name);
        const reference = await fs.lstat(source);
        if (reference.isSymbolicLink()) { return; }
        const original = await fs.lstat(target).catch(optional);
        if (original?.isSymbolicLink() || original && original.isDirectory() !== reference.isDirectory()) {
            throw new Error('Arduino 工具目录包含异常链接或文件，请检查 ' + name);
        }
        if (reference.isDirectory()) {
            if (!original && /^data\/internal\/[^/]+$/.test(name)) { return; }
            for (const entry of await fs.readdir(source)) {
                if (entry === 'installed.json' || /[\\:\r\n]/.test(entry)) { continue; }
                await visit(name + '/' + entry);
            }
        } else if (reference.isFile()) {
            // Espressif ships some libc.a/libg.a pairs as hard links. Replacements
            // are atomic renames, so a repaired path never mutates its siblings.
            if (original && (!original.isFile() || original.nlink > reference.nlink)) { throw new Error('Arduino 文件可能被共享，请检查 ' + name); }
            if (!original || original.size !== reference.size || (original.mode & 0o111) !== (reference.mode & 0o111)
                || await digest(source, signal) !== await digest(target, signal)) { changed.push(name); }
        }
    };
    // Only the clean scratch copy determines what may be repaired. Validate shared
    // ancestors individually so a junction cannot redirect even the comparison.
    for (const path of ['data', 'data/packages', 'data/packages/builtin']) {
        const stat = await fs.lstat(join(home, path)).catch(optional);
        if (stat && !stat.isDirectory()) { throw new Error('Arduino 工具目录无效。'); }
    }
    for (const path of ['data/internal', 'data/packages/builtin/tools']) {
        if (await fs.lstat(join(clean, path)).catch(optional)) { await visit(path); }
    }
    return changed;
}
