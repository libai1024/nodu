// SPDX-License-Identifier: MIT
// RTT as a monitor source, size and hook bookkeeping in the model, the build-file upgrade,
// firmware component and PATH dialogs, and manifest errors at the project entry.
// The model and views are the compiled production code with a recorded `call`; no sidecar runs.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const path = require('node:path');
const { component, load, expand, nodes, text, lib } = require('./fixtures/gui-harness.cjs');

class Empty { update() {} }
class Emitter { listeners = []; event = listener => { this.listeners.push(listener); return { dispose() {} }; }; fire(value) { for (const l of this.listeners) l(value); } }
const fallback = new Proxy({ Emitter, ReactWidget: Empty, injectable: () => value => value, inject: () => () => {}, postConstruct: () => () => {} },
    { get: (target, name) => name in target ? target[name] : Empty });
const timers = { setInterval: () => 0, clearInterval() {} };

function model(responses = {}) {
    const { exports } = load('browser/nodu-embedded-model.js', { '*': fallback }, undefined, timers);
    const m = new exports.NoduEmbeddedModel();
    m.project = { path: '/work/demo', manifest: { monitor: { encoding: 'gbk' } }, flashMethod: 'stlink' };
    m.systemDiagnostics = { report() {}, resolve() {} };
    m.monitor = { open: true, port: '/dev/cu.usb', baud: 115200, state: 'open' }; m.monitorPort = '/dev/cu.usb';
    m.probe = 'probe-1';
    m.calls = [];
    m.call = async (method, args) => {
        m.calls.push([method, args]);
        const response = responses[method];
        if (response instanceof Error) throw response;
        return typeof response === 'function' ? response(args) : response;
    };
    return m;
}
const tick = () => new Promise(resolve => setImmediate(resolve));
const b64 = value => Buffer.from(value).toString('base64');

test('choosing RTT closes the serial monitor, opens channel 0 on the selected probe and routes TX through rttWrite', async () => {
    const m = model({
        closeMonitor: {}, monitorStatus: { open: false, state: 'closed' },
        rttOpen: { open: true, state: 'open', port: 'rtt:0', channel: 0, session: 'r1', path: '/work/demo' },
        rttStatus: { open: true, state: 'open', port: 'rtt:0', channel: 0, session: 'r1', path: '/work/demo' },
        rttWrite: args => ({ session: 'r1', sent: 2, data: b64('hi') }),
    });
    m.setMonitorSource('rtt'); await tick(); await tick();
    assert.equal(m.monitorSource, 'rtt');
    assert.ok(m.calls.some(([method]) => method === 'closeMonitor'), 'one visible source at a time');
    await m.toggleMonitor();
    assert.deepEqual(m.calls.find(([method]) => method === 'rttOpen')[1], { path: '/work/demo', probe: 'probe-1', channel: 0 });
    assert.equal(m.activeMonitor.state, 'open'); assert.equal(m.rtt.session, 'r1');
    assert.equal(await m.sendMonitor('hi'), true);
    assert.deepEqual(m.calls.find(([method]) => method === 'rttWrite')[1], { session: 'r1', text: 'hi', encoding: 'gbk' });
    assert.equal(m.calls.some(([method]) => method === 'writeMonitor'), false);
    assert.equal(m.monitorLines.at(-1).kind, 'sent');
    assert.match(m.monitorHex, /TX 68 69$/);
});

