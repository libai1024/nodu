// SPDX-License-Identifier: MIT
import { optionString } from '../args';
import { CommandSpec } from '../command';
import { identityLines, portLines, probeLines } from '../human';
import { identifyChip, listPorts, listProbes, resetChip } from '../operations';

const probeOption = [{ name: 'probe', type: 'string', value: '序列号', description: '指定 ST-LINK（多个下载器时）' }] as const;

const probes: CommandSpec = {
    name: 'probes',
    summary: '列出已连接的下载器（只读 USB 枚举）',
    async run(context) {
        const result = await listProbes(context);
        context.out.human(probeLines(result));
        return { result };
    },
};

const ports: CommandSpec = {
    name: 'ports',
    summary: '列出串口',
    async run(context) {
        const result = await listPorts(context);
        context.out.human(portLines(result));
        return { result };
    },
};

const identify: CommandSpec = {
    name: 'identify',
    summary: '通过 ST-LINK 识别芯片并与工程比对',
    usage: '[--probe <序列号>]',
    options: probeOption,
    async run(context) {
        const project = await context.project();
        const result = await identifyChip(context, project, optionString(context.options, 'probe'));
        context.out.human(identityLines(result));
        return { result };
    },
};

const reset: CommandSpec = {
    name: 'reset',
    summary: '通过 ST-LINK 复位芯片',
    usage: '[--probe <序列号>]',
    options: probeOption,
    async run(context) {
        const project = await context.project();
        const result = await resetChip(context, project, optionString(context.options, 'probe'));
        context.out.human('已复位。');
        return { result };
    },
};

export const deviceCommands: readonly CommandSpec[] = [probes, ports, identify, reset];
