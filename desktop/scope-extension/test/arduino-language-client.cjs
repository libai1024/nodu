// SPDX-License-Identifier: MIT
'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const START = 'nodu.arduino.language.start';
const STOP = 'nodu.arduino.language.stop';
const RESTART = 'nodu.arduino.language.restart';

const deferred = () => {
    let resolve, reject;
    const promise = new Promise((a, b) => { resolve = a; reject = b; });
    return { promise, resolve, reject };
};
const settle = async () => {
    for (let i = 0; i < 6; i++) {
        await new Promise(resolve => setImmediate(resolve));
    }
};

function harness(initialPath = '/Users/wangwei/Project/202613001Y-基于ESP32的移动式洗手台系统设计与实现/esp32_firmware') {
    const events = new Map();
    const commands = new Map();
    const specCalls = [];
    const executed = [];
    const reports = [];
    const records = [];
    const resolved = [];
    const timers = [];
    let now = 0;
    let available = true;
    let pluginRegistered = true;
    let disposed = 0;
    const exports = {};

    class DisposableCollection {
        values = [];
        push(value) { this.values.push(value); }
        dispose() { this.values.splice(0).forEach(value => value.dispose()); }
    }

    const signal = name => listener => {
        events.set(name, listener);
        return { dispose() { events.delete(name); disposed++; } };
    };

    const sandbox = {
        exports,
        Object,
        Promise,
        Error,
        String,
        Date: { now: () => now },
        setTimeout(fn, delay) {
            const token = { fn, at: now + delay };
            timers.push(token);
            return token;
        },
        clearTimeout(token) {
            const idx = timers.indexOf(token);
            if (idx >= 0) { timers.splice(idx, 1); }
        },
        require(name) {
            if (name.includes('inversify')) { return { inject: () => () => {}, injectable: () => target => target }; }
            if (name === '@theia/core/lib/common') { return { DisposableCollection }; }
            if (name.includes('ws-connection-provider')) { return { WebSocketConnectionProvider: class {} }; }
            if (name.includes('file-service')) { return { FileService: class {} }; }
            if (name.endsWith('nodu-arduino-language-protocol')) {
                return require('../lib/common/nodu-arduino-language-protocol');
            }
            if (name.endsWith('nodu-arduino-model')) { return { NoduArduinoModel: class {} }; }
            if (name.endsWith('nodu-diagnostics')) { return { NoduDiagnostics: class {} }; }
            throw new Error(`Unexpected require: ${name}`);
        },
    };

    vm.runInNewContext(
        fs.readFileSync(path.join(__dirname, '../lib/browser/nodu-arduino-language-client.js'), 'utf8'),
        sandbox
    );

    const client = new exports.NoduArduinoLanguageClient();
    const h = {
        client,
        specCalls,
        executed,
        reports,
        records,
        resolved,
        commands,
        events,
        get available() { return available; },
        set available(value) { available = value; },
        get pluginRegistered() { return pluginRegistered; },
        set pluginRegistered(value) { pluginRegistered = value; },
        get disposed() { return disposed; },
        spec: async ({ path: projectPath }) => ({
            ok: true,
            command: '/tools/arduino-language-server',
            args: ['-fqbn', 'esp32:esp32:esp32s3'],
            project: projectPath,
            fingerprint: `fp:${projectPath}`,
            incrementalSync: true,
        }),
        start: async () => {},
        stop: async () => {},
        async advance(ms) {
            now += ms;
            while (true) {
                const due = timers.filter(t => t.at <= now);
                if (!due.length) { break; }
                for (const timer of due) {
                    const idx = timers.indexOf(timer);
                    if (idx >= 0) { timers.splice(idx, 1); }
                    timer.fn();
                }
                await settle();
            }
            await settle();
        },
        changeProject(nextPath, overrides = {}) {
            client.model.path = nextPath;
            client.model.project = nextPath
                ? { ready: true, fqbn: 'esp32:esp32:esp32s3', ...overrides }
                : undefined;
            events.get('model')?.();
        },
        touchSketchYaml(projectPath = client.model.path) {
            events.get('files')?.({
                changes: [{ resource: { path: { fsPath: () => `${projectPath}/sketch.yaml` } } }],
            });
        },
        begin() {
            client.onStart();
            return client.chain;
        },
        restart() {
            return commands.get(RESTART).execute();
        },
    };

    client.model = {
        path: initialPath,
        busy: false,
        libraryRevision: 0,
        project: initialPath ? { ready: true, fqbn: 'esp32:esp32:esp32s3' } : undefined,
        onDidChange: signal('model'),
    };
    client.connection = {
        createProxy: () => ({
            spec: req => {
                specCalls.push(req.path);
                return h.spec(req);
            },
        }),
    };
    client.files = { onDidFilesChange: signal('files') };
    client.registry = {
        getCommand: id => (id === START && pluginRegistered ? { id: START } : undefined),
        getActiveHandler: id => (id === START && available ? { execute() {} } : undefined),
        registerCommand(command, handler) { commands.set(command.id, handler); },
    };
    client.commands = {
        async executeCommand(id, spec) {
            executed.push({ id, spec });
            return id === START ? h.start(spec) : h.stop();
        },
    };
    client.diagnostics = {
        record: (...args) => records.push(args),
        report: failure => reports.push(failure),
        resolve: (...args) => resolved.push(args),
    };
    client.registerCommands(client.registry);
    return h;
}

