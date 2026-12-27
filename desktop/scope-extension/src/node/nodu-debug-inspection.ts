// SPDX-License-Identifier: MIT
import type { CpuRegister } from '../common/nodu-records';
import type { MiProcess, MiRecord, MiValue } from './nodu-debug-mi';

type Transport = Pick<MiProcess, 'command'>;
const order = [...Array.from({ length: 13 }, (_, n) => 'r' + n), 'sp', 'lr', 'pc',
    'xpsr', 'cpsr', 'msp', 'psp', 'control', 'primask', 'basepri', 'faultmask'];

/** One verified stop, including a shared lookup of its current GDB thread.
 * Use MI context options, never the global -thread-select or -stack-select-frame. */
export class DebugInspection {
    private currentThread?: Promise<string>;

    constructor(private readonly transport: Transport, readonly current: () => boolean) {}

    check(): void {
        if (!this.current()) { throw new Error('调试现场已变化，请重新读取。'); }
    }

    async command(text: string): Promise<MiRecord> {
        this.check();
        try { return await this.transport.command(text); }
        finally { this.check(); }
    }

    private async thread(): Promise<string> {
        const result = (await this.command('-thread-info')).results;
        const id = result['current-thread-id'];
        if (typeof id !== 'string' || !/^[1-9]\d{0,9}$/.test(id)) { throw new Error('无法确定当前暂停线程。'); }
        return id;
    }

    async context(frame?: number): Promise<string> {
        this.check();
        this.currentThread ??= this.thread().catch(error => { this.currentThread = undefined; throw error; });
        const id = await this.currentThread;
        this.check();
        return '--thread ' + id + (frame === undefined ? '' : ' --frame ' + frame);
    }

    /** The remote target determines register numbering. Only read named ARM core registers. */
    async cpu(): Promise<CpuRegister[]> {
        const context = await this.context(0);
        const names = (await this.command('-data-list-register-names')).results['register-names'];
        if (!Array.isArray(names)) { throw new Error('未收到内核寄存器名称。'); }
        const ids = new Map<string, number>();
        const aliases = new Map([['r13', 'sp'], ['r14', 'lr'], ['r15', 'pc']]);
        names.forEach((item, index) => {
            if (typeof item !== 'string') { return; }
            const lower = item.toLowerCase(), name = aliases.get(lower) ?? lower;
            if (order.includes(name) && !ids.has(name)) { ids.set(name, index); }
        });
        const selected = order.filter(name => ids.has(name));
        if (!selected.length) { throw new Error('当前目标没有可用的 ARM 内核寄存器。'); }
        const values = new Map<string, MiValue>();
        const read = async (list: string[]): Promise<void> => {
            const numbers = list.map(name => ids.get(name)).join(' ');
            const data = (await this.command('-data-list-register-values ' + context + ' x ' + numbers)).results['register-values'];
            if (!Array.isArray(data)) { throw new Error('未收到内核寄存器值。'); }
            for (const item of data) {
                if (typeof item === 'object' && !Array.isArray(item) && typeof item.number === 'string') {
                    values.set(item.number, item.value);
                }
            }
        };
        try { await read(selected); }
        catch (error) {
            // Some remote stubs fail the entire list for a single unavailable optional register.
            // Only a live GDB command rejection can be narrowed down. Never retry a lost session.
            if ((error as { code?: string }).code !== 'debugCommand') { throw error; }
            for (const name of selected) {
                try { await read([name]); }
                catch (reason) {
                    if ((reason as { code?: string }).code !== 'debugCommand') { throw reason; }
                }
            }
        }
        return selected.map(name => {
            const raw = values.get(String(ids.get(name)));
            if (typeof raw !== 'string' || !/^0x[\da-f]{1,8}$/i.test(raw)) { return { name, error: '不可用' }; }
            return { name, value: Number(raw) };
        });
    }
}
