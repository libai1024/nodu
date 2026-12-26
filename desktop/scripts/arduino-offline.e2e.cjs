// SPDX-License-Identifier: MIT
'use strict';

// Opt-in cold-start acceptance. The worker and every compiler child run with
// macOS ARM64 network access denied, no developer CLI on PATH, and a brand-new home.
// No physical device, user Arduino installation, or warm cache is used.
const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const fsSync = require('node:fs');
const path = require('node:path');
const os = require('node:os');
const net = require('node:net');
const { spawn, execFile } = require('node:child_process');
const { createHash } = require('node:crypto');
const { createRequire } = require('node:module');
const { parseArgs, promisify } = require('node:util');
const { values } = parseArgs({ options: { worker: { type: 'boolean' }, root: { type: 'string' }, resources: { type: 'string' }, bundles: { type: 'string' },
    first: { type: 'string', default: 'esp32c3' }, simulation: { type: 'boolean' },
    app: { type: 'string' }, pack: { type: 'string' }, language: { type: 'boolean' } }, allowPositionals: false });
const { measureSpace, size } = require('./arduino-space.cjs');
assert.ok(['esp32c3', 'esp32s3'].includes(values.first));
const extensionRequire = createRequire(path.resolve(__dirname, '../scope-extension/package.json'));
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
const cleanPath = '/usr/bin:/bin:/usr/sbin:/sbin';
const execFileAsync = promisify(execFile);
const source = `#include <Arduino.h>
#include <WiFi.h>
#include <ArduinoJson.h>
#include <ArduinoMqttClient.h>
#include <Adafruit_SSD1306.h>
#include <Adafruit_GFX.h>
#include <Adafruit_I2CDevice.h>
#include <Adafruit_NeoPixel.h>
#include <DHT.h>
#include <Adafruit_Sensor.h>
#include <OneWire.h>
#include <DallasTemperature.h>
#include <ESP32Servo.h>
// Compile fixture only: these pin numbers are not a board wiring recommendation.
WiFiClient transport;
MqttClient mqtt(transport);
Adafruit_SSD1306 oled(128, 64, &Wire, -1);
Adafruit_I2CDevice i2c(0x3c);
Adafruit_NeoPixel pixels(1, 4, NEO_GRB + NEO_KHZ800);
DHT dht(5, DHT22);
OneWire wire(6);
DallasTemperature temperatures(&wire);
Servo servo;
void setup() {
  Serial.begin(115200);
  JsonDocument json;
  deserializeJson(json, "{\\"ok\\":true}");
  serializeJson(json, Serial);
  mqtt.setId("nodu-offline-compile-check");
  oled.begin(SSD1306_SWITCHCAPVCC, 0x3c);
  oled.drawPixel(0, 0, SSD1306_WHITE);
  i2c.begin(); pixels.begin(); pixels.setPixelColor(0, 12, 0, 0); pixels.show();
  dht.begin(); Serial.println(dht.readTemperature());
  temperatures.begin(); temperatures.requestTemperatures();
  servo.attach(7); servo.write(90);
}
void loop() { delay(1000); }
`;

function deniedNetwork(host) {
    return new Promise((resolve, reject) => {
        const socket = net.createConnection({ host, port: 9 });
        socket.once('connect', () => { socket.destroy(); reject(new Error(`Network is not denied: ${host}`)); });
        socket.once('error', error => {
            if (['EPERM', 'EACCES'].includes(error.code)) { resolve({ host, port: 9, code: error.code }); }
            else { reject(new Error(`Expected policy denial for ${host}, got ${error.code}`)); }
        });
        socket.setTimeout(2000, () => { socket.destroy(); reject(new Error(`Network probe timed out: ${host}`)); });
    });
}

