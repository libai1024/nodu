// SPDX-License-Identifier: MIT
import { promises as fs } from 'node:fs';
import { basename, dirname, extname, isAbsolute, join, relative, resolve } from 'node:path';
import { parse, ParseError } from 'jsonc-parser';
import { parseDocument, stringify } from 'yaml';
import { arduinoInputDigest, readArduinoProject } from './nodu-arduino-project';
import { readArduinoLibraryProfile } from './nodu-arduino-libraries';
import type { SketchPreview } from '../common/nodu-launcher-protocol';
import { ESP32_ARDUINO_CORE_VERSION, ESP32_ARDUINO_INDEX_URL, validProjectName } from '../common/nodu-project-catalog';
import { boardCatalog, catalogBoards, catalogOptions } from './nodu-arduino-boards';
import { createSourceProject, parseProjectRequest } from './nodu-project-generator';

const inside = (dir: string, file: string): boolean => {
    const rel = relative(dir, file);
    return !!rel && !rel.startsWith('..') && !isAbsolute(rel);
};

async function vscode(root: string): Promise<Record<string, unknown>> {
    const file = join(root, '.vscode/arduino.json');
    const stat = await fs.lstat(file).catch(() => undefined);
    if (!stat || !stat.isFile() || stat.size > 128 * 1024 || await fs.realpath(file) !== file) return {};
    const errors: ParseError[] = [];
    const config = parse(await fs.readFile(file, 'utf8'), errors, { allowTrailingComma: true });
    return !errors.length && config && typeof config === 'object' ? config : {};
}

/** Inspect only inert metadata. Never execute prebuild/postbuild, or adopt the user's output path. */
export async function inspectSketch(selected: string): Promise<SketchPreview | undefined> {
    const input = await fs.realpath(selected);
    const isDir = (await fs.stat(input)).isDirectory();
    if (!isDir && extname(input).toLowerCase() !== '.ino') return undefined;
    const root = isDir ? input : dirname(input);
    if (await fs.lstat(join(root, 'nodu.json')).catch(() => undefined)) return undefined;
    const config = await vscode(root);
    let entry = isDir ? join(root, basename(root) + '.ino') : input;
    if (isDir && typeof config.sketch === 'string') {
        const candidate = resolve(root, config.sketch.replace(/\\/g, '/'));
        if (inside(root, candidate) && /\.ino$/i.test(candidate)) entry = candidate;
    }
    if (!(await fs.lstat(entry).catch(() => undefined))?.isFile()) {
        const sketches = (await fs.readdir(root, { withFileTypes: true })).filter(f => f.isFile() && /\.ino$/i.test(f.name));
        if (!sketches.length) return undefined;
        if (sketches.length !== 1) throw new Error('有多个 .ino 文件，请直接选择主文件。');
        entry = join(root, sketches[0].name);
    }
    if (await fs.realpath(entry) !== entry) throw new Error('不能通过链接导入工程外的文件。');
    const fqbn = typeof config.board === 'string' ? config.board + (config.configuration ? ':' + config.configuration : '') : '';
    const preview: SketchPreview = { entry, name: basename(entry, extname(entry)), note: '仅复制源码、src、libraries 和 data。不会执行导入工程的脚本。' };
    if (!validProjectName(preview.name)) preview.name = 'ImportedSketch';
    if (fqbn && /^esp32:esp32:[a-z0-9_]+(?::[A-Za-z0-9_=,.-]+)?$/.test(fqbn)) {
        const catalog = await boardCatalog('', ESP32_ARDUINO_CORE_VERSION);
        for (const chip of ['esp32c3','esp32s3']) {
            const board = catalogBoards(catalog, chip).find(b => b.fqbn === fqbn.split(':').slice(0, 3).join(':'));
            if (!board) continue;
            preview.chip = chip;
            try { catalogOptions(catalog, fqbn, chip); preview.fqbn = fqbn; }
            catch { preview.note += ' 旧板卡参数不兼容，将使用所选开发板默认值。'; preview.fqbn = board.fqbn; }
        }
        if (!preview.chip) preview.note += ' 未匹配旧板型，请手动选择目标。';
    }
    if (typeof config.port === 'string' && /^(COM[1-9]\d*|\/dev\/[\w.-]+)$/i.test(config.port)) preview.port = config.port;
    return preview;
}

