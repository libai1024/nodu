// SPDX-License-Identifier: MIT
import { promises as fs } from 'fs';
import { optionFlag, optionList } from '../args';
import { createEmbeddedBackend } from '../backend';
import { CommandSpec } from '../command';
import { CliError } from '../errors';
import { McpServer } from '../mcp/server';
import { cliVersion } from '../paths';
import { findProjectRoot, resolveProjectRoot } from '../project';

export const mcpCommand: CommandSpec = {
    name: 'mcp',
    summary: 'MCP Server（stdio，JSON-RPC）；默认只读加编译',
    usage: '[--project <目录>...] [--port <串口>...] [--allow-device-write [--confirm-compatible]]',
    options: [
        { name: 'allow-device-write', type: 'boolean', description: '注册烧写、复位、写入变量、串口/RTT 发送等设备写工具' },
        { name: 'confirm-compatible', type: 'boolean', description: '确认兼容芯片型号，允许 nodu_flash 烧写兼容芯片（仅在同时指定 --allow-device-write 时有效）' },
        { name: 'port', type: 'string', value: '串口', multiple: true, description: '允许串口监视工具访问的串口（未用工程串口或存在多个串口时指定）' },
    ],
    notes: [
        '只操作 --project 列出且已信任的工程；未指定 --project 时缺省为当前目录所在的工程，当前目录不在任何工程内时不允许操作任何工程。',
        '编译会运行工程中的 CMake 脚本与构建钩子。',
        '例：nodu mcp --project ~/work/oled-scale',
        '例：nodu mcp --project ~/work/oled-scale --allow-device-write --confirm-compatible',
    ],
    async run(context) {
        if (context.out.json) throw new CliError('usage', 'nodu mcp 的标准输出是 MCP 协议流，不使用 --json。');
        const requested = optionList(context.options, 'project');
        const defaultedProject = requested.length === 0;
        const roots = requested.length
            ? await Promise.all(requested.map(item => resolveProjectRoot([item], context.io.cwd)))
            : await findProjectRoot(context.io.cwd).then(root => root ? fs.realpath(root).then(real => [real]) : []);
        const projects = [...new Set(roots)];
        const ports = [...new Set(optionList(context.options, 'port').map(item => item.trim()).filter(Boolean))];
        const allowDeviceWrite = optionFlag(context.options, 'allow-device-write');
        const requestedCompatible = optionFlag(context.options, 'confirm-compatible');
        const confirmCompatible = allowDeviceWrite && requestedCompatible;
        const server = new McpServer({
            input: context.io.stdin,
            output: context.io.stdout,
            log: text => context.io.stderr.write(text.endsWith('\n') ? text : text + '\n'),
            backendFactory: context.io.backendFactory ?? createEmbeddedBackend,
            projects,
            defaultedProject,
            ports,
            allowDeviceWrite,
            confirmCompatible,
            version: cliVersion().version,
        });
        const projectSummary = projects.length
            ? `允许的工程 ${projects.join('、')}${defaultedProject ? '（未指定 --project，缺省为当前目录所在工程）' : ''}`
            : '不允许任何工程（未指定 --project，且当前目录不在任何工程内）';
        const writeSummary = allowDeviceWrite
            ? `设备写工具已开启${confirmCompatible ? '（已确认兼容芯片）' : ''}`
            : `设备写工具未开启${requestedCompatible ? '（未指定 --allow-device-write，--confirm-compatible 不生效）' : ''}`;
        const portSummary = ports.length ? `；允许的串口 ${ports.join('、')}` : '';
        context.io.stderr.write(`nodu mcp：${projectSummary}；${writeSummary}${portSummary}。\n`);
        const stop = context.onInterrupt(() => server.close());
        try { await server.run(); } finally { stop(); }
        return { result: undefined };
    },
};
