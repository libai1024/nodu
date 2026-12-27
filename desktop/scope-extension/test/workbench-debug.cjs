// SPDX-License-Identifier: MIT
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const path = require('node:path');
const os = require('node:os');
const crypto = require('node:crypto');
const { parseMi, miQuote, MiProcess } = require('../lib/node/nodu-debug-mi');
const { parseSvd, builtinPeripherals, decodeFields } = require('../lib/node/nodu-debug-svd');
const { DebugController, watchExpression } = require('../lib/node/nodu-debug-controller');

test('MI parser handles nested stack, value arrays, octal UTF8 and malformed records', () => {
    const record = parseMi('19^done,stack=[frame={level="0",func="main",args=[{name="x",value="3"}]},frame={level="1",func="Reset_Handler"}]');
    assert.equal(record.token, 19);
    assert.equal(record.results.stack[0].frame.args[0].value, '3');
    assert.equal(record.results.stack[1].frame.func, 'Reset_Handler');
    assert.equal(parseMi('~"\\344\\270\\255\\346\\226\\207\\n"').text, '中文\n');
    assert.equal(parseMi('=thread-created,id="1",group-id="i1"').class, 'thread-created');
    assert.equal(parseMi('(gdb)'), undefined);
    assert.throws(() => parseMi('1^done,value="broken'));
    assert.throws(() => parseMi('1^done,value={a="x"'));
    assert.equal(miQuote('D:\\工程\\main.c'), '"D:\\\\工程\\\\main.c"');
    assert.throws(() => miQuote('x\0y'));
});

test('Watch expressions allow side-effect-free inspection and reject calls and assignment', () => {
    for (const expression of ['sensor.value', 'values[2]', 'ptr->value', '$pc', '*ptr', '(temperature + 4) / 2']) assert.equal(watchExpression(expression), expression);
    for (const expression of ['reboot()', 'reboot2()', 'call/**/()', 'x=1', 'x++', 'x--', 'system("x")', 'a;quit', '(*fn)()', 'arr[2]()']) assert.throws(() => watchExpression(expression));
});

test('SVD handles inheritance, register arrays, fields and read side effects', () => {
    const xml = `<device><size>32</size><peripherals><peripheral><name>GPIOA</name><baseAddress>0x40010000</baseAddress><registers><register><name>ODR%s</name><addressOffset>0x10</addressOffset><dim>2</dim><dimIncrement>4</dimIncrement><fields><field><name>MODE</name><bitRange>[7:4]</bitRange></field></fields></register><register><name>FIFO</name><addressOffset>24</addressOffset><readAction>clear</readAction></register></registers></peripheral><peripheral derivedFrom="GPIOA"><name>GPIOB</name><baseAddress>0x40010400</baseAddress></peripheral></peripherals></device>`;
    const result = parseSvd(xml);
    assert.equal(result[1].registers[1].name, 'ODR1');
    assert.equal(result[1].registers[1].address, 0x40010414);
    assert.equal(decodeFields(result[0].registers[0], 0x90)[0].value, 9);
    assert.equal(result[0].registers[2].readAction, 'clear');
    assert.throws(() => parseSvd('<!DOCTYPE device [<!ENTITY x SYSTEM "file:///etc/passwd">]><device/>'));
    assert.throws(() => parseSvd('<device><peripherals><peripheral derivedFrom="A"><name>A</name><baseAddress>0</baseAddress></peripheral></peripherals></device>'));
    for (const chip of ['STM32F103C8Tx', 'STM32F407ZGTx']) {
        const catalog = builtinPeripherals(chip);
        assert(catalog.some(item => item.name === 'GPIOA'));
        assert(catalog.some(item => item.name === 'TIM2'));
        assert.equal(catalog.find(item => item.name === 'USART1').registers.find(item => item.name === 'DR').readAction, 'modifyExternal');
    }
});

