// SPDX-License-Identifier: MIT
import { spawnSync } from 'child_process';
import { constants, promises as fs } from 'fs';
import { homedir } from 'os';
import { delimiter as hostDelimiter, join, posix, win32 } from 'path';
import { cliDirectory } from './paths';

export interface CliShimOptions {
    platform?: NodeJS.Platform;
    env?: NodeJS.ProcessEnv;
    /** PATH to evaluate; defaults to `env.PATH`. */
    pathValue?: string;
    /** macOS desktop processes start with a minimal PATH; merge the login shell's PATH. */
    loginShell?: boolean;
    home?: string;
    /** Directory holding the launchers (`nodu`, `nodu.cmd`). */
    cliDir?: string;
    /** System-wide link directory tried after `~/.local/bin`. */
    systemBin?: string;
    /** Windows: the user-level `Path` value (HKCU\Environment). */
    readUserPath?: () => string | undefined;
}

export interface CliShimStatus {
    platform: NodeJS.Platform;
    /** The launcher of this installation. */
    launcher: string;
    launcherReady: boolean;
    /** `nodu` resolves to this installation (or, on Windows, the directory is in the user Path). */
    installed: boolean;
    /** First `nodu` on PATH, if any. */
    found?: string;
    foundTarget?: string;
    /** A different `nodu` takes precedence. */
    conflict?: string;
    /** Directory to add to PATH by hand. */
    directory: string;
    /** Where `installCliShim` links on macOS/Linux. */
    target?: string;
    inUserPath?: boolean;
    message: string;
}

export interface CliShimInstallResult extends CliShimStatus {
    action: 'created' | 'replaced' | 'unchanged' | 'conflict' | 'manual';
    link?: string;
    manual?: string[];
}

interface Resolved { platform: NodeJS.Platform; env: NodeJS.ProcessEnv; home: string; dir: string; launcher: string; paths: string[]; systemBin: string; windows: boolean }

/** PATH reported by the user's login shell (`$SHELL -ilc`), bounded by a short timeout. */
export function loginShellPath(env: NodeJS.ProcessEnv = process.env): string | undefined {
    const shell = env.SHELL && posix.isAbsolute(env.SHELL) ? env.SHELL : '/bin/zsh';
    const marker = '__NODU_PATH__';
    const result = spawnSync(shell, ['-ilc', `printf '${marker}%s${marker}' "$PATH"`], { encoding: 'utf8', timeout: 3000, stdio: ['ignore', 'pipe', 'ignore'], env });
    const match = new RegExp(`${marker}(.*?)${marker}`, 's').exec(result.stdout ?? '');
    return match?.[1] || undefined;
}

function readWindowsUserPath(): string | undefined {
    const result = spawnSync('reg', ['query', 'HKCU\\Environment', '/v', 'Path'], { encoding: 'utf8', windowsHide: true, timeout: 5000 });
    const line = (result.stdout ?? '').split(/\r?\n/).find(item => /^\s+Path\s+REG_(EXPAND_)?SZ\s+/i.test(item));
    return line?.replace(/^\s+Path\s+REG_(EXPAND_)?SZ\s+/i, '').trim();
}

function resolveOptions(options: CliShimOptions): Resolved {
    const platform = options.platform ?? process.platform;
    const windows = platform === 'win32';
    const env = options.env ?? process.env;
    const delimiter = options.platform ? (windows ? ';' : ':') : hostDelimiter;
    let pathValue = options.pathValue ?? env.PATH ?? env.Path ?? '';
    if (options.loginShell && !windows) {
        const shell = loginShellPath(env);
        if (shell) pathValue = [pathValue, shell].filter(Boolean).join(delimiter);
    }
    const seen = new Set<string>();
    const paths = pathValue.split(delimiter).map(item => item.trim().replace(/^"(.*)"$/, '$1')).filter(item => {
        const key = windows ? item.toLowerCase() : item;
        if (!item || seen.has(key)) return false;
        seen.add(key); return true;
    });
    const dir = options.cliDir ?? cliDirectory();
    const separator = dir.includes('\\') ? '\\' : '/';
    return { platform, env, windows, dir, paths, home: options.home ?? (windows ? env.USERPROFILE : env.HOME) ?? homedir(),
        launcher: dir.replace(/[\\/]+$/, '') + separator + (windows ? 'nodu.cmd' : 'nodu'), systemBin: options.systemBin ?? '/usr/local/bin' };
}

const exists = (file: string): Promise<boolean> => fs.lstat(file).then(() => true, () => false);
const canonical = (file: string): Promise<string | undefined> => fs.realpath(file).catch(() => undefined);
const isAppTranslocation = (file: string | undefined): boolean => typeof file === 'string' && /(^|[\\/])AppTranslocation([\\/]|$)/.test(file);

