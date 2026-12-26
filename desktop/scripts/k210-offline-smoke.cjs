// SPDX-License-Identifier: MIT
// Use only the shipped generator and device service help. No device discovery or serial calls.
'use strict';
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { execFileSync } = require('node:child_process');
const { createHash } = require('node:crypto');
const sha = file => createHash('sha256').update(fs.readFileSync(file)).digest('hex');
const json = file => JSON.parse(fs.readFileSync(file, 'utf8'));

function verifyBase(app, host) {
    const resources = path.join(app, 'node_modules/@scope/studio-extension/resources');
    const root = path.join(resources, 'arduino/offline');
    const pin = json(path.join(root, 'required.json')).optionalPack;
    const info = json(path.join(app, 'build-info.json'));
    assert.equal(info.profile, 'base');
    assert.equal(pin.schema, 2);
    assert.equal(pin.host, host);
    assert.equal(pin.version, info.version);
    assert.equal(pin.sha256, info.esp32Package);
    assert.match(pin.sha256, /^[0-9a-f]{64}$/);
    assert.match(pin.storageKey, /^[0-9a-f]{64}$/);
    assert.notEqual(pin.storageKey, pin.sha256);
    const file = path.join(root, host, 'manifest.json');
    assert.equal(pin.manifestSha256, sha(file));
    const manifest = json(file);
    assert.equal(manifest.host, host);
    assert.equal(manifest.releaseReady, true);
    assert.deepEqual(fs.readdirSync(path.join(root, host)).sort(), ['manifest.json', 'sources']);
    assert.deepEqual(fs.readdirSync(path.join(root, host, 'sources')), ['CORRESPONDING-SOURCES.json']);
    assert.deepEqual(fs.readdirSync(path.join(resources, 'bin', host)).filter(name => /^arduino-/i.test(name)), []);
    return pin;
}

// Exercise the installed backend with the same file inventory and a different
// transport identity. No application metadata or user resources are edited.
async function verifyPackReuse(app, home, pin) {
    const { readArduinoOfflineManifest, installedArduinoPack, verifiedPackEditor } = require('./packaged-arduino-acceptance-loader.cjs')(app);
    const offline = path.join(app, 'node_modules/@scope/studio-extension/resources/arduino/offline');
    const { pack } = await readArduinoOfflineManifest(offline, pin.host);
    assert.equal(pack.storageKey, pin.storageKey);
    const dir = path.join(home, 'offline-packs', pin.storageKey);
    const receipt = path.join(dir, '.verified');
    const before = fs.statSync(receipt);
    const repacked = { ...pack, sha256: createHash('sha256').update('different ZIP').digest('hex') };
    const reuse = await installedArduinoPack(home, repacked);
    assert.equal(reuse.prefix, 'offline-packs/' + pin.storageKey);
    assert.equal(await verifiedPackEditor(home, repacked), path.join(dir, 'editor'));
    const after = fs.statSync(receipt);
    assert.deepEqual([after.ino, after.ctimeMs, after.size], [before.ino, before.ctimeMs, 64]);
    assert.deepEqual(fs.readdirSync(path.dirname(dir)), [pin.storageKey]);
    return { storageKey: pin.storageKey, simulatedRepack: true, directories: 1, unchangedReceipt: true, editorVerified: true };
}

async function inspectK210(app, parent, home) {
    const { createSourceProject, parseProjectRequest } = require('./packaged-arduino-acceptance-loader.cjs')(app);
    const host = process.platform + '-' + process.arch;
    const device = path.join(app, 'node_modules/@scope/studio-extension/resources/bin', host,
        'nodu-device' + (process.platform === 'win32' ? '.exe' : ''));
    const unused = () => assert.ok(!fs.existsSync(home) || !fs.readdirSync(home).length, 'K210 should not seed ESP32');
    unused();
    const result = { templates: [], deviceSha256: sha(device), help: false, hardwareAccessed: false };
    for (const template of ['hello', 'empty']) {
        const name = 'K210_' + template;
        const project = await createSourceProject(parseProjectRequest({ parent, name, template, chip: 'k210' }));
        const metadata = json(path.join(project.path, 'nodu.json'));
        assert.deepEqual(metadata, { schema: 1, name, kind: 'k210-maixpy', target: { mcu: 'k210' } });
        const script = path.join(project.path, 'main.py');
        assert.match(fs.readFileSync(script, 'utf8'), template === 'hello' ? /Hello, K210!/ : /MaixPy/);
        result.templates.push({ template, sourceSha256: sha(script) });
    }
    const help = execFileSync(device, ['--help'], { encoding: 'utf8', timeout: 15_000, windowsHide: true });
    assert.match(help, /usage: nodu-device/);
    result.help = true;
    unused();
    return result;
}
module.exports = { inspectK210, verifyBase, verifyPackReuse };