test('with RTT shown, RTT data is decoded and serial data is not; RTT state never replaces the serial state', () => {
    const m = model();
    m.monitorSource = 'rtt'; m.rtt = { open: true, port: 'rtt:0', state: 'open', session: 'r1' };
    m.onEvent('monitor.data', { port: '/dev/cu.usb', session: 'm1', data: b64('serial\n') });
    m.onEvent('monitor.data', { port: 'rtt:0', session: 'r1', data: b64('rtt line\n') });
    assert.deepEqual(m.monitorLines.filter(line => line.kind === 'data').map(line => line.text), ['rtt line']);
    m.onEvent('monitor.state', { port: 'rtt:0', session: 'r1', state: 'suspended', message: '烧写期间暂停' });
    assert.equal(m.rtt.state, 'suspended'); assert.equal(m.monitor.state, 'open'); assert.equal(m.monitor.port, '/dev/cu.usb');
    m.onEvent('monitor.state', { port: 'rtt:0', session: 'r1', state: 'open' });
    assert.equal(m.activeMonitor.state, 'open');
    m.onEvent('monitor.state', { port: 'rtt:0', session: 'r1', state: 'open', path: '/work/other' });
    m.onEvent('monitor.state', { port: 'rtt:0', session: 'r1', state: 'closed' });
    assert.equal(m.rtt.open, false); assert.equal(m.rtt.session, null);
    m.monitorSource = 'serial';
    m.onEvent('monitor.data', { port: 'rtt:0', session: 'r1', data: b64('late rtt\n') });
    m.onEvent('monitor.data', { port: '/dev/cu.usb', session: 'm1', data: b64('serial 2\n') });
    assert.deepEqual(m.monitorLines.filter(line => line.kind === 'data').map(line => line.text), ['rtt line', 'serial 2']);
});

test('an ST-LINK download with RTT shown does not reopen the serial port; ISP still uses it', async () => {
    const m = model({ openMonitor: {} });
    m.monitor = { open: false, port: '', baud: 115200, state: 'closed' };
    m.monitorSource = 'rtt';
    await m.ensureMonitor();
    assert.equal(m.calls.length, 0);
    m.project.flashMethod = 'uart';
    await m.ensureMonitor();
    assert.equal(m.calls[0][0], 'openMonitor');
});

test('a failed RTT open is shown in the monitor and leaves RTT closed', async () => {
    const error = Object.assign(new Error('RAM 中没有 RTT 控制块'), { code: 'rttNotFound' });
    const m = model({ rttOpen: error, rttStatus: { open: false, state: 'closed', port: 'rtt:0', channel: 0, session: null } });
    m.monitorSource = 'rtt';
    await m.toggleMonitor();
    assert.equal(m.monitorError, 'RAM 中没有 RTT 控制块'); assert.equal(m.rtt.open, false); assert.equal(m.monitorBusy, false);
    assert.equal(await m.sendMonitor('x'), false);
});

test('Keil file changes are judged with the project manifest (library directories)', () => {
    const m = model();
    let scheduled = 0; m.scheduleKeil = () => { scheduled++; };
    m.toCanonical = value => value;
    m.project.manifest = { build: { libraries: { scan: ['Vendor'] } } };
    m.keilFilesChanged('/work/demo/Vendor/sensor', true); assert.equal(scheduled, 1);
    m.keilFilesChanged('/work/demo/ThirdParty/x', true); assert.equal(scheduled, 1, 'ThirdParty is not scanned by this manifest');
    m.project.manifest = {};
    m.keilFilesChanged('/work/demo/Vendor/sensor', true); assert.equal(scheduled, 1, 'no libraries, no scan');
});

test('hook results reach the build output; the size report is loaded on demand and dropped by the next build', async () => {
    const report = { flash: { used: 1, size: 2, total: 2, reserved: 0, percent: 50 }, topSymbols: [], topFiles: [], libraries: [] };
    const m = model({ sizeReport: report, build: { ok: true, diagnostics: [], buildId: 'b2', errors: 0, warnings: 0, ms: 1 } });
    m.reload = async () => {}; m.setDiagnostics = () => {};
    m.onEvent('build.hook', { buildId: 'b0', name: 'idle', state: 'done' });
    assert.equal(m.output.length, 0, 'no build, no hook lines');
    const held = model({ build: () => new Promise(resolve => { m.release = resolve; }) });
    held.reload = async () => {}; held.setDiagnostics = () => {}; held.clearKeilDiagnostics = () => {};
    const running = held.build();
    held.onEvent('build.hook', { buildId: 'c1', name: 'font', state: 'started' });
    held.onEvent('build.hook', { buildId: 'c1', name: 'font', state: 'done', ms: 42.4 });
    held.onEvent('build.started', { path: '/work/demo', buildId: 'b1' });
    held.onEvent('build.hook', { buildId: 'b1', name: 'lint', state: 'failed' });
    held.onEvent('build.hook', { buildId: 'other', name: 'x', state: 'done' });
    m.release({ ok: true, diagnostics: [], buildId: 'b1', errors: 0, warnings: 0, ms: 1, hooks: [{ name: 'font', ok: true, ms: 42 }, { name: 'stamp', ok: true, ms: 3 }] });
    await running;
    assert.deepEqual(held.output.filter(line => line.startsWith('构建钩子')), ['构建钩子 font 完成（42 ms）', '构建钩子 lint 失败', '构建钩子 stamp 完成（3 ms）']);
    m.lastBuild = { ok: true, diagnostics: [] };
    assert.equal(await m.loadSizeReport(), report);
    assert.deepEqual(m.calls.at(-1), ['sizeReport', { path: '/work/demo', top: 10 }]);
    assert.equal(m.sizeReport, report);
    await m.build();
    assert.equal(m.sizeReport, undefined);
    const failing = model({ sizeReport: Object.assign(new Error('没有可用的编译结果'), { code: 'noBuild' }) });
    failing.lastBuild = { ok: true, diagnostics: [] };
    assert.equal(await failing.loadSizeReport(), undefined); assert.equal(failing.sizeError, '没有可用的编译结果'); assert.equal(failing.sizeLoading, false);
});