async function worker() {
    const root = await fs.realpath(values.root), evidence = path.join(root, 'evidence'), home = path.join(root, 'home');
    const report = { schema: 1, started: new Date().toISOString(), root, home, hardwareAccessed: false,
        networkPolicy: 'macOS sandbox-exec deny network* (inherited by all subprocesses)', commands: [], cases: [], events: [] };
    let service;
    await fs.mkdir(evidence);
    const saveReport = () => fs.writeFile(path.join(evidence, 'result.json'), JSON.stringify(report, null, 2) + '\n');
    try {
        report.networkProbes = await Promise.all(['127.0.0.1', '1.1.1.1'].map(deniedNetwork));
        assert.equal(process.env.PATH, cleanPath);
        assert.equal(process.env.NODU_ARDUINO_HOME, home);
        assert.equal(process.env.NODU_ARDUINO_CLI, undefined);
        assert.equal(await fs.stat(home).catch(() => undefined), undefined, 'The cold home must not exist before the service runs');
        report.cleanPath = process.env.PATH;
        const resources = await fs.realpath(values.resources), bundles = await fs.realpath(values.bundles || path.join(resources, 'offline'));
        const bundlePath = path.join(bundles, `${process.platform}-${process.arch}`, 'manifest.json');
        const manifestBytes = await fs.readFile(bundlePath), manifest = JSON.parse(manifestBytes);
        report.bundle = { path: bundlePath, id: manifest.id, host: manifest.host, sha256: sha(manifestBytes), files: manifest.files.length,
            cliVersion: manifest.cliVersion, coreVersion: manifest.coreVersion, releaseReady: manifest.releaseReady,
            runtimeManifestSha256: sha(Buffer.from(JSON.stringify(manifest.files.filter(file => file.target).sort((a, b) => a.target.localeCompare(b.target))))),
            runtimeFiles: manifest.files.filter(file => file.target).length, runtimeBytes: manifest.files.filter(file => file.target).reduce((sum, file) => sum + file.size, 0) };
        assert.equal(manifest.host, `${process.platform}-${process.arch}`);
        const archives = require('./arduino-archive-check.cjs')(home, manifest);
        report.offlineArchives = archives.report;
        let currentChip;
        const libraries = JSON.parse(await fs.readFile(path.join(resources, 'libraries/manifest.json'))).libraries;
        assert.equal(libraries.length, 11);
        const installed = values.app && path.join(values.app, 'Contents/Resources/app');
        let tools = path.resolve(resources, '../bin');
        let pin;
        if (installed) {
            assert.equal(await fs.realpath(process.execPath), await fs.realpath(path.join(values.app, 'Contents/MacOS/Nodu')));
            assert.equal(manifest.releaseReady, true);
            if (values.pack) {
                pin = require('./k210-offline-smoke.cjs').verifyBase(installed, manifest.host);
                assert.equal(path.basename(values.pack), pin.name);
                assert.equal((await fs.stat(values.pack)).size, pin.size);
                tools = path.join(home, 'offline-packs', pin.storageKey, 'editor');
            } else {
                require('./package-arduino.cjs').validateBundle(path.dirname(bundlePath), manifest.host);
            }
            const info = JSON.parse(await fs.readFile(path.join(installed, 'build-info.json'), 'utf8'));
            assert.equal(info.profile, values.pack ? 'base' : 'full');
            assert.equal(info.sourceDirty, false);
            report.installed = { profile: info.profile, version: info.version, commit: info.sourceCommit, electron: process.versions.electron };
        } else {
            extensionRequire('reflect-metadata');
        }
        const api = installed ? require('./packaged-arduino-acceptance-loader.cjs')(installed) : {
            ...require('../scope-extension/lib/node/nodu-arduino-server'),
            ...require('../scope-extension/lib/node/nodu-arduino-language'),
            ...require('../scope-extension/lib/node/nodu-project-generator'),
        };
        const { NoduArduinoServer, NoduArduinoLanguageServer, createSourceProject, parseProjectRequest } = api;
        if (installed) report.installed.backendSha256 = api.productionBackend.sha256;
        const yaml = extensionRequire('yaml');
        class RecordedService extends NoduArduinoServer {
            resolvedCli() { return super.binary(); }
            async run(...parameters) {
                const [, request, args, cwd, config, , , executable = this.binary(), raw = false] = parameters;
                if (args[0] === 'version') { archives.beforeCli(request.operationId, currentChip); }
                assert.ok(executable.startsWith(home + path.sep), `Compiler launcher escaped the clean home: ${executable}`);
                const record = { executable, args: raw ? args : ['--config-file', config, ...args], cwd, operation: request.operationId,
                    log: `${String(report.commands.length + 1).padStart(2, '0')}-${request.operationId}.log` };
                report.commands.push(record);
                const started = Date.now();
                try {
                    const result = await super.run(...parameters);
                    Object.assign(record, { code: result.code, elapsedMs: Date.now() - started });
                    await fs.writeFile(path.join(evidence, record.log), result.output);
                    return result;
                } catch (error) { record.error = error.stack; throw error; }
            }
        }
        const makeService = () => {
            const server = new RecordedService();
            server.addClient({ onArduinoOutput(event) { report.events.push(event); } });
            return server;
        };
        const parent = path.join(root, 'projects with spaces'); await fs.mkdir(parent);
        service = makeService();
        if (installed) report.k210 = await require('./k210-offline-smoke.cjs').inspectK210(installed, parent, home);
        if (values.pack) {
            const before = await service.storage();
            assert.equal(before.bundle, 'import');
            assert.equal(before.pack.name, pin.name);
            assert.equal(before.pack.canDownload, true);
            assert.equal(before.pack.installed, false);
            const pending = await createSourceProject(parseProjectRequest({ parent, name: 'CheckMissing', chip: values.first, template: 'hello' }));
            const source = path.join(pending.path, 'CheckMissing.ino'), original = await fs.readFile(source);
            assert.equal((await service.inspect(pending.path)).missingPack, pin.name);
            await service.maintain({ kind: 'import', operationId: 'offline-import', file: values.pack });
            assert.deepEqual(await fs.readFile(source), original);
            const after = await service.storage();
            assert.equal(after.bundle, 'available');
            assert.equal(after.pack.bytes, after.pack.installedSize);
            assert.equal(after.pack.bytes, archives.report.bytes + pin.data.size + pin.editor.reduce((n, e) => n + e.size, 0) + 64);
            assert.equal(archives.report.samples.length, 0);
            report.imported = after.pack;
            report.reuse = await require('./k210-offline-smoke.cjs').verifyPackReuse(installed, home, pin);
        }
        for (const chip of [values.first, values.first === 'esp32c3' ? 'esp32s3' : 'esp32c3']) {
            currentChip = chip;
            const item = { chip, name: `offline_${chip}` }; report.cases.push(item);
            const generated = await createSourceProject(parseProjectRequest({ parent, name: item.name, chip, framework: 'arduino', template: 'hello' }));
            if (values.simulation) {
                const { ARDUINO_SIMULATION_PROFILES } = require('../scope-extension/lib/common/nodu-arduino-simulation-profiles');
                const preset = ARDUINO_SIMULATION_PROFILES[chip];
                await service.configure({ path: generated.path, fqbn: preset.fqbn, options: { ...preset.options } });
            }
            const sketch = path.join(generated.path, `${item.name}.ino`);
            item.project = generated.path;
            const profileText = await fs.readFile(path.join(generated.path, 'sketch.yaml'), 'utf8');
            const profile = yaml.parse(profileText).profiles.nodu;
            assert.equal(profile.libraries.length, 11);
            item.profile = profile;
            // Opening an unfinished sketch must initialize the environment
            // without compiling, saving, or otherwise changing the user's file.
            const draft = source + '\nvoid unfinished(\n';
            await fs.writeFile(sketch, draft);
            item.draftSha256 = sha(Buffer.from(draft));
            await fs.copyFile(path.join(generated.path, 'sketch.yaml'), path.join(evidence, `${chip}.sketch.yaml`));
            console.log(`${chip}: opening an unfinished sketch initializes bundled tools`);
            const openStarted = Date.now();
            item.openInspect = await service.inspect(generated.path);
            item.openElapsedMs = Date.now() - openStarted;
            assert.equal(item.openInspect.ready, true, JSON.stringify(item.openInspect));
            archives.afterSuccess('opened-' + chip);
            item.openSpace = measureSpace(home, 'arduino');
            archives.checkInstalled(item.openSpace);
            assert.equal(sha(await fs.readFile(sketch)), item.draftSha256, 'Opening must preserve the unfinished source');
            assert.equal(await fs.readFile(path.join(generated.path, 'sketch.yaml'), 'utf8'), profileText, 'Opening must preserve the profile');
            item.openLanguage = await new NoduArduinoLanguageServer().spec({ path: generated.path });
            assert.equal(item.openLanguage.ok, true, JSON.stringify(item.openLanguage));
            assert.ok(item.openLanguage.command.startsWith(tools + path.sep), 'Opening must use the bundled language server');
            assert.ok(item.openLanguage.args[item.openLanguage.args.indexOf('-cli') + 1].startsWith(path.join(home, 'bin') + path.sep), 'Opening must use the managed CLI');
            if (!report.nativeCtags) {
                const tool = manifest.files.find(file => file.target?.startsWith('tools/ctags/') && file.target.endsWith('/ctags'));
                assert.ok(tool, 'Apple Silicon bundle must include native ctags');
                const executable = path.join(home, tool.target), bytes = await fs.readFile(executable);
                assert.equal(bytes.readUInt32LE(0), 0xfeedfacf, 'ctags must be a native Mach-O 64-bit executable');
                assert.equal(bytes.readUInt32LE(4), 0x0100000c, 'ctags must use the ARM64 CPU type');
                const file = await execFileAsync('/usr/bin/file', [executable]);
                const version = await execFileAsync(executable, ['--version']);
                const platform = manifest.files.find(file => file.target?.endsWith('/platform.local.txt'));
                assert.ok(platform, 'Core must select bundled native ctags');
                const override = await fs.readFile(path.join(home, platform.target), 'utf8');
                assert.match(override, /tools\/ctags\/darwin-arm64/);
                report.nativeCtags = { executable, sha256: sha(bytes), cpuType: 'ARM64 (0x0100000c)', file: file.stdout.trim(),
                    version: version.stdout.trim(), platformLocal: override, officialX64Execution: 'denied by sandbox policy' };
                await fs.writeFile(path.join(evidence, 'platform.local.txt'), override);
            }
            await fs.writeFile(sketch, source);
            await fs.copyFile(sketch, path.join(evidence, `${chip}.ino`));
            console.log(`${chip}: cold home compile with bundled tools and all 11 libraries`);
            const started = Date.now();
            item.compile = await service.compile({ path: generated.path, operationId: `offline-${chip}`, simulation: values.simulation });
            item.elapsedMs = Date.now() - started;
            assert.equal(item.compile.ok, true, JSON.stringify(item.compile));
            assert.ok(item.compile.buildToken);
            if (values.simulation) { assert.ok(item.compile.simulationReady, item.compile.simulationError); }
            item.cli = service.resolvedCli();
            archives.afterSuccess('compiled-' + chip);
            item.space = measureSpace(home, 'arduino');
            archives.checkInstalled(item.space);
            assert.ok(item.cli.startsWith(path.join(home, 'bin') + path.sep));
            item.inspect = await service.inspect(generated.path); assert.equal(item.inspect.ready, true);
            item.language = await new NoduArduinoLanguageServer().spec({ path: generated.path });
            assert.equal(item.language.ok, true, JSON.stringify(item.language));
            assert.ok(item.language.command.startsWith(tools + path.sep), 'Language server must be bundled');
            assert.ok(item.language.args[item.language.args.indexOf('-cli') + 1].startsWith(path.join(home, 'bin') + path.sep), 'Language service must reuse the managed CLI');
            const buildOptions = JSON.parse(await fs.readFile(path.join(item.compile.buildPath, 'build.options.json'), 'utf8'));
            await fs.writeFile(path.join(evidence, `${chip}.build.options.json`), JSON.stringify(buildOptions, null, 2) + '\n');
            item.buildFqbn = buildOptions.fqbn;
            assert.ok(buildOptions.fqbn.startsWith(`esp32:esp32:${chip}`));
            item.artifacts = [];
            for (const name of (await fs.readdir(item.compile.buildPath)).filter(name => /\.(bin|elf)$/.test(name))) {
                const bytes = await fs.readFile(path.join(item.compile.buildPath, name));
                item.artifacts.push({ name, size: bytes.length, sha256: sha(bytes) });
            }
            item.ok = true; await saveReport();
            if (!values.simulation) { await service.onStop(); service = makeService(); }
        }
        if (values.simulation) {
            // Keep the original in-memory build tokens alive across the peer install.
            for (const item of report.cases) {
                const destination = path.join(evidence, item.chip + '.esp-sim.zip');
                console.log(item.chip + ': exporting the original build after installing both targets');
                const result = await service.exportSimulation({ path: item.project, operationId: 'export-' + item.chip,
                    buildToken: item.compile.buildToken, destination });
                assert.ok(result.ok, result.error);
                assert.equal(result.buildId, item.compile.buildToken);
                assert.equal(result.elfSha256, item.compile.receipt.elfSha256);
                assert.equal(result.packageSha256, sha(await fs.readFile(destination)));
                item.simulation = result;
            }
            await saveReport();
            // Use a second ZIP reader and rebuild the flash from its segments.
            // This validates the handoff without running or emulating a board.
            const verified = await execFileAsync('/usr/bin/python3', ['-I', path.join(__dirname, 'verify-arduino-simulation.py'), evidence]);
            report.simulationCheck = JSON.parse(verified.stdout);
            assert.equal(report.simulationCheck.length, 2);
            await service.onStop(); service = makeService();
        }
        // A fresh service instance must use Nodu's managed CLI without PATH or Homebrew.
        const reopened = report.cases[0];
        currentChip = reopened.chip;
        console.log(currentChip + ': reopened service reuses the bundled environment');
        const repeat = await service.compile({ path: reopened.project, operationId: 'offline-reopen-' + currentChip });
        report.reopen = { ok: repeat.ok, cli: service.resolvedCli(), result: repeat };
        assert.equal(repeat.ok, true, JSON.stringify(repeat));
        archives.afterSuccess('reopened-' + currentChip);
        report.reopen.space = measureSpace(home, 'arduino');
        archives.checkInstalled(report.reopen.space);
        assert.equal(repeat.receipt.elfSha256, reopened.compile.receipt.elfSha256);
        assert.ok(report.reopen.cli.startsWith(path.join(home, 'bin') + path.sep));
        assert.ok(report.commands.every(command => command.executable.startsWith(path.join(home, 'bin') + path.sep)));
        // CLI accepts an existing tool directory even if g++ has disappeared. Exercise
        // real partial recovery in the disposable home and check both previous outputs.
        const internal = path.join(home, 'data/internal');
        const prefix = currentChip === 'esp32c3' ? 'esp32_esp-rv32_' : 'esp32_esp-x32_';
        const compiler = currentChip === 'esp32c3' ? 'riscv32-esp-elf-g++' : 'xtensa-esp32s3-elf-g++';
        const folders = (await fs.readdir(internal)).filter(name => name.startsWith(prefix));
        assert.equal(folders.length, 1);
        if (manifest.slimmedPackages) {
            assert.match(folders[0], /_2601[.]0[.]0-nodu[.]1_/);
            assert.equal(await fs.lstat(path.join(internal, folders[0], 'picolibc')).catch(e => e.code), 'ENOENT');
        }
        const binary = path.join(internal, folders[0], 'bin', compiler);
        const digest = sha(await fs.readFile(binary));
        await fs.rename(binary, path.join(root, 'removed-g++'));
        archives.invalidateEvidence();
        console.log(currentChip + ': restoring a missing compiler binary without removing the tool directory');
        const repaired = await service.compile({ path: reopened.project, operationId: 'offline-repair-' + currentChip });
        assert.ok(repaired.ok, JSON.stringify(repaired));
        archives.afterSuccess('repaired-' + currentChip);
        assert.equal(sha(await fs.readFile(binary)), digest);
        assert.equal(repaired.receipt.elfSha256, reopened.compile.receipt.elfSha256);
        assert.ok(!(await fs.readdir(home)).some(name => name.startsWith('.repair-')));
        const peer = report.cases[1];
        currentChip = peer.chip;
        const other = await service.compile({ path: peer.project, operationId: 'offline-peer-' + currentChip });
        assert.ok(other.ok, JSON.stringify(other));
        archives.afterSuccess('peer-' + currentChip);
        assert.equal(other.receipt.elfSha256, peer.compile.receipt.elfSha256);
        report.repair = { ok: true, compiler, digest, restored: repaired.receipt.elfSha256, peer: other.receipt.elfSha256 };
        console.log('Storage: confirm a cache preview, preserve published firmware and rebuild offline');
        const snapshot = await service.storage();
        assert.equal(snapshot.bytes, measureSpace(home, 'arduino').bytes);
        assert.equal(snapshot.historyBytes, size(path.join(home, 'builds')) + size(path.join(home, 'projects')));
        assert.ok(snapshot.historyBytes > 0 && snapshot.retained >= snapshot.historyBytes);
        assert.ok(snapshot.cache.files && snapshot.cache.bytes);
        const savedElf = path.join(other.buildPath, (await fs.readdir(other.buildPath)).find(name => name.endsWith('.elf')));
        const saved = sha(await fs.readFile(savedElf));
        assert.equal(saved, other.receipt.elfSha256);
        const cleanup = await service.maintain({ kind: 'clean', preview: snapshot.cache.preview, operationId: 'offline-clean' });
        const after = await service.storage();
        assert.equal(cleanup.removed, snapshot.cache.bytes);
        assert.equal(after.cache.bytes, 0);
        assert.equal(after.bytes, snapshot.bytes - cleanup.removed);
        assert.equal(after.historyBytes, snapshot.historyBytes);
        assert.deepEqual(after.chips, snapshot.chips);
        assert.equal(sha(await fs.readFile(savedElf)), saved);
        const rebuilt = await service.compile({ path: peer.project, operationId: 'offline-rebuild-' + currentChip });
        assert.ok(rebuilt.ok, JSON.stringify(rebuilt));
        assert.equal(sha(await fs.readFile(savedElf)), saved);
        archives.afterSuccess('rebuilt-' + currentChip);
        report.cleanup = { files: snapshot.cache.files, bytes: cleanup.removed, saved, rebuilt: rebuilt.receipt.elfSha256,
            historyBytes: snapshot.historyBytes, historyAfterCleanup: after.historyBytes };
        console.log('Storage: prepare and verify a separate empty profile, without an open project');
        const isolated = path.join(root, 'maintenance');
        class MaintenanceService extends NoduArduinoServer {
            directory() { return isolated; }
            async run(...args) {
                assert.ok(this.binary().startsWith(isolated + path.sep));
                return super.run(...args);
            }
        }
        const maintenance = new MaintenanceService();
        try {
            const chip = values.first;
            assert.equal((await maintenance.storage()).bytes, 0);
            assert.equal(await fs.stat(isolated).catch(() => undefined), undefined);
            if (values.pack) {
                await maintenance.maintain({ kind: 'import', file: values.pack, operationId: 'maintenance-import' });
                assert.equal((await maintenance.storage()).pack.installed, true);
            }
            await maintenance.maintain({ kind: 'prepare', chip, operationId: 'offline-provision' });
            const prepared = await maintenance.storage();
            assert.equal(prepared.chips[chip].state, 'ready');
            assert.equal(prepared.chips[peer.chip].bytes, 0);
            const data = path.join(isolated, 'data/internal');
            const sdk = (await fs.readdir(data)).find(name => name.startsWith('esp32_' + chip + '-libs_'));
            const flag = path.join(data, sdk, 'flags/defines'), original = await fs.readFile(flag);
            const corrupt = Buffer.from(original); corrupt[0] ^= 1; await fs.writeFile(flag, corrupt);
            assert.equal((await maintenance.storage()).chips[chip].state, 'unverified');
            const result = await maintenance.maintain({ kind: 'repair', chip, operationId: 'offline-verify' });
            assert.equal(result.repaired, 1);
            assert.deepEqual(await fs.readFile(flag), original);
            assert.equal((await maintenance.storage()).chips[chip].state, 'ready');
            assert.deepEqual(await fs.readdir(path.join(isolated, 'downloads/packages')), []);
            assert.ok(!(await fs.readdir(isolated)).some(file => /^\.(repair|maintenance)-/.test(file)));
            report.maintenance = { chip, prepared, repaired: result.repaired };
        } finally { await maintenance.onStop(); }
        if (values.language) {
            console.log('Language: verifying C3 and S3 against the same offline profile');
            const folder = path.join(evidence, 'language');
            const args = [path.join(__dirname, 'arduino-language.e2e.cjs'), '--middleware', '--incremental',
                '--check-libraries', '--evidence=' + folder];
            if (installed) args.push('--installed-app=' + installed);
            await execFileAsync(process.execPath, args, { timeout: 240000 });
            report.language = JSON.parse(await fs.readFile(path.join(folder, 'result.json'), 'utf8')).results;
            assert.equal(report.language.length, 2);
        }
        report.ok = true;
    } catch (error) { report.ok = false; report.error = error.stack; process.exitCode = 1; console.error(error.stack); }
    finally {
        service?.onStop(); report.finished = new Date().toISOString(); await saveReport();
        console.log(JSON.stringify({ ok: report.ok, evidence, cases: report.cases.map(item => ({ chip: item.chip, ok: item.ok, elapsedMs: item.elapsedMs })) }));
    }
}

