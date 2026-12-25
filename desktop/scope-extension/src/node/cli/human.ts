// SPDX-License-Identifier: MIT
import type { BuildResult, Capacity, ChipIdentity, Diagnostic, FlashResult, PortInfo, ProbeInfo, ProjectStatus } from '../../common/nodu-embedded-protocol';
import { formatBytes, formatMs, Output } from './output';
import { buildSizeLines } from './render';

const STEP_LABELS: Record<string, string> = { build: '编译', identify: '识别芯片', backup: '首次备份', program: '写入', verify: '读回校验', run: '运行' };
const SEVERITY: Record<string, string> = { error: '错误', warning: '警告' };
const PHASES: Record<string, string> = { configure: '配置', build: '编译', link: '链接', hook: '构建钩子', fonts: '字模', font: '字模' };
const TEST_PHASES: Record<string, string> = { configure: '配置主机测试', build: '编译主机测试', run: '运行测试' };

type Region = Capacity[string] & { total?: number; reserved?: number };

export function capacityLines(capacity: Capacity | undefined): string[] {
    if (!capacity) return [];
    return Object.entries(capacity).map(([name, value]) => {
        const region = value as Region;
        const reserved = region.reserved ? `，保留 ${formatBytes(region.reserved)}` : '';
        return `  ${name.padEnd(6)} ${formatBytes(region.used)} / ${formatBytes(region.size)}（${Number(region.percent).toFixed(1)}%${reserved}）`;
    });
}

export function diagnosticLine(item: Diagnostic & { fix?: string }): string {
    const where = item.file ? `${item.file}${item.line ? `:${item.line}${item.column ? `:${item.column}` : ''}` : ''}: ` : '';
    const fix = item.explanation?.fix ?? item.fix;
    return `  ${where}${SEVERITY[item.severity] ?? '错误'}: ${item.message}${fix ? `\n      提示：${fix}` : ''}`;
}

export function buildLines(result: BuildResult): string[] {
    const lines: string[] = [];
    const counts = `${result.errors} 个错误，${result.warnings} 个警告，用时 ${formatMs(result.ms)}`;
    if (result.ok) lines.push(`编译成功：${counts}`);
    else lines.push(`编译失败${result.phase ? `（${PHASES[result.phase] ?? result.phase}阶段）` : ''}：${counts}`);
    if (result.stale) lines.push('注意：编译期间文件有修改，本次产物不可烧写，请重新编译。');
    const capacity = capacityLines(result.capacity);
    if (capacity.length) lines.push('占用：', ...capacity);
    if (result.keil) {
        lines.push(result.keil.compilation === 'passed'
            ? `Keil 实编通过：${result.keil.targets.map(t => `${t.name}${t.warnings ? `（${t.warnings} 个警告）` : ''}`).join('、')}`
            : 'Keil 兼容检查通过；本机未检测到 Keil，未进行实编验证。');
    }
    for (const hook of result.hooks ?? []) lines.push(`钩子 ${hook.name}：${hook.ok ? '完成' : '失败'}（${formatMs(hook.ms)}）`);
    for (const font of result.fonts ?? []) lines.push(`字模 ${font.name}：${font.glyphs} 个字形，${formatBytes(font.bytes)}${font.changed ? '（已更新）' : ''}`);
    if (result.size) lines.push(...buildSizeLines(result.size));
    if (result.sizeError) lines.push(`体积报告不可用：${result.sizeError.message}`);
    if (!result.ok && result.code && result.message && !result.diagnostics?.length) lines.push(`${result.message}（${result.code}）`);
    if (result.diagnostics?.length) {
        lines.push('诊断：', ...result.diagnostics.slice(0, 200).map(diagnosticLine));
        if (result.diagnostics.length > 200) lines.push(`  … 另有 ${result.diagnostics.length - 200} 条`);
    }
    if (!result.ok && !result.diagnostics?.length && result.output) lines.push(result.output.split(/\r?\n/).slice(-30).join('\n'));
    return lines;
}