test('every sidecar event is fanned out for session-owning views', () => {
    const m = model(); const seen = [];
    m.onDidEvent(event => seen.push(event.event));
    m.onEvent('observe.data', { session: 's1' }); m.onEvent('monitor.data', { port: 'rtt:0', data: '' });
    assert.deepEqual(seen, ['observe.data', 'monitor.data']);
});

/* ---------- monitor source selector ---------- */

function panel(overrides = {}) {
    const { exports } = load('browser/nodu-embedded-panel.js', { '*': fallback, './nodu-select': { NoduSelect: 'nodu-select' }, './nodu-size-view': { SizeSection: 'size-section' } });
    const p = new exports.NoduEmbeddedPanel();
    const calls = [];
    p.model = {
        project: { path: '/work/demo', manifest: { monitor: { baud: 115200, encoding: 'utf-8' } } }, isArduino: false,
        monitor: { state: 'open', open: true, port: '/dev/cu.usb' }, monitorPort: '/dev/cu.usb', ports: [{ path: '/dev/cu.usb' }],
        monitorSource: 'serial', rtt: { open: false, port: 'rtt:0', state: 'closed', session: null },
        monitorConfig: { baud: 115200, encoding: 'utf-8' }, monitorLocked: false, monitorSettingsLocked: false, monitorBusy: false,
        monitorLines: [], monitorPartial: '', monitorBytes: { hex: () => '' },
        setMonitorSource: value => calls.push(['source', value]), setMonitorPort: value => calls.push(['port', value]), setOption() {}, toggleMonitor: () => calls.push(['toggle']),
        ...overrides,
    };
    const view = () => expand(p.connection());
    const select = label => nodes(view()).find(n => n.type === 'nodu-select' && n.props['aria-label'] === label);
    return { p, calls, view, select };
}

test('RTT is offered beside the serial ports without choosing a port; baud disappears for RTT', () => {
    const serial = panel();
    const source = serial.select('串口');
    assert.deepEqual(source.props.options.at(-1), { value: 'rtt:0', label: 'RTT（ST-LINK）', detail: '通道 0' });
    assert.ok(serial.select('波特率'));
    source.props.onChange('rtt:0');
    assert.deepEqual(serial.calls, [['source', 'rtt']]);
    const rtt = panel({ monitorSource: 'rtt', monitorPort: '', rtt: { open: false, port: 'rtt:0', state: 'closed', session: null } });
    assert.equal(rtt.select('串口').props.value, 'rtt:0');
    assert.equal(rtt.select('波特率'), undefined);
    assert.ok(rtt.select('编码'), 'the send encoding applies to RTT too');
    const open = nodes(rtt.view()).find(n => n.type === 'button' && text(n) === '打开');
    assert.equal(open.props.disabled, false, 'RTT opens without a serial port');
    rtt.select('串口').props.onChange('/dev/cu.usb');
    assert.deepEqual(rtt.calls, [['source', 'serial'], ['port', '/dev/cu.usb']]);
    const arduino = panel({ isArduino: true });
    assert.equal(arduino.select('串口').props.options.some(o => o.value === 'rtt:0'), false);
});

