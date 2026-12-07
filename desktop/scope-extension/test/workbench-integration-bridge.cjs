// SPDX-License-Identifier: MIT
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const path = require('node:path');
const os = require('node:os');
const { NoduEmbeddedServer } = require('../lib/node/nodu-embedded-server');
const { NoduWorkbench, WORKBENCH_ACTIONS } = require('../lib/node/nodu-workbench');
const keil = require('../lib/node/nodu-keil-build');

function project() {
    return { path: '/fixture/project', trusted: true, name: 'Fixture', chip: { id: 'STM32F103C8Tx' },
        manifest: { kind: 'stm32-hal', target: { mcu: 'STM32F103C8Tx' } }, toolkit: { root: '/fixture/toolkit' } };
}

test('serialized RPC arguments cannot impersonate an internal abort signal', async () => {
    const server = new NoduEmbeddedServer();
    server.request = async () => { assert.fail('invalid signal must be rejected before service access'); };
    const result = await server.call('build', { path: '/fixture/project' }, { aborted: false });
    assert.equal(result.ok, false);
    assert.equal(result.error.code, 'badRequest');
    assert.equal(server.checkedBuilds.size, 0);
    assert.equal(server.keilJobs.size, 0);
});

test('workbench public bridge routes builds through the existing Keil gate and keeps internal leases private', async t => {
    const server = new NoduEmbeddedServer(), calls = [];
    const original = keil.buildWithKeil;
    t.after(() => { keil.buildWithKeil = original; });
    keil.buildWithKeil = async (project, clean, host) => {
        calls.push({ method: 'keilGate', path: project.path });
        return host.request('build', { path: project.path, expectedInputDigest: 'verified-by-gate' });
    };
    server.request = async (method, args) => {
        calls.push({ method, args });
        if (method === 'openProject') return project();
        return { ok: true, method, args };
    };
    server.workbench.handle = async (_action, _args, host) => {
        const build = await host.request('build', { path: '/fixture/project' });
        const lease = await host.request('debugHeartbeat', { sessionId: 'test-session' });
        return { build, lease };
    };
    const result = await server.call('workbench', { path: '/fixture/project', action: 'profiles.batch' });
    assert.equal(result.ok, true);
    assert.equal(calls.filter(call => call.method === 'keilGate').length, 1);
    assert.equal(calls.find(call => call.method === 'build').args.expectedInputDigest, 'verified-by-gate');
    assert.equal(calls.find(call => call.method === 'debugHeartbeat').args.sessionId, 'test-session');
    assert.equal((await server.call('debugHeartbeat', { sessionId: 'test-session' })).ok, false);
});

test('workbench trust and action checks apply before device or filesystem operations', async () => {
    const workbench = new NoduWorkbench();
    const host = { project: { ...project(), trusted: false }, request: async () => { assert.fail('unexpected operation'); }, emit() {} };
    await assert.rejects(workbench.handle('debug.start', {}, host), { code: 'untrusted' });
    await assert.rejects(workbench.handle('delivery.export', { destination: '/tmp/export' }, host), { code: 'untrusted' });
    await assert.rejects(workbench.handle('constructor', {}, host), { code: 'badRequest' });
    await assert.rejects(workbench.handle('debug.__proto__', {}, host), { code: 'badRequest' });
    assert.equal((await workbench.handle('debug.status', {}, host)).state, 'closed');
    assert(WORKBENCH_ACTIONS.has('profiles.batch'));
    await workbench.dispose();
});

test('bridge preserves structured failures from normal build operations', async t => {
    const server = new NoduEmbeddedServer();
    const original = keil.buildWithKeil;
    t.after(() => { keil.buildWithKeil = original; });
    keil.buildWithKeil = async () => { throw Object.assign(new Error('specific compiler diagnostic'), { code: 'keilSource', detail: { line: 17 } }); };
    server.request = async method => method === 'openProject' ? project() : { ok: true };
    server.workbench.handle = async (_action, _args, host) => host.request('build', { path: '/fixture/project' });
    const result = await server.call('workbench', { path: '/fixture/project', action: 'profiles.batch' });
    assert.equal(result.ok, false);
    assert.equal(result.error.code, 'keilSource');
    assert.equal(result.error.detail.line, 17);
});

test('MQTT disconnect bypasses a pending connect job while retaining the trust boundary', async () => {
    const workbench = new NoduWorkbench(), calls = [];
    let connected;
    workbench.cloud.handle = async action => {
        calls.push(action);
        if (action === 'cloud.mqtt.connect') await new Promise(resolve => { connected = resolve; });
        if (action === 'cloud.mqtt.disconnect') connected();
        return { action };
    };
    const host = { project: project(), request: async () => ({}), emit() {} };
    const pending = workbench.handle('cloud.mqtt.connect', {}, host);
    await new Promise(setImmediate);
    const result = await workbench.handle('cloud.mqtt.disconnect', {}, host);
    assert.equal(result.action, 'cloud.mqtt.disconnect');
    await pending;
    assert.deepEqual(calls, ['cloud.mqtt.connect', 'cloud.mqtt.disconnect']);
    await assert.rejects(workbench.handle('cloud.mqtt.disconnect', {}, { ...host, project: { ...project(), trusted: false } }), { code: 'untrusted' });
    await workbench.dispose();
});

