// SPDX-License-Identifier: MIT
import { existsSync, mkdirSync, readFileSync } from 'fs';
import { dirname, join, resolve } from 'path';
import { checkPositionals, formatOptions, GLOBAL_OPTIONS, parseArgs, ParsedArgs } from './args';
import { CliIO, CommandContext, CommandSpec } from './command';
import { COMMANDS, findCommand } from './commands';
import { CliError, EXIT, toCliError } from './errors';
import { failureDetailLines } from './human';
import { Output } from './output';
import { cliVersion, extensionRoot } from './paths';

export type { CliIO } from './command';

const PORTABLE_DATA_DIRS: Readonly<Record<string, string>> = {
    NODU_PROFILE_DIR: 'profile',
    NODU_EMBEDDED_HOME: 'embedded',
    NODU_DACIR_HOME: 'shared-embedded',
    NODU_RESOURCES_HOME: 'resources',
    NODU_ARDUINO_HOME: 'arduino',
    NODU_PROJECTS_DIR: 'Projects',
    APPDATA: 'appdata',
    LOCALAPPDATA: 'localappdata',
    TEMP: 'temp',
    TMP: 'temp',
};

/**
 * Mirrors `portable-profile.cjs` for standalone `nodu.cmd` invocations inside a
 * marked Windows portable installation (`NoduPortable.json`), without overriding
 * any caller-supplied `NODU_*` test or automation environment variables.
 */
export function applyPortableCliDefaults(
    env: NodeJS.ProcessEnv = process.env,
    options: { platform?: NodeJS.Platform; execPath?: string; extRoot?: string } = {},
): string | undefined {
    const platform = options.platform ?? process.platform;
    if (platform !== 'win32' || env.NODU_PROFILE_DIR) { return undefined; }
    const execDir = dirname(options.execPath ?? process.execPath);
    const extRoot = options.extRoot ?? extensionRoot();
    const candidates = [execDir, resolve(extRoot, '..', '..', '..', '..', '..')];
    for (const root of candidates) {
        const marker = join(root, 'NoduPortable.json');
        if (!existsSync(marker)) { continue; }
        let parsed: { schema?: unknown; dataDirectory?: unknown };
        try { parsed = JSON.parse(readFileSync(marker, 'utf8')) as { schema?: unknown; dataDirectory?: unknown }; }
        catch { continue; }
        if (parsed.schema !== 1 || parsed.dataDirectory !== 'Data') { continue; }
        const dataRoot = join(root, 'Data');
        for (const [key, subdir] of Object.entries(PORTABLE_DATA_DIRS)) {
            if (!env[key]) {
                const target = join(dataRoot, subdir);
                mkdirSync(target, { recursive: true });
                env[key] = target;
            }
        }
        return dataRoot;
    }
    return undefined;
}

function generalHelp(): string {
    const width = Math.max(...COMMANDS.map(command => command.name.length)) + 2;
    return [
        `nodu ${cliVersion().version} — Nodu 嵌入式命令行`,
        '',
        '用法：nodu <命令> [参数] [--project <目录>] [--json]',
        '',
        '命令：',
        ...COMMANDS.map(command => `  ${command.name.padEnd(width)}${command.summary}`),
        '',
        '通用参数：',
        ...formatOptions(GLOBAL_OPTIONS),
        '',
        '退出码：0 成功；1 操作失败（编译错误、设备失败）；2 用法错误；3 环境问题（工具包、服务、未信任工程）。',
        '运行 nodu <命令> --help 查看命令参数。',
    ].join('\n');
}

function commandHelp(command: CommandSpec): string {
    const positionals = (command.positionals ?? []).map(item => item.required ? `<${item.name}${item.variadic ? '...' : ''}>` : `[${item.name}${item.variadic ? '...' : ''}]`).join(' ');
    return [
        `用法：nodu ${command.name}${positionals ? ` ${positionals}` : ''}${command.usage ? ` ${command.usage}` : ''}`,
        '',
        command.summary,
        ...(command.options?.length ? ['', '参数：', ...formatOptions(command.options)] : []),
        '',
        '通用参数：',
        ...formatOptions(GLOBAL_OPTIONS),
        ...(command.notes?.length ? ['', ...command.notes] : []),
    ].join('\n');
}