test('the hosted build output carries capacity and the size list after a build', () => {
    const view = panel({ panelTab: 'output', output: ['── 编译 ──'], lastBuild: { ok: true, diagnostics: [], capacity: { FLASH: { used: 1, size: 2, percent: 50 }, RAM: { used: 1, size: 2, percent: 50 } } },
        sizeReport: undefined, sizeLoading: false, sizeError: '', errors: [] });
    view.p.hosted = true;
    const tree = nodes(view.p.render());
    const size = tree.find(n => n.type === 'size-section');
    assert.ok(size, 'capacity follows the build log'); assert.equal(size.props.capacity.FLASH.percent, 50);
    assert.equal(text(tree.find(n => n.type === 'strong' && text(n).includes('GCC 构建通过'))), 'GCC 构建通过');
    view.p.model.lastBuild.receipt = { buildId: 'abcd1234-long-id' };
    assert.ok(nodes(view.p.render()).some(n => n.type === 'strong' && text(n) === 'GCC 构建通过 · abcd1234'));
    view.p.model.lastBuild = undefined;
    assert.equal(nodes(view.p.render()).some(n => n.type === 'size-section'), false, 'nothing before the first build');
});

test('RTT suspension during a download reads as 下载中, and the send box targets RTT', () => {
    const suspended = panel({ monitorSource: 'rtt', rtt: { open: true, port: 'rtt:0', state: 'suspended', session: 'r1', message: '烧写期间暂停' } });
    const status = nodes(suspended.view()).find(n => n.props?.role === 'status');
    assert.equal(text(status), '下载中'); assert.equal(status.props.title, '烧写期间暂停');
    const open = panel({ monitorSource: 'rtt', rtt: { open: true, port: 'rtt:0', state: 'open', session: 'r1' } });
    const input = nodes(expand(open.p.monitor())).find(n => n.type === 'input');
    assert.equal(input.props['aria-label'], '发送到 RTT'); assert.equal(input.props.disabled, false);
});

/* ---------- dialogs ---------- */

const toolStubs = { './nodu-select': { NoduSelect: 'nodu-select' } };
const tools = component('browser/nodu-project-tools.js', 'UpgradeForm', {}, toolStubs).exports;
function caller(responses) {
    const calls = [];
    return { calls, call: async (method, args) => { calls.push([method, args]); const r = responses[method]; if (r instanceof Error) throw r; return typeof r === 'function' ? r(args) : r; } };
}
const demo = { path: '/work/demo', name: 'demo', trusted: true, manifest: {} };

test('upgrade preview lists replaced, kept and current files with behaviour notes; apply writes once', async () => {
    const files = [
        { path: 'cmake/nodu.cmake', action: 'replace' }, { path: 'cmake/arm-gcc.cmake', action: 'keepModified', proposal: '.nodu/upgrade/cmake/arm-gcc.cmake' },
        { path: 'CMakePresets.json', action: 'current' },
    ];
    const notes = ['C 标准由 gnu11 改为 c99，并关闭 GNU 扩展。'];
    const rpc = caller({ upgradeProject: args => ({ from: 1, to: 2, applied: args.apply, files, notes }) });
    let applied = 0; const compared = [];
    const c = component('browser/nodu-project-tools.js', 'UpgradeForm', { model: rpc, project: demo, close() {}, openFile: async () => {}, compare: async (...args) => { compared.push(args); }, applied: async () => { applied++; } }, toolStubs);
    c.render(); await c.flush();
    assert.deepEqual(rpc.calls[0], ['upgradeProject', { path: '/work/demo', apply: false }]);
    const textNow = c.text();
    assert.ok(textNow.includes('v1 → v2') && textNow.includes('将更新') && textNow.includes('保留你的修改，新版本另存') && textNow.includes('已是最新 1 个'));
    assert.ok(c.find(n => n.props?.['aria-label'] === '编译行为变化' && c.text(n).includes('gnu11')), 'notes are visible before applying');
    assert.equal(c.button('对比'), undefined, 'proposals do not exist before applying');
    c.button('升级').props.onClick(); await c.flush();
    assert.deepEqual(rpc.calls[1], ['upgradeProject', { path: '/work/demo', apply: true }]);
    assert.equal(applied, 1);
    assert.ok(c.text().includes('已升级'));
    c.button('对比').props.onClick();
    assert.deepEqual(compared, [['cmake/arm-gcc.cmake', '.nodu/upgrade/cmake/arm-gcc.cmake']]);
    assert.ok(c.button('关闭'));
});