async function executable(file, source) {
    await fs.mkdir(path.dirname(file), { recursive: true });
    await fs.writeFile(file, '#!/usr/bin/env node\n' + source, { mode: 0o755 });
}
async function waitState(controller, host, expected) {
    for (let count = 0; count < 50; count++) {
        if ((await controller.handle('debug.status', {}, host)).state === expected) return;
        await new Promise(resolve => setTimeout(resolve, 20));
    }
    assert.fail(`Debug session did not enter ${expected}`);
}
async function fixture(t) {
    const root = await fs.mkdtemp(path.join(os.tmpdir(), 'nodu-debug-test-'));
    t.after(() => fs.rm(root, { recursive: true, force: true }));
    const toolkit = path.join(root, 'toolkit');
    const binary = Buffer.from('00100020090000080000000000000000', 'hex');
    const files = { 'firmware.bin': binary, 'firmware.elf': Buffer.from('fake ELF'), 'firmware.hex': Buffer.from('hex'), 'firmware.map': Buffer.from('map') };
    const hash = data => crypto.createHash('sha256').update(data).digest('hex');
    const body = '{' + Object.keys(files).sort().map(key => `${JSON.stringify(key)}: ${JSON.stringify(hash(files[key]))}`).join(', ') + '}';
    const bundle = hash(body), directory = path.join(root, '.nodu/artifacts', bundle);
    await fs.mkdir(directory, { recursive: true });
    for (const [name, data] of Object.entries(files)) await fs.writeFile(path.join(directory, name), data);
    await fs.writeFile(path.join(root, 'fixture-flash.bin'), binary);
    const gdb = path.join(toolkit, 'arm-gnu/bin/arm-none-eabi-gdb');
    await executable(gdb, `const fs=require('fs'),p=require('path'),r=require('readline');let elf='';
const send=s=>process.stdout.write(s+'\\n');
r.createInterface({input:process.stdin}).on('line',line=>{
const m=/^(\\d+)(.*)$/.exec(line),n=m[1],c=m[2];
if(c.startsWith('-file-exec-and-symbols'))elf=JSON.parse(c.slice('-file-exec-and-symbols '.length));
if(c==='-gdb-exit'){send(n+'^exit');process.exit();}
if(c.startsWith('-data-read-memory-bytes')){let[a,l]=c.split(' ').slice(1).map(Number);let b=Buffer.alloc(l);if(a>=0x08000000&&a<0x08010000)fs.readFileSync('fixture-flash.bin').copy(b,0,a-0x08000000,a-0x08000000+l);if(a===0xe000ed28){b.writeUInt32LE(0x02000000,0);b.writeUInt32LE(0x40000000,4);}if(a===0x20000000&&l===32){b.writeUInt32LE(0x08000010,24);b.writeUInt32LE(0x01000000,28);}send(n+'^done,memory=[{begin="'+a+'",contents="'+b.toString('hex')+'"}]');return;}
if(c==='-thread-info'){send(n+'^done,current-thread-id="17"');return;}
if(c.startsWith('-stack-list-variables')&&!c.includes('--thread 17 --frame ')){send(n+'^error,msg="missing thread"');return;}
if(c.startsWith('-data-list-register-names')){send(n+'^done,register-names=["sp","f0","pc","xPSR","r0","UNSAFE","lr","r1"]');return;}
if(c==='-data-list-register-values --thread 17 --frame 0 x 4 7 0 6 2 3'){send(n+'^done,register-values=[{number="2",value="0x08000020"},{number="7",value="<unavailable>"},{number="4",value="0x0"}]');return;}
if(c.startsWith('-stack-list-frames')){send(n+'^done,stack=[frame={level="0",func="main",file="main.c",line="12"}]');return;}
if(c.startsWith('-stack-list-variables')){send(n+'^done,variables=[{name="counter",value="7",type="int"}]');return;}
if(c.startsWith('-data-evaluate-expression')){let v=c.includes('--thread 17 --frame 1')?42:c.includes('$msp')?0x20000000:c.includes('$psp')?0x20001000:c.includes('$lr')?0xfffffff9:c.includes('$xpsr')?3:c.includes('$pc')?0x08000020:7;send(n+'^done,value="'+v+'"');return;}
if(c==='-break-list'){send(n+'^done,BreakpointTable={body=[bkpt={number="1",file="main.c",line="12"}]}');return;}
if(c.startsWith('-break-insert')){send(n+'^done,bkpt={number="1"}');return;}
if(c==='-exec-continue'){send(n+'^running');send('*running,thread-id="all"');return;}
if(c.startsWith('-exec-interrupt')||c.startsWith('-exec-next')||c.startsWith('-exec-step')||c.startsWith('-exec-finish')){send(n+'^done');send('*stopped,reason="end-stepping-range",frame={func="main",file="main.c",line="13"}');return;}
send(n+'^done');});`);
    await executable(path.join(toolkit, 'arm-gnu/bin/arm-none-eabi-addr2line'), 'process.stdout.write("main\\n/workspace/main.c:12\\n");');
    const events = [], calls = [];
    const host = { project: { path: root, trusted: true, chip: { id: 'STM32F103C8Tx', flash: { size: 65536 }, ram: { size: 20480 } } }, toolkit, resources: root, dataDir: root,
        emit: (name, data) => events.push({ name, data }), request: async (method, args) => {
            calls.push({ method, args });
            if (method === 'debugAcquire') return { sessionId: 'test-session', port: 3333, identity: { uid: 'fixture' }, toolkit, bundle, buildPath: root };
            return { released: true };
        } };
    return { root, host, calls, events, directory, gdb };
}