function suggest(name: string): string {
    const close = COMMANDS.map(command => command.name).filter(candidate => candidate.startsWith(name.slice(0, 2)) || name.startsWith(candidate.slice(0, 3)));
    return close.length ? ` 是不是 ${close.join(' / ')}？` : '';
}

/** Runs one invocation and returns the exit code. All I/O goes through `io`. */
export async function runCli(io: CliIO): Promise<number> {
    const wantsJson = io.argv.includes('--json');
    let parsed: ParsedArgs;
    try {
        parsed = parseArgs(io.argv, name => findCommand(name)?.options ?? []);
    } catch (error) {
        const out = new Output(wantsJson, io.stdout, io.stderr, io.tty.stderr, false, io.tty.stdout);
        const failure = toCliError(error);
        out.error(failure);
        return failure.exitCode;
    }
    const out = new Output(parsed.options.json === true, io.stdout, io.stderr, io.tty.stderr, parsed.options.verbose === true, io.tty.stdout);
    const showHelp = (text: string, code: number): number => {
        if (out.json) {
            if (code === EXIT.ok) out.result({ usage: text });
            else out.error(new CliError('usage', '缺少命令。', { usage: text }));
        } else (code === EXIT.ok ? io.stdout : io.stderr).write(text + '\n');
        return code;
    };
    if (parsed.command === undefined) return showHelp(generalHelp(), parsed.options.help ? EXIT.ok : EXIT.usage);
    if (parsed.command === 'help') {
        const target = parsed.positionals[0] ? findCommand(parsed.positionals[0]) : undefined;
        if (parsed.positionals[0] && !target) {
            out.error(new CliError('unknownCommand', `没有命令 ${parsed.positionals[0]}。${suggest(parsed.positionals[0])}`));
            return EXIT.usage;
        }
        return showHelp(target ? commandHelp(target) : generalHelp(), EXIT.ok);
    }
    const spec = findCommand(parsed.command);
    if (!spec) {
        out.error(new CliError('unknownCommand', `没有命令 ${parsed.command}。${suggest(parsed.command)}运行 nodu --help 查看全部命令。`));
        return EXIT.usage;
    }
    if (parsed.options.help) return showHelp(commandHelp(spec), EXIT.ok);
    const context = new CommandContext(io, parsed, out, spec);
    const removeInterrupt = io.interrupts(() => context.interrupt());
    try {
        checkPositionals(spec.name, spec.positionals, parsed.positionals);
        const outcome = await spec.run(context);
        out.result(outcome.result);
        return outcome.exitCode ?? EXIT.ok;
    } catch (error) {
        const failure = toCliError(error);
        if (failure.code === 'internal' && !(error instanceof CliError)) io.stderr.write(`${(error as Error)?.stack ?? String(error)}\n`);
        out.error(failure);
        if (!out.json) for (const line of failureDetailLines(failure.detail)) io.stderr.write(line + '\n');
        return failure.exitCode;
    } finally {
        removeInterrupt();
        await context.dispose();
    }
}

/** Process entry: real streams, Ctrl-C handling, stdout protected in machine modes. */
export async function main(argv: readonly string[] = process.argv.slice(2)): Promise<never> {
    applyPortableCliDefaults(process.env);
    const machine = argv.includes('--json') || argv[0] === 'mcp' || argv.includes('mcp');
    if (machine) {
        const toStderr = (...values: unknown[]): void => { process.stderr.write(values.map(value => typeof value === 'string' ? value : JSON.stringify(value)).join(' ') + '\n'); };
        console.log = toStderr; console.info = toStderr; console.debug = toStderr;
    }
    process.stdout.on('error', () => undefined);
    const code = await runCli({
        argv, stdout: process.stdout, stderr: process.stderr, stdin: process.stdin, env: process.env, cwd: process.cwd(),
        tty: { stdin: !!process.stdin.isTTY, stdout: !!process.stdout.isTTY, stderr: !!process.stderr.isTTY },
        columns: process.stdout.isTTY ? process.stdout.columns : undefined,
        interrupts: handler => {
            process.on('SIGINT', handler); process.on('SIGTERM', handler);
            return () => { process.off('SIGINT', handler); process.off('SIGTERM', handler); };
        },
        forceExit: exitCode => process.exit(exitCode),
    });
    await new Promise<void>(resolve => process.stdout.write('', () => resolve()));
    process.exit(code);
}

if (require.main === module) void main();
