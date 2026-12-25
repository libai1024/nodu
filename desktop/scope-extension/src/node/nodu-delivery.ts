// SPDX-License-Identifier: MIT
import { promises as fs } from 'fs';
import { basename, dirname, isAbsolute, join, relative, sep } from 'path';
import { randomUUID } from 'crypto';
import { WorkbenchHost } from '../common/nodu-workbench';
import { ProjectStatus } from '../common/nodu-embedded-protocol';
import { supportsKeil } from '../common/nodu-keil';
import { generateKeil } from './nodu-keil-project';
import { verifyKeilCompilation } from './nodu-keil-build';
import { digest, jsonText, mutateProject, projectFile, readJson, runWorkbenchTool, toolkitExecutable, workbenchError } from './nodu-workbench-files';

interface DeliveryFile { path: string; bytes: number; sha256: string }
export interface DeliveryReport {
    schema: 1;
    createdAt: string;
    name: string;
    chip: string;
    toolkit: string;
    preset: string;
    compilation: 'passed';
    files: DeliveryFile[];
    absolutePathReferences: string[];
    buildLog: string;
    wiring?: { path: string; components: number };
    historicalProjectFiles?: string[];
    keil: {
        supported: boolean;
        compatibility: 'passed' | 'not-applicable';
        compilation: 'passed' | 'unavailable' | 'not-applicable';
        project?: string;
        targets: { name: string; warnings: number; log: string }[];
        reason?: string;
    };
}

