// SPDX-License-Identifier: MIT
// Live observation pane against an injected host: session lifecycle, event filtering,
// suspension, value tree, framebuffer mirrors and the confirmed RAM write. No sidecar or probe.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const { component, deferred } = require('./fixtures/gui-harness.cjs');

const stubs = { './nodu-select': { NoduSelect: 'nodu-select' } };
const pane = component('browser/nodu-observe-pane.js', 'ObservePane', { project: {}, host: {} }, stubs).exports;

function project(overrides = {}) {
    return {
        path: '/work/demo', name: 'demo', trusted: true, currentBuild: { bundle: 'abc', binaryBytes: 1 },
        manifest: { target: { mcu: 'STM32F103C8Tx', board: 'bluepill' }, debug: { watch: ['g_count', 'g_scale'], framebuffers: [{ name: 'oled', symbol: 'g_fb', width: 128, height: 64, format: 'ssd1306' }] } },
        ...overrides,
    };
}
function host(responses = {}) {
    const calls = [], listeners = new Set(), confirms = [], saved = [], watches = [];
    let confirmAnswer = true;
    const h = {
        calls, confirms, saved, watches,
        set confirmAnswer(value) { confirmAnswer = value; },
        emit: (event, data) => { for (const listener of listeners) listener(event, data); },
        listeners,
        call: async (method, args) => {
            calls.push([method, args]);
            const response = responses[method];
            if (response instanceof Error) throw response;
            return typeof response === 'function' ? response(args) : response ?? {};
        },
        subscribe: listener => { listeners.add(listener); return { dispose: () => listeners.delete(listener) }; },
        probe: () => 'probe-1',
        confirm: async (...args) => { confirms.push(args); return confirmAnswer; },
        savePng: async (...args) => { saved.push(args); },
        saveWatch: async list => { watches.push(list); },
    };
    return h;
}
function mount(p = project(), h = host({ observeStatus: { session: null, state: 'closed' }, observeOpen: { session: 's1', state: 'running', verified: true, expressions: [], intervalMs: 500 } })) {
    const c = component('browser/nodu-observe-pane.js', 'ObservePane', { project: p, host: h }, stubs);
    c.render();
    return { c, h };
}
const values = (c) => c.all(n => n.props?.className?.startsWith?.('nodu-observe-value')).map(n => c.text(n));

test('value text covers integers, hex, floats, 64-bit strings, enums, char arrays and containers', () => {
    const { formatWatch, watchChildren } = pane;
    assert.equal(formatWatch(42), '42'); assert.equal(formatWatch(42, true), '0x2A'); assert.equal(formatWatch(-3, true), '-0x3');
    assert.equal(formatWatch(0.1 + 0.2), '0.3'); assert.equal(formatWatch(true), 'true'); assert.equal(formatWatch(null), 'null');
    assert.equal(formatWatch('18446744073709551615', true), '0xFFFFFFFFFFFFFFFF'); assert.equal(formatWatch('0x20000010'), '0x20000010');
    assert.equal(formatWatch({ enum: 'READY', value: 1 }), 'READY (1)'); assert.equal(formatWatch({ enum: null, value: 7 }), '7');
    assert.equal(formatWatch([72, 105, 0], false, 'Hi'), '"Hi" [3]'); assert.equal(formatWatch({ a: 1, b: 2 }), '{2}'); assert.equal(formatWatch(undefined), '—');
    assert.deepEqual(watchChildren([5, 6]), [['[0]', 5], ['[1]', 6]]);
    assert.deepEqual(watchChildren({ enum: 'A', value: 0 }), []);
    assert.deepEqual(watchChildren({ raw: 3, ok: true }), [['raw', 3], ['ok', true]]);
});

test('changed paths reach nested members and array elements only', () => {
    const before = new Map([['g', { raw: 1, list: [1, 2], name: 'x' }], ['n', 5]]);
    const changed = pane.changedPaths(before, [{ expression: 'g', value: { raw: 2, list: [1, 3], name: 'x' } }, { expression: 'n', value: 5 }, { expression: 'new', value: 1 }]);
    assert.deepEqual([...changed].sort(), ['g.list[1]', 'g.raw']);
});

