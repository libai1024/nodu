// SPDX-License-Identifier: MIT
// Run via the installed Electron in Node mode. No serial ports or debug probes are used.
'use strict';
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { createHash } = require('node:crypto');
const { execFileSync } = require('node:child_process');
const { size, measureSpace } = require('./arduino-space.cjs');
const root = path.dirname(process.execPath), app = path.join(root, 'resources/app');
const resources = path.join(app, 'node_modules/@scope/studio-extension/resources');
const version = fs.readFileSync(path.resolve(__dirname, '../../VERSION'), 'utf8').trim();

async function exercise(profileRoot, first, installedBytes, packFile) {
    const { configurePortableProfile } = require(path.join(app, 'scripts/portable-profile.cjs'));
    const data = configurePortableProfile({
        executable: path.join(profileRoot, 'Nodu.exe'), app: { isPackaged: true, setPath() {} }
    });
    assert.equal(data, path.join(profileRoot, 'Data'));
    assert.equal(size(data), 0);
    const cli = execFileSync(process.execPath, [path.join(resources, 'cli/nodu-cli.cjs'), 'version', '--json'], { encoding: 'utf8' });
    assert.equal(JSON.parse(cli.trim().split(/\r?\n/).at(-1)).result.version, version);
    const { NoduArduinoServer, createSourceProject, parseProjectRequest } = require('./packaged-arduino-acceptance-loader.cjs')(app);
    const manifest = JSON.parse(fs.readFileSync(path.join(process.env.NODU_ARDUINO_OFFLINE_BUNDLES, 'win32-x64/manifest.json'), 'utf8'));
    const archives = require('./arduino-archive-check.cjs')(process.env.NODU_ARDUINO_HOME, manifest);
    let current;
    class RecordedService extends NoduArduinoServer {
        async run(...args) {
            if (args[2][0] === 'version') archives.beforeCli(args[1].operationId, current);
            return super.run(...args);
        }
    }
    const stages = [], projects = new Map();
    const report = { first, offlineArchives: archives.report, stages };
    async function openProject(chip) {
        if (!projects.has(chip)) {
            const generated = await createSourceProject(parseProjectRequest({
                parent: process.env.NODU_PROJECTS_DIR, name: 'Hello_' + chip, chip, framework: 'arduino', template: 'hello'
            }));
            projects.set(chip, generated.path);
        }
        return projects.get(chip);
    }
    if (packFile) {
        const service = new RecordedService();
        try {
            const before = await service.storage();
            assert.equal(before.bundle, 'import');
            assert.equal(before.pack.name, path.basename(packFile));
            assert.equal(before.pack.size, fs.statSync(packFile).size);
            const project = await openProject(first), sketch = path.join(project, path.basename(project) + '.ino');
            const original = fs.readFileSync(sketch);
            const pending = await service.inspect(project);
            assert.equal(pending.ready, false);
            assert.equal(pending.missingPack, before.pack.name);
            assert.equal(pending.chip, first);
            assert.ok(pending.boardName && pending.monitor.baud);
            await assert.rejects(service.maintain({ kind: 'prepare', chip: first, operationId: 'missing' }),
                error => error.message.includes(before.pack.name));
            assert.equal(archives.report.samples.length, 0, 'Cannot run CLI without a pack');
            await service.maintain({ kind: 'import', operationId: 'local-zip', file: packFile });
            const after = await service.storage();
            assert.equal(after.bundle, 'available');
            assert.equal(after.pack.installed, true);
            assert.equal(after.pack.bytes, archives.report.bytes + 64);
            assert.equal(archives.report.samples.length, 0, 'Importing must not run CLI');
            assert.deepEqual(fs.readFileSync(sketch), original);
            report.missingPack = pending.missingPack;
            report.imported = after.pack;
        } finally { await service.onStop(); }
    }
    for (const chip of [first, first === 'esp32c3' ? 'esp32s3' : 'esp32c3', first]) {
        current = chip;
        const service = new RecordedService();
        const repeat = stages.some(stage => stage.chip === chip);
        try {
            const project = await openProject(chip);
            if (first === 'esp32s3' && !repeat) {
                assert.equal((await service.inspect(project)).ready, true);
                archives.afterSuccess('opened-' + chip);
            }
            const start = Date.now();
            const result = await service.compile({ path: project, operationId: (repeat ? 'reopen-' : 'installed-') + chip });
            const elapsedMs = Date.now() - start;
            if (!result.ok) throw new Error(JSON.stringify([result.error, result.diagnostics?.slice(0, 3)]));
            const file = path.join(result.buildPath, path.basename(project) + '.ino.elf');
            assert.equal(createHash('sha256').update(fs.readFileSync(file)).digest('hex'), result.receipt.elfSha256);
            const space = measureSpace(data);
            console.log('Space', first, chip, JSON.stringify(space));
            archives.afterSuccess((repeat ? 'reopened-' : 'compiled-') + chip);
            archives.checkInstalled(space);
            assert.equal(space.breakdown.offlinePacks, report.imported?.bytes ?? 0);
            const stage = { chip, dataBytes: space.bytes, totalBytes: installedBytes + space.bytes,
                breakdown: space.breakdown, elapsedMs, elfSha256: result.receipt.elfSha256 };
            if (repeat) report.reopen = stage;
            else stages.push(stage);
        } finally { await service.onStop(); }
    }
    return report;
}

async function main() {
    const info = JSON.parse(fs.readFileSync(path.join(app, 'build-info.json'), 'utf8'));
    assert.equal(info.sourceCommit, process.env.GITHUB_SHA);
    assert.equal(info.sourceDirty, false);
    assert.equal(info.version, version);
    const packFile = process.argv[3];
    assert.equal(info.profile, packFile ? 'base' : 'full');
    require('./package-stm32.cjs').validateToolkit(path.join(resources, 'toolkits/stm32/win32-x64'));
    const installedBytes = size(root);
    process.env.NODU_ARDUINO_RESOURCES = path.join(resources, 'arduino');
    process.env.NODU_ARDUINO_OFFLINE_BUNDLES = path.join(resources, 'arduino/offline');
    if (packFile) {
        assert.ok(path.isAbsolute(packFile));
        const forward = await exercise(root, 'esp32c3', installedBytes, packFile);
        const report = { version, profile: info.profile, commit: info.sourceCommit, installedBytes, ...forward };
        fs.writeFileSync(process.argv[2], JSON.stringify(report, null, 2) + '\n');
        console.log('Base import, offline C3/S3 and reopen passed.');
        return;
    }
    // Run S3-first in a separate, disposable profile so no existing user data needs to be cleared.
    const scratch = fs.mkdtempSync(path.join(path.dirname(root), 'NoduSmoke-'));
    let reverse;
    try {
        fs.copyFileSync(path.join(root, 'NoduPortable.json'), path.join(scratch, 'NoduPortable.json'));
        reverse = await exercise(scratch, 'esp32s3', installedBytes);
    } finally {
        delete process.env.NODU_PROFILE_DIR;
        fs.rmSync(scratch, { recursive: true, force: true, maxRetries: 5 });
    }
    const forward = await exercise(root, 'esp32c3', installedBytes);
    const report = { version, profile: info.profile, commit: info.sourceCommit, installedBytes, ...forward, reverse };
    fs.writeFileSync(process.argv[2], JSON.stringify(report, null, 2) + '\n');
    console.log('Both cold orders and reopen passed.');
}
main().catch(error => { console.error(error); process.exitCode = 1; });
