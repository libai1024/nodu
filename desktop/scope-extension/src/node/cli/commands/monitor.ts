// SPDX-License-Identifier: MIT
import { createInterface } from 'readline';
import type { ProjectStatus } from '../../../common/nodu-embedded-protocol';
import { optionFlag, optionNumber, optionString } from '../args';
import { CommandSpec } from '../command';
import { CliError, toCliError } from '../errors';
import { formatBytes } from '../output';
import { BAUD_RATES, chooseMonitorTarget, ENCODINGS, LINE_ENDINGS, LineEnding, MonitorSession, MonitorTarget, RTT_CHANNEL_MAX, rttTarget } from '../operations';

export const monitorCommand: CommandSpec = {
    name: 'monitor',
    summary: '串口或 RTT 监视器：持续输出直到 Ctrl-C，标准输入逐行发送',
    usage: '[--port <串口> | --rtt [--channel <通道>]] [--baud <波特率>] [--encoding utf-8|gbk] [--eol lf|crlf|cr|none] [--raw] [--take-control] [--duration <毫秒>]',
    options: [
        { name: 'rtt', type: 'boolean', description: '经 ST-LINK 的 RTT 通道收发（不占串口、不停核；固件需包含 RTT 组件）' },
        { name: 'channel', type: 'integer', value: '通道', min: 0, max: RTT_CHANNEL_MAX, description: 'RTT 通道，缺省 0' },
        { name: 'probe', type: 'string', value: '序列号', description: 'RTT 使用的 ST-LINK（多个下载器时）' },
        { name: 'port', type: 'string', value: '串口', description: '缺省用工程设置的串口，或唯一检测到的串口' },
        { name: 'baud', type: 'integer', value: '波特率', description: `缺省用工程设置或 115200（${BAUD_RATES.join('/')}）` },
        { name: 'encoding', type: 'string', choices: ENCODINGS, description: '收发编码；缺省用工程设置或 utf-8' },
        { name: 'eol', type: 'string', choices: Object.keys(LINE_ENDINGS), description: '发送时每行追加的行尾，缺省 lf' },
        { name: 'raw', type: 'boolean', description: '在终端中不过滤 C0/C1 控制字符，保留原样输出' },
        { name: 'take-control', type: 'boolean', description: '串口由其他应用发送时，接管发送权' },
        { name: 'duration', type: 'integer', value: '毫秒', min: 1, description: '到时自动结束（脚本使用）' },
    ],
    notes: [
        '与 Nodu 界面同时监视同一串口时共享接收；发送权默认留在先打开的一方。',
        '人读模式在交互终端下默认过滤 C0/C1 控制字符（保留 \\n、\\r、\\t），需要显示 ANSI 序列时加 --raw；--json 不受影响。',
        'RTT：控制块地址取自当前构建；烧写、识别或复位期间自动暂停，结束后恢复。添加组件：nodu component add rtt --apply。',
    ],
    async run(context) {
        const rtt = optionFlag(context.options, 'rtt');
        let target: MonitorTarget;
        let project: ProjectStatus | undefined;
        if (rtt) {
            for (const name of ['port', 'baud', 'take-control']) {
                if (context.options[name] !== undefined) throw new CliError('usage', `--rtt 不能与 --${name} 同时使用。`);
            }
            project = await context.project();
            target = rttTarget(project, { channel: optionNumber(context.options, 'channel'), encoding: optionString(context.options, 'encoding'), probe: optionString(context.options, 'probe') });
        } else {
            for (const name of ['channel', 'probe']) {
                if (context.options[name] !== undefined) throw new CliError('usage', `--${name} 只用于 --rtt。`);
            }
            project = await context.optionalProject();
            target = await chooseMonitorTarget(context, project, {
                port: optionString(context.options, 'port'), baud: optionNumber(context.options, 'baud'), encoding: optionString(context.options, 'encoding'),
            });
        }
        const label = rtt ? `RTT 通道 ${target.rtt!.channel}` : `串口 ${target.port}`;
        const raw = optionFlag(context.options, 'raw');
        const eol = LINE_ENDINGS[(optionString(context.options, 'eol') ?? 'lf') as LineEnding];
        const monitor = new MonitorSession(context, target, project?.path);
        let received = 0, sent = 0;
        let failure: CliError | undefined;
        let finish!: () => void;
        const finished = new Promise<void>(resolve => { finish = resolve; });
        monitor.onData(chunk => {
            received += chunk.bytes.length;
            if (context.out.json) context.out.event('monitor.data', { port: target.port, offset: chunk.offset, text: chunk.text, data: chunk.bytes.toString('base64') });
            else context.out.stream(chunk.text, raw);
        });
        monitor.onState(change => {
            context.emit('monitor.state', { port: target.port, ...change });
            if (!context.out.json && change.message) context.out.log(change.message);
            else if (!context.out.json && rtt && change.state === 'suspended') context.out.log('RTT 已暂停（下载器被烧写、识别或复位占用），结束后自动恢复。');
            if (change.state === 'disconnected' || change.state === 'closed') {
                failure = new CliError(rtt ? 'rttClosed' : 'portDisconnected', change.message ?? (rtt ? `${label} 已关闭。` : `串口 ${target.port} 已断开。`));
                finish();
            }
        });
        await monitor.open();
        const reader = createInterface({ input: context.io.stdin, terminal: false });
        let sending = Promise.resolve();
        const stopInterrupt = context.onInterrupt(finish);
        const timer = optionNumber(context.options, 'duration') ? setTimeout(finish, optionNumber(context.options, 'duration')) : undefined;
        try {
            if (optionFlag(context.options, 'take-control') && !monitor.canWrite) await monitor.takeControl();
            context.out.log(`已连接 ${rtt ? `${label}（${target.encoding}，不停核）` : `${target.port}（${target.baud}，${target.encoding}）`}${monitor.snapshot?.shared ? '，与其他应用共享' : ''}。`
                + `${monitor.canWrite ? '输入一行后回车发送，' : '当前只读（--take-control 可接管发送），'}Ctrl-C 结束。`);
            reader.on('line', line => {
                sending = sending.then(async () => {
                    try {
                        const written = await monitor.write(line + eol);
                        sent += written.sent;
                        context.emit('monitor.sent', { port: target.port, bytes: written.sent });
                    } catch (error) { context.out.log(`发送失败：${toCliError(error).message}`); }
                });
            });
            await finished;
            await sending;
        } finally {
            clearTimeout(timer);
            stopInterrupt();
            reader.close();
            await monitor.close();
        }
        if (failure) throw failure;
        context.out.log(`已断开 ${rtt ? label : target.port}：接收 ${formatBytes(received)}，发送 ${formatBytes(sent)}。`);
        return { result: rtt
            ? { port: target.port, channel: target.rtt!.channel, encoding: target.encoding, received, sent }
            : { port: target.port, baud: target.baud, encoding: target.encoding, received, sent } };
    },
};
