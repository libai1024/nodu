// SPDX-License-Identifier: MIT
// Run via the installed Electron in Node mode. No serial ports or debug probes are used.
'use strict';
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { createHash } = require('node:crypto');
const { execFileSync } = require('node:child_process');
const { size, measureInstallation, measureSpace } = require('./arduino-space.cjs');
const root = path.dirname(process.execPath), app = path.join(root, 'resources/app');
const resources = path.join(app, 'node_modules/@scope/studio-extension/resources');
const version = fs.readFileSync(path.resolve(__dirname, '../../VERSION'), 'utf8').trim();
const readJson = file => JSON.parse(fs.readFileSync(file, 'utf8'));
const digest = file => createHash('sha256').update(fs.readFileSync(file)).digest('hex');

function verifyLanguageTools(bin = path.join(resources, 'bin/win32-x64')) {
    const source = path.resolve(__dirname, '../scope-extension/resources/arduino/language/tools.json');
    const language = path.join(resources, 'arduino/language');
    const catalog = readJson(source), actual = readJson(path.join(bin, 'ARDUINO-LANGUAGE-TOOLS.json'));
    assert.deepEqual(readJson(path.join(language, 'tools.json')), catalog);
    assert.equal(actual.host, 'win32-x64');
    assert.equal(actual.alsVersion, catalog.alsVersion);
    assert.equal(actual.als.sha256, catalog.alsSource.sha256);
    assert.equal(actual.als.patchSha256, catalog.alsSource.patchSha256);
    assert.equal(digest(path.join(language, catalog.alsSource.archive)), actual.als.sha256);
    assert.equal(digest(path.join(language, catalog.alsSource.patch)), actual.als.patchSha256);
    assert.equal(digest(path.join(bin, 'arduino-language-server.exe')), actual.als.binarySha256);
    assert.equal(digest(path.join(bin, 'arduino-clangd/bin/clangd.exe')), actual.clangd.binarySha256);
    assert.equal(digest(path.join(bin, 'arduino-clangd-launcher.exe')), actual.launcher.binarySha256);
    assert.equal(digest(path.join(__dirname, 'arduino-clangd-launcher.c')), actual.launcher.sha256);
    return { alsVersion: actual.alsVersion, alsSha256: actual.als.binarySha256, launcherSha256: actual.launcher.binarySha256 };
}

