// SPDX-License-Identifier: MIT
const { test } = require('node:test');
const assert = require('node:assert/strict');
const { component, deferred } = require('./fixtures/gui-harness.cjs');
const stubs = { './nodu-debug-view': require('../lib/browser/nodu-debug-view') };

function storage() {
    const values = new Map();
    return { values, getItem: name => values.get(name), setItem: (name, value) => values.set(name, value) };
}
function mount(t, { path = '/project', store = storage(), paused = true, overrides = {} } = {}) {
    const calls = [], listeners = new Set();
    const stop = (pauseId, sessionId = 'A') => ({ path, state: 'stopped', verified: true, pauseId, sessionId, bundle: 'test' });
    const source = {
        points: [], state: paused ? stop(1) : { state: 'closed' },
        onDidChange(listener) { listeners.add(listener); return { dispose: () => listeners.delete(listener) }; },
        async refresh() {},
        async call(action, args = {}) {
            const { pauseId, sessionId } = source.state;
            calls.push({ action, ...args, pauseId, sessionId });
            if (overrides[action]) return overrides[action](args);
            const value = String((args.frame === 1 ? 10 : 20) + pauseId);
            switch (action) {
                case 'debug.stack': return [{ level: '0', func: 'child', file: 'main.c', line: '3' },
                    { level: '1', func: 'parent', file: 'main.c', line: '8' }];
                case 'debug.locals': return [{ name: 'counter', value, type: 'int' }];
                case 'debug.watch':
                    if (args.expression === 'missing') throw new Error('已超出作用域');
                    return { expression: args.expression, value };
                case 'debug.cpuRegisters': return [{ name: 'r0', value: 0 }, { name: 'pc', value: 0x08000000 + pauseId }];
                case 'debug.peripherals': return [{ name: 'GPIOC' }, { name: 'GPIOA' }];
                case 'debug.registers': return [{ name: args.peripheral + '.ODR', address: 0x40000000, value: 100 + pauseId }];
                case 'debug.memory': return { address: 0x20000000, data: 'aabbccdd' };
                default: throw new Error('Unexpected action ' + action);
            }
        },
    };
    const revealed = [];
    const props = { project: { path, chip: { id: 'STM32F103C8Tx' } }, source, reveal: async (...args) => revealed.push(args) };
    const c = component('browser/nodu-debug-pane.js', 'DebugPane', props, stubs, { localStorage: store });
    c.render();
    t.after(() => c.unmount());
    const emit = state => { source.state = state; for (const listener of listeners) listener(); c.render(); };
    const click = label => {
        const button = c.button(label); assert.ok(button, label); assert.ok(!button.props.disabled, label);
        button.props.onClick(); c.render();
    };
    const input = (label, value) => { c.labelled(label).props.onChange({ target: { value } }); c.render(); };
    const add = async expression => { input('Watch 表达式', expression); click('监视'); await c.flush(); };
    return { c, store, revealed, calls, emit, stop, click, input, add, overrides };
}

test('stack selection evaluates all watches and locals in the selected frame while CPU stays at the top', async t => {
    const v = mount(t); await v.c.flush();
    v.click('监视 counter'); await v.c.flush();
    await v.add('missing');
    v.click('#1 parent main.c:8'); await v.c.flush();
    assert.deepEqual(v.revealed, [['main.c', 8]]);
    assert.equal(v.c.button('#1 parent main.c:8').props['aria-current'], 'step');
    assert.match(v.c.text(v.c.labelled('局部变量')), /counterint11/);
    assert.match(v.c.text(v.c.labelled('监视列表')), /counter11.*已超出作用域/);
    assert.deepEqual(v.calls.filter(c => ['debug.locals', 'debug.watch'].includes(c.action)).slice(-3).map(c => c.frame), [1, 1, 1]);
    v.click('刷新现场'); await v.c.flush();
    assert.equal(v.calls.filter(c => c.action === 'debug.watch').at(-1).frame, 1);
    assert.match(v.c.text(), /PC0x08000001/);
    await v.add('counter'); assert.match(v.c.text(), /已在监视列表/);
    await v.add('call2()'); assert.match(v.c.text(), /只读/);
    assert.ok(!v.calls.some(x => x.expression === 'call2()'));
});

test('watch storage is scoped, constrained to names, does not retain values and needs a verified stop', async t => {
    const store = storage(), v = mount(t, { store }); await v.c.flush();
    await v.add('buffer[0].count'); await v.add('*ptr'); await v.add('a + 3');
    assert.match(v.c.text(), /临时/);
    assert.deepEqual([...store.values.values()], ['["buffer[0].count"]']);
    const other = mount(t, { store, path: '/other' }); await other.c.flush();
    assert.ok(!other.calls.some(x => x.action === 'debug.watch'));
    const reopened = mount(t, { store, paused: false }); await reopened.c.flush();
    assert.match(reopened.c.text(), /buffer\[0\].count等待暂停/);
    reopened.emit({ ...reopened.stop(1), verified: false }); await reopened.c.flush();
    assert.equal(reopened.calls.length, 0);
    reopened.emit(reopened.stop(2)); await reopened.c.flush();
    assert.deepEqual(reopened.calls.filter(x => x.action === 'debug.watch').map(x => x.expression), ['buffer[0].count']);
    reopened.click('移除 buffer[0].count'); await reopened.c.flush();
    assert.deepEqual([...store.values.values()], ['[]']);
});