test('cold project opening with a damaged toolkit preserves the metadata needed to reach repair', async t => {
    const directory = await fs.mkdtemp(path.join(os.tmpdir(), 'nodu-toolkit-cold-'));
    t.after(() => fs.rm(directory, { recursive: true, force: true }));
    await fs.writeFile(path.join(directory, 'nodu.json'), JSON.stringify({ schema: 1, kind: 'stm32-hal', name: 'Cold repair',
        target: { mcu: 'STM32F103C8Tx', board: 'chip-f103c8@1' }, build: { preset: 'debug' } }));
    const server = new NoduEmbeddedServer();
    server.request = async () => { throw Object.assign(new Error('共同工具包校验失败'), { code: 'toolkitDigest' }); };
    const opened = await server.call('openProject', { path: directory });
    assert.equal(opened.ok, true);
    assert.equal(opened.result.name, 'Cold repair');
    assert.equal(opened.result.toolkit.ok, false);
    assert.equal(opened.result.trusted, false);
    assert.equal(opened.result.buildStale, true);
    assert.equal(opened.result.currentBuild, null);
    assert.equal(opened.result.chip.id, 'STM32F103C8Tx');
    let action;
    server.workbench.handle = async (requested, _args, host) => { action = requested; assert.equal(host.project.toolkit.ok, false); return { repairReachable: true }; };
    const repair = await server.call('workbench', { path: directory, action: 'toolkits.repair' });
    assert.equal(action, 'toolkits.repair');
    assert.equal(repair.result.repairReachable, true);
    await fs.writeFile(path.join(directory, 'nodu.json'), JSON.stringify({ kind: 'stm32-hal', target: { mcu: '../outside', board: 'chip-f103c8@1' } }));
    const invalid = await server.call('openProject', { path: directory });
    assert.equal(invalid.ok, false);
    assert.equal(invalid.error.code, 'toolkitDigest');
});

test('cancelling one workbench job aborts only its linked build and sends a path-scoped coordinator cancellation', async t => {
    const server = new NoduEmbeddedServer(), jobs = new Map(), cancellations = [];
    const original = keil.buildWithKeil;
    t.after(() => { keil.buildWithKeil = original; });
    keil.buildWithKeil = async (project, _clean, host) => new Promise((resolve, reject) => {
        jobs.set(project.path, { resolve, signal: host.signal });
        host.signal.addEventListener('abort', () => reject(Object.assign(new Error('cancelled fixture build'), { code: 'cancelled' })), { once: true });
    });
    server.request = async (method, args) => {
        if (method === 'openProject') return { ...project(), path: args.path };
        if (method === 'cancel') cancellations.push(args);
        return { ok: true };
    };
    server.workbench.cloud.handle = async (_action, _args, host) => host.request('build', { path: host.project.path });
    const first = server.call('workbench', { path: '/fixture/a', action: 'cloud.query' });
    const second = server.call('workbench', { path: '/fixture/b', action: 'cloud.query' });
    await new Promise(setImmediate);
    assert.equal(jobs.size, 2);
    await server.call('workbench', { path: '/fixture/a', action: 'workbench.cancel' });
    const cancelled = await first;
    assert.equal(cancelled.ok, false);
    assert.equal(cancelled.error.code, 'cancelled');
    assert.equal(jobs.get('/fixture/a').signal.aborted, true);
    assert.equal(jobs.get('/fixture/b').signal.aborted, false);
    assert.deepEqual(cancellations, [{ queue: 'build', path: '/fixture/a' }]);
    jobs.get('/fixture/b').resolve({ ok: true });
    assert.equal((await second).ok, true);
    await server.onStop();
});

test('cancel during project preflight prevents the deferred workbench mutation from starting', async () => {
    const server = new NoduEmbeddedServer();
    let release, started = false;
    server.request = async method => {
        if (method === 'openProject') return new Promise(resolve => { release = resolve; });
        return { ok: true };
    };
    server.workbench.handle = async () => { started = true; return { ok: true }; };
    const pending = server.call('workbench', { path: '/fixture/project', action: 'cloud.set', params: { light: true } });
    await new Promise(setImmediate);
    await server.call('workbench', { path: '/fixture/project', action: 'workbench.cancel' });
    release(project());
    const result = await pending;
    assert.equal(started, false);
    assert.equal(result.ok, false);
    assert.equal(result.error.code, 'cancelled');
});
