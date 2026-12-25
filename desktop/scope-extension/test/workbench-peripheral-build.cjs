// SPDX-License-Identifier: MIT
// Opt-in real ARM GCC integration. Uses disposable projects and never touches hardware.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const os = require('node:os');
const path = require('node:path');
const { spawn } = require('node:child_process');
const { createInterface } = require('node:readline');
const { handlePeripherals } = require('../lib/node/nodu-peripherals');
const { newPeripheral } = require('../lib/common/nodu-peripheral');
const toolkit = process.env.NODU_PERIPHERAL_TOOLKIT;
test('generated component pack and five single-module test projects build on F103 and F407', { skip: !toolkit, timeout: 240000 }, async t => {
    const root = await fs.mkdtemp(path.join(os.tmpdir(), 'nodu-peripheral-gcc-'));
    const resources = path.resolve(__dirname, '../resources');
    const binary = process.env.NODU_PERIPHERAL_NATIVE || path.resolve(__dirname, '../../native/target/release/nodu-embedded');
    const child = spawn(binary, ['--resources', path.join(resources, 'stm32'), '--toolkit', toolkit, '--data-dir', path.join(root, 'native-data')]);
    const pending = new Map();
    let next = 0, stderr = '';
    child.stderr.on('data', bytes => { stderr += bytes; });
    child.on('error', error => { for (const callback of pending.values()) { callback.reject(error); } pending.clear(); });
    child.on('exit', code => { for (const callback of pending.values()) { callback.reject(Error(`native exit ${code}: ${stderr}`)); } pending.clear(); });
    const reader = createInterface({ input: child.stdout });
    reader.on('line', line => {
        const message = JSON.parse(line), callback = pending.get(message.id);
        if (!callback) { return; }
        pending.delete(message.id); clearTimeout(callback.timer);
        if (message.error) { callback.reject(Error(`${message.error}\n${JSON.stringify(message.detail)}`)); }
        else { callback.resolve(message.result); }
    });
    const request = (method, args) => new Promise((resolve, reject) => {
        const id = ++next;
        const timer = setTimeout(() => { pending.delete(id); reject(Error(`timeout ${method}`)); }, 90000);
        pending.set(id, { resolve, reject, timer }); child.stdin.write(JSON.stringify({ id, method, args }) + '\n');
    });
    t.after(async () => { child.stdin.end(); child.kill(); reader.close(); for (const callback of pending.values()) { clearTimeout(callback.timer); } await fs.rm(root, { recursive: true, force: true }); });
    for (const board of ['chip-f103c8@1', 'chip-f407zg@1']) {
        const project = await request('createProject', { parent: root, name: board.split('@')[0], board, template: 'uart-hello', method: 'stlink' });
        const host = { project, resources, toolkit, dataDir: path.join(root, 'workbench-data'), request, emit() {} };
        const components = ['ssd1306', 'dht11', 'bh1750', 'relay', 'buzzer'].map(kind => newPeripheral(kind, 1));
        const wiring = { schema: 1, components, reservations: [] };
        const preview = await handlePeripherals('peripherals.preview', { wiring }, host);
        assert.deepEqual(preview.errors, []);
        await handlePeripherals('peripherals.apply', { wiring, token: preview.token }, host);
        const result = await request('build', { path: project.path });
        assert.equal(result.ok, true, JSON.stringify(result));
        assert.equal(result.warnings, 0, JSON.stringify(result.diagnostics));
        t.diagnostic(`${board} full component pack built; Flash ${result.capacity.FLASH.used}, RAM ${result.capacity.RAM.used}`);
        for (const component of components) {
            const prepared = await handlePeripherals('peripherals.prepareTest', { component: component.id }, host);
            assert.equal(prepared.build.ok, true, JSON.stringify(prepared.build));
            assert.equal(prepared.build.warnings, 0, JSON.stringify(prepared.build.diagnostics));
            assert.notEqual(prepared.path, project.path);
            t.diagnostic(`${board} ${component.kind} test firmware built`);
        }
    }
});