test('successive stops display deltas, clearing current readings on continue, gaps and session changes', async t => {
    const v = mount(t); await v.c.flush(); await v.add('counter');
    v.click('读取内存'); await v.c.flush(); assert.match(v.c.text(), /aa bb cc dd/);
    v.emit({ ...v.stop(1), state: 'running' }); await v.c.flush();
    assert.doesNotMatch(v.c.text(), /aa bb|counter21|GPIOC.ODR|0x08000001/);
    v.emit(v.stop(2)); await v.c.flush();
    assert.match(v.c.text(v.c.labelled('监视列表')), /counter22上次 21/);
    assert.match(v.c.text(v.c.labelled('局部变量')), /counterint22上次 21/);
    assert.match(v.c.text(), /0x08000002上次 0x08000001/);
    assert.match(v.c.text(v.c.labelled('外设寄存器')), /0x00000066上次 0x00000065/);
    v.click('刷新现场'); await v.c.flush();
    assert.match(v.c.text(), /上次 21/);
    v.click('#1 parent main.c:8'); await v.c.flush();
    assert.doesNotMatch(v.c.text(v.c.labelled('监视列表')), /上次/);
    v.emit(v.stop(4)); await v.c.flush(); assert.doesNotMatch(v.c.text(), /上次/);
    v.emit(v.stop(5, 'B')); await v.c.flush(); assert.doesNotMatch(v.c.text(), /上次/);
});

test('slow watch and peripheral responses cannot overwrite a new pause, selection or closed pane', async t => {
    const v = mount(t); await v.c.flush(); await v.add('counter');
    const watch = deferred(), rows = deferred();
    v.overrides['debug.watch'] = () => watch.promise;
    v.overrides['debug.registers'] = () => rows.promise;
    v.emit(v.stop(2)); await v.c.flush();
    v.input('外设', 'GPIOA'); await v.c.flush();
    assert.doesNotMatch(v.c.text(), /GPIOC.ODR/);
    delete v.overrides['debug.registers']; delete v.overrides['debug.watch'];
    v.emit(v.stop(3)); await v.c.flush();
    rows.resolve([{ name: 'wrong', address: 1, value: 1 }]); watch.reject(new Error('previous stop'));
    await v.c.flush();
    assert.doesNotMatch(v.c.text(), /wrong|previous stop|GPIOC.ODR/);
    assert.match(v.c.text(), /GPIOA.ODR/); assert.match(v.c.text(), /counter23/);
    const later = deferred(); v.overrides['debug.stack'] = () => later.promise;
    v.emit(v.stop(4)); await v.c.flush();
    v.c.unmount(); const count = v.calls.length;
    later.resolve([]); await v.c.flush();
    assert.equal(v.calls.length, count);
});

test('corrupt storage cannot replay arbitrary expressions, failures stay local to their panel', async t => {
    const saved = storage();
    saved.values.set('nodu.source.watch.v1./project', JSON.stringify(['counter', 'counter', '*flag', 'call()', 'x=3', 23, null]));
    const v = mount(t, { store: saved, overrides: {
        'debug.cpuRegisters': () => { throw new Error('CPU 读取失败'); },
        'debug.locals': () => { throw new Error('无调试信息'); },
    } });
    await v.c.flush();
    assert.deepEqual(v.calls.filter(x => x.action === 'debug.watch').map(x => x.expression), ['counter']);
    assert.match(v.c.text(), /CPU 读取失败/); assert.match(v.c.text(), /无调试信息/);
    assert.match(v.c.text(), /counter21/); assert.match(v.c.text(), /GPIOC.ODR/);
    const deny = () => { throw new Error('disabled'); };
    const blocked = mount(t, { store: { getItem: deny, setItem: deny } }); await blocked.c.flush();
    assert.match(blocked.c.text(), /监视列表无法读取/);
    await blocked.add('counter');
    assert.match(blocked.c.text(), /未能保存/); assert.match(blocked.c.text(), /counter21/);
});

test('reading a custom GPIO definition stays manual and a peripheral selection discards its last values immediately', async t => {
    const v = mount(t, { overrides: { 'debug.peripherals': () => [{ name: 'GPIOC', custom: true }, { name: 'GPIOA', custom: true }] } });
    await v.c.flush();
    assert.ok(!v.calls.some(x => x.action === 'debug.registers'));
    assert.match(v.c.text(), /仅手动读取/);
    v.click('读取寄存器'); await v.c.flush();
    assert.match(v.c.text(), /GPIOC.ODR/);
    v.input('外设', 'GPIOA'); assert.doesNotMatch(v.c.text(), /GPIOC.ODR/);
    v.click('加载寄存器定义'); await v.c.flush();
    assert.equal(v.calls.filter(x => x.action === 'debug.peripherals').at(-1).builtin, true);
});

test('a late memory failure and a stale frame cannot be published when the target changes', async t => {
    const memory = deferred(), old = deferred();
    const v = mount(t, { overrides: { 'debug.memory': () => memory.promise, 'debug.locals': () => old.promise } });
    await v.c.flush();
    v.click('读取内存'); await v.c.flush();
    delete v.overrides['debug.locals'];
    v.emit(v.stop(2)); await v.c.flush();
    old.resolve([{ name: 'obsolete', value: 'stale' }]); memory.reject(new Error('stale timeout'));
    await v.c.flush();
    assert.doesNotMatch(v.c.text(), /obsolete|stale/);
    assert.match(v.c.text(), /counterint22/);
});