test('an upgrade refusal is shown; a current project has nothing to apply', async () => {
    const refused = caller({ upgradeProject: Object.assign(new Error('外部工程不能升级构建文件。'), { code: 'upgradeConflict' }) });
    const c = component('browser/nodu-project-tools.js', 'UpgradeForm', { model: refused, project: demo, close() {}, openFile: async () => {}, compare: async () => {}, applied: async () => {} }, toolStubs);
    c.render(); await c.flush();
    assert.ok(c.find(n => n.props?.role === 'alert' && c.text(n) === '外部工程不能升级构建文件。'));
    const current = caller({ upgradeProject: { from: 2, to: 2, applied: false, files: [{ path: 'cmake/nodu.cmake', action: 'current' }], notes: [] } });
    const d = component('browser/nodu-project-tools.js', 'UpgradeForm', { model: current, project: demo, close() {}, openFile: async () => {}, compare: async () => {}, applied: async () => {} }, toolStubs);
    d.render(); await d.flush();
    assert.ok(d.text().includes('构建文件已是最新')); assert.equal(d.button('升级'), undefined);
});

test('components are previewed with options, then added; the next step is shown afterwards', async () => {
    const components = [
        { id: 'rtt', version: 1, name: 'RTT 通道', description: 'SWD 读写的调试通道', installed: false, modified: false, available: true, requires: [], notes: [],
            options: [{ id: 'upBuffer', label: '上行缓冲', type: 'integer', default: 1024, min: 256, max: 8192 }, { id: 'printf', label: '重定向 printf', type: 'boolean', default: true }] },
        { id: 'clock-hse72', version: 1, name: 'HSE 72 MHz', description: '外部晶振时钟', installed: true, installedVersion: 1, modified: true, available: true, requires: [], notes: [], options: [] },
        { id: 'f4-only', version: 1, name: 'F4 组件', description: '', installed: false, modified: false, available: false, reason: '仅支持 STM32F4', requires: [], notes: [], options: [] },
    ];
    const rpc = caller({
        listComponents: { components },
        addComponent: args => ({ id: args.id, version: 1, applied: args.apply, options: args.options,
            files: [{ path: 'Lib/nodu_rtt/nodu_rtt.c', action: 'create' }, { path: 'Core/Src/main.c', action: 'edit', note: '在 main() 开头调用 nodu_rtt_init()' }],
            notes: args.apply ? ['在 main() 里调用 nodu_rtt_init()，然后在监视器选择 RTT。'] : [] }),
    });
    let applied = 0; const opened = [];
    const c = component('browser/nodu-project-tools.js', 'ComponentsForm', { model: rpc, project: demo, close() {}, openFile: async file => { opened.push(file); }, applied: async () => { applied++; } }, toolStubs);
    c.render(); await c.flush();
    const tags = c.all(n => n.props?.className?.startsWith?.('nodu-component-tag')).map(n => c.text(n));
    assert.deepEqual(tags, ['v1', '已添加 v1 · 有修改', '不适用']);
    c.labelled('上行缓冲'); // the option field exists for the selected component
    const buffer = c.find(n => n.type === 'input' && n.props.type === 'number');
    buffer.props.onChange({ currentTarget: { value: '2048' } }); c.render();
    c.button('预览变更').props.onClick(); await c.flush();
    assert.deepEqual(rpc.calls[1], ['addComponent', { path: '/work/demo', id: 'rtt', options: { upBuffer: 2048, printf: true }, apply: false }]);
    assert.ok(c.text().includes('Lib/nodu_rtt/nodu_rtt.c') && c.text().includes('修改') && c.text().includes('nodu_rtt_init'));
    c.button('添加').props.onClick(); await c.flush();
    assert.equal(rpc.calls[2][1].apply, true); assert.equal(applied, 1);
    assert.ok(c.find(n => n.props?.['aria-label'] === '下一步' && c.text(n).includes('在监视器选择 RTT')));
    c.button('Lib/nodu_rtt/nodu_rtt.c').props.onClick();
    assert.deepEqual(opened, ['Lib/nodu_rtt/nodu_rtt.c']);
    const select = component('browser/nodu-project-tools.js', 'ComponentsForm', { model: rpc, project: demo, close() {}, openFile: async () => {}, applied: async () => {} }, toolStubs);
    select.render(); await select.flush();
    select.find(n => n.type === 'button' && select.text(n).startsWith('F4 组件')).props.onClick(); select.render();
    assert.ok(select.text().includes('仅支持 STM32F4')); assert.equal(select.button('预览变更').props.disabled, true);
});

