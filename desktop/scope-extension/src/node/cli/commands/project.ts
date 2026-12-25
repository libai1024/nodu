// SPDX-License-Identifier: MIT
import { constants, promises as fs } from 'fs';
import { join } from 'path';
import type { ProjectStatus } from '../../../common/nodu-embedded-protocol';
import { optionFlag } from '../args';
import { call } from '../backend';
import { CommandContext, CommandSpec } from '../command';
import { CliError, EXIT, toCliError } from '../errors';
import { projectLines } from '../human';
import { cliShimStatus } from '../install';
import { formatBytes } from '../output';
import { cliVersion, extensionRoot } from '../paths';

interface ToolkitReport { ok: boolean; version?: string; root?: string; fileCount?: number; problemCount?: number; missing?: string[]; damaged?: string[]; full?: boolean; totalBytes?: number }

function runtime(): Record<string, string | undefined> {
    return { node: process.versions.node, electron: process.versions.electron, platform: process.platform, arch: process.arch };
}

const status: CommandSpec = {
    name: 'status',
    summary: '工程与工具包状态',
    async run(context) {
        const project = await context.optionalProject();
        if (project) {
            context.out.human(projectLines(project));
            return { result: project };
        }
        const toolkit = await call<ToolkitReport>(context, 'checkToolkit', {});
        context.out.human([`未找到工程（当前目录及上级没有 nodu.json）。`, `工具包：${toolkit.ok ? `正常（${toolkit.version ?? '-'}）` : `异常，${toolkit.problemCount ?? 0} 个文件缺失或损坏`}`]);
        return { result: { project: null, toolkit }, exitCode: toolkit.ok ? EXIT.ok : EXIT.environment };
    },
};

const version: CommandSpec = {
    name: 'version',
    summary: '版本与运行环境（不启动后台服务）',
    async run(context) {
        const root = extensionRoot();
        const info = { name: 'nodu', ...cliVersion(root), runtime: runtime(), extension: root };
        context.out.human([`nodu ${info.version}${info.app ? `（${info.app.name} ${info.app.version}）` : ''}`,
            `运行时：${info.runtime.electron ? `Electron ${info.runtime.electron} / ` : ''}Node ${info.runtime.node}，${info.runtime.platform}-${info.runtime.arch}`]);
        return { result: info };
    },
};

type CheckState = 'ok' | 'warn' | 'fail';
interface Check { id: string; state: CheckState; message: string; detail?: unknown }

async function isExecutable(file: string): Promise<boolean> {
    try { await fs.access(file, process.platform === 'win32' ? constants.F_OK : constants.X_OK); return (await fs.stat(file)).isFile(); } catch { return false; }
}

