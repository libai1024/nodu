// SPDX-License-Identifier: MIT
import { promises as fs } from 'fs';
import { join, isAbsolute, relative } from 'path';
import { createHash } from 'crypto';
import { execFile } from 'child_process';
import { promisify } from 'util';
import type { BuildReceipt, SourceStop as DebugState, DebugFrame as Frame, SourcePoint } from '../common/nodu-records';
import { watchExpression } from '../common/nodu-debug-watch';
export { watchExpression } from '../common/nodu-debug-watch';
import { DebugInspection } from './nodu-debug-inspection';
import { SourceBreakpoints } from './nodu-source-breakpoints';
import { WorkbenchHost } from '../common/nodu-workbench';
import { MiProcess, MiRecord, MiValue, miQuote } from './nodu-debug-mi';
import { builtinPeripherals, DebugPeripheral, decodeFields, parseSvd } from './nodu-debug-svd';

export const DEBUG_ACTIONS = ['debug.status', 'debug.start', 'debug.stop', 'debug.pause', 'debug.continue', 'debug.stepIn', 'debug.stepOver', 'debug.stepOut', 'debug.setBreakpoints', 'debug.breakpoints', 'debug.addBreakpoint', 'debug.removeBreakpoint', 'debug.stack', 'debug.cpuRegisters', 'debug.locals', 'debug.watch', 'debug.memory', 'debug.peripherals', 'debug.registers', 'debug.fault'] as const;
interface Lease { receipt?: BuildReceipt; sessionId: string; port: number; identity: unknown; toolkit: string; bundle: string; buildPath: string }
function object(value: MiValue | undefined): Record<string, MiValue> { return value && !Array.isArray(value) && typeof value === 'object' ? value : {}; }
function items(value: MiValue | undefined, key?: string): Record<string, MiValue>[] {
    return Array.isArray(value) ? value.map(item => key ? object(object(item)[key]) : object(item)) : [];
}
function integer(value: unknown, max: number, label: string): number {
    const number = typeof value === 'string' && /^(?:0x[\da-f]+|\d+)$/i.test(value) ? Number(value) : value;
    if (!Number.isSafeInteger(number) || (number as number) < 0 || (number as number) > max) throw new Error(`${label}无效。`);
    return number as number;
}
function digest(data: Buffer | string): string { return createHash('sha256').update(data).digest('hex'); }
function requiredText(value: unknown, label: string): string {
    if (typeof value !== 'string' || !value.trim() || value.length > 4096 || /[\0\r\n]/.test(value)) throw new Error(`${label}无效。`);
    return value;
}
export class DebugController {
    private state: DebugState = { state: 'closed' };
    private sourcePoints = new SourceBreakpoints();
    private gdb?: MiProcess;
    private inspection?: DebugInspection;
    private resuming?: DebugState;
    private lease?: Lease;
    private host?: WorkbenchHost;
    private heartbeat?: NodeJS.Timeout;
    private generation = 0;
    private elf = '';
    private sourceRoot = '';
    private peripherals: DebugPeripheral[] = [];
    private customPeripherals = false;
    private catalogVersion = 0;
    private ending?: Promise<void>;

    private publish(): DebugState {
        const snapshot = { ...this.state };
        this.host?.emit('debug.state', snapshot);
        return snapshot;
    }

