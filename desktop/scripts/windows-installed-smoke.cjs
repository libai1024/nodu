// SPDX-License-Identifier: MIT
// Run via the installed Electron in Node mode. No serial ports or debug probes are used.
'use strict';
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { createHash } = require('node:crypto');
const { execFileSync } = require('node:child_process');
const root = path.dirname(process.execPath), app = path.join(root, 'resources/app');
const resources = path.join(app, 'node_modules/@scope/studio-extension/resources');
const version = fs.readFileSync(path.resolve(__dirname, '../../VERSION'), 'utf8').trim();

function size(directory) {
    let bytes = 0;
    for (const item of fs.readdirSync(directory, { withFileTypes: true })) {
        const file = path.join(directory, item.name);
        if (item.isDirectory()) bytes += size(file);
        else if (item.isFile()) bytes += fs.statSync(file).size;
    }
    return bytes;
}

async function main() {
    const info = JSON.parse(fs.readFileSync(path.join(app, 'build-info.json'), 'utf8'));
    assert.equal(info.sourceCommit, process.env.GITHUB_SHA);
    assert.equal(info.sourceDirty, false);
    assert.equal(info.version, version);
    assert.equal(info.profile, 'full');
    require('./package-stm32.cjs').validateToolkit(path.join(resources, 'toolkits/stm32/win32-x64'));
    const report = { version, commit: info.sourceCommit, installedBytes: size(root), stages: [] };
    const data = require(path.join(app, 'scripts/portable-profile.cjs')).configurePortableProfile({
        app: { isPackaged: true, setPath() {} }
    });
    assert.equal(data, path.join(root, 'Data'));
    assert.equal(size(data), 0);
    const cli = execFileSync(process.execPath, [path.join(resources, 'cli/nodu-cli.cjs'), 'version', '--json'], {encoding: 'utf8'});
    assert.equal(JSON.parse(cli.trim().split(/\r?\n/).at(-1)).result.version, version);
    const { NoduArduinoServer, createSourceProject, parseProjectRequest } = require('./packaged-arduino-acceptance-loader.cjs')(app);
    process.env.NODU_ARDUINO_RESOURCES = path.join(resources, 'arduino');
    process.env.NODU_ARDUINO_OFFLINE_BUNDLES = path.join(resources, 'arduino/offline');
    const service = new NoduArduinoServer();
    try {
        for (const chip of ['esp32c3', 'esp32s3']) {
            const { path: project } = await createSourceProject(parseProjectRequest({
                parent: process.env.NODU_PROJECTS_DIR, name: 'Hello_' + chip, chip, framework: 'arduino', template: 'hello'
            }));
            const result = await service.compile({ path: project, operationId: 'installed-' + chip });
            if (!result.ok) throw new Error(JSON.stringify([result.error, result.diagnostics?.slice(0, 3)]));
            const file = path.join(result.buildPath, path.basename(project) + '.ino.elf');
            assert.equal(createHash('sha256').update(fs.readFileSync(file)).digest('hex'), result.receipt.elfSha256);
            report.stages.push({ chip, dataBytes: size(data), totalBytes: size(root), elfSha256: result.receipt.elfSha256 });
            console.log(report.stages.at(-1));
        }
    } finally { await service.onStop(); }
    fs.writeFileSync(process.argv[2], JSON.stringify(report, null, 2) + '\n');
    console.log(report);
}
main().catch(error => { console.error(error); process.exitCode = 1; });