async function exercise(profileRoot, first, installedBytes, packFile) {
    const { configurePortableProfile } = require(path.join(app, 'scripts/portable-profile.cjs'));
    const data = configurePortableProfile({
        executable: path.join(profileRoot, 'Nodu.exe'), app: { isPackaged: true, setPath() {} }
    });
    assert.equal(data, path.join(profileRoot, 'Data'));
    assert.equal(size(data), 0);
    const cli = execFileSync(process.execPath, [path.join(resources, 'cli/nodu-cli.cjs'), 'version', '--json'], { encoding: 'utf8' });
    assert.equal(JSON.parse(cli.trim().split(/\r?\n/).at(-1)).result.version, version);
    const { NoduArduinoServer, NoduArduinoLanguageServer, createSourceProject, parseProjectRequest, arduinoConnection } = require('./packaged-arduino-acceptance-loader.cjs')(app);
    const manifest = readJson(path.join(resources, 'arduino/offline/win32-x64/manifest.json'));
    const home = process.env.NODU_ARDUINO_HOME;
    assert.equal(home, path.join(data, 'arduino'));
    const archives = require('./arduino-archive-check.cjs')(home, manifest);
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
            const pin = require('./k210-offline-smoke.cjs').verifyBase(app, 'win32-x64');
            if (first === 'esp32s3') {
                report.download = await require('./esp32-download-smoke.cjs')({
                    connect: arduinoConnection, server: service, file: packFile, home, pin
                });
            } else {
                await service.maintain({ kind: 'import', operationId: 'local-zip', file: packFile });
            }
            const after = await service.storage();
            assert.equal(after.bundle, 'available');
            assert.equal(after.pack.installed, true);
            const expected = archives.report.bytes + pin.data.size + pin.editor.reduce((n, item) => n + item.size, 0) + 64;
            assert.equal(after.pack.bytes, expected);
            assert.equal(after.pack.installedSize, expected);
            assert.equal(after.pack.canDownload, true);
            report.languageTools = verifyLanguageTools(path.join(home, 'offline-packs', pin.storageKey, 'editor'));
            report.reuse = await require('./k210-offline-smoke.cjs').verifyPackReuse(app, home, pin);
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
            const { historyBytes, retained } = await service.storage();
            assert.equal(historyBytes, space.breakdown.builds + size(path.join(home, 'projects')));
            assert.ok(historyBytes > 0 && retained >= historyBytes);
            console.log('Space', first, chip, JSON.stringify(space));
            archives.afterSuccess((repeat ? 'reopened-' : 'compiled-') + chip);
            archives.checkInstalled(space);
            for (const target of ['data/package_index.json', 'data/package_index.json.sig']) {
                assert.equal(digest(path.join(home, target)), manifest.files.find(f => f.target === target).sha256);
            }
            const tool = chip === 'esp32c3' ? 'esp-rv32' : 'esp-x32';
            const compilers = fs.readdirSync(path.join(home, 'data/internal')).filter(name => name.startsWith('esp32_' + tool + '_'));
            assert.equal(compilers.length, 1);
            assert.match(compilers[0], /_2601\.0\.0-nodu\.1_[a-f0-9]{16}$/);
            const spec = await new NoduArduinoLanguageServer().spec({ path: project });
            assert.ok(spec.ok, spec.error);
            assert.equal(spec.incrementalSync, true, 'Installed language server must match the pinned source and binary');
            assert.equal(space.breakdown.offlinePacks, report.imported?.bytes ?? 0);
            const stage = { chip, compiler: compilers[0], dataBytes: space.bytes, totalBytes: installedBytes + space.bytes,
                breakdown: space.breakdown, historyBytes, elapsedMs, elfSha256: result.receipt.elfSha256 };
            if (repeat) report.reopen = stage;
            else stages.push(stage);
        } finally { await service.onStop(); }
    }
    if (packFile && first === 'esp32c3') report.external = await exerciseExternal(home, projects.get(first));
    return report;
}

// Only in the disposable installation, after measuring its warm footprint.
// Hide just the activation receipt to prove the external path is independent
// of the managed pack. Reuse the verified binaries without a second SDK copy.
async function exerciseExternal(home, project) {
    assert.equal(process.env.GITHUB_ACTIONS, 'true');
    assert.equal(process.env.RUNNER_ENVIRONMENT, 'github-hosted');
    const { NoduArduinoServer, NoduArduinoLanguageServer } = require('./packaged-arduino-acceptance-loader.cjs')(app);
    const pin = require('./k210-offline-smoke.cjs').verifyBase(app, 'win32-x64');
    const dir = path.join(home, 'offline-packs', pin.storageKey), editor = path.join(dir, 'editor');
    const config = {
        NODU_ARDUINO_HOME: home,
        NODU_ARDUINO_CLI: path.join(home, 'bin/1.5.1/win32-x64/arduino-cli.exe'),
        NODU_ARDUINO_LANGUAGE_SERVER: path.join(editor, 'arduino-language-server.exe'),
        NODU_ARDUINO_CLANGD: path.join(editor, 'arduino-clangd/bin/clangd.exe'),
        NODU_ARDUINO_CLANGD_LAUNCHER: path.join(editor, 'arduino-clangd-launcher.exe'),
    };
    // A second portable launch must keep this explicitly selected environment
    // while placing all other writable directories beside the second app.
    const { configurePortableProfile } = require(path.join(app, 'scripts/portable-profile.cjs'));
    const scratch = fs.mkdtempSync(path.join(root, 'External-'));
    try {
        fs.copyFileSync(path.join(root, 'NoduPortable.json'), path.join(scratch, 'NoduPortable.json'));
        const data = configurePortableProfile({ executable: path.join(scratch, 'Nodu.exe'), env: config,
            app: { isPackaged: true, setPath() {} } });
        assert.equal(config.NODU_ARDUINO_HOME, home);
        assert.equal(config.NODU_PROJECTS_DIR, path.join(data, 'Projects'));
        assert.equal(fs.existsSync(path.join(data, 'arduino')), false);
        return await compileExternal(NoduArduinoServer, NoduArduinoLanguageServer, dir, config, project);
    } finally {
        fs.rmSync(scratch, { recursive: true, force: true, maxRetries: 5 });
    }
}