/** Supporting lines for a failure: diagnostics, log location, or the tail of tool output. */
export function failureDetailLines(detail: unknown): string[] {
    if (!detail || typeof detail !== 'object') return [];
    const record = detail as { diagnostics?: unknown; log?: unknown; output?: unknown };
    const lines: string[] = [];
    if (Array.isArray(record.diagnostics) && record.diagnostics.length) lines.push(...(record.diagnostics as Diagnostic[]).slice(0, 50).map(diagnosticLine));
    else if (typeof record.output === 'string' && record.output.trim()) lines.push(...record.output.trimEnd().split(/\r?\n/).slice(-30).map(line => `  │ ${line}`));
    if (typeof record.log === 'string') lines.push(`日志：${record.log}`);
    return lines;
}

export function identityLines(identity: ChipIdentity): string[] {
    const name = identity.deviceName || '未知芯片';
    const lines = [`芯片：${name}（ID ${identity.deviceIdHex}${identity.flashKiB ? `，Flash ${identity.flashKiB} KiB` : ''}）`];
    if (identity.uid) lines.push(`UID：${identity.uid}`);
    if (identity.probe) lines.push(`下载器：${identity.probe}`);
    if (typeof identity.voltage === 'number') lines.push(`目标电压：${identity.voltage.toFixed(2)} V`);
    if (identity.readProtected) lines.push('读保护：已开启');
    if (identity.matches) lines.push(`注意：${identity.matches}`);
    else if (identity.matches === null) lines.push('与工程芯片一致。');
    if (identity.hasBackup !== undefined) lines.push(identity.hasBackup ? '已有首次备份。' : '尚无首次备份，首次烧写前会自动备份。');
    return lines;
}

export function flashLines(result: FlashResult): string[] {
    const lines = ['烧写完成', ...identityLines({ ...result.identity, matches: undefined, hasBackup: undefined }).map(line => `  ${line}`)];
    if (result.backup) lines.push(`  首次备份：${result.backup.id}（${formatBytes(result.backup.bytes)}）`);
    lines.push(`  擦除范围：${result.erase?.label ?? '-'}`);
    lines.push(`  写入：${formatBytes(result.bytes)}，用时 ${formatMs(result.ms)}`);
    lines.push(`  读回校验：通过（SHA-256 ${result.readbackSha256.slice(0, 16)}…）`);
    if (result.needsBootRestore) lines.push('  请把 BOOT0 拨回低电平并按复位，程序才会运行。');
    else if (result.running === false) lines.push('  程序没有运行（心跳未变化），请检查时钟与启动代码。');
    else lines.push(result.autoBoot ? '  已请求运行。' : '  程序运行中。');
    return lines;
}

export function probeLines(probes: ProbeInfo[]): string[] {
    if (!probes.length) return ['没有检测到下载器。'];
    return probes.map(item => `${item.model || item.product || '下载器'}  序列号 ${item.serial || '-'}${item.location ? `  位置 ${item.location}` : ''}${item.driver === 'missing' ? '  （驱动缺失）' : ''}`);
}

export function portLines(ports: PortInfo[]): string[] {
    if (!ports.length) return ['没有检测到串口。'];
    return ports.map(item => `${item.path}  ${item.description || ''}${item.stlinkVcp ? '  （ST-LINK 虚拟串口）' : ''}`.trimEnd());
}