    async handle(action: string, args: Record<string, unknown>, host: WorkbenchHost): Promise<unknown> {
        if (!(DEBUG_ACTIONS as readonly string[]).includes(action)) throw new Error('不支持的调试操作。');
        if (action === 'debug.status') return this.state;
        if (action === 'debug.start') return this.start(args, host);
        if (this.state.path && this.state.path !== host.project.path) throw new Error('请切换到正在调试的工程后操作。');
        if (args.sessionId !== undefined && this.state.sessionId !== args.sessionId) throw new Error('调试会话已切换。');
        if (args.pauseId !== undefined && this.state.pauseId !== args.pauseId) throw new Error('目标已再次暂停，请刷新现场。');
        if (action === 'debug.stop') { await this.dispose(); return this.state; }
        if (!this.gdb || !this.lease || !this.state.verified) throw new Error('请先连接目标并完成固件校验。');
        if (action === 'debug.peripherals') {
            if (args.builtin === true) {
                this.catalogVersion++; this.customPeripherals = false;
                this.peripherals = builtinPeripherals(host.project.chip.id);
            } else if (args.svdPath) {
                const session = this.gdb, version = ++this.catalogVersion;
                const path = requiredText(args.svdPath, 'SVD 路径');
                if (!isAbsolute(path) || (await fs.stat(path)).size > 8 * 1024 * 1024) throw new Error('请选择有效的 SVD 文件。');
                const catalog = parseSvd(await fs.readFile(path, 'utf8'));
                if (session !== this.gdb || version !== this.catalogVersion) { throw new Error('调试会话或外设已切换。'); }
                this.peripherals = catalog;
                this.customPeripherals = true;
            }
            return args.summary === true ? this.peripherals.map(({ name, description }) =>
                ({ name, description, custom: this.customPeripherals })) : this.peripherals;
        }
        if (action === 'debug.pause') { await this.gdb.command('-exec-interrupt --all'); return this.state; }
        if (this.state.state !== 'stopped' || this.resuming === this.state) throw new Error('请先暂停目标，再查看或修改调试状态。');
        const execution: Record<string, string> = { 'debug.continue': '-exec-continue', 'debug.stepIn': '-exec-step', 'debug.stepOver': '-exec-next', 'debug.stepOut': '-exec-finish' };
        if (execution[action]) {
            // GDB may acknowledge before *running, or send the next *stopped in the same chunk.
            // Invalidate old reads immediately and never overwrite a newer pause with 'running'.
            const paused = this.state, transport = this.gdb;
            this.resuming = paused;
            try {
                await transport.command(execution[action]);
                if (this.state === paused && this.gdb === transport) {
                    this.state = { ...paused, state: 'running', frame: undefined, reason: undefined };
                    this.publish();
                }
                return this.state;
            } finally { if (this.resuming === paused) { this.resuming = undefined; } }
        }
        if (action === 'debug.setBreakpoints') {
            return this.sourcePoints.replace(this.gdb, host.project.path, requiredText(args.file, '源码路径'), args.breakpoints as SourcePoint[], watchExpression);
        }
        if (action === 'debug.breakpoints') return items(object((await this.gdb.command('-break-list')).results.BreakpointTable).body, 'bkpt');
        if (action === 'debug.addBreakpoint') {
            const file = requiredText(args.file, '源码路径');
            const line = integer(args.line, 10000000, '行号');
            if (!line) throw new Error('行号从 1 开始。');
            const condition = args.condition ? `-c ${miQuote(watchExpression(args.condition))} ` : '';
            const result = await this.gdb.command(`-break-insert -h ${condition}${miQuote(`${file}:${line}`)}`);
            return result.results.bkpt;
        }
        if (action === 'debug.removeBreakpoint') {
            const id = requiredText(args.id, '断点编号');
            if (!/^\d+(?:\.\d+)?$/.test(id)) throw new Error('断点编号无效。');
            await this.gdb.command(`-break-delete ${id}`); return { removed: id };
        }
        const gdb = this.gdb, state = this.state;
        if (!this.inspection?.current()) {
            this.inspection = new DebugInspection(gdb, () => gdb === this.gdb && state === this.state && state !== this.resuming);
        }
        const view = this.inspection;
        if (action === 'debug.stack') {
            return items((await view.command(`-stack-list-frames ${await view.context()} 0 63`)).results.stack, 'frame');
        }
        if (action === 'debug.cpuRegisters') { return view.cpu(); }
        if (action === 'debug.locals' || action === 'debug.watch') {
            const frame = integer(args.frame ?? 0, 63, '栈帧');
            if (action === 'debug.locals') {
                return items((await view.command(`-stack-list-variables ${await view.context(frame)} --simple-values`)).results.variables);
            }
            const expression = watchExpression(args.expression);
            const result = await view.command(`-data-evaluate-expression ${await view.context(frame)} ${miQuote(expression)}`);
            if (typeof result.results.value !== 'string') { throw new Error('当前栈帧中没有可用的值。'); }
            return { expression, value: result.results.value };
        }
        if (action === 'debug.memory') {
            const address = integer(args.address, 0xffffffff, '内存地址');
            const count = integer(args.count ?? 64, 1024, '字节数');
            if (!count || address + count > 0x100000000) throw new Error('内存读取范围无效。');
            return { address, data: (await this.readMemory(address, count, view)).toString('hex'), count };
        }
        if (action === 'debug.registers') {
            if (args.automatic === true && (this.customPeripherals || !/^(?:GPIO[ABC]|RCC|EXTI|AFIO)$/.test(String(args.peripheral)))) {
                throw new Error('此外设仅支持手动读取。');
            }
            const catalog = this.peripherals;
            const peripheral = catalog.find(item => item.name === args.peripheral);
            if (!peripheral) throw new Error('请选择外设。');
            const results = [];
            for (const register of peripheral.registers) {
                if (catalog !== this.peripherals) { throw new Error('外设定义已切换。'); }
                if (register.access === 'write-only' || register.readAction) { results.push({ ...register, skipped: '此寄存器读取具有副作用或为只写。' }); continue; }
                try {
                    const bytes = await this.readMemory(register.address, register.size / 8, view);
                    const value = bytes.readUIntLE(0, bytes.length);
                    results.push({ ...register, value, decoded: decodeFields(register, value) });
                } catch (error) { view.check(); results.push({ ...register, error: (error as Error).message }); }
            }
            if (catalog !== this.peripherals) { throw new Error('外设定义已切换。'); }
            return results;
        }
        if (action === 'debug.fault') return this.fault(view);
        throw new Error('不支持的调试操作。');
    }