test('write values parse as booleans, integers (hex, beyond 2^53), floats and enum names', () => {
    const { parseWriteValue } = pane;
    assert.equal(parseWriteValue('true'), true); assert.equal(parseWriteValue(' 12 '), 12); assert.equal(parseWriteValue('-0x10'), -16);
    assert.equal(parseWriteValue('0xFFFFFFFFFFFFFFFF'), '18446744073709551615'); assert.equal(parseWriteValue('1.5e3'), 1500);
    assert.equal(parseWriteValue('STATE_IDLE'), 'STATE_IDLE'); assert.equal(parseWriteValue('9007199254740993'), '9007199254740993');
});

test('defaults come from debug.watch; start sends expressions, interval, framebuffers and the selected probe', async () => {
    const { c, h } = mount();
    assert.deepEqual(c.all(n => n.props?.className === 'nodu-observe-name').map(n => c.text(n)), ['g_count', 'g_scale']);
    assert.equal(c.button('开始观测').props.disabled, false);
    c.button('开始观测').props.onClick(); await c.flush();
    const open = h.calls.find(([method]) => method === 'observeOpen')[1];
    assert.deepEqual(open, { path: '/work/demo', probe: 'probe-1', expressions: ['g_count', 'g_scale'], intervalMs: 500, framebuffers: ['oled'] });
    assert.match(c.text(c.find(n => n.props?.role === 'status' && /nodu-observe-state/.test(n.props.className))), /观测中/);
    assert.ok(c.text().includes('与当前构建一致'));
    assert.ok(c.button('停止'));
});

test('samples of another session are ignored; own samples fill the tree and mark changes', async () => {
    const { c, h } = mount();
    c.button('开始观测').props.onClick(); await c.flush();
    h.emit('observe.data', { session: 'other', seq: 1, t: 0, values: [{ expression: 'g_count', value: 999 }] });
    c.render(); assert.deepEqual(values(c), ['—', '—']);
    h.emit('observe.data', { session: 's1', seq: 1, t: 0, values: [{ expression: 'g_count', value: 1, type: 'int' }, { expression: 'g_scale', value: { raw: 10, ok: true }, type: 'struct scale' }] });
    c.render(); assert.deepEqual(values(c), ['1', '{2}']);
    h.emit('observe.data', { session: 's1', seq: 2, t: 500, values: [{ expression: 'g_count', value: 2 }, { expression: 'g_scale', value: { raw: 11, ok: true } }] });
    c.render();
    assert.ok(c.find(n => n.props?.className?.includes('nodu-observe-changed') && c.text(n) === '2'));
    c.button('展开 g_scale').props.onClick(); c.render();
    assert.deepEqual(values(c), ['2', '{2}', '11', 'true']);
    assert.ok(c.find(n => n.props?.className?.includes('nodu-observe-changed') && c.text(n) === '11'), 'nested member change is highlighted');
});

test('a download suspends the session visibly and the resume returns to sampling', async () => {
    const { c, h } = mount();
    c.button('开始观测').props.onClick(); await c.flush();
    h.emit('observe.state', { session: 's1', state: 'suspended', reason: '正在烧写' }); c.render();
    assert.match(c.text(), /已暂停 · 正在烧写/);
    h.emit('observe.state', { session: 's1', state: 'running' }); c.render();
    assert.match(c.text(), /观测中/);
    h.emit('observe.state', { session: 's1', state: 'closed', reason: '探针已断开' }); c.render();
    assert.ok(c.button('开始观测'), 'a closed session offers start again');
    assert.match(c.text(), /已停止 · 探针已断开/);
    h.emit('observe.data', { session: 's1', seq: 9, t: 0, values: [{ expression: 'g_count', value: 5 }] }); c.render();
    assert.deepEqual(values(c), ['—', '—'], 'a closed session no longer updates the tree');
});