async function launch() {
    assert.equal(process.platform, 'darwin', 'This acceptance runner requires macOS sandbox-exec; it does not claim offline isolation on other hosts.');
    assert.equal(process.arch, 'arm64', 'This acceptance runner checks Apple Silicon without Rosetta; other host variants need their own execution policy.');
    assert.equal(values.root, undefined, 'The launcher always creates a new empty root; --root is reserved for its worker.');
    if (values.app) assert.ok(!values.resources && !values.bundles, 'An installed test requires the application’s own resources');
    const app = values.app && await fs.realpath(values.app);
    const pack = values.pack && await fs.realpath(values.pack);
    if (pack) assert.ok(app && (await fs.stat(pack)).isFile(), '--pack requires an installed app and a local ZIP');
    const resources = await fs.realpath(app ? path.join(app, 'Contents/Resources/app/node_modules/@scope/studio-extension/resources/arduino')
        : values.resources || path.resolve(__dirname, '../scope-extension/resources/arduino'));
    const bundles = await fs.realpath(values.bundles || path.join(resources, 'offline'));
    await fs.access(path.join(bundles, `${process.platform}-${process.arch}`, 'manifest.json'));
    const root = await fs.realpath(await fs.mkdtemp('/private/tmp/nodu-arduino-offline-'));
    for (const file of ['arduino-archive-check.cjs', 'arduino-space.cjs', 'k210-offline-smoke.cjs']) {
        await fs.copyFile(path.join(__dirname, file), path.join(root, file));
    }
    await fs.copyFile(__filename, path.join(root, 'runner.cjs'));
    const deniedPaths = [path.join(os.homedir(), 'Library/Arduino15'), path.join(os.homedir(), '.arduino15'),
        path.join(os.homedir(), '.local/share/bysj-common-app/arduino'), path.join(os.homedir(), '.nodu/arduino'),
        '/Applications/Arduino IDE.app', '/private/tmp/nodu-arduino-e2e-20261026',
        '/opt/homebrew/bin/arduino-cli', '/usr/local/bin/arduino-cli'];
    const allDenied = [...new Set(deniedPaths.flatMap(item => {
        try { return [item, fsSync.realpathSync(item)]; } catch { return [item]; }
    }))];
    const policy = '(version 1)\n(allow default)\n(deny network*)\n'
        + (app ? `(deny file-write* (subpath ${JSON.stringify(app)}))\n` : '')
        + (pack ? '(deny file-write* (literal ' + JSON.stringify(pack) + '))\n' : '')
        + allDenied.map(item => `(deny file-read* (subpath ${JSON.stringify(item)}))`).join('\n') + '\n'
        + ['home', 'maintenance'].map(name => `(deny process-exec (literal ${JSON.stringify(path.join(root, name, 'data/packages/builtin/tools/ctags/5.8-arduino11/ctags'))}))\n`).join('');
    const policyFile = path.join(root, 'sandbox.sb'); await fs.writeFile(policyFile, policy);
    const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !key.startsWith('ARDUINO_') && !key.startsWith('NODU_ARDUINO_') && !['NODE_PATH', 'NODE_OPTIONS'].includes(key)));
    env.PATH = cleanPath; env.NODU_ARDUINO_HOME = path.join(root, 'home'); env.NODU_ARDUINO_RESOURCES = resources; env.NODU_ARDUINO_OFFLINE_BUNDLES = bundles;
    console.log(`Evidence root: ${root}`);
    const executable = app ? path.join(app, 'Contents/MacOS/Nodu') : process.execPath;
    const args = ['-f', policyFile, executable, __filename, '--worker', '--root', root, '--resources', resources, '--bundles', bundles, '--first', values.first];
    if (app) {
        env.ELECTRON_RUN_AS_NODE = '1';
        env.HOME = path.join(root, 'user');
        env.TMPDIR = path.join(root, 'tmp');
        await fs.mkdir(env.HOME); await fs.mkdir(env.TMPDIR);
        args.push('--app', app);
        if (pack) args.push('--pack', pack);
    }
    if (values.language) args.push('--language');
    if (values.simulation) { args.push('--simulation'); }
    await fs.writeFile(path.join(root, 'launch.json'), JSON.stringify({ executable: '/usr/bin/sandbox-exec', args, path: cleanPath, deniedPaths: allDenied,
        runnerSha256: sha(await fs.readFile(__filename)) }, null, 2) + '\n');
    const code = await new Promise((resolve, reject) => {
        const child = spawn('/usr/bin/sandbox-exec', args, { env, stdio: ['ignore', 'pipe', 'pipe'], shell: false });
        const log = fsSync.createWriteStream(path.join(root, 'worker.log'));
        child.stdout.on('data', bytes => { log.write(bytes); process.stdout.write(bytes); });
        child.stderr.on('data', bytes => { log.write(bytes); process.stderr.write(bytes); });
        child.once('error', reject); child.once('close', (code, signal) => { log.end(); resolve(signal ? 1 : code); });
    });
    process.exitCode = code;
}

(values.worker ? worker() : launch()).catch(error => { console.error(error.stack); process.exitCode = 1; });