test('real MI child transport and controller exercise attach, memory, stack, watch, execution and release', { skip: process.platform === 'win32' }, async t => {
    const f = await fixture(t), controller = new DebugController();
    t.after(() => controller.dispose());
    const state = await controller.handle('debug.start', {}, f.host);
    assert.equal(state.verified, true); assert.equal(state.state, 'stopped');
    assert.equal((await controller.handle('debug.stack', {}, f.host))[0].func, 'main');
    assert.equal((await controller.handle('debug.locals', { frame: 0 }, f.host))[0].value, '7');
    assert.equal((await controller.handle('debug.watch', { expression: 'counter' }, f.host)).value, '7');
    assert.equal((await controller.handle('debug.watch', { expression: 'counter', frame: 1 }, f.host)).value, '42');
    await assert.rejects(controller.handle('debug.watch', { expression: 'counter', frame: 64 }, f.host), /栈帧/);
    const cpu = await controller.handle('debug.cpuRegisters', {}, f.host);
    assert.deepEqual(cpu.map(r => r.name), ['r0', 'r1', 'sp', 'lr', 'pc', 'xpsr']);
    assert.equal(cpu[0].value, 0); assert.equal(cpu[1].error, '不可用'); assert.equal(cpu[4].value, 0x08000020);
    assert.equal((await controller.handle('debug.memory', { address: '0x08000000', count: 16 }, f.host)).data, '00100020090000080000000000000000');
    await controller.handle('debug.addBreakpoint', { file: 'main.c', line: 12 }, f.host);
    assert.equal((await controller.handle('debug.breakpoints', {}, f.host))[0].number, '1');
    await controller.handle('debug.removeBreakpoint', { id: '1' }, f.host);
    await controller.handle('debug.continue', {}, f.host);
    await waitState(controller, f.host, 'running');
    assert.equal((await controller.handle('debug.status', {}, f.host)).state, 'running');
    await assert.rejects(controller.handle('debug.memory', { address: 0, count: 16 }, f.host), /暂停/);
    await controller.handle('debug.pause', {}, f.host); await waitState(controller, f.host, 'stopped');
    const prior = await controller.handle('debug.status', {}, f.host);
    const stepping = controller.handle('debug.stepOver', {}, f.host);
    await assert.rejects(controller.handle('debug.stepIn', {}, f.host), /暂停/);
    await assert.rejects(controller.handle('debug.locals', {}, f.host), /暂停/);
    await stepping;
    await waitState(controller, f.host, 'stopped');
    assert.equal((await controller.handle('debug.status', {}, f.host)).pauseId, prior.pauseId + 1);
    await assert.rejects(controller.handle('debug.cpuRegisters', { pauseId: prior.pauseId }, f.host), /再次暂停/);
    const fault = await controller.handle('debug.fault', {}, f.host);
    assert.equal(fault.stacked.pc, 0x08000010);
    assert.equal(fault.stackAvailable, true);
    assert(fault.explanations.some(value => value.includes('DIVBYZERO')));
    assert.equal(fault.location.line, 12);
    await assert.rejects(controller.handle('debug.memory', { address: '0x1', count: 2048 }, f.host), /字节数/);
    await assert.rejects(controller.handle('debug.watch', { expression: 'reboot()' }, f.host), /只读/);
    await controller.dispose();
    assert.equal(f.calls.at(-1).method, 'debugRelease');
    assert.equal((await controller.handle('debug.status', {}, f.host)).state, 'closed');
});