    private async start(args: Record<string, unknown>, host: WorkbenchHost): Promise<DebugState> {
        if (this.state.state !== 'closed' && this.state.state !== 'error') throw new Error('已有调试会话，请先结束。');
        if (this.ending) await this.ending;
        const generation = ++this.generation;
        this.sourcePoints = new SourceBreakpoints();
        this.host = host; this.state = { state: 'starting', pauseId: 0, path: host.project.path }; this.publish();
        try {
            const lease = await host.request('debugAcquire', { path: host.project.path, probe: args.probe }) as Lease;
            if (generation !== this.generation) { await host.request('debugRelease', { sessionId: lease.sessionId }); throw new Error('调试连接已取消。'); }
            this.lease = lease;
            this.state = { ...this.state, sessionId: lease.sessionId, identity: lease.identity, bundle: lease.bundle, receipt: lease.receipt };
            this.heartbeat = setInterval(() => {
                void host.request('debugHeartbeat', { sessionId: lease.sessionId }).catch(error => { if (generation === this.generation) void this.fail(error); });
            }, 5000);
            this.heartbeat.unref();
            if (!/^[a-f0-9]{64}$/.test(lease.bundle)) throw new Error('固件版本摘要无效。');
            const buildPath = await fs.realpath(lease.buildPath);
            this.sourceRoot = buildPath;
            const directory = await fs.realpath(join(buildPath, '.nodu/artifacts', lease.bundle));
            if (relative(buildPath, directory).startsWith('..')) throw new Error('调试固件必须属于当前构建目录。');
            const files = ['firmware.bin', 'firmware.elf', 'firmware.hex', 'firmware.map'];
            const hashes: Record<string, string> = {};
            for (const file of files) {
                const path = join(directory, file), stat = await fs.lstat(path);
                if (!stat.isFile() || stat.isSymbolicLink() || stat.size > 64 * 1024 * 1024) throw new Error('固件产物无效。');
                hashes[file] = digest(await fs.readFile(path));
            }
            const body = '{' + Object.keys(hashes).sort().map(key => `${JSON.stringify(key)}: ${JSON.stringify(hashes[key])}`).join(', ') + '}';
            if (digest(body) !== lease.bundle) throw new Error('固件产物摘要不一致，请重新编译。');
            const receipt = lease.receipt;
            if (receipt && (receipt.schema !== 1 || receipt.bundle !== lease.bundle || receipt.binarySha256 !== hashes['firmware.bin']
                || receipt.elfSha256 !== hashes['firmware.elf'] || receipt.target !== host.project.chip.id)) throw new Error('构建记录与固件或符号不一致，请重新编译。');
            if (generation !== this.generation) throw new Error('调试连接已取消。');
            this.elf = join(directory, 'firmware.elf');
            const exe = join(lease.toolkit, 'arm-gnu/bin', process.platform === 'win32' ? 'arm-none-eabi-gdb.exe' : 'arm-none-eabi-gdb');
            const gdb = new MiProcess(exe, host.project.path);
            this.gdb = gdb;
            gdb.on('record', record => { if (this.gdb === gdb) this.onRecord(record); });
            gdb.on('closed', error => { if (this.gdb === gdb && !this.ending) void this.fail(error); });
            await gdb.command('-gdb-set mi-async on');
            await gdb.command('-gdb-set pagination off');
            await gdb.command('-gdb-set auto-load off');
            await gdb.command('-gdb-set may-call-functions off');
            await gdb.command(`-file-exec-and-symbols ${miQuote(this.elf)}`);
            if (buildPath !== host.project.path) await gdb.command(`-gdb-set substitute-path ${miQuote(buildPath)} ${miQuote(host.project.path)}`);
            await gdb.command(`-target-select extended-remote 127.0.0.1:${lease.port}`, 20000);
            await gdb.command(`-interpreter-exec console ${miQuote('monitor halt')}`);
            const binary = await fs.readFile(join(directory, 'firmware.bin'));
            if (!binary.length || binary.length > host.project.chip.flash.size) throw new Error('固件大小超出目标 Flash。');
            // Source-level inspection is only enabled after every programmed byte matches.
            for (let offset = 0; offset < binary.length; offset += 4096) {
                if (generation !== this.generation) throw new Error('调试连接已取消。');
                const expected = binary.subarray(offset, offset + 4096);
                const actual = await this.readMemory(0x08000000 + offset, expected.length);
                const mismatch = actual.findIndex((byte, index) => byte !== expected[index]);
                if (mismatch !== -1) {
                    const address = '0x' + (0x08000000 + offset + mismatch).toString(16).padStart(8, '0');
                    throw new Error('实板固件与当前编译结果不同，首个差异在 ' + address + '。请先用正常烧写入口写入当前固件，再连接调试。');
                }
            }
            const stack = await gdb.command('-stack-list-frames 0 0').catch(() => undefined);
            if (generation !== this.generation) throw new Error('调试连接已取消。');
            const frame = items(stack?.results.stack, 'frame')[0] as Frame | undefined;
            this.customPeripherals = false; this.catalogVersion++;
            this.peripherals = builtinPeripherals(host.project.chip.id);
            this.state = { ...this.state, state: 'stopped', frame, pauseId: (this.state.pauseId || 0) + 1, reason: '连接后暂停，已核对完整固件', verified: true };
            return this.publish();
        } catch (error) {
            if (generation === this.generation) await this.fail(error as Error);
            throw error;
        }
    }