test('events that arrive before observeOpen resolves are replayed for that session', async () => {
    const held = deferred();
    const h = host({ observeStatus: { session: null, state: 'closed' }, observeOpen: () => held.promise });
    const { c } = mount(project(), h);
    c.button('开始观测').props.onClick(); await c.flush(1);
    assert.match(c.text(), /正在连接/);
    h.emit('observe.data', { session: 's9', seq: 1, t: 0, values: [{ expression: 'g_count', value: 7 }] });
    held.resolve({ session: 's9', state: 'running', verified: false });
    await c.flush();
    assert.equal(values(c)[0], '7');
    assert.ok(c.text().includes('板上程序与当前构建不一致'));
});

test('stop while connecting closes the session as soon as it opens', async () => {
    const held = deferred();
    const h = host({ observeStatus: { session: null, state: 'closed' }, observeOpen: () => held.promise });
    const { c } = mount(project(), h);
    c.button('开始观测').props.onClick(); await c.flush(1);
    assert.equal(c.button('停止').props.disabled, false);
    c.button('停止').props.onClick(); c.render();
    assert.ok(c.button('开始观测'));
    held.resolve({ session: 's7', state: 'running' }); await c.flush();
    assert.deepEqual(h.calls.at(-1), ['observeClose', { session: 's7' }]);
    h.emit('observe.data', { session: 's7', seq: 1, t: 0, values: [{ expression: 'g_count', value: 1 }] }); c.render();
    assert.deepEqual(values(c), ['—', '—']);
});

test('adding and removing expressions updates the running session; the list can become the project default', async () => {
    const { c, h } = mount();
    c.button('开始观测').props.onClick(); await c.flush();
    const input = () => c.labelled('变量表达式');
    input().props.onChange({ currentTarget: { value: 'g_fb[0]' } }); c.render();
    c.find(n => n.type === 'form' && n.props.className === 'nodu-observe-add').props.onSubmit({ preventDefault() {} }); await c.flush();
    assert.deepEqual(h.calls.filter(([m]) => m === 'observeUpdate').at(-1)[1], { session: 's1', expressions: ['g_count', 'g_scale', 'g_fb[0]'] });
    c.button('移除 g_count').props.onClick(); await c.flush();
    assert.deepEqual(h.calls.filter(([m]) => m === 'observeUpdate').at(-1)[1].expressions, ['g_scale', 'g_fb[0]']);
    c.button('设为工程默认').props.onClick(); await c.flush();
    assert.deepEqual(h.watches, [['g_scale', 'g_fb[0]']]);
    c.labelled('采样间隔').props.onChange('1000'); await c.flush();
    assert.deepEqual(h.calls.filter(([m]) => m === 'observeUpdate').at(-1)[1], { session: 's1', intervalMs: 1000 });
});

test('duplicates and the 32-expression limit are refused before any request', async () => {
    const watch = Array.from({ length: 32 }, (_, i) => `v${i}`);
    const { c, h } = mount(project({ manifest: { target: {}, debug: { watch } } }));
    assert.equal(c.labelled('变量表达式').props.disabled, true);
    const small = mount();
    small.c.labelled('变量表达式').props.onChange({ currentTarget: { value: 'g_count' } }); small.c.render();
    assert.equal(small.c.button('添加').props.disabled, true);
    assert.equal(h.calls.some(([m]) => m === 'observeUpdate'), false);
});

test('without a build there is nothing to observe; framebuffers alone are enough to start', () => {
    const none = mount(project({ currentBuild: null }));
    assert.equal(none.c.button('开始观测').props.disabled, true);
    assert.match(none.c.text(), /先编译工程/);
    const frames = mount(project({ manifest: { target: {}, debug: { framebuffers: [{ name: 'lcd', symbol: 'fb', width: 160, height: 80, format: 'rgb565' }] } } }));
    assert.equal(frames.c.button('开始观测').props.disabled, false);
});