test('a different board firmware is rejected before source debugging and its lease is released', { skip: process.platform === 'win32' }, async t => {
    const f = await fixture(t), controller = new DebugController();
    await fs.writeFile(path.join(f.root, 'fixture-flash.bin'), Buffer.alloc(16, 0xff));
    await assert.rejects(controller.handle('debug.start', {}, f.host), /实板固件/);
    assert.equal(f.calls.at(-1).method, 'debugRelease');
    assert.equal((await controller.handle('debug.status', {}, f.host)).verified, undefined);
});

test('artifact tampering aborts connection and releases the probe', { skip: process.platform === 'win32' }, async t => {
    const f = await fixture(t), controller = new DebugController();
    await fs.writeFile(path.join(f.directory, 'firmware.bin'), 'changed');
    await assert.rejects(controller.handle('debug.start', {}, f.host), /摘要/);
    assert.equal(f.calls.at(-1).method, 'debugRelease');
    assert.equal((await controller.handle('debug.status', {}, f.host)).state, 'error');
});

test('cancel during acquisition releases a late lease and cannot resurrect a session', { skip: process.platform === 'win32' }, async t => {
    const f = await fixture(t), controller = new DebugController();
    const request = f.host.request;
    let acquired;
    f.host.request = async (method, args) => {
        if (method === 'debugAcquire') await new Promise(resolve => { acquired = resolve; });
        return request(method, args);
    };
    const pending = controller.handle('debug.start', {}, f.host);
    await new Promise(setImmediate);
    await assert.rejects(controller.handle('debug.start', {}, f.host), /已有/);
    await controller.handle('debug.stop', {}, f.host);
    acquired();
    await assert.rejects(pending, /取消/);
    assert.equal(f.calls.at(-1).method, 'debugRelease');
    assert.equal((await controller.handle('debug.status', {}, f.host)).state, 'closed');
});

test('unexpected GDB exit tears down the shared lease', { skip: process.platform === 'win32' }, async t => {
    const f = await fixture(t), controller = new DebugController();
    t.after(() => controller.dispose());
    await controller.handle('debug.start', {}, f.host);
    controller.gdb.child.kill('SIGKILL');
    for (let count = 0; count < 50 && controller.state.state !== 'error'; count++) await new Promise(resolve => setTimeout(resolve, 20));
    assert.equal(controller.state.state, 'error');
    assert.equal(f.calls.at(-1).method, 'debugRelease');
});

test('MI child timeout rejects pending commands and exits', { skip: process.platform === 'win32' }, async t => {
    const root = await fs.mkdtemp(path.join(os.tmpdir(), 'nodu-mi-timeout-'));
    t.after(() => fs.rm(root, { recursive: true, force: true }));
    const child = path.join(root, 'silent'); await executable(child, 'setInterval(()=>{},1000);');
    const mi = new MiProcess(child, root); t.after(() => mi.close());
    await assert.rejects(mi.command('-list-features', 50), { code: 'debugTimeout' });
    await assert.rejects(mi.command('-list-features'), /关闭/);
});

