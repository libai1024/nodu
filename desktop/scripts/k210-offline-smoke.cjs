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
module.exports = { inspectK210, verifyBase };