test('an untrusted project can preview a component but not add it', async () => {
    const rpc = caller({ listComponents: { components: [{ id: 'printf', version: 1, name: '轻量 printf', description: '', installed: false, modified: false, available: true, requires: [], notes: [], options: [] }] },
        addComponent: { id: 'printf', version: 1, applied: false, options: {}, files: [], notes: [] } });
    const c = component('browser/nodu-project-tools.js', 'ComponentsForm', { model: rpc, project: { ...demo, trusted: false }, close() {}, openFile: async () => {}, applied: async () => {} }, toolStubs);
    c.render(); await c.flush();
    c.button('预览变更').props.onClick(); await c.flush();
    assert.equal(c.button('添加').props.disabled, true);
});

const status = (overrides = {}) => ({ platform: 'darwin', launcher: '/Applications/Nodu.app/Contents/Resources/cli/nodu', launcherReady: true, installed: false,
    directory: '/Applications/Nodu.app/Contents/Resources/cli', target: '/Users/me/.local/bin/nodu', message: '~/.local/bin 已在 PATH 中', ...overrides });

test('installing the nodu command shows the state, links once and reports the link', async () => {
    const rpc = caller({ cliStatus: status(), cliInstall: { ...status({ installed: true, found: '/Users/me/.local/bin/nodu' }), action: 'created', link: '/Users/me/.local/bin/nodu' } });
    const c = component('browser/nodu-project-tools.js', 'CliInstallForm', { model: rpc, close() {}, copy: async () => {} }, toolStubs);
    c.render(); await c.flush();
    assert.ok(c.text().includes('未安装') && c.text().includes('/Users/me/.local/bin/nodu'));
    c.button('安装到 PATH').props.onClick(); await c.flush();
    assert.deepEqual(rpc.calls.map(([m]) => m), ['cliStatus', 'cliInstall']);
    assert.ok(c.text().includes('已安装')); assert.ok(c.button('关闭'));
});