export function absoluteBuildReferences(text: string): boolean {
    const uncommented = text.replace(/^\s*#(?!include).*$/gm, '').replace(/https?:\/\/[^\s"<>]+/g, '');
    return /(?:^|["'>(=;\s])(?:[A-Za-z]:[\\/]|\\\\[^\\\s]+\\|\/(?![/*\s>])(?:[^\s"'<>;]+\/)+[^\s"'<>;]*)/m.test(uncommented)
        || /(?:-I|-L|-T)\/(?!\$)/.test(uncommented);
}
function redactPaths(text: string, paths: readonly (readonly [unknown, string])[]): string {
    for (const [value, replacement] of paths) {
        if (typeof value !== 'string' || !value) continue;
        for (const form of [JSON.stringify(value).slice(1, -1), value, value.replace(/\\/g, '/')]) {
            text = text.split(form).join(replacement);
        }
    }
    return text;
}
function compilerLog(bytes: Buffer): string {
    if (bytes[0] === 0xff && bytes[1] === 0xfe) return bytes.subarray(2).toString('utf16le');
    try { return new TextDecoder('utf-8', { fatal: true }).decode(bytes); }
    catch { return new TextDecoder('gb18030').decode(bytes); }
}

async function inventory(root: string, directory = root): Promise<DeliveryFile[]> {
    const result: DeliveryFile[] = [];
    for (const entry of await fs.readdir(directory, { withFileTypes: true })) {
        const file = join(directory, entry.name);
        if (entry.isSymbolicLink()) throw workbenchError('deliverySymlink', '交付目录包含符号链接。');
        if (entry.isDirectory()) result.push(...await inventory(root, file));
        else if (entry.isFile()) {
            const bytes = await fs.readFile(file);
            result.push({ path: relative(root, file).split(sep).join('/'), bytes: bytes.length, sha256: digest(bytes) });
        }
    }
    return result.sort((a, b) => a.path.localeCompare(b.path));
}

export async function createDelivery(args: Record<string, unknown>, host: WorkbenchHost): Promise<{ path: string; report: DeliveryReport }> {
    const destination = args.destination;
    if (typeof destination !== 'string' || !isAbsolute(destination) || destination.includes('\0')) throw workbenchError('deliveryPath', '请选择绝对路径作为交付目录。');
    const parent = await fs.realpath(dirname(destination));
    const root = await fs.realpath(host.project.path);
    const rel = relative(root, parent);
    if (!rel || rel === '.' || (!rel.startsWith('..' + sep) && rel !== '..' && !isAbsolute(rel))) throw workbenchError('deliveryPath', '交付目录必须位于原工程以外。');
    const target = join(parent, basename(destination));
    if (await fs.lstat(target).catch(() => undefined)) throw workbenchError('deliveryExists', '交付目录已存在，请选择新的目录名称。');
    const staging = join(parent, '.' + basename(target) + '.nodu-' + randomUUID());
    const progress = (text: string) => host.emit('workbench.progress', { path: root, action: 'delivery.export', text });
    try {
        progress('复制独立工程与依赖');
        await mutateProject(host, async () => {
            await host.request('exportProject', { path: root, destination: staging });
            // The ordinary exporter intentionally excludes .nodu. Preserve the active
            // generated configuration and only explicitly selected workbench records.
            for (const name of ['build-profile-report.json']) {
                const source = await projectFile(root, '.nodu/' + name);
                if (await fs.stat(source).catch(() => undefined)) {
                    await fs.mkdir(join(staging, 'Nodu-Reports'), { recursive: true });
                    const report = await fs.readFile(source, 'utf8');
                    await fs.writeFile(join(staging, 'Nodu-Reports', name), redactPaths(report, [[root, '<原工程>'], [host.toolkit, '<工具包>']]));
                }
            }
        });
        if (host.signal?.aborted) throw workbenchError('cancelled', '交付已停止。');
        const manifest = await readJson<Record<string, any>>(join(staging, 'nodu.json'));
        const importReportFile = join(staging, 'keil-import-report.json');
        const importReport = await readJson<Record<string, unknown> | null>(importReportFile, null);
        const imported = manifest.build?.external === true && typeof importReport?.file === 'string' && typeof importReport.sourceRoot === 'string'
            && typeof importReport.destination === 'string' && typeof importReport.fingerprint === 'string' && /^[a-f0-9]{64}$/.test(importReport.fingerprint)
            && (importReport.build as { status?: string; compiler?: string } | undefined)?.status === 'passed'
            && (importReport.build as { compiler?: string } | undefined)?.compiler === 'GCC';
        if (imported && importReport) {
            const text = redactPaths(jsonText(importReport), [[importReport.sourceRoot, '<导入来源>'], [importReport.destination, '<导入工程>'], [root, '<原工程>'], [host.toolkit, '<工具包>']]);
            await fs.mkdir(join(staging, 'Nodu-Reports'), { recursive: true });
            await fs.writeFile(join(staging, 'Nodu-Reports/keil-import-report.json'), text);
            await fs.rm(importReportFile);
            const readme = join(staging, 'README-Keil-import.md');
            const original = await fs.readFile(readme, 'utf8').catch(error => { if (error.code === 'ENOENT') return undefined; throw error; });
            if (original) await fs.writeFile(readme, original.replaceAll('keil-import-report.json', 'Nodu-Reports/keil-import-report.json'));
        }
        const wiringData = await readJson<{ schema?: number; components?: unknown[] } | null>(join(staging, 'nodu-peripherals.json'), null);
        const wiring = wiringData?.schema === 1 && Array.isArray(wiringData.components) ? { path: 'nodu-peripherals.json', components: wiringData.components.length } : undefined;
        const preset = manifest.build?.preset === 'release' ? 'release' : 'debug';
        const cmake = toolkitExecutable(host.toolkit, 'cmake', 'cmake');
        progress('在独立目录配置并重新编译');
        const configured = await runWorkbenchTool(cmake, ['--preset', preset], staging, host.toolkit, host.signal, progress);
        if (configured.code !== 0) throw Object.assign(workbenchError('deliveryBuild', '独立目录配置失败，交付目录尚未发布。'), { detail: configured.output });
        const project: ProjectStatus = { ...host.project, path: staging, manifest: manifest as ProjectStatus['manifest'], preset,
            toolkit: { ...host.project.toolkit, root: host.toolkit } };
        let keil: DeliveryReport['keil'] = { supported: false, compatibility: 'not-applicable', compilation: 'not-applicable', targets: [],
            reason: imported ? 'Sources 中的 Keil 文件为导入来源归档，本次独立工程通过 GCC 验收。' : '此工程使用外部构建配置。' };
        if (supportsKeil(project)) {
            progress('按交付副本的实际源码更新 Keil 工程并检查兼容性');
            const stm32Resources = await fs.access(join(host.resources, 'chips')).then(() => host.resources, () => join(host.resources, 'stm32'));
            const generated = await generateKeil(project, join(staging, `build/${preset}/compile_commands.json`), stm32Resources);
            const checked = await verifyKeilCompilation(generated.path, host.signal ?? new AbortController().signal, progress);
            const targets: DeliveryReport['keil']['targets'] = [];
            await fs.mkdir(join(staging, 'Nodu-Reports'), { recursive: true });
            for (const item of checked.targets) {
                const log = `Nodu-Reports/keil-${item.name.replace(/[^a-zA-Z0-9_-]/g, '-')}.log`;
                const text = compilerLog(await fs.readFile(item.log));
                await fs.writeFile(join(staging, log), redactPaths(text, [[staging, '<交付工程>'], [root, '<原工程>'], [host.toolkit, '<工具包>']]));
                targets.push({ name: item.name, warnings: item.warnings, log });
            }
            keil = { supported: true, compatibility: checked.compatibility, compilation: checked.compilation, project: 'MDK-ARM/Nodu.uvprojx', targets,
                ...(checked.compilation === 'unavailable' ? { reason: '共用源码与内存布局兼容检查通过，本机 Keil 实编待验收。' } : {}) };
            await fs.writeFile(join(staging, 'Nodu-Reports/keil-validation.json'), jsonText(keil));
        }
        const compiled = await runWorkbenchTool(cmake, ['--build', '--preset', preset], staging, host.toolkit, host.signal, progress, 600_000);
        if (compiled.code !== 0) throw Object.assign(workbenchError('deliveryBuild', '独立目录编译失败，交付目录尚未发布。'), { detail: compiled.output });
        const firmware = join(staging, 'Firmware');
        await fs.mkdir(firmware, { recursive: true });
        for (const name of ['firmware.elf', 'firmware.bin', 'firmware.hex', 'firmware.map']) {
            const source = await projectFile(staging, `build/${preset}/${name}`);
            if (!(await fs.stat(source)).isFile()) throw workbenchError('deliveryArtifact', `编译缺少 ${name}`);
            await fs.copyFile(source, join(firmware, name));
        }
        // CMake caches contain temporary absolute locations. The deliverable is
        // rebuilt from source by its recipient, while verified firmware is retained.
        await fs.rm(join(staging, 'build'), { recursive: true, force: true });
        await fs.rm(join(staging, '.nodu'), { recursive: true, force: true });
        const files = await inventory(staging);
        const absolutePathReferences: string[] = [];
        const historicalProjectFiles: string[] = [];
        for (const item of files) {
            if (imported && (item.path === 'Nodu-Reports/keil-import-report.json' || /^Sources\/.*\.(?:uvprojx?|uvoptx?)$/i.test(item.path))) {
                historicalProjectFiles.push(item.path);
                continue;
            }
            if (!/\.(cmake|json|uvprojx|uvoptx|ld|sct)$|CMakeLists\.txt$/.test(item.path) || item.path.startsWith('Nodu-Reports/')) continue;
            if (item.bytes > 8 * 1024 * 1024) throw workbenchError('deliveryConfigSize', `配置文件过大，无法验收 ${item.path}`);
            const text = await fs.readFile(join(staging, item.path), 'utf8');
            if (absoluteBuildReferences(text) || [root, host.toolkit, staging].some(path => text.includes(path) || text.includes(path.replace(/\\/g, '/')))) absolutePathReferences.push(item.path);
        }
        if (absolutePathReferences.length) throw Object.assign(workbenchError('deliveryAbsolutePath', '交付配置仍引用本机绝对路径，请先修正。'), { detail: absolutePathReferences });
        const report: DeliveryReport = { schema: 1, createdAt: new Date().toISOString(), name: host.project.name,
            chip: host.project.chip.id, toolkit: host.project.toolkit.version || 'unknown', preset, compilation: 'passed',
            files, absolutePathReferences, wiring, historicalProjectFiles, keil, buildLog: (configured.output + '\n' + compiled.output).split(staging).join('<交付工程>').split(root).join('<原工程>').split(host.toolkit).join('<工具包>') };
        await fs.writeFile(join(staging, 'Nodu-Delivery.json'), jsonText(report));
        const keilDescription = keil.supported
            ? `Keil 工程入口为 ${keil.project}，已按本次源码更新。${keil.compilation === 'passed' ? '本机 Arm 编译器实编通过，日志见 Nodu-Reports。' : keil.reason}`
            : keil.reason;
        await fs.writeFile(join(staging, '交付说明.md'), `# ${host.project.name}\n\n芯片 ${report.chip}。工具包 ${report.toolkit}。构建配置 ${preset}。\n\n本目录已在独立位置通过 Arm GNU GCC 重新编译。Firmware 保存本次验收固件，Nodu-Delivery.json 保存编译报告，SHA256SUMS.txt 保存文件摘要。\n\n独立编译步骤见 README-Nodu-export.md。${keilDescription}\n\n实际接线见 nodu-peripherals.json（工程配置外设时提供）。构建配置验收见 Nodu-Reports（工程具备记录时提供）。现场声光与传感器结果由对应实测记录确认。\n`);
        const finalFiles = await inventory(staging);
        await fs.writeFile(join(staging, 'SHA256SUMS.txt'), finalFiles.map(file => `${file.sha256}  ${file.path}`).join('\n') + '\n');
        if (host.signal?.aborted) throw workbenchError('cancelled', '交付已停止。');
        if (await fs.lstat(target).catch(() => undefined)) throw workbenchError('deliveryExists', '目标目录刚被创建，请重新选择。');
        await fs.rename(staging, target);
        return { path: target, report };
    } catch (error) {
        await fs.rm(staging, { recursive: true, force: true });
        throw error;
    }
}