export async function importSketch(selected: string, parent: string, chip: string, suggested?: string): Promise<string> {
    const plan = await inspectSketch(selected);
    if (!plan || !['esp32s3','esp32c3'].includes(chip)) throw new Error('请选择 ESP32-C3 或 S3 的 .ino 工程。');
    const src = dirname(plan.entry), target = await fs.realpath(parent);
    if (target === src || inside(src, target)) throw new Error('导入位置不能位于原工程内。');
    const staging = await fs.mkdtemp(join(target, '.nodu-import-'));
    const name = suggested || plan.name;
    const dest = join(target, name);
    try {
        const { path } = await createSourceProject(parseProjectRequest({ parent: staging, name, chip, framework: 'arduino', template: 'empty' }));
        await fs.unlink(join(path, name + '.ino'));
        await copySources(src, path, plan.entry, name);
        const profileFile = join(path, 'sketch.yaml'), profile = parseDocument(await fs.readFile(profileFile, 'utf8'));
        if (plan.chip === chip && plan.fqbn) profile.setIn(['profiles','nodu','fqbn'], plan.fqbn);
        // With --profile, the CLI only accepts local libraries through sketch.yaml.
        const libraries = await fs.readdir(join(path, 'libraries'), { withFileTypes: true }).catch((error: NodeJS.ErrnoException) => {
            if (error.code !== 'ENOENT') throw error;
            return [];
        });
        for (const lib of libraries.filter(item => item.isDirectory()).sort((a, b) => a.name.localeCompare(b.name))) {
            if (/[\\\r\n]/.test(lib.name)) throw new Error('项目库目录名无效。');
            profile.addIn(['profiles', 'nodu', 'libraries'], { dir: 'libraries/' + lib.name });
        }
        await fs.writeFile(profileFile, profile.toString());
        const [, , board, configuration] = String(profile.getIn(['profiles','nodu','fqbn'])).split(':');
        await fs.writeFile(join(path,'.vscode','arduino.json'), JSON.stringify({ sketch: name + '.ino', board: 'esp32:esp32:' + board, configuration }, null, 2) + '\n');
        if (await fs.lstat(dest).catch(() => undefined)) throw new Error('目标工程已存在，请选择其他目录。原工程未修改。');
        await fs.rename(path, dest);
        return dest;
    } finally { await fs.rm(staging, { recursive: true, force: true }); }
}

async function copySources(src: string, path: string, primary: string, name: string): Promise<void> {
    let count = 0, total = 0;
    async function copy(from: string, to: string, depth = 0): Promise<void> {
        if (depth > 24) throw new Error('工程目录过深。');
        for (const entry of await fs.readdir(from, { withFileTypes: true })) {
            if (entry.name.startsWith('.') || ['build','node_modules','out','dist','target'].includes(entry.name)) continue;
            const file = join(from, entry.name);
            if (entry.isSymbolicLink()) throw new Error('工程包含符号链接，请将源文件复制到工程后导入。');
            if (entry.isDirectory()) {
                if (!depth && !['src','libraries','data'].includes(entry.name)) continue;
                await fs.mkdir(join(to, entry.name));
                await copy(file, join(to, entry.name), depth + 1);
            } else if (entry.isFile() && (depth || /\.(?:ino|c|h|cpp|hpp|s|cc|cxx|inc|ipp|tpp|csv)$/i.test(entry.name))) {
                const stat = await fs.lstat(file);
                if (++count > 10000 || (total += stat.size) > 128 * 1024 * 1024 || !stat.isFile() || stat.size > 32 * 1024 * 1024) throw new Error('工程文件超出导入范围。');
                await fs.copyFile(file, join(to, file === primary ? name + '.ino' : entry.name), fs.constants.COPYFILE_EXCL);
            }
        }
    }
    await copy(src, path);
}

/** A successful build is the dependency check. Reconstruct only portable profile fields. */
export async function exportSketch(source: string, parent: string, digest: string, cancelled: () => boolean): Promise<string> {
    const project = await readArduinoProject(source), pinned = await readArduinoLibraryProfile(source);
    const target = await fs.realpath(parent), name = basename(project.path);
    if (!validProjectName(name) || !isAbsolute(parent) || target === project.path || inside(project.path, target)) throw new Error('请选择工程外的目标文件夹。');
    const dest = join(target, name);
    if (await fs.lstat(dest).catch(() => undefined)) throw new Error('目标已存在，请选择其他文件夹。');
    const staging = await fs.mkdtemp(join(target, '.nodu-export-'));
    try {
        const { path } = await createSourceProject(parseProjectRequest({ parent: staging, name, chip: project.chip, framework: 'arduino', template: 'empty' }));
        await fs.unlink(join(path, name + '.ino'));
        await copySources(project.path, path, join(project.path, name + '.ino'), name);
        const libraries: (string | { dependency: string } | { dir: string })[] = pinned.libraries.map(lib => {
            const text = lib.name + ' (' + lib.version + ')';
            return lib.direct ? text : { dependency: text };
        });
        for (const local of pinned.local) {
            const dir = local.dir.replace(/\\/g, '/');
            if (!/^(\.\/)?(?:libraries|src)\//.test(dir) || !inside(path, resolve(path, dir)) || !(await fs.stat(resolve(path, dir)).catch(() => undefined))?.isDirectory()) {
                throw new Error('项目引用外部库，请先将它放入工程的 libraries 文件夹并使用相对路径。');
            }
            libraries.push({ dir });
        }
        const profile = { fqbn: project.fqbn, platforms: [{ platform: 'esp32:esp32 (' + pinned.coreVersion + ')', platform_index_url: ESP32_ARDUINO_INDEX_URL }], libraries };
        await fs.writeFile(join(path, 'sketch.yaml'), stringify({ default_profile: project.profile, profiles: { [project.profile]: profile } }));
        const [, , board, configuration] = project.fqbn.split(':');
        await fs.writeFile(join(path, '.vscode', 'arduino.json'), JSON.stringify({ sketch: name + '.ino', board: 'esp32:esp32:' + board, configuration }, null, 2) + '\n');
        const loaded = await readArduinoProject(path);
        if (loaded.fqbn !== project.fqbn || await arduinoInputDigest(project.path) !== digest || cancelled()) throw new Error('导出已中止，请保存并重新编译。');
        if (await fs.lstat(dest).catch(() => undefined)) throw new Error('目标已存在。');
        await fs.rename(path, dest);
        return dest;
    } finally { await fs.rm(staging, { recursive: true, force: true }); }
}