test('Windows returns manual steps with the directory; manual or permission failure offers ln -s without -f, and conflicts never offer ln -sf', async () => {
    const copied = [];
    const windows = caller({ cliStatus: status({ platform: 'win32', target: undefined, directory: 'C:\\Nodu\\resources\\cli', message: '' }),
        cliInstall: { ...status({ platform: 'win32', target: undefined, directory: 'C:\\Nodu\\resources\\cli', message: '' }), action: 'manual', manual: ['打开“编辑账户的环境变量”', '在 Path 中新建一行并粘贴目录'] } });
    const w = component('browser/nodu-project-tools.js', 'CliInstallForm', { model: windows, close() {}, copy: async value => { copied.push(value); } }, toolStubs);
    w.render(); await w.flush();
    w.button('检查并给出步骤').props.onClick(); await w.flush();
    assert.ok(w.find(n => n.props?.['aria-label'] === '手动步骤' && w.text(n).includes('Path 中新建一行')));
    w.button('复制目录').props.onClick(); await w.flush();
    assert.deepEqual(copied, ['C:\\Nodu\\resources\\cli']);

    const manualMac = caller({ cliStatus: status({ target: '/usr/local/bin/nodu', message: '/usr/local/bin 无写入权限' }),
        cliInstall: { ...status({ target: '/usr/local/bin/nodu', message: '没有写入 /usr/local/bin 的权限，请手动创建链接。' }), action: 'manual', link: '/usr/local/bin/nodu',
            manual: ['mkdir -p ~/.local/bin && ln -s \'/Applications/Nodu.app/Contents/Resources/cli/nodu\' ~/.local/bin/nodu'] } });
    const m = component('browser/nodu-project-tools.js', 'CliInstallForm', { model: manualMac, close() {}, copy: async () => {} }, toolStubs);
    m.render(); await m.flush(); m.button('安装到 PATH').props.onClick(); await m.flush();
    assert.ok(m.find(n => n.props?.['aria-label'] === '手动步骤' && m.text(n).includes('~/.local/bin')));
    assert.equal(m.text(m.find(n => n.props?.['aria-label'] === '手动执行')).includes('ln -s /Applications/Nodu.app/Contents/Resources/cli/nodu /usr/local/bin/nodu'), true);
    assert.equal(m.text().includes('ln -sf'), false);

    const conflict = caller({ cliStatus: status(), cliInstall: { ...status({ conflict: '/usr/local/bin/nodu', message: 'PATH 中先找到 /usr/local/bin/nodu' }), action: 'conflict' } });
    const k = component('browser/nodu-project-tools.js', 'CliInstallForm', { model: conflict, close() {}, copy: async () => {} }, toolStubs);
    k.render(); await k.flush(); k.button('安装到 PATH').props.onClick(); await k.flush();
    assert.ok(k.text().includes('PATH 中已有其他 nodu'));
    assert.ok(k.find(n => n.props?.['aria-label'] === '冲突处理建议' && k.text(n).includes('核实或移走冲突路径上的已有命令') && k.text(n).includes('~/.local/bin')));
    assert.equal(k.find(n => n.props?.['aria-label'] === '手动执行'), undefined);
    assert.equal(k.text().includes('ln -sf'), false);
    assert.equal(k.text().includes('ln -s '), false);

    const statusConflict = caller({ cliStatus: status({ conflict: '/usr/local/bin/nodu', found: '/usr/local/bin/nodu', message: 'PATH 中的 nodu 指向 /opt/other/nodu' }),
        cliInstall: new Error('权限不足') });
    const sc = component('browser/nodu-project-tools.js', 'CliInstallForm', { model: statusConflict, close() {}, copy: async () => {} }, toolStubs);
    sc.render(); await sc.flush(); sc.button('安装到 PATH').props.onClick(); await sc.flush();
    assert.ok(sc.find(n => n.props?.['aria-label'] === '冲突处理建议'));
    assert.equal(sc.find(n => n.props?.['aria-label'] === '手动执行'), undefined);
    assert.equal(sc.text().includes('ln -sf'), false);

    const failing = caller({ cliStatus: status({ launcher: '/Applications/My Nodu.app/cli/nodu' }), cliInstall: new Error('没有写入 ~/.local/bin 的权限') });
    const f = component('browser/nodu-project-tools.js', 'CliInstallForm', { model: failing, close() {}, copy: async () => {} }, toolStubs);
    f.render(); await f.flush(); f.button('安装到 PATH').props.onClick(); await f.flush();
    assert.ok(f.find(n => n.props?.role === 'alert' && f.text(n).includes('权限')));
    assert.ok(f.text().includes('ln -s "/Applications/My Nodu.app/cli/nodu" /Users/me/.local/bin/nodu'));
    assert.equal(f.text().includes('ln -sf'), false);
    assert.equal(tools.manualCliStep(status({ platform: 'win32' })), undefined);
    assert.equal(tools.manualCliStep(status({ conflict: '/usr/local/bin/nodu' })), undefined);
    assert.equal(tools.manualCliStep({ ...status(), action: 'conflict' }), undefined);
});

test('a missing backend method is reported instead of a blank dialog', async () => {
    const rpc = caller({ cliStatus: Object.assign(new Error('不支持的方法 cliStatus'), { code: 'unknownMethod' }) });
    const c = component('browser/nodu-project-tools.js', 'CliInstallForm', { model: rpc, close() {}, copy: async () => {} }, toolStubs);
    c.render(); await c.flush();
    assert.ok(c.find(n => n.props?.role === 'alert' && c.text(n).includes('cliStatus')));
    assert.equal(c.button('安装到 PATH').props.disabled, true);
});