test('framebuffer frames render pixel-scaled and save as PNG; one-shot read works without a session', async () => {
    const h = host({ observeStatus: { session: null, state: 'closed' }, readFramebuffer: { name: 'oled', width: 128, height: 64, format: 'ssd1306', address: 1, png: 'iVBORw0KGgo=', sha256: 'x' } });
    const { c } = mount(project(), h);
    assert.equal(c.button('保存 PNG').props.disabled, true);
    c.button('读取一次').props.onClick(); await c.flush();
    assert.deepEqual(h.calls.find(([m]) => m === 'readFramebuffer')[1], { path: '/work/demo', name: 'oled', probe: 'probe-1' });
    const image = c.find(n => n.type === 'img');
    assert.equal(image.props.width, 384); assert.equal(image.props.src, 'data:image/png;base64,iVBORw0KGgo=');
    c.labelled('显存放大倍数').props.onChange('4'); c.render();
    assert.equal(c.find(n => n.type === 'img').props.width, 512);
    c.button('保存 PNG').props.onClick(); await c.flush();
    assert.deepEqual(h.saved, [['oled.png', 'iVBORw0KGgo=']]);
});

test('a frame error replaces the picture with its message', async () => {
    const { c, h } = mount();
    c.button('开始观测').props.onClick(); await c.flush();
    h.emit('observe.frame', { session: 's1', name: 'oled', png: '', sha256: '', error: { code: 'notInRam', message: 'g_fb 不在 RAM 中' } }); c.render();
    assert.ok(c.text().includes('g_fb 不在 RAM 中'));
    assert.equal(c.find(n => n.type === 'img'), undefined);
});

test('writing a variable needs confirmation, sends a parsed value and reports previous and written', async () => {
    const h = host({ observeStatus: { session: null, state: 'closed' }, writeSymbol: { expression: 'g_count', address: 0x20000000, previous: 3, written: 16 } });
    const { c } = mount(project(), h);
    assert.equal(c.find(n => n.type === 'details').props.open, undefined, 'the write form starts collapsed');
    c.labelled('要修改的变量').props.onChange({ currentTarget: { value: 'g_count' } });
    c.labelled('新值').props.onChange({ currentTarget: { value: '0x10' } }); c.render();
    const form = () => c.find(n => n.type === 'form' && n.props.onSubmit && c.text(n).includes('写入'));
    h.confirmAnswer = false;
    form().props.onSubmit({ preventDefault() {} }); await c.flush();
    assert.equal(h.calls.some(([m]) => m === 'writeSymbol'), false, 'declined confirmation writes nothing');
    assert.match(h.confirms[0][1], /g_count/);
    h.confirmAnswer = true;
    form().props.onSubmit({ preventDefault() {} }); await c.flush();
    assert.deepEqual(h.calls.find(([m]) => m === 'writeSymbol')[1], { path: '/work/demo', expression: 'g_count', value: 16, probe: 'probe-1' });
    assert.ok(c.text().includes('已写入 g_count：3 → 16'));
});

test('an untrusted project cannot write', () => {
    const { c } = mount(project({ trusted: false }));
    c.labelled('要修改的变量').props.onChange({ currentTarget: { value: 'g_count' } });
    c.labelled('新值').props.onChange({ currentTarget: { value: '1' } }); c.render();
    assert.equal(c.button('写入…').props.disabled, true);
});

test('sidecar failures are shown and the pane returns to idle', async () => {
    const error = Object.assign(new Error('另一个工程正在停核调试'), { code: 'debugBusy' });
    const h = host({ observeStatus: { session: null, state: 'closed' }, observeOpen: error });
    const { c } = mount(project(), h);
    c.button('开始观测').props.onClick(); await c.flush();
    assert.ok(c.find(n => n.props?.role === 'alert' && c.text(n).includes('另一个工程正在停核调试')));
    assert.ok(c.button('开始观测'));
});

