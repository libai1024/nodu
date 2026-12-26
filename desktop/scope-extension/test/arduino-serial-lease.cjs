// SPDX-License-Identifier: MIT
require('reflect-metadata');
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const os = require('node:os');
const path = require('node:path');
const { createHash } = require('node:crypto');
const { captureBuild, projectRecord, atomicRecord } = require('../lib/node/nodu-arduino-records');
const { NoduArduinoServer } = require('../lib/node/nodu-arduino-server');
const { arduinoInputDigest } = require('../lib/node/nodu-arduino-project');
const port = { path: '/dev/cu.nodu-audit-original', vid: 0x303a, pid: 0x1001, serial_number: 'AUDIT-UNIQUE-01' };
async function arduinoFixture(t, embedded) {
    const dir = await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(), 'nodu-lease-audit-')));
    t.after(() => fs.rm(dir, { recursive: true, force: true }));
    const project = path.join(dir, 'hello'), artifacts = path.join(dir, 'build');
    await fs.mkdir(project); await fs.mkdir(artifacts);
    await fs.writeFile(path.join(project, 'nodu.json'), JSON.stringify({ kind: 'esp32-arduino', target: { mcu: 'esp32c3' } }));
    await fs.writeFile(path.join(project, 'hello.ino'), 'void setup() {}\nvoid loop() {}\n');
    await fs.writeFile(path.join(project, 'sketch.yaml'), 'default_profile: nodu\nprofiles:\n  nodu:\n    fqbn: esp32:esp32:esp32c3\n    platforms:\n      - platform: esp32:esp32 (3.3.12)\n        platform_index_url: https://espressif.github.io/arduino-esp32/package_esp32_index.json\n');
    const header = Buffer.alloc(48); header[0] = 0xe9; header[1] = 1; header[23] = 1;
    header.writeUInt16LE(5, 12); header.writeUInt32LE(4, 28); header.set([1, 2, 3, 4], 32); header[47] = 0xef ^ 1 ^ 2 ^ 3 ^ 4;
    const image = Buffer.concat([header, createHash('sha256').update(header).digest()]);
    await fs.writeFile(path.join(artifacts, 'hello.ino.bin'), image); await fs.writeFile(path.join(artifacts, 'hello.ino.bootloader.bin'), image);
    await fs.writeFile(path.join(artifacts, 'build.options.json'), JSON.stringify({ fqbn: 'esp32:esp32:esp32c3', sketchLocation: project }));
    await fs.writeFile(path.join(artifacts, 'flash_args'), '--flash-mode dio --flash-freq 80m --flash-size 4MB\n0x0 hello.ino.bootloader.bin\n0x10000 hello.ino.bin\n');
    const server = new NoduArduinoServer();
    server.directory = () => path.join(dir, 'home'); server.embedded = embedded;
    server.checkCli = async () => undefined;
    const digest = await arduinoInputDigest(project), buildToken = require('node:crypto').randomUUID();
    const fqbn = 'esp32:esp32:esp32c3';
    const saved = await captureBuild(server.directory(), { path: project, chip: 'esp32c3', coreVersion: '3.3.12', fqbn }, buildToken, artifacts, digest);
    server.builds.set(buildToken, { path: project, ...saved, digest, fqbn });
    server.run = () => assert.fail('Desktop must never spawn a serial uploader');
    t.after(() => server.onStop());
    return { server, saved, request: { path: project, operationId: 'private-id', journalId: 'audit-upload', port: port.path, buildToken,
        identity: { path: port.path, vid: port.vid, pid: port.pid, serialNumber: port.serial_number } } };
}

const success = { operationId: 'audit-upload', writeOutcome: 'toolSucceeded', verification: 'toolVerified', monitor: 'restored' };
test('desktop submits a typed plan with the public ID and looks up the same journal after a lost reply', async t => {
    const calls = [];
    const { server, request, saved } = await arduinoFixture(t, { async arduinoOperation(method, args) {
        calls.push({ method, args });
        if (method === 'arduinoUpload') {
            const link = path.join(projectRecord(server.directory(), args.project), 'last-upload.json');
            await assert.rejects(fs.stat(link), { code: 'ENOENT' });
            await atomicRecord(link, { operationId: args.operationId, buildId: args.buildId });
            throw new Error('lost response');
        }
        return success;
    } });
    const result = await server.upload(request);
    assert.equal(result.ok, true, result.error);
    assert.equal(result.monitorRestored, true);
    assert.deepEqual(await server.lastUpload(request.path), success);
    assert.deepEqual(calls.map(c => c.method), ['arduinoUpload', 'arduinoOperation', 'arduinoOperation']);
    assert.ok(calls.every(c => c.args.operationId === request.journalId));
    assert.deepEqual(calls[0].args.port, port);
    assert.deepEqual(calls[0].args.files, saved.files);
    assert.equal(calls[0].args.buildId, request.buildToken);
    assert.ok(!('cliPath' in calls[0].args));
});
test('ambiguous device outcome never retries the write or reports cancellation', async t => {
    let calls = 0;
    const { server, request } = await arduinoFixture(t, { async arduinoOperation() { calls++; throw new Error('connection lost'); } });
    const result = await server.upload(request);
    assert.equal(result.operation.writeOutcome, 'unknown');
    assert.equal(result.ok, false); assert.ok(!result.cancelled); assert.equal(calls, 2);
});
test('a busy window cannot replace the upload recorded by the coordinator', async t => {
    const { server, request } = await arduinoFixture(t, { async arduinoOperation(method, args) {
        if (method === 'arduinoUpload') throw Object.assign(new Error('busy'), { code: 'deviceBusy' });
        return { operationId: args.operationId };
    } });
    const link = path.join(projectRecord(server.directory(), request.path), 'last-upload.json');
    await atomicRecord(link, { operationId: 'owner', buildId: 'earlier' });
    assert.equal((await server.upload(request)).ok, false);
    assert.equal((await server.lastUpload(request.path)).operationId, 'owner');
});
test('stop after handoff interrupts monitor restore only', async t => {
    const entered = Promise.withResolvers(), released = Promise.withResolvers();
    const { server, request } = await arduinoFixture(t, { async arduinoOperation(method, args) {
        assert.equal(args.operationId, 'audit-upload');
        if (method === 'arduinoStopRestore') { released.resolve(); return {}; }
        entered.resolve(); await released.promise; return { ...success, monitor: 'cancelled' };
    } });
    const pending = server.upload(request);
    await Promise.race([entered.promise, pending.then(r => assert.fail(r.error))]);
    await server.cancel(request.operationId);
    const result = await pending;
    assert.equal(result.ok, true); assert.equal(result.monitorRestored, false);
    assert.equal(result.operation.monitor, 'cancelled');
});
test('identity mismatch, source edits and modified snapshots are rejected before the device RPC', async t => {
    let called = false;
    const { server, request, saved } = await arduinoFixture(t, { async arduinoOperation() { called = true; } });
    assert.match((await server.upload({ ...request, port: 'COM12' })).error, /串口/);
    const sketch = path.join(request.path, 'hello.ino'), code = await fs.readFile(sketch);
    await fs.appendFile(sketch, '// stale');
    assert.match((await server.upload(request)).error, /重新编译/);
    await fs.writeFile(sketch, code);
    await fs.appendFile(path.join(saved.directory, 'hello.ino.bin'), 'modified');
    assert.match((await server.upload(request)).error, /重新编译/);
    assert.ok(!called);
});
