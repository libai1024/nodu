// SPDX-License-Identifier: MIT
/** Exit codes of the `nodu` command (contracts §4). */
export const EXIT = { ok: 0, failure: 1, usage: 2, environment: 3, interrupted: 130 } as const;

const USAGE_CODES = new Set([
    'usage', 'unknownCommand', 'badRequest', 'badArguments', 'noProject', 'projectRequired', 'portRequired',
    'interactiveRequired', 'compatibilityConfirmation', 'badSerialConfig', 'badExpression', 'badValue', 'noSymbol',
]);
const ENVIRONMENT_CODES = new Set([
    'untrusted', 'service', 'serviceUnavailable', 'versionMismatch', 'handshakeRequired', 'forbidden',
    'keilCompilerMissing', 'projectNotAllowed', 'environment', 'toolStart', 'noHostCompiler',
]);

export function exitCodeFor(code: string | undefined): number {
    if (!code) return EXIT.failure;
    if (USAGE_CODES.has(code)) return EXIT.usage;
    if (ENVIRONMENT_CODES.has(code) || code.startsWith('toolkit')) return EXIT.environment;
    return EXIT.failure;
}

/** A failure with a stable `code`; the message is shown to people. */
export class CliError extends Error {
    readonly exitCode: number;
    constructor(readonly code: string, message: string, readonly detail?: unknown, exitCode?: number) {
        super(message);
        this.exitCode = exitCode ?? exitCodeFor(code);
    }
}

const HINTS: Record<string, string> = {
    untrusted: '在交互终端运行 nodu trust 信任该工程（会执行工程中的 CMake 脚本与构建钩子），或在 Nodu 中确认信任。',
    versionMismatch: '请关闭仍在运行的旧版 Nodu/DACIR 后重试。',
    readOnly: '串口发送由另一应用控制；需要从命令行发送时加 --take-control 接管。',
    debugBusy: '停核调试会话正在使用下载器；结束调试后重试。',
    deviceBusy: '下载器正在烧写、识别或复位；完成后重试。',
    rttNotFound: '固件需要包含 RTT 控制块：运行 nodu component add rtt --apply 后重新编译并烧写。',
    elfMismatch: '板内固件与当前构建不一致；烧写当前构建后再观测。',
};

/** Normalise anything thrown into a CliError, appending the operator hint for known codes. */
export function toCliError(error: unknown): CliError {
    if (error instanceof CliError) return error;
    const e = error as { code?: unknown; message?: unknown; detail?: unknown } | undefined;
    const code = typeof e?.code === 'string' && e.code ? e.code : 'internal';
    let message = typeof e?.message === 'string' && e.message ? e.message : String(error);
    const hint = HINTS[code];
    if (hint && !message.includes(hint)) message = `${message} ${hint}`;
    return new CliError(code, message, e?.detail);
}