async function writableDirectory(dir: string): Promise<boolean> {
    try {
        if (!(await fs.stat(dir)).isDirectory()) return false;
        await fs.access(dir, constants.W_OK);
        return true;
    } catch { return false; }
}

async function executable(file: string, windows: boolean): Promise<boolean> {
    try {
        const stat = await fs.stat(file);
        if (!stat.isFile()) return false;
        if (windows) return true;
        await fs.access(file, constants.X_OK);
        return true;
    } catch { return false; }
}

function sameDirectory(a: string, b: string, windows: boolean): boolean {
    const normalise = (value: string): string => {
        const trimmed = value.replace(/[\\/]+$/, '');
        return windows ? win32.normalize(trimmed).toLowerCase() : posix.normalize(trimmed);
    };
    return normalise(a) === normalise(b);
}

async function findOnPath(r: Resolved): Promise<string | undefined> {
    const extensions = r.windows ? (r.env.PATHEXT || '.COM;.EXE;.BAT;.CMD').split(';').filter(Boolean) : [''];
    for (const directory of r.paths) {
        for (const extension of extensions) {
            const candidate = join(directory, `nodu${extension.toLowerCase()}`);
            if (await executable(candidate, r.windows)) return candidate;
        }
    }
    return undefined;
}

async function linkDirectory(r: Resolved): Promise<string> {
    const local = posix.join(r.home, '.local', 'bin');
    const localReady = (await fs.stat(local).then(stat => stat.isDirectory(), () => false)) && r.paths.some(item => sameDirectory(item, local, false));
    return localReady ? local : r.systemBin;
}

function expandWindows(value: string, env: NodeJS.ProcessEnv): string {
    return value.replace(/%([^%]+)%/g, (whole, name: string) => {
        const key = Object.keys(env).find(item => item.toLowerCase() === name.toLowerCase());
        return key ? String(env[key]) : whole;
    });
}

async function status(r: Resolved, options: CliShimOptions): Promise<CliShimStatus> {
    const launcherReady = await executable(r.launcher, r.windows);
    const ownTarget = await canonical(r.launcher);
    const found = await findOnPath(r);
    const foundTarget = found ? await canonical(found) : undefined;
    const sameFile = (a?: string, b?: string): boolean => !!a && !!b && (r.windows ? a.toLowerCase() === b.toLowerCase() : a === b);
    const ours = sameFile(foundTarget, ownTarget);
    const translocated = !r.windows && (isAppTranslocation(r.launcher) || isAppTranslocation(ownTarget));
    const base: CliShimStatus = { platform: r.platform, launcher: r.launcher, launcherReady, installed: ours && !translocated, directory: r.dir, message: '' };
    if (found) { base.found = found; base.foundTarget = foundTarget; }
    if (found && !ours) base.conflict = `PATH 中的 nodu 指向 ${foundTarget ?? found}，不是当前安装（${r.launcher}）。`;
    if (translocated) {
        base.message = '当前从临时安全路径（App Translocation）运行，重启后路径会失效。请先把 Nodu 移到“应用程序”文件夹并重新打开，再安装命令到 PATH。';
        return base;
    }
    if (r.windows) {
        const userPath = (options.readUserPath ?? (r.platform === process.platform ? readWindowsUserPath : () => undefined))();
        base.inUserPath = !!userPath && userPath.split(';').some(item => item.trim() && sameDirectory(expandWindows(item.trim(), r.env), r.dir, true));
        base.installed = ours || (!found && base.inUserPath);
    } else base.target = posix.join(await linkDirectory(r), 'nodu');
    if (!launcherReady) base.message = `当前安装缺少命令启动脚本：${r.launcher}`;
    else if (base.installed) base.message = ours ? `nodu 已指向当前安装（${found}）。` : `已加入用户 Path：${r.dir}；重新打开终端后生效。`;
    else if (base.conflict) base.message = base.conflict;
    else if (r.windows) base.message = `nodu 不在 PATH 中。可把 ${r.dir} 加入用户 Path。`;
    else {
        const linkDir = posix.dirname(base.target!);
        const writable = await writableDirectory(linkDir);
        if (writable) base.message = `nodu 不在 PATH 中。可安装到 ${base.target}。`;
        else {
            const local = posix.join(r.home, '.local', 'bin');
            const localOnPath = r.paths.some(item => sameDirectory(item, local, false));
            base.message = localOnPath
                ? `nodu 不在 PATH 中（~/.local/bin 尚未创建，且 ${linkDir} 无写入权限；点击安装将给出无需管理员权限的步骤）。`
                : `nodu 不在 PATH 中（~/.local/bin 未加入 PATH，且 ${linkDir} 无写入权限；点击安装将给出无需管理员权限的 ~/.local/bin 配置步骤）。`;
        }
    }
    return base;
}