test('delayed plugin deployment waits up to 30s and starts once for non-ASCII ESP32 project paths', async () => {
    const h = harness();
    h.available = false;
    h.begin();
    await settle();
    assert.equal(h.executed.length, 0);
    assert.equal(h.reports.length, 0);

    await h.advance(15_000);
    assert.equal(h.executed.length, 0);

    h.available = true;
    await h.advance(100);
    await h.client.chain;
    assert.equal(h.executed.length, 1);
    assert.equal(h.executed[0].id, START);
    assert.match(h.executed[0].spec.project, /基于ESP32的移动式洗手台系统设计与实现/);
    assert.equal(h.resolved.length, 1);
});

test('readiness timeout distinguishes missing nodu-arduino-language plugin from slow plugin host and recovers on restart', async () => {
    const missing = harness('/esp32/missing-plugin');
    missing.available = false;
    missing.pluginRegistered = false;
    missing.begin();
    await settle();
    await missing.advance(30_000);
    await missing.client.chain;
    assert.equal(missing.reports.length, 1);
    assert.equal(missing.reports[0].message, 'Arduino 编辑器服务未启动');
    assert.equal(missing.reports[0].error.code, 'ARDUINO_PLUGIN_MISSING');
    assert.match(missing.reports[0].error.message, /nodu-arduino-language/);

    const slow = harness('/esp32/slow-host');
    slow.available = false;
    slow.pluginRegistered = true;
    slow.begin();
    await settle();
    await slow.advance(30_000);
    await slow.client.chain;
    assert.equal(slow.reports.length, 1);
    assert.equal(slow.reports[0].error.code, 'ARDUINO_PLUGIN_NOT_READY');
    assert.equal(slow.reports[0].context.stage, '启动插件');

    slow.available = true;
    await slow.restart();
    assert.equal(slow.executed.length, 1);
    assert.equal(slow.resolved[0][1], '/esp32/slow-host');
    assert.equal(slow.reports[0].isCurrent(), false);
});

test('transient NO_ACTIVE_HANDLER on start retries automatically while real ALS startup error fails fast', async () => {
    const h = harness('/esp32/reconnect');
    let attempts = 0;
    h.start = async () => {
        if (++attempts === 1) {
            throw Object.assign(new Error('bridge revoked'), { code: 'NO_ACTIVE_HANDLER' });
        }
    };
    h.begin();
    await settle();
    assert.equal(attempts, 1);
    await h.advance(100);
    await h.client.chain;
    assert.equal(attempts, 2);
    assert.equal(h.reports.length, 0);

    const failed = harness('/esp32/als-crash');
    failed.start = async () => { throw new Error('als binary failed'); };
    await failed.begin();
    assert.equal(failed.executed.length, 1);
    assert.equal(failed.reports.length, 1);
});

test('missing stop bridge after plugin-host reconnect does not permanently brick subsequent starts', async () => {
    const h = harness('/esp32/one');
    await h.begin();
    h.stop = async () => {
        throw Object.assign(new Error('plugin host restarted'), { code: 'NO_ACTIVE_HANDLER' });
    };
    h.changeProject('/esp32/two');
    await h.client.chain;
    assert.deepEqual(h.executed.map(call => call.id), [START, STOP, START]);
    assert.equal(h.executed[2].spec.project, '/esp32/two');
    assert.equal(h.reports.length, 0);
});

test('superseded in-flight start is stopped before the next project session starts', async () => {
    const h = harness('/esp32/a');
    const held = deferred();
    h.start = spec => (spec.project === '/esp32/a' ? held.promise : Promise.resolve());
    h.begin();
    await settle();
    h.changeProject('/esp32/b');
    held.resolve();
    await h.client.chain;
    assert.deepEqual(h.executed.map(call => call.id), [START, STOP, START]);
    assert.deepEqual(h.resolved.map(args => args[1]), ['/esp32/b']);
});

test('sketch.yaml edits debounce session refresh and teardown cancels readiness cleanly', async () => {
    const h = harness('/esp32/sketch');
    await h.begin();
    assert.deepEqual(h.executed.map(call => call.id), [START]);

    h.touchSketchYaml('/esp32/sketch');
    await h.advance(500);
    await h.client.chain;
    assert.deepEqual(h.executed.map(call => call.id), [START, STOP, START]);

    h.client.onStop();
    await settle();
    assert.equal(h.disposed, 2);
    assert.equal(h.commands.get(RESTART).isEnabled(), false);
    assert.deepEqual(h.executed.map(call => call.id), [START, STOP, START, STOP]);
});
