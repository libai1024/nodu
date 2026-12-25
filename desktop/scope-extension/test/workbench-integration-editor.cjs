// SPDX-License-Identifier: MIT
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
class Empty {}

/** Execute the compiled production model with UI services replaced at its DI seam. */
function fixture() {
    const exports = {}, lib = path.join(__dirname, '../lib/browser');
    vm.runInNewContext(fs.readFileSync(path.join(lib, 'nodu-embedded-model.js'), 'utf8'), {
        exports, Date, Promise, Error, Set, Map, TextDecoder, TextEncoder, Uint8Array, crypto: require('node:crypto').webcrypto,
        setInterval: () => 0, clearInterval() {}, setTimeout, clearTimeout,
        require(id) {
            if (id.includes('inversify')) return { inject: () => () => {}, injectable: () => value => value, postConstruct: () => () => {} };
            if (id.startsWith('../common/')) return require(path.resolve(lib, id));
            if (id.endsWith('/event')) return { Emitter: class { event() {} fire() {} } };
            return new Proxy({}, { get: () => Empty });
        },
    });
    const model = new exports.NoduEmbeddedModel(), calls = [];
    model.project = { path: '/project', trusted: true, chip: { id: 'STM32F103C8Tx' }, manifest: { build: {} } };
    model.editors = { all: [] };
    model.call = async (method, args) => { calls.push({ method, args }); return { requestedLeaseId: null, expiresAt: null }; };
    function editor(file, options = {}) {
        const changes = [];
        const control = { readOnly: !!options.readOnly, getRawOptions() { return { readOnly: this.readOnly }; }, updateOptions(value) { this.readOnly = value.readOnly; changes.push(value.readOnly); } };
        const widget = { isDisposed: !!options.disposed, saveable: { dirty: !!options.dirty }, editor: { uri: { path: { fsPath: () => file } }, ...(options.unsupported ? {} : { getControl: () => control }) } };
        model.editors.all.push(widget);
        return { widget, control, changes };
    }
    return { model, calls, editor };
}

test('ordinary native STM32 projects without adapters publish editor presence and dirty state', async () => {
    const f = fixture();
    const source = f.editor('/project/Core/Src/main.c');
    f.editor('/other/main.c', { dirty: true });
    f.editor('/project/build/debug/generated.c', { dirty: true });
    f.editor('/project/App/closed.c', { dirty: true, disposed: true });
    await f.model.pulseSharedEditor();
    assert.equal(f.calls.length, 1);
    assert.equal(f.calls[0].method, 'editorPulse');
    assert.equal(f.calls[0].args.path, '/project');
    assert.deepEqual(Array.from(f.calls[0].args.dirty), []);
    assert.equal(f.model.project.manifest.build.adapter, undefined);
    source.widget.saveable.dirty = true;
    await f.model.pulseSharedEditor();
    assert.deepEqual(Array.from(f.calls[1].args.dirty), ['*']);
});

test('editor lease locks actual Monaco controls before ACK and restores their original readOnly state on release', async () => {
    const f = fixture(), writable = f.editor('/project/Core/Src/main.c'), originalReadOnly = f.editor('/project/Board/board.c', { readOnly: true }), outside = f.editor('/other/file.c');
    let leased = true;
    f.model.call = async (method, args) => {
        f.calls.push({ method, args });
        if (args.ready) {
            assert.equal(writable.control.readOnly, true);
            assert.equal(originalReadOnly.control.readOnly, true);
            assert.equal(outside.control.readOnly, false);
        }
        return leased ? { requestedLeaseId: 'lease-1', expiresAt: Date.now() + 8000 } : { requestedLeaseId: null, expiresAt: null };
    };
    await f.model.pulseSharedEditor();
    assert.equal(f.calls.length, 2);
    assert.equal(f.calls[1].args.leaseId, 'lease-1');
    assert.equal(f.calls[1].args.ready, true);
    leased = false;
    await f.model.pulseSharedEditor();
    assert.equal(writable.control.readOnly, false);
    assert.equal(originalReadOnly.control.readOnly, true);
    assert.equal(f.model.sharedControls.size, 0);
});

test('unsupported editors never acknowledge a lease as protected', async () => {
    const f = fixture(); f.editor('/project/App/custom.c', { unsupported: true });
    f.model.call = async (method, args) => { f.calls.push({ method, args }); return { requestedLeaseId: 'unsupported', expiresAt: Date.now() + 8000 }; };
    await f.model.pulseSharedEditor();
    assert.equal(f.calls[1].args.ready, false);
});

test('dirty editor changes are re-read before the second lease acknowledgement', async () => {
    const f = fixture(), source = f.editor('/project/Core/Src/main.c');
    f.model.call = async (method, args) => {
        f.calls.push({ method, args });
        source.widget.saveable.dirty = true;
        return { requestedLeaseId: 'dirty', expiresAt: Date.now() + 8000 };
    };
    await f.model.pulseSharedEditor();
    assert.deepEqual(Array.from(f.calls[0].args.dirty), []);
    assert.deepEqual(Array.from(f.calls[1].args.dirty), ['*']);
});

test('lease expiration restores controls even when the coordinator is unavailable', async () => {
    const f = fixture(), source = f.editor('/project/Core/Src/main.c');
    f.model.sharedLease = { id: 'expired', expires: Date.now() + 8000 };
    f.model.syncSharedReadOnly(); assert.equal(source.control.readOnly, true);
    f.model.sharedLease.expires = Date.now() - 1;
    f.model.call = async () => { throw Error('service offline'); };
    await f.model.pulseSharedEditor();
    assert.equal(source.control.readOnly, false);
    assert.equal(f.model.sharedFlight, false);
});

test('project switching closes old presence and a late lease cannot ACK controls from the new project', async () => {
    const f = fixture(), old = f.editor('/project/Core/Src/main.c'), next = f.editor('/next/Core/Src/main.c');
    let release;
    f.model.call = async (method, args) => {
        f.calls.push({ method, args });
        if (method === 'editorPulse' && f.calls.length === 1) return new Promise(resolve => { release = resolve; });
        return { requestedLeaseId: null, expiresAt: null };
    };
    const pending = f.model.pulseSharedEditor();
    await new Promise(setImmediate);
    f.model.project = { ...f.model.project, path: '/next' };
    f.model.detection++;
    release({ requestedLeaseId: 'old-project-lease', expiresAt: Date.now() + 8000 });
    await pending;
    assert(!f.calls.some(call => call.args.path === '/project' && call.args.ready === true));
    assert.equal(next.control.readOnly, false);
    assert.equal(old.control.readOnly, false);
    await f.model.pulseSharedEditor();
    assert(f.calls.some(call => call.method === 'editorClose' && call.args.path === '/project'));
    assert(f.calls.some(call => call.method === 'editorPulse' && call.args.path === '/next'));
});
