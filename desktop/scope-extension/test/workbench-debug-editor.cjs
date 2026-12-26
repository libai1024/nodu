// SPDX-License-Identifier: MIT
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const ts = require('typescript');
const vm = require('node:vm');
const { URI, Emitter } = require('@theia/core/lib/common');
const { SourceBreakpoint } = require('@theia/debug/lib/browser/breakpoint/breakpoint-marker');

function fixture() {
    // Load only the binding layer, with the real Theia URI and source breakpoint model.
    const filename = path.join(__dirname, '../src/browser/nodu-source-debug.ts');
    const code = ts.transpileModule(fs.readFileSync(filename, 'utf8'), { compilerOptions: {
        target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS, experimentalDecorators: true,
    } }).outputText;
    const exports = {};
    vm.runInNewContext(code, { exports, require(id) {
        if (id.endsWith('inversify')) return { inject: () => () => {}, injectable: () => target => target };
        if (id.endsWith('debug-commands')) return { DebugCommands: { START: { id: 'start' } } };
        if (id.endsWith('breakpoint-marker')) return { SourceBreakpoint };
        if (id.endsWith('/common')) return { URI, Emitter };
        if (id.endsWith('nodu-embedded-commands')) return { C_COMMANDS: { build: 'build', flash: 'flash' } };
        return {};
    } });
    const controller = new exports.NoduSourceDebug(), events = new Emitter(), markers = new Emitter();
    const calls = [], points = [], actions = new Map(), messages = [];
    let dirty = false;
    const emit = (state, pauseId) => events.fire({ event: 'debug.state', data: {
        state, pauseId, path: '/project', sessionId: 's', verified: true, bundle: 'a',
    } });
    controller.manager = {
        onDidChangeMarkers: markers.event, breakpointsEnabled: true, getBreakpoints: () => points,
        addBreakpoint(origin) {
            points.push({ origin, uri: new URI(origin.uri), enabled: true }); markers.fire(new URI(origin.uri));
        },
        removeBreakpoint(bp) { points.splice(points.indexOf(bp), 1); markers.fire(bp.uri); },
    };
    controller.messages = { warn: m => messages.push(m), error: m => messages.push(m) };
    controller.model = {
        isC: true, project: { path: '/project', trusted: true, currentBuild: { bundle: 'a' } },
        onDidEvent: events.event, onDidChange: new Emitter().event,
        toLocal: file => file, hasUnsavedSources: () => dirty,
        async call(method, args) {
            calls.push(args);
            assert.equal(method, 'workbench');
            if (args.action === 'debug.status') return { state: 'closed' };
            if (args.action === 'debug.start') { emit('stopped', 1); return controller.state; }
            if (args.action === 'debug.setBreakpoints') return args.breakpoints.map(p => ({ id: p.id, actualLine: p.line, verified: true }));
            if (args.action === 'debug.continue') emit('running', args.pauseId);
        },
    };
    controller.registerCommands({
        registerCommand: ({ id }, handler) => actions.set(id, handler.execute),
        registerHandler: (id, handler) => actions.set(id, handler.execute),
        executeCommand: async id => { calls.push({ action: id }); },
    });
    controller.onStart();
    return { controller, actions, calls, messages, emit, dirty: () => { dirty = true; } };
}
const tick = () => new Promise(resolve => setImmediate(resolve));
test('F5 waits for editor breakpoints, removes the last one on pause, and never downloads', async () => {
    const { controller, actions, calls, emit, messages } = fixture();
    await tick();
    controller.add('Core/Src/main.c', 10, 'counter == 3');
    await actions.get('start')();
    const sync = calls.find(call => call.action === 'debug.setBreakpoints');
    assert.equal(sync.file, 'Core/Src/main.c');
    assert.equal(sync.breakpoints[0].line, 10);
    assert.equal(sync.breakpoints[0].condition, 'counter == 3');
    assert.equal(sync.pauseId, 1);
    assert.equal(calls.at(-1).action, 'debug.continue');
    assert.equal(controller.state.state, 'running');
    controller.remove(sync.breakpoints[0].id);
    await tick();
    assert.equal(calls.at(-1).action, 'debug.continue');
    emit('stopped', 2); await tick();
    assert.equal(calls.at(-1).file, 'Core/Src/main.c');
    assert.equal(calls.at(-1).breakpoints.length, 0);
    assert.equal(calls.at(-1).pauseId, 2);
    assert.ok(!calls.some(c => c.action === 'flash'));
    assert.deepEqual(messages, []);
});
test('a changed source blocks stepping and breakpoints outside the active project stay local', async () => {
    const { controller, actions, calls, dirty, messages } = fixture();
    await tick();
    controller.manager.addBreakpoint(SourceBreakpoint.create(URI.fromFilePath('/elsewhere/main.c'), { line: 12 }));
    await actions.get('nodu.debug.start')();
    assert.equal(controller.state.state, 'stopped');
    dirty();
    await actions.get('nodu.debug.stepOver')();
    assert.match(messages.at(-1), /源码/);
    assert.ok(!calls.some(c => c.action === 'debug.setBreakpoints' || c.action === 'debug.stepOver'));
});
