// SPDX-License-Identifier: MIT
import {
    formatUpdateBytes,
    NODU_DEFAULT_UPDATE_FEED_URL,
    NoduApplyStrategy,
} from '../../../common/nodu-update-protocol';
import { optionString } from '../args';
import { CommandSpec } from '../command';
import { CliError } from '../errors';
import {
    runUpdateApply,
    runUpdateCheck,
    runUpdateStage,
    UpdateApplyResult,
    UpdateCheckResult,
    UpdateStageResult,
} from '../updater-runner';

function strategyLabel(strategy: NoduApplyStrategy | null | undefined): string {
    switch (strategy) {
        case 'frontend_reload':
            return '免重启界面刷新';
        case 'out_of_process_restart':
            return '重启后原子生效';
        case 'requires_full_installer':
            return '需下载完整安装包升级运行时';
        default:
            return '无需更新';
    }
}

function checkLines(result: UpdateCheckResult): string[] {
    if (!result.updateAvailable) {
        return [
            result.currentVersion === result.latestVersion
                ? `当前已是最新版本 ${result.currentVersion}。`
                : `当前版本 ${result.currentVersion} 无需更新（远端 ${result.latestVersion}）。`,
        ];
    }
    const sizeText = formatUpdateBytes(result.estimatedDownloadBytes) || '0 B';
    const lines = [
        `发现可用增量更新：${result.currentVersion} -> ${result.latestVersion}（约 ${sizeText}，${strategyLabel(result.strategy)}）`,
        `文件变更：新增 ${result.addedFiles}，更新 ${result.modifiedFiles}，移除 ${result.removedFiles}，跳过未变文件 ${result.unchangedFiles}`,
    ];
    if (result.notes) {
        lines.push(`更新说明：${result.notes}`);
    }
    return lines;
}

function stageLines(result: UpdateStageResult): string[] {
    const sizeText = formatUpdateBytes(result.downloadedBytes) || '0 B';
    return [
        `已暂存增量更新：${result.sourceVersion} -> ${result.targetVersion}（下载 ${sizeText}，${strategyLabel(result.strategy)}）`,
        `暂存文件：${result.stagedFiles} 个已就绪，${result.unchangedFiles} 个未变文件免下载跳过`,
        `更新计划：${result.planPath}`,
    ];
}

function applyLines(result: UpdateApplyResult): string[] {
    return [
        `已应用增量更新：${result.previousVersion} -> ${result.appliedVersion}（更新 ${result.appliedFiles} 个文件，移除 ${result.removedFiles} 个文件，${strategyLabel(result.strategy)}）`,
        `回执文件：${result.receiptPath}`,
    ];
}

export const updateCommand: CommandSpec = {
    name: 'update',
    summary: '检查、下载暂存或应用 Nodu 增量更新',
    usage: '[--feed-url <url>] [--app-root <dir>] [--plan <file>] [--trust-key <hex>]',
    positionals: [{ name: 'action', description: 'check（缺省）、stage 或 apply' }],
    options: [
        { name: 'feed-url', type: 'string', value: 'url', description: `更新源地址（默认 ${NODU_DEFAULT_UPDATE_FEED_URL}）` },
        { name: 'app-root', type: 'string', value: 'dir', description: '目标应用载荷根目录（开发或沙盒测试用）' },
        { name: 'plan', type: 'string', value: 'file', description: '指定已暂存的 stage-plan.json 路径（用于 nodu update apply）' },
        { name: 'trust-key', type: 'string', value: 'hex', description: '指定受信任的 64 位十六进制 Ed25519 公钥（离线/沙盒验证用）' },
    ],
    notes: [
        '操作：check 检查远端签名更新（缺省）；stage 下载并校验增量暂存包；apply 原子替换已暂存更新。',
        '不依赖当前目录工程（无需 nodu.json）。',
    ],
    async run(context) {
        const action = context.positionals[0] ?? 'check';
        if (action !== 'check' && action !== 'stage' && action !== 'apply') {
            throw new CliError('usage', `未知的更新操作 ${JSON.stringify(action)}：只能是 check、stage 或 apply。`);
        }

        const feedUrl = optionString(context.options, 'feed-url');
        const appRoot = optionString(context.options, 'app-root');
        const planPath = optionString(context.options, 'plan');
        const trustKeyHex = optionString(context.options, 'trust-key');

        if (planPath !== undefined && action !== 'apply') {
            throw new CliError('usage', '--plan 仅用于 nodu update apply。');
        }

        const common = {
            env: context.io.env,
            cwd: context.io.cwd,
            appRoot,
            feedUrl,
            trustKeyHex,
            signal: context.signal,
        };

        if (action === 'check') {
            const result = await runUpdateCheck(common);
            context.out.human(checkLines(result));
            return { result };
        }

        if (action === 'stage') {
            const result = await runUpdateStage(common);
            context.out.human(stageLines(result));
            return { result };
        }

        const result = await runUpdateApply({ ...common, planPath });
        context.out.human(applyLines(result));
        return { result };
    },
};
