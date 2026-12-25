// SPDX-License-Identifier: MIT
import { OptionSpec, optionFlag, optionString } from '../args';
import { CommandContext, CommandSpec } from '../command';
import { EXIT } from '../errors';
import { buildLines, flashLines } from '../human';
import { buildProject, FlashOptions, flashProject, FlashOutcome, PRESETS } from '../operations';

const deviceOptions: readonly OptionSpec[] = [
    { name: 'probe', type: 'string', value: '序列号', description: '指定 ST-LINK（多个下载器时）' },
    { name: 'method', type: 'string', choices: ['stlink', 'uart'], description: '下载方式；缺省用工程设置' },
    { name: 'port', type: 'string', value: '串口', description: '串口下载使用的 USB 转串口' },
    { name: 'confirm-compatible', type: 'boolean', description: '确认兼容芯片型号后继续（工程标记为兼容芯片时需要）' },
];

const build: CommandSpec = {
    name: 'build',
    summary: '编译工程（与界面同一入口：Keil 兼容检查、钩子、字模）',
    usage: '[--clean] [--preset <名>] [--size]',
    options: [
        { name: 'clean', type: 'boolean', description: '清除后完整编译' },
        { name: 'preset', type: 'string', choices: PRESETS, description: '切换并保存构建档位后编译' },
        { name: 'size', type: 'boolean', description: '结果附带体积报告' },
    ],
    async run(context) {
        const project = await context.project();
        const result = await buildProject(context, project, {
            clean: optionFlag(context.options, 'clean'), preset: optionString(context.options, 'preset'), size: optionFlag(context.options, 'size'),
        });
        context.out.human(buildLines(result));
        return { result, exitCode: result.ok ? EXIT.ok : EXIT.failure };
    },
};

function flashOptions(context: CommandContext, mode: FlashOptions['build']): FlashOptions {
    return {
        build: mode,
        probe: optionString(context.options, 'probe'),
        method: optionString(context.options, 'method') as FlashOptions['method'],
        port: optionString(context.options, 'port'),
        compatibleConfirmed: optionFlag(context.options, 'confirm-compatible'),
        confirm: context.interactive ? question => context.confirm(question) : undefined,
    };
}

function report(context: CommandContext, outcome: FlashOutcome): { result: FlashOutcome; exitCode: number } {
    if (outcome.build && (!outcome.ok || outcome.build.warnings || outcome.build.errors)) context.out.human(buildLines(outcome.build));
    else if (outcome.build) context.out.human(buildLines(outcome.build)[0]);
    if (outcome.flash) context.out.human(flashLines(outcome.flash));
    return { result: outcome, exitCode: outcome.ok ? EXIT.ok : EXIT.failure };
}

const flash: CommandSpec = {
    name: 'flash',
    summary: '烧写当前产物；产物缺失或过期时先编译',
    usage: '[--no-build] [--probe <序列号>] [--method stlink|uart] [--port <串口>] [--confirm-compatible]',
    options: [{ name: 'no-build', type: 'boolean', description: '不编译；产物缺失或过期时报错' }, ...deviceOptions],
    notes: ['首次烧写某块芯片前会自动备份整片 Flash；兼容芯片需要确认型号。'],
    async run(context) {
        const project = await context.project();
        return report(context, await flashProject(context, project, flashOptions(context, optionFlag(context.options, 'no-build') ? 'never' : 'auto')));
    },
};

const run: CommandSpec = {
    name: 'run',
    summary: '编译并烧写（与界面“运行”相同）',
    usage: '[--probe <序列号>] [--method stlink|uart] [--port <串口>] [--confirm-compatible]',
    options: deviceOptions,
    async run(context) {
        const project = await context.project();
        return report(context, await flashProject(context, project, flashOptions(context, 'always')));
    },
};

export const buildCommands: readonly CommandSpec[] = [build, flash, run];