test('editor breakpoint replacement, read-only conditions and late actions are scoped to a single pause', { skip: process.platform === 'win32' }, async t => {
    const f = await fixture(t), controller = new DebugController();
    t.after(() => controller.dispose());
    await fs.writeFile(path.join(f.root, 'main.c'), 'int counter;');
    const { sessionId, pauseId } = await controller.handle('debug.start', {}, f.host);
    const set = breakpoints => controller.handle('debug.setBreakpoints', { sessionId, pauseId, file: 'main.c', breakpoints }, f.host);
    const valid = { id: 'p', line: 12, condition: 'counter == 7' };
    const results = await set([valid, { id: 'q', line: 2, condition: 'counter = 1' }]);
    assert.equal(results[0].verified, true); assert.equal(results[1].verified, false);
    assert.deepEqual(await set([valid]), [results[0]]);
    assert.deepEqual(await set([]), []);
    await assert.rejects(controller.handle('debug.setBreakpoints', { file: '../other.c', breakpoints: [valid] }, f.host), /当前工程/);
    await controller.handle('debug.stepOver', { sessionId, pauseId }, f.host);
    for (let tries = 0; tries < 20 && (await controller.handle('debug.status', {}, f.host)).pauseId === pauseId; tries++) await new Promise(resolve => setTimeout(resolve, 10));
    await assert.rejects(set([]), /再次暂停/);
    await assert.rejects(controller.handle('debug.stop', { sessionId: 'old' }, f.host), /会话已切换/);
    assert.ok(f.events.some(e => e.name === 'debug.state' && e.data.pauseId > pauseId));
});

test('unexpected probe release closes only the matching session and permits reconnect', { skip: process.platform === 'win32' }, async t => {
    const f = await fixture(t), controller = new DebugController();
    t.after(() => controller.dispose());
    const state = await controller.handle('debug.start', {}, f.host);
    controller.coordinatorClosed({ sessionId: 'previous' });
    assert.equal((await controller.handle('debug.status', {}, f.host)).state, 'stopped');
    controller.coordinatorClosed({ sessionId: state.sessionId, reason: 'probe disconnected' });
    await waitState(controller, f.host, 'error');
    assert.equal(f.calls.filter(c => c.method === 'debugRelease').length, 0);
    assert.equal((await controller.handle('debug.start', {}, f.host)).verified, true);
});

test('an inspection binds its MI commands to one pause, rejects stale results and declines malformed thread IDs', async () => {
    const { DebugInspection } = require('../lib/node/nodu-debug-inspection');
    let current = true, finish, count = 0;
    const pending = new Promise(resolve => { finish = resolve; });
    const read = new DebugInspection({ command: async () => { ++count; return pending; } }, () => current);
    const result = Promise.all([read.context(0), read.context(1)]);
    current = false;
    finish({ results: { 'current-thread-id': '17' } });
    await assert.rejects(result, /现场已变化/);
    await assert.rejects(read.command('-thread-info'), /现场已变化/);
    assert.equal(count, 1);
    for (const id of ['0', '17 --frame 1', 'all', undefined]) {
        const invalid = new DebugInspection({ command: async () => ({ results: { 'current-thread-id': id } }) }, () => true);
        await assert.rejects(invalid.context(0), /暂停线程/);
    }
});

test('a partially readable CPU still shows valid registers, and a disconnect never retries', async () => {
    const { DebugInspection } = require('../lib/node/nodu-debug-inspection');
    const values = [], failure = Object.assign(new Error('unavailable'), { code: 'debugCommand' });
    const transport = { async command(command) {
        if (command === '-thread-info') return { results: { 'current-thread-id': '1' } };
        if (command === '-data-list-register-names') return { results: { 'register-names': ['pc', 'msp'] } };
        values.push(command);
        if (!command.endsWith(' x 0')) throw failure;
        return { results: { 'register-values': [{ number: '0', value: '0x08000100' }] } };
    } };
    assert.deepEqual(await new DebugInspection(transport, () => true).cpu(),
        [{ name: 'pc', value: 0x08000100 }, { name: 'msp', error: '不可用' }]);
    assert.equal(values.length, 3);
    failure.code = 'debugTimeout';
    await assert.rejects(new DebugInspection(transport, () => true).cpu(), /unavailable/);
    assert.equal(values.length, 4);
});