test('an existing session of this project is adopted; leaving the pane closes it', async () => {
    const h = host({ observeStatus: { session: 's5', state: 'suspended', path: '/work/demo', verified: null, expressions: ['a'], intervalMs: 200, reason: '正在烧写' } });
    const { c } = mount(project(), h);
    await c.flush();
    assert.deepEqual(h.calls.find(([m]) => m === 'observeOpen')[1], { path: '/work/demo', attach: true }, 'a running session is joined, not replaced');
    assert.match(c.text(), /已暂停 · 正在烧写/);
    assert.deepEqual(c.all(n => n.props?.className === 'nodu-observe-name').map(n => c.text(n)), ['a']);
    c.unmount();
    assert.deepEqual(h.calls.at(-1), ['observeClose', { session: 's5' }]);
    assert.equal(h.listeners.size, 0);
});

test('when another client observes the board the pane offers to join its session', async () => {
    let attempt = 0;
    const busy = Object.assign(new Error('另一窗口正在实时观测这个开发板'), { code: 'observeBusy' });
    const h = host({ observeStatus: { session: null, state: 'closed' }, observeOpen: args => { if (attempt++ === 0) throw busy; return { session: 's8', state: 'running', expressions: ['shared_a'], intervalMs: 1000, shared: true, ...(args.attach ? {} : { unexpected: true }) }; } });
    const { c } = mount(project(), h);
    c.button('开始观测').props.onClick(); await c.flush();
    assert.ok(c.text().includes('另一窗口正在实时观测'));
    c.button('加入这次观测').props.onClick(); await c.flush();
    assert.deepEqual(h.calls.filter(([m]) => m === 'observeOpen').at(-1)[1], { path: '/work/demo', attach: true });
    assert.deepEqual(c.all(n => n.props?.className === 'nodu-observe-name').map(n => c.text(n)), ['shared_a']);
    assert.match(c.text(), /观测中/);
});

test('a session of another project is left alone', async () => {
    const h = host({ observeStatus: { session: 's6', state: 'running', path: '/work/other' } });
    const { c } = mount(project(), h);
    await c.flush(); c.unmount();
    assert.equal(h.calls.some(([m]) => m === 'observeClose'), false);
});

test('the halting debugger offers to close observation when the service reports observeBusy', async () => {
    const calls = []; let released = 0, attempts = 0;
    const call = async (action, args) => {
        calls.push([action, args]);
        if (action === 'debug.status') return { state: 'closed' };
        if (action === 'debug.start' && attempts++ === 0) throw Object.assign(new Error('请先关闭实时观测与 RTT，再开始在线调试。'), { code: 'observeBusy' });
        if (action === 'debug.start') return { state: 'stopped', verified: true, path: '/work/demo' };
        return [];
    };
    const source = {
        state: { state: 'closed' }, points: [], call,
        onDidChange(listener) { this.notify = listener; return { dispose() {} }; },
        async refresh() { this.state = await call('debug.status'); this.notify(); },
        async control(action, probe) { this.state = await call(action, { probe }); this.notify(); }
    };
    const props = { project: project({ chip: { id: 'STM32F103C8Tx' } }), source, reveal: async () => {}, explain: async () => {},
        releaseObservation: async () => { released++; } };
    const c = component('browser/nodu-debug-pane.js', 'DebugPane', props, {
        './nodu-debug-view': require('../lib/browser/nodu-debug-view'),
    });
    c.render(); await c.flush(2);
    c.button('连接并暂停').props.onClick(); await c.flush();
    assert.ok(c.find(n => n.props?.role === 'alert' && c.text(n).includes('请先关闭实时观测')));
    c.button('关闭观测后连接').props.onClick(); await c.flush();
    assert.equal(released, 1);
    assert.equal(calls.filter(([action]) => action === 'debug.start').length, 2);
    assert.equal(c.button('关闭观测后连接'), undefined);
    c.unmount();
});