export function projectLines(project: ProjectStatus): string[] {
    const lines = [
        `工程：${project.name}`,
        `  位置：${project.path}`,
        `  芯片：${project.chip?.name ?? project.manifest?.target?.mcu}（${project.board?.name ?? project.manifest?.target?.board}）`,
        `  档位：${project.preset}，下载方式：${project.flashMethod === 'uart' ? '串口' : 'ST-LINK'}`,
        `  信任：${project.trusted ? '已信任' : '未信任（运行 nodu trust）'}`,
    ];
    if (project.currentBuild) {
        lines.push(`  当前产物：${project.currentBuild.bundle.slice(0, 12)}，${formatBytes(project.currentBuild.binaryBytes)}${project.buildStale ? '（文件已修改，需要重新编译）' : ''}`);
        lines.push(...capacityLines(project.currentBuild.capacity).map(line => `  ${line}`));
    } else lines.push('  当前产物：无');
    if (project.reserve) lines.push(`  Flash 保留区：末尾 ${formatBytes(project.reserve.bytes)}（自 ${project.reserve.startHex}）`);
    const files = project.buildFiles;
    if (files) {
        lines.push(`  构建文件：版本 ${files.version}${files.upgradable && files.latest > files.version ? `，可升级到 ${files.latest}（nodu upgrade 预览）` : files.version >= files.latest ? '（最新）' : ''}`
            + `${files.outdated?.length ? `；清单用到了新版本才支持的 ${files.outdated.join('、')}` : ''}`);
    }
    if (project.manifestError) lines.push(`  清单问题：${project.manifestError.message}（${project.manifestError.code}）`);
    const toolkit = project.toolkit;
    lines.push(`  工具包：${toolkit?.ok ? `正常${toolkit.version ? `（${toolkit.version}）` : ''}` : `不可用${toolkit?.message ? `：${toolkit.message}` : ''}`}`);
    return lines;
}

/** Human rendering of process events; JSON mode forwards the raw events instead. */
export function createEventRenderer(out: Output): (event: string, data: unknown) => void {
    let configuring = false;
    let testPhase: unknown;
    return (event, raw) => {
        const data = (raw ?? {}) as Record<string, unknown>;
        switch (event) {
            case 'build.started': configuring = false; out.log('开始编译'); break;
            case 'build.progress': {
                const total = Number(data.total), done = Number(data.done);
                if (data.phase === 'configure') { if (!configuring) { configuring = true; out.progress('配置工程'); } }
                else if (total) out.progress(`编译中 ${done}/${total} ${String(data.file ?? '')}`);
                break;
            }
            case 'build.output': case 'flash.output': if (out.verbose && typeof data.line === 'string') out.log(`  │ ${data.line}`); break;
            case 'build.hook':
                if (data.state === 'started') out.progress(`运行钩子 ${String(data.name)}`);
                else out.log(`钩子 ${String(data.name)}：${data.state === 'done' ? '完成' : '失败'}${typeof data.ms === 'number' ? `（${formatMs(data.ms)}）` : ''}${data.state === 'failed' && data.output ? `\n${String(data.output)}` : ''}`);
                break;
            case 'keil.validation': if (typeof data.text === 'string') out.log(data.text); break;
            case 'flash.started': {
                const erase = (data.erase as { label?: string } | undefined)?.label;
                out.log(`开始${data.restore ? '恢复' : '烧写'}：${typeof data.bytes === 'number' ? formatBytes(data.bytes) : ''}${erase ? `，擦除 ${erase}` : ''}`);
                break;
            }
            case 'flash.step': {
                const label = STEP_LABELS[String(data.step)] ?? String(data.step);
                if (data.state === 'running') out.progress(`${label}…`);
                else if (data.state === 'done') out.log(`· ${label}：完成`);
                else if (data.state === 'failed' || data.state === 'error') out.log(`· ${label}：失败`);
                break;
            }
            case 'flash.progress': out.progress(`${STEP_LABELS[String(data.step)] ?? '写入'} ${Number(data.percent).toFixed(0)}%`); break;
            case 'flash.awaitUser':
                out.log(data.kind === 'exitBoot' ? '请把 BOOT0 拨回低电平并按复位，让程序运行。' : '请把 BOOT0 接高电平并按复位，进入串口下载模式（等待中，Ctrl-C 取消）。');
                break;
            case 'flash.detected': out.log('已检测到串口引导程序。'); break;
            case 'test.output':
                if (out.verbose && typeof data.line === 'string') out.log(`  │ ${data.line}`);
                else if (data.phase !== testPhase) { testPhase = data.phase; out.progress(TEST_PHASES[String(data.phase)] ?? '主机测试'); }
                break;
            default: break;
        }
    };
}