    private onRecord(record: MiRecord): void {
        if (record.kind === '=' && record.class === 'thread-group-exited' && this.state.verified) {
            void this.fail(new Error('目标已断开，请重新连接 ST-LINK。')); return;
        }
        if (record.kind !== '*') return;
        if (record.class === 'running') this.state = { ...this.state, state: 'running', frame: undefined, reason: undefined };
        if (record.class === 'stopped') this.state = { ...this.state, state: 'stopped', pauseId: (this.state.pauseId || 0) + 1, frame: object(record.results.frame) as Frame, reason: String(record.results.reason || 'paused') };
        this.publish();
    }

    private async readMemory(address: number, count: number, reader: Pick<MiProcess, 'command'> | undefined = this.gdb): Promise<Buffer> {
        if (!reader) throw new Error('调试会话已关闭。');
        const result = await reader.command(`-data-read-memory-bytes 0x${address.toString(16)} ${count}`);
        const memory = items(result.results.memory);
        let offset = 0;
        for (const block of memory) {
            if (block.begin !== undefined && Number(block.begin) !== address + offset) throw new Error('目标内存返回了不同地址。');
            offset += String(block.contents || '').length / 2;
        }
        const hex = memory.map(item => String(item.contents || '')).join('');
        if (!/^[0-9a-f]*$/i.test(hex) || hex.length !== count * 2) throw new Error('目标内存读取不完整。');
        return Buffer.from(hex, 'hex');
    }

    private async register(name: string, view: DebugInspection): Promise<number> {
        const result = await view.command(`-data-evaluate-expression ${miQuote(`(unsigned int)$${name}`)}`);
        const value = /^(0x[\da-f]+|\d+)/i.exec(String(result.results.value));
        if (!value) throw new Error(`无法读取 ${name}。`);
        return integer(value[1], 0xffffffff, '寄存器');
    }