test('a manifest error locates the named field in nodu.json', () => {
    const json = '{\n  "build": {\n    "libraries": {\n      "items": [\n        { "path": "A" },\n        { "path": "../B" }\n      ]\n    }\n  },\n  "flash": { "reserveTailKiB": 3 }\n}\n';
    assert.equal(tools.manifestErrorLine(json, 'nodu.json：flash.reserveTailKiB = 3 不在擦除单元边界上。'), 10);
    assert.equal(tools.manifestErrorLine(json, 'nodu.json：build.libraries.items[1].path 不能包含 ..'), 6);
    assert.equal(tools.manifestErrorLine(json, '构建文件过旧'), undefined);
});

/* ---------- project entry ---------- */

test('the device popover shows a manifest error with nodu.json and upgrade entries', () => {
    const commands = require(path.join(lib, 'browser/nodu-embedded-commands.js'));
    const deviceStubs = { './nodu-embedded-model': { formatBytes: String, NoduEmbeddedModel: class {} }, './nodu-embedded-commands': commands, './nodu-project-icon': { ChipMark: 'chip-mark' }, './nodu-select': { NoduSelect: 'nodu-select' } };
    const executed = [];
    const project = {
        path: '/work/demo', flashMethod: 'stlink', chip: { name: 'STM32F103C8T6', core: 'Cortex-M3', flash: { size: 65536 }, ram: { size: 20480 } },
        manifest: { target: { vendor: 'st' } }, toolkit: { ok: true, version: 'kit' },
        manifestError: { code: 'buildFilesOutdated', message: '这个工程的构建文件不支持 build.libraries，请先升级构建文件。' }, buildFiles: { version: 1, latest: 2, upgradable: true, modified: [], outdated: ['build.libraries'] },
    };
    const m = { project, projectGeneration: 1, probes: [], ports: [], probe: '', monitorPort: '', monitorBusy: false, backups: [], backupScope: 'history', savingOptions: false, busy: false };
    for (const simple of [true, false]) {
        const c = component('browser/nodu-embedded-device.js', 'NoduCDevicePanel', { model: m, simple, confirm: async () => true, showOutput() {}, exec: id => executed.push(id) }, deviceStubs);
        c.render();
        assert.ok(c.find(n => n.props?.role === 'alert' && c.text(n).includes('请先升级构建文件')));
        c.button('升级构建文件…').props.onClick(); c.button('打开 nodu.json').props.onClick();
    }
    assert.deepEqual(executed, [commands.C_COMMANDS.upgradeBuildFiles, commands.C_COMMANDS.openManifest, commands.C_COMMANDS.upgradeBuildFiles, commands.C_COMMANDS.openManifest]);
    const upgradable = component('browser/nodu-embedded-device.js', 'NoduCDevicePanel', { model: { ...m, project: { ...project, manifestError: null } }, simple: true, confirm: async () => true, showOutput() {}, exec() {} }, deviceStubs);
    upgradable.render();
    assert.ok(upgradable.button('构建文件可升级…'));
    assert.equal(upgradable.find(n => n.props?.role === 'alert'), undefined);
});

test('releasing the ST-LINK for the debugger leaves this client observation and RTT', async () => {
    const m = model({ observeStatus: { session: 's1', state: 'running', path: '/work/demo' }, observeClose: { session: 's1', state: 'closed' },
        rttStatus: args => m.calls.some(([method]) => method === 'rttClose') ? { open: false, state: 'closed', port: 'rtt:0', channel: 0, session: null } : { open: true, state: 'open', port: 'rtt:0', channel: 0, session: 'r1', path: '/work/demo' },
        rttClose: { open: false, state: 'closed', port: 'rtt:0', channel: 0, session: null } });
    m.rtt = { open: true, port: 'rtt:0', state: 'open', session: 'r1' };
    await m.releaseObservation();
    assert.deepEqual(m.calls.filter(([method]) => method.endsWith('Close')), [['observeClose', { session: 's1' }], ['rttClose', { session: 'r1' }]]);
    assert.equal(m.rtt.open, false);
    const idle = model({ observeStatus: { session: null, state: 'closed' }, rttStatus: { open: false, state: 'closed', port: 'rtt:0', channel: 0, session: null } });
    await idle.releaseObservation();
    assert.equal(idle.calls.some(([method]) => method.endsWith('Close')), false);
});