async function compileExternal(NoduArduinoServer, NoduArduinoLanguageServer, dir, config, project) {
    const before = Object.fromEntries(Object.keys(config).map(key => [key, process.env[key]]));
    const receipt = path.join(dir, '.verified'), backup = path.join(dir, '.external-test');
    assert.equal(fs.existsSync(backup), false);
    const service = new NoduArduinoServer();
    fs.renameSync(receipt, backup);
    try {
        assert.equal((await service.storage()).bundle, 'import');
        Object.assign(process.env, config);
        assert.equal((await service.storage()).bundle, 'external');
        assert.equal((await service.inspect(project)).missingPack, undefined);
        const built = await service.compile({ path: project, operationId: 'external-cli' });
        assert.equal(built.ok, true, built.error);
        const spec = await new NoduArduinoLanguageServer().spec({ path: project });
        assert.equal(spec.ok, true, spec.error);
        const real = file => fs.realpathSync(file);
        assert.equal(real(spec.command), real(config.NODU_ARDUINO_LANGUAGE_SERVER));
        assert.equal(real(spec.args[spec.args.indexOf('-cli') + 1]), real(config.NODU_ARDUINO_CLI));
        assert.equal(real(spec.args[spec.args.indexOf('-clangd') + 1]), real(config.NODU_ARDUINO_CLANGD_LAUNCHER));
        assert.equal(real(spec.environment.NODU_ARDUINO_CLANGD_REAL), real(config.NODU_ARDUINO_CLANGD));
        assert.equal(fs.existsSync(receipt), false);
        return { compiled: true, elfSha256: built.receipt.elfSha256, editor: true, managedPackRequired: false, portableHomePreserved: true };
    } finally {
        for (const [key, value] of Object.entries(before)) {
            if (value === undefined) delete process.env[key];
            else process.env[key] = value;
        }
        fs.renameSync(backup, receipt);
        await service.onStop();
        assert.equal((await new NoduArduinoServer().storage()).pack.installed, true);
    }
}

async function exerciseArm(report) {
    const { inspectArm, inspectProjects, inspectF103Templates } = require('./stm32-arm-smoke.cjs');
    const { NoduEmbeddedServer } = require('./packaged-arduino-acceptance-loader.cjs')(app);
    const { configurePortableProfile } = require(path.join(app, 'scripts/portable-profile.cjs'));
    const toolkit = path.join(resources, 'toolkits/stm32/win32-x64');
    // Use a new directory within this disposable installation. Keep the first-use
    // measurements for Arduino and STM32 independent of one another.
    const scratch = fs.mkdtempSync(path.join(root, 'Arm-'));
    fs.copyFileSync(path.join(root, 'NoduPortable.json'), path.join(scratch, 'NoduPortable.json'));
    delete process.env.NODU_PROFILE_DIR;
    const data = configurePortableProfile({
        executable: path.join(scratch, 'Nodu.exe'), app: { isPackaged: true, setPath() {} }
    });
    assert.equal(size(data), 0);
    const arm = inspectArm(path.join(toolkit, 'arm-gnu'), path.join(resources, 'stm32/chips'));
    assert.deepEqual(arm, readJson(process.env.NODU_ARM_REFERENCE), 'Arm binaries must match the original SDK');
    arm.matchesReference = true;
    arm.projects = await inspectProjects(NoduEmbeddedServer, process.env.NODU_PROJECTS_DIR, toolkit);
    arm.sharedToolkitBytes = size(path.join(process.env.NODU_DACIR_HOME, 'toolkits'));
    assert.equal(arm.projects.inPlace, true, 'Use the installed STM32 toolchain');
    assert.equal(arm.sharedToolkitBytes, 0, 'No second copy of the toolkit after STM32 builds');
    const checked = require('./package-stm32.cjs').validateToolkit(toolkit);
    assert.equal(checked.builtinStorage, 'in-place');
    assert.equal(digest(path.join(toolkit, 'toolkit.json')), arm.projects.digest);
    assert.equal(size(toolkit), checked.totalBytes + fs.statSync(path.join(toolkit, 'toolkit.json')).size);
    assert.equal(size(process.env.NODU_ARDUINO_HOME), 0);
    arm.dataBytes = size(data);
    arm.totalBytes = report.installedBytes + arm.dataBytes;
    report.arm = arm;
    report.k210 = await require('./k210-offline-smoke.cjs').inspectK210(app, process.env.NODU_PROJECTS_DIR, process.env.NODU_ARDUINO_HOME);
    // Record template coverage after the two-project storage measurement.
    arm.templates = await inspectF103Templates(NoduEmbeddedServer, process.env.NODU_PROJECTS_DIR);
    assert.equal(size(process.env.NODU_ARDUINO_HOME), 0);
    assert.equal(size(path.join(process.env.NODU_DACIR_HOME, 'toolkits')), 0);
    delete process.env.NODU_PROFILE_DIR;
    console.log('STM32 offline compilation passed', JSON.stringify(arm.projects), arm.dataBytes, arm.sharedToolkitBytes);
}