/** Whether `nodu` on PATH runs this installation. Read-only. */
export async function cliShimStatus(options: CliShimOptions = {}): Promise<CliShimStatus> {
    return status(resolveOptions(options), options);
}

const NODU_LAUNCHER = /[\\/]resources[\\/]cli[\\/]nodu$/;

/**
 * macOS/Linux: symlink `nodu` into `~/.local/bin` (when present and on PATH)
 * or `/usr/local/bin`, without elevation; never replaces anything that is
 * not a Nodu launcher link. Windows: report the directory to add to the user
 * Path; the user Path is not edited automatically.
 */
export async function installCliShim(options: CliShimOptions = {}): Promise<CliShimInstallResult> {
    const r = resolveOptions(options);
    const own = await canonical(r.launcher);
    const current = await status(r, options);
    if (!r.windows && (isAppTranslocation(r.launcher) || isAppTranslocation(own))) {
        return {
            ...current,
            installed: false,
            action: 'manual',
            message: current.message,
            manual: [
                '退出当前运行的 Nodu。',
                '在访达中把 Nodu 移到“应用程序”（/Applications）文件夹。',
                '从“应用程序”文件夹重新打开 Nodu，再安装命令到 PATH。',
            ],
        };
    }
    if (!current.launcherReady) return { ...current, action: 'manual', manual: [current.message] };
    if (r.windows) {
        if (current.installed) return { ...current, action: 'unchanged' };
        const manual = [
            '打开“设置 → 系统 → 系统信息 → 高级系统设置 → 环境变量”。',
            `在“用户变量”中编辑 Path，新建一项：${r.dir}`,
            '确定保存后，重新打开终端，运行 nodu version 检查。',
        ];
        return { ...current, action: 'manual', manual, message: `请把 ${r.dir} 加入用户 Path（Nodu 不会自动修改 Path）。` };
    }
    const link = current.target!;
    const linkDir = posix.dirname(link);
    const onPath = r.paths.some(item => sameDirectory(item, linkDir, false));
    const finish = (action: CliShimInstallResult['action'], message: string): CliShimInstallResult => {
        const notes = [message];
        if (!onPath) notes.push(`${linkDir} 不在 PATH 中，请把它加入 PATH。`);
        else if (current.found && current.conflict && current.found !== link) notes.push(`PATH 中更靠前的 ${current.found} 仍会优先生效。`);
        return { ...current, installed: onPath && (!current.conflict || current.found === link), action, link, message: notes.join(' ') };
    };
    const manual = (reason: string): CliShimInstallResult => ({ ...current, action: 'manual', link, message: `${reason} 请手动创建链接。`, manual: [
        `mkdir -p ~/.local/bin && ln -s '${r.launcher.replace(/'/g, `'\\''`)}' ~/.local/bin/nodu`,
        '并确认 ~/.local/bin 在 PATH 中（例如在 ~/.zprofile 加入 export PATH="$HOME/.local/bin:$PATH"）。',
    ] });
    if (await exists(link)) {
        const stat = await fs.lstat(link);
        if (!stat.isSymbolicLink()) return { ...current, action: 'conflict', link, message: `${link} 已存在且不是 Nodu 的命令链接，未覆盖。删除或改名后再试。` };
        const previous = await fs.readlink(link);
        const resolved = await canonical(link);
        if (resolved && resolved === own) return finish('unchanged', `nodu 已链接到当前安装：${link}`);
        if (!NODU_LAUNCHER.test(previous)) return { ...current, action: 'conflict', link, message: `${link} 链接到 ${previous}，不是 Nodu 的命令，未覆盖。` };
        try { await fs.unlink(link); await fs.symlink(r.launcher, link); }
        catch (error) { return manual(`无法更新 ${link}（${(error as NodeJS.ErrnoException).code ?? '失败'}）。`); }
        return finish('replaced', `已把 ${link} 从 ${previous} 改为指向当前安装。`);
    }
    if (!(await fs.stat(linkDir).then(item => item.isDirectory(), () => false))) return manual(`${linkDir} 不存在。`);
    try { await fs.symlink(r.launcher, link); }
    catch (error) { return manual(`没有写入 ${linkDir} 的权限（${(error as NodeJS.ErrnoException).code ?? '失败'}），Nodu 不会使用管理员权限。`); }
    return finish('created', `已创建 ${link} → ${r.launcher}`);
}
