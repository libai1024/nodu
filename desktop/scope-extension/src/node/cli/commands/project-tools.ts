// SPDX-License-Identifier: MIT
import type { ComponentInfo } from '../../../common/nodu-observe';
import { optionFlag, optionList, optionNumber, optionString } from '../args';
import { CommandSpec } from '../command';
import { CliError, EXIT } from '../errors';
import { addComponent, generateFonts, listComponents, runTests, sizeReport, upgradeProject } from '../operations';
import { componentAddLines, componentListLines, fontLines, sizeLines, testLines, upgradeLines } from '../render';

const size: CommandSpec = {
    name: 'size',
    summary: '体积报告：各段、最大符号、文件与库的 Flash/RAM 占用（离线）',
    usage: '[--top <数量>] [--bundle <产物>]',
    options: [
        { name: 'top', type: 'integer', value: '数量', min: 1, max: 200, description: '最大符号与文件各列出多少项，缺省 20' },
        { name: 'bundle', type: 'string', value: '产物', description: '指定产物编号（SHA-256）；缺省为当前产物' },
    ],
    notes: ['读取最近一次成功编译的 ELF 与 map，不编译、不访问设备。编译时顺带输出：nodu build --size。'],
    async run(context) {
        const project = await context.project();
        const bundle = optionString(context.options, 'bundle');
        const result = await sizeReport(context, project, { top: optionNumber(context.options, 'top'), bundle });
        context.out.human(sizeLines(result, { stale: !bundle && project.buildStale, color: context.color }));
        return { result };
    },
};

const test: CommandSpec = {
    name: 'test',
    summary: '在电脑上编译并运行 tests/ 中的主机单元测试（不访问设备）',
    usage: '[--filter <名称片段>] [--timeout <秒>]',
    options: [
        { name: 'filter', type: 'string', value: '名称片段', description: '只运行名称包含该片段的用例' },
        { name: 'timeout', type: 'integer', value: '秒', min: 1, max: 600, description: '运行用例的时限，缺省 120 秒' },
    ],
    notes: ['需要主机测试脚手架：nodu component add host-test --apply。可用时启用 ASan/UBSan。', '退出码：全部通过 0；有失败或无法运行 1；缺少主机编译器 3。'],
    async run(context) {
        const project = await context.project();
        const result = await runTests(context, project, optionString(context.options, 'filter'), optionNumber(context.options, 'timeout'));
        context.out.human(testLines(result, context.color));
        const exitCode = result.ok ? EXIT.ok : result.unavailable?.code === 'noHostCompiler' ? EXIT.environment : EXIT.failure;
        return { result, exitCode };
    },
};

const fonts: CommandSpec = {
    name: 'fonts',
    summary: '按源码用字生成中文字模（nodu.json 的 fonts）',
    notes: ['编译时会自动生成；单独运行用于先查看缺字与体积。缺字等警告不使命令失败。'],
    async run(context) {
        const project = await context.project();
        const result = await generateFonts(context, project);
        context.out.human(fontLines(result.fonts));
        return { result };
    },
};

const upgrade: CommandSpec = {
    name: 'upgrade',
    summary: '升级构建文件（先预览；--apply 才写入）',
    usage: '[--apply]',
    options: [{ name: 'apply', type: 'boolean', description: '应用升级；未修改的构建文件直接替换，改过的保留并写出新版本供合并' }],
    async run(context) {
        const project = await context.project();
        const result = await upgradeProject(context, project, optionFlag(context.options, 'apply'));
        context.out.human(upgradeLines(result));
        return { result };
    },
};

const TRUE = new Set(['true', '1', 'yes', 'on']), FALSE = new Set(['false', '0', 'no', 'off']);

function convertOption(info: ComponentInfo | undefined, key: string, raw: string): number | boolean | string {
    const option = info?.options.find(item => item.id === key);
    if (info && !option) throw new CliError('usage', `组件 ${info.id} 没有选项 ${key}${info.options.length ? `；可用：${info.options.map(item => item.id).join('、')}` : '，它不接受选项'}。`);
    if (option?.type === 'integer' || (!option && /^-?\d+$/.test(raw))) {
        if (!/^-?\d+$/.test(raw)) throw new CliError('usage', `选项 ${key} 需要整数。`);
        return Number(raw);
    }
    if (option?.type === 'boolean' || (!option && (TRUE.has(raw.toLowerCase()) || FALSE.has(raw.toLowerCase())))) {
        if (TRUE.has(raw.toLowerCase())) return true;
        if (FALSE.has(raw.toLowerCase())) return false;
        throw new CliError('usage', `选项 ${key} 需要 true 或 false。`);
    }
    if (option?.type === 'enum' && option.values?.length && !option.values.some(item => item.value === raw)) {
        throw new CliError('usage', `选项 ${key} 只能是 ${option.values.map(item => item.value).join(' / ')}。`);
    }
    return raw;
}

const component: CommandSpec = {
    name: 'component',
    summary: '固件组件：list 列出，add <id> 预览添加（--apply 写入）',
    usage: 'list | add <id> [--set <选项=值>...] [--apply]',
    positionals: [{ name: 'list|add', required: true }, { name: 'id' }],
    options: [
        { name: 'apply', type: 'boolean', description: '写入工程并记入 nodu.lock.json（不覆盖改过的文件）' },
        { name: 'set', type: 'string', value: '选项=值', multiple: true, description: '组件选项，可重复' },
    ],
    notes: ['例：nodu component add rtt --set upSize=1024 --apply'],
    async run(context) {
        const [action, id] = context.positionals;
        if (action === 'list') {
            if (id !== undefined || optionFlag(context.options, 'apply') || optionList(context.options, 'set').length) throw new CliError('usage', 'component list 不接受其他参数。');
            const project = await context.project();
            const result = await listComponents(context, project);
            context.out.human(componentListLines(result));
            return { result };
        }
        if (action !== 'add') throw new CliError('usage', `未知的操作 ${JSON.stringify(action)}：只能是 list 或 add。`);
        if (!id) throw new CliError('usage', '缺少组件 id。运行 nodu component list 查看可用组件。');
        const sets = optionList(context.options, 'set').map(item => {
            const equals = item.indexOf('=');
            if (equals <= 0) throw new CliError('usage', `--set 需要“选项=值”，收到 ${JSON.stringify(item)}。`);
            return [item.slice(0, equals), item.slice(equals + 1)] as const;
        });
        const project = await context.project();
        const info = sets.length ? (await listComponents(context, project)).components.find(item => item.id === id) : undefined;
        const options = Object.fromEntries(sets.map(([key, raw]) => [key, convertOption(info, key, raw)]));
        const result = await addComponent(context, project, id, options, optionFlag(context.options, 'apply'));
        context.out.human(componentAddLines(result));
        return { result };
    },
};

export const sizeCommand = size;
export const projectToolCommands: readonly CommandSpec[] = [test, fonts, upgrade, component];