async function main() {
    const info = JSON.parse(fs.readFileSync(path.join(app, 'build-info.json'), 'utf8'));
    assert.equal(info.sourceCommit, process.env.GITHUB_SHA);
    assert.equal(info.sourceDirty, false);
    assert.equal(info.version, version);
    const packFile = process.argv[3];
    assert.equal(info.profile, packFile ? 'base' : 'full');
    require('./package-stm32.cjs').validateToolkit(path.join(resources, 'toolkits/stm32/win32-x64'));
    const { bytes: installedBytes, breakdown: installation } = measureInstallation(root);
    const languageTools = packFile ? undefined : verifyLanguageTools();
    assert.ok(installation.armGnu && installation.stm32Other && installation.arduinoLanguage && installation.drivers);
    assert.equal(Object.values(installation).reduce((sum, n) => sum + n, 0), installedBytes);
    const initial = { version, profile: info.profile, commit: info.sourceCommit, installedBytes, installation, languageTools };
    initial.updateCheck = await require('./packaged-update-smoke.cjs')(app);
    console.log('Installed bytes', JSON.stringify(installation));
    // Resolve resources just like a normal installed launch, without development overrides.
    delete process.env.NODU_ARDUINO_RESOURCES;
    delete process.env.NODU_ARDUINO_OFFLINE_BUNDLES;
    if (packFile) {
        assert.ok(path.isAbsolute(packFile));
        require('./k210-offline-smoke.cjs').verifyBase(app, 'win32-x64');
        await exerciseArm(initial);
        assert.equal(installation.esp32Archives, 0);
    }
    // Run S3-first in a separate, disposable profile so no existing user data needs to be cleared.
    // The test host blocks the CLI at both of these exact paths before launch.
    const scratch = root + '-S3';
    fs.mkdirSync(scratch); // exclusive, never reuse/remove a pre-existing directory
    let reverse;
    try {
        fs.copyFileSync(path.join(root, 'NoduPortable.json'), path.join(scratch, 'NoduPortable.json'));
        reverse = await exercise(scratch, 'esp32s3', installedBytes, packFile);
    } finally {
        delete process.env.NODU_PROFILE_DIR;
        fs.rmSync(scratch, { recursive: true, force: true, maxRetries: 5 });
    }
    const forward = await exercise(root, 'esp32c3', installedBytes, packFile);
    const report = { ...initial, ...forward, reverse };
    if (packFile) {
        assert.deepEqual(forward.imported, reverse.imported);
        assert.deepEqual(forward.languageTools, reverse.languageTools);
    } else {
        assert.equal(installation.esp32Archives, forward.offlineArchives.bytes);
        await exerciseArm(report);
    }
    fs.writeFileSync(process.argv[2], JSON.stringify(report, null, 2) + '\n');
    console.log('Both cold orders and reopen passed.');
}
main().catch(error => { console.error(error); process.exitCode = 1; });