const doctor: CommandSpec = {
    name: 'doctor',
    summary: '环境自检：侧车、共同服务、工具包完整性、PATH 中的 nodu',
    options: [{ name: 'full', type: 'boolean', description: '逐个校验工具包文件摘要（较慢）' }],
    async run(context: CommandContext) {
        const checks: Check[] = [];
        const add = (check: Check): void => {
            checks.push(check);
            const mark = check.state === 'ok' ? '✓' : check.state === 'warn' ? '!' : '✗';
            context.out.human(`${mark} ${check.message}`);
        };
        const info = context.backend.describe?.();
        add({ id: 'runtime', state: 'ok', message: `运行时：${process.versions.electron ? `Electron ${process.versions.electron} / ` : ''}Node ${process.versions.node}`, detail: runtime() });
        if (info) {
            const sidecar = await isExecutable(info.binary);
            add({ id: 'sidecar', state: sidecar ? 'ok' : 'fail', message: sidecar ? `侧车：${info.binary}` : `侧车不存在或不可执行：${info.binary}。开发者请运行 npm run build:native。`, detail: { binary: info.binary } });
            const resources = await fs.stat(join(info.extensionDir, 'resources', 'stm32')).then(item => item.isDirectory(), () => false);
            add({ id: 'resources', state: resources ? 'ok' : 'fail', message: resources ? `资源：${join(info.extensionDir, 'resources')}` : `缺少 STM32 资源目录：${join(info.extensionDir, 'resources', 'stm32')}` });
        }
        let serviceUp = false;
        try {
            const ping = await call<{ version?: string }>(context, 'ping', {});
            serviceUp = true;
            add({ id: 'service', state: 'ok', message: `共同服务可连通（侧车 ${ping?.version ?? '-'}）`, detail: ping });
        } catch (error) {
            const failure = toCliError(error);
            add({ id: 'service', state: 'fail', message: `共同服务不可用：${failure.message}`, detail: { code: failure.code } });
        }
        if (serviceUp) {
            try {
                const report = await call<ToolkitReport>(context, 'checkToolkit', { full: optionFlag(context.options, 'full') }, context.signal);
                add({ id: 'toolkit', state: report.ok ? 'ok' : 'fail', detail: report,
                    message: report.ok ? `工具包完整：${report.version ?? '-'}，${report.fileCount ?? '?'} 个文件${report.totalBytes ? `，${formatBytes(report.totalBytes)}` : ''}${report.full ? '（已逐个校验）' : ''}`
                        : `工具包有 ${report.problemCount ?? 0} 个文件缺失或损坏：${[...(report.missing ?? []), ...(report.damaged ?? [])].slice(0, 5).join('、')}` });
            } catch (error) {
                const failure = toCliError(error);
                add({ id: 'toolkit', state: 'fail', message: `工具包检查失败：${failure.message}`, detail: { code: failure.code } });
            }
        }
        const shim = await cliShimStatus();
        add({ id: 'path', state: shim.installed ? 'ok' : 'warn', message: shim.message, detail: shim });
        let project: ProjectStatus | undefined;
        try { project = serviceUp ? await context.optionalProject() : undefined; }
        catch (error) {
            const failure = toCliError(error);
            add({ id: 'project', state: failure.code === 'noProject' ? 'warn' : 'fail', message: `工程：${failure.message}`, detail: { code: failure.code } });
        }
        if (project) {
            add({ id: 'project', state: project.trusted && project.toolkit?.ok ? 'ok' : 'warn', detail: { path: project.path, trusted: project.trusted, toolkit: project.toolkit },
                message: `工程 ${project.name}：${project.trusted ? '已信任' : '未信任（运行 nodu trust）'}${project.toolkit?.ok ? '' : `，工具包不可用：${project.toolkit?.message ?? ''}`}` });
        }
        const ok = !checks.some(check => check.state === 'fail');
        return { result: { ok, checks }, exitCode: ok ? EXIT.ok : EXIT.environment };
    },
};

const trust: CommandSpec = {
    name: 'trust',
    summary: '信任当前工程（仅交互终端）',
    notes: ['信任后，编译会执行工程中的 CMake 脚本与构建钩子。只信任来源可靠的工程。'],
    async run(context) {
        if (!context.io.tty.stdin || !context.io.tty.stderr) throw new CliError('interactiveRequired', 'nodu trust 只能在交互终端中使用；脚本与 MCP 不能信任工程。');
        const project = await context.project();
        if (project.trusted) {
            context.out.human(`工程已信任：${project.path}`);
            return { result: { path: project.path, trusted: true, changed: false } };
        }
        context.out.log(`工程：${project.name}\n位置：${project.path}\n信任后，编译会执行工程中的 CMake 脚本与构建钩子。只信任来源可靠的工程。`);
        const answer = (await context.ask('输入 yes 确认信任：')).trim().toLowerCase();
        if (answer !== 'yes' && answer !== 'y') throw new CliError('cancelled', '未信任工程。');
        const updated = await call<ProjectStatus>(context, 'trustProject', { path: project.path });
        context.out.human(`已信任：${updated.path}`);
        return { result: { path: updated.path, trusted: updated.trusted, changed: true } };
    },
};

export const projectCommands: readonly CommandSpec[] = [status, doctor, version, trust];