    private async fault(view: DebugInspection): Promise<unknown> {
        const core: Record<string, number> = {};
        for (const name of ['pc', 'lr', 'msp', 'psp', 'xpsr']) core[name] = await this.register(name, view);
        const status = await this.readMemory(0xe000ed28, 20, view);
        const cfsr = status.readUInt32LE(0), hfsr = status.readUInt32LE(4), mmfar = status.readUInt32LE(12), bfar = status.readUInt32LE(16);
        const flags: [number, string][] = [[0, 'IACCVIOL 指令访问违规'], [1, 'DACCVIOL 数据访问违规'], [3, 'MUNSTKERR 异常返回出栈错误'], [4, 'MSTKERR 异常入栈错误'], [8, 'IBUSERR 指令总线错误'], [9, 'PRECISERR 精确数据总线错误'], [10, 'IMPRECISERR 非精确总线错误'], [11, 'UNSTKERR 出栈总线错误'], [12, 'STKERR 入栈总线错误'], [16, 'UNDEFINSTR 未定义指令'], [17, 'INVSTATE 无效处理器状态'], [18, 'INVPC 无效异常返回'], [19, 'NOCP 协处理器不可用'], [24, 'UNALIGNED 非对齐访问'], [25, 'DIVBYZERO 除零']];
        const explanations = flags.filter(([bit]) => cfsr & 2 ** bit).map(([, message]) => message);
        if (hfsr & 0x40000000) explanations.push('FORCED 可配置故障升级为 HardFault');
        if (hfsr & 2) explanations.push('VECTTBL 读取中断向量失败');
        let stacked: Record<string, number> | undefined;
        const exception = core.xpsr & 0x1ff;
        if (exception >= 3 && exception <= 6 && (core.lr >>> 5) === (0xffffffe0 >>> 5)) {
            const base = (core.lr & 4 ? core.psp : core.msp) + (core.lr & 16 ? 0 : 72);
            const ramSize = this.host!.project.chip.ram.size;
            if (base >= 0x20000000 && base + 32 <= 0x20000000 + ramSize) {
                const data = await this.readMemory(base, 32, view);
                const candidate = Object.fromEntries(['r0', 'r1', 'r2', 'r3', 'r12', 'lr', 'pc', 'xpsr'].map((name, index) => [name, data.readUInt32LE(index * 4)]));
                const inFlash = candidate.pc >= 0x08000000 && candidate.pc < 0x08000000 + this.host!.project.chip.flash.size;
                const inRam = candidate.pc >= 0x20000000 && candidate.pc < 0x20000000 + ramSize;
                if ((candidate.xpsr & 0x01000000) && (inFlash || inRam)) stacked = candidate;
            }
        }
        const address = stacked?.pc ?? core.pc;
        const executable = join(this.lease!.toolkit, 'arm-gnu/bin', process.platform === 'win32' ? 'arm-none-eabi-addr2line.exe' : 'arm-none-eabi-addr2line');
        const result = await promisify(execFile)(executable, ['-e', this.elf, '-f', '-C', `0x${address.toString(16)}`], { timeout: 5000, maxBuffer: 65536, windowsHide: true });
        view.check();
        const [func, source] = result.stdout.trim().split(/\r?\n/);
        const location = /^(.*):(\d+)(?:\s.*)?$/.exec(source || '');
        if (location && this.sourceRoot !== this.host!.project.path && location[1].startsWith(this.sourceRoot + '/')) location[1] = this.host!.project.path + location[1].slice(this.sourceRoot.length);
        return { capturedAt: new Date().toISOString(), project: this.state.path, bundle: this.state.bundle, identity: this.state.identity, core, stacked, exception, cfsr, hfsr, mmfar: cfsr & 128 ? mmfar : null, bfar: cfsr & 32768 ? bfar : null, explanations, location: location && location[1] !== '??' ? { file: location[1], line: Number(location[2]), func } : null, stackAvailable: !!stacked };
    }

    coordinatorClosed(value: unknown): void {
        const event = value as { sessionId?: string; reason?: string } | undefined;
        if (!this.lease || this.ending || event?.sessionId !== this.lease.sessionId) return;
        this.lease = undefined; // OpenOCD has already been released by the coordinator.
        void this.fail(new Error(event.reason || '调试探针已断开。'));
    }

    private async fail(error: Error): Promise<void> {
        await this.dispose();
        this.state = { ...this.state, state: 'error', error: error.message };
        this.publish();
    }

    async dispose(): Promise<void> {
        if (this.ending) return this.ending;
        ++this.generation;
        const gdb = this.gdb, lease = this.lease, host = this.host;
        this.inspection = undefined; this.gdb = undefined; this.lease = undefined;
        clearInterval(this.heartbeat); this.heartbeat = undefined;
        this.ending = (async () => {
            if (gdb) {
                try { await gdb.command('-target-detach', 2000); } catch { /* The shared service also resumes on release. */ }
                await gdb.close();
            }
            if (lease && host) {
                try { await host.request('debugRelease', { sessionId: lease.sessionId }); } catch { /* Lease expiry releases a disconnected coordinator. */ }
            }
            this.state = { state: 'closed', path: host?.project.path };
            this.publish();
        })();
        try { await this.ending; } finally { this.ending = undefined; }
    }
}
