// SPDX-License-Identifier: MIT
require('reflect-metadata');
const { test } = require('node:test');
const assert = require('node:assert/strict');
const { createHash } = require('node:crypto');
const fs = require('node:fs/promises');
const { existsSync } = require('node:fs');
const { tmpdir } = require('node:os');
const { join, dirname, basename } = require('node:path');
const { gzipSync } = require('node:zlib');
const { NoduArduinoServer } = require('../lib/node/nodu-arduino-server');
const { arduinoBuildPath } = require('../lib/node/nodu-arduino-project');
const { installArduinoCli } = require('../lib/node/nodu-arduino-toolchain');
const { createSourceProject, parseProjectRequest } = require('../lib/node/nodu-project-generator');
const { captureArduinoSimulationInputs, discoverArduinoSimulationDependencies } = require('../lib/node/nodu-arduino-simulation-package');

const host = `${process.platform}-${process.arch}`, suffix = process.platform === 'win32' ? '.exe' : '';
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
const cliFile = 'arduino-cli_1.5.1_fixture.tar.gz';
const core = 'data/internal/esp32_esp32_3.3.12_feadd113249efafd';
function cliArchive() {
    const chunks = [];
    for (const name of ['arduino-cli' + suffix, 'LICENSE.txt']) {
        const header = Buffer.alloc(512);
        header.write(name); header.write('00000000003', 124); header[156] = 48;
        chunks.push(header, Buffer.from('cli'), Buffer.alloc(509));
    }
    return gzipSync(Buffer.concat([...chunks, Buffer.alloc(1024)]));
}

// Exercise the real service, seed, CLI installer, build receipts and cleanup. Only the CLI process is simulated.
async function fixture(t, grouped = false) {
    const dir = await fs.realpath(await fs.mkdtemp(join(tmpdir(), 'nodu-storage-')));
    const home = join(dir, 'home'), root = join(dir, 'offline'), resources = join(dir, 'resources');
    t.after(() => fs.rm(dir, { recursive: true, force: true }));
    for (const [key, value] of Object.entries({ NODU_ARDUINO_OFFLINE_BUNDLES: root, NODU_ARDUINO_RESOURCES: resources, NODU_ARDUINO_CLI: undefined })) {
        const before = process.env[key];
        const set = v => { if (v === undefined) { delete process.env[key]; } else { process.env[key] = v; } };
        set(value); t.after(() => set(before));
    }
    const cli = cliArchive(), properties = { 'esp32c3.name': 'C3', 'esp32c3.build.mcu': 'esp32c3',
        'esp32s3.name': 'S3', 'esp32s3.build.mcu': 'esp32s3', 'esp32s3.menu.USBMode.hwcdc': 'Hardware',
        'esp32s3.menu.CDCOnBoot.default': 'Default', 'esp32s3.menu.UploadMode.default': 'Default' };
    await fs.mkdir(join(resources, 'libraries'), { recursive: true });
    await fs.writeFile(join(resources, 'libraries/manifest.json'), '{"libraries":[]}');
    await fs.writeFile(join(resources, 'boards-3.3.12.json'), JSON.stringify({ version: '3.3.12', properties }));
    await fs.writeFile(join(resources, 'cli-manifest.json'), JSON.stringify({ version: '1.5.1', assets: { [host]: { file: cliFile, sha256: sha(cli) } } }));
    const manifest = { id: 'storage', schemaVersion: 1, host, cliVersion: '1.5.1', coreVersion: '3.3.12', files: [] };
    async function add(kind, target, bytes) {
        const path = kind + '/' + basename(target), file = join(root, host, path);
        await fs.mkdir(dirname(file), { recursive: true });
        await fs.writeFile(file, bytes);
        manifest.files.push({ kind, path, target, sha256: sha(bytes), size: Buffer.byteLength(bytes) });
        return file;
    }
    const arch = process.arch === 'arm64' ? 'aarch64' : 'x86_64';
    const system = { host: arch + ({ darwin: '-apple-darwin', linux: '-linux-gnu', win32: '-mingw32' })[process.platform],
        archiveFileName: 'tool.zip', checksum: 'SHA-256:' + sha('tool') };
    const tool = { name: 'dfu-util', version: '0.1' };
    await add('index', 'data/package_index.json', JSON.stringify({ packages: [{ name: 'arduino', tools: [{ ...tool, systems: [system] }] }] }));
    await add('profile', core + '/boards.txt', Object.entries(properties).map(row => row.join('=')).join('\n'));
    await add('profile', core + '/platform.txt', '\nversion=3.3.12\n');
    const platform = { version: '3.3.12', toolsDependencies: [{ packager: 'arduino', ...tool }] };
    const pack = { name: 'esp32', platforms: [platform], tools: [] };
    if (grouped) {
        manifest.components = [{ id: 'arduino-cli@1.5.1', archive: 'cli/' + cliFile }];
        const builtin = ['ctags', 'dfu-discovery', 'mdns-discovery', 'serial-discovery', 'serial-monitor'];
        for (const name of [...builtin, 'esp-rv32', 'esp-x32', 'esptool_py', 'mklittlefs', 'mkspiffs', 'esp32c3-libs', 'esp32s3-libs']) {
            const file = name + '.zip', packager = builtin.includes(name) ? 'builtin' : 'esp32';
            await add('package', 'downloads/packages/' + file, name);
            manifest.components.push({ id: packager + ':' + name + '@1', archive: 'package/' + file });
            if (packager === 'esp32') {
                platform.toolsDependencies.push({ name, packager, version: '1' });
                pack.tools.push({ name, version: '1', systems: [{ ...system, archiveFileName: file,
                    checksum: 'SHA-256:' + sha(name), size: name.length }] });
            }
        }
    }
    await add('profile', core + '/installed.json', JSON.stringify({ packages: [pack] }));
    await add('cli', 'downloads/' + cliFile, cli);
    const source = await add('package', 'downloads/packages/tool.zip', 'tool');
    await fs.writeFile(join(root, host, 'manifest.json'), JSON.stringify(manifest));
    const project = await createSourceProject(parseProjectRequest({ parent: dir, name: 'StorageCase', chip: 'esp32c3', template: 'hello' }));
    const compiler = join(home, 'data/internal/esp32_compiler/bin/compiler' + suffix);
    const archive = join(home, 'downloads/packages/tool.zip'), cliCopy = join(home, 'downloads', cliFile);
    const seen = [], staged = [], request = { path: project.path, operationId: 'storage' };
    class Server extends NoduArduinoServer {
        directory() { return home; }
        async run(operation, _request, args, cwd) {
            if (args.includes('version')) {
                staged.push((await fs.readdir(join(home, 'downloads/packages'))).sort());
                return { code: 0, output: '{"VersionString":"1.5.1"}' };
            }
            seen.push([existsSync(archive), existsSync(cliCopy)]);
            if (this.cancelled) { operation.cancelled = true; operation.abort.abort(); }
            if (this.fail) { return { code: 1, output: 'installation failed' }; }
            const build = args.includes('--build-path') ? args[args.indexOf('--build-path') + 1] : arduinoBuildPath(home, cwd);
            await fs.mkdir(build, { recursive: true });
            let binary = compiler;
            if (grouped) {
                const chip = JSON.parse(await fs.readFile(join(cwd, 'nodu.json'))).target.mcu;
                const name = chip === 'esp32c3' ? 'esp-rv32' : 'esp-x32';
                const metadata = JSON.parse(await fs.readFile(join(home, core, 'installed.json')));
                const deps = metadata.packages[0].platforms[0].toolsDependencies.map(d => d.name);
                assert.ok(deps.includes(name) && deps.includes(chip + '-libs'));
                binary = join(home, 'data/internal/esp32_' + name + '_1_hash/bin/test-g++' + suffix);
                const flags = join(home, 'data/internal/esp32_' + chip + '-libs_1_hash/flags/cpp_flags');
                if (!existsSync(flags)) { await fs.mkdir(dirname(flags), { recursive: true }); await fs.writeFile(flags, '-Os'); }
            }
            if (!existsSync(binary)) {
                await fs.mkdir(dirname(binary), { recursive: true });
                await fs.writeFile(binary, 'compiler', { mode: 0o755 });
            }
            if (!this.noDatabase) { await fs.writeFile(join(build, 'compile_commands.json'), JSON.stringify([{ arguments: [binary] }])); }
            await fs.writeFile(join(build, basename(cwd) + '.ino.bin'), 'firmware');
            return { code: 0, output: '' };
        }
    }
    function start() { const server = new Server(); t.after(() => server.onStop()); return server; }
    return { dir, home, source, request, compiler, seen, staged, start, offline: { root, manifest }, copies: () => [existsSync(archive), existsSync(cliCopy)] };
}

test('direct compile reclaims downloads, restart and bootstrap reuse tools, removing a compiler triggers offline repair', async t => {
    const f = await fixture(t), first = f.start();
    const result = await first.compile(f.request);
    assert.equal(result.ok, true, result.error);
    assert.deepEqual(f.copies(), [false, false]);
    const second = f.start();
    assert.equal((await second.prepare(f.request)).ok, true);
    assert.equal((await second.inspect(f.request.path)).ready, true);
    assert.equal((await f.start().inspect(f.request.path)).ready, true);
    assert.deepEqual(f.seen, [[true, true], [false, false], [false, false]]);
    await fs.unlink(f.compiler);
    assert.equal((await second.inspect(f.request.path)).ready, true);
    assert.deepEqual(f.seen.at(-1), [true, true]);
    assert.deepEqual(f.copies(), [false, false]);
    await fs.unlink(f.compiler); await fs.unlink(f.source);
    const missing = await second.prepare(f.request);
    assert.equal(missing.ok, false); assert.match(missing.error, /修复 Nodu/);
    assert.equal(f.seen.length, 4);
});

test('failure, cancellation and an unproven compiler keep downloads for the next successful preparation', async t => {
    const f = await fixture(t);
    for (const key of ['fail', 'cancelled', 'noDatabase']) {
        const server = f.start(); server[key] = true;
        const result = await server.prepare(f.request);
        assert.equal(result.ok, false);
        assert.deepEqual(f.copies(), [true, true]);
        assert.equal(existsSync(join(f.home, '.environment-ready.json')), false);
    }
    const server = f.start(); server.noDatabase = true;
    assert.equal((await server.compile(f.request)).ok, true);
    assert.deepEqual(f.copies(), [true, true]);
    assert.equal((await f.start().prepare(f.request)).ok, true);
    assert.deepEqual(f.copies(), [false, false]);
});

test('an explicitly managed external CLI does not opt into archive reclamation', async t => {
    const f = await fixture(t); process.env.NODU_ARDUINO_CLI = join(f.home, 'external-cli');
    assert.equal((await f.start().prepare(f.request)).ok, true);
    assert.deepEqual(f.copies(), [true, true]);
});

test('CLI recovery and simulation use bundled bytes after reclamation and still reject tampering', async t => {
    const f = await fixture(t), server = f.start();
    assert.equal((await server.inspect(f.request.path)).ready, true);
    assert.deepEqual(f.copies(), [false, false]);
    const cli = server.binary();
    await fs.unlink(cli);
    assert.equal(await installArduinoCli(f.home, new AbortController().signal, () => {}, false, f.offline), cli);
    assert.deepEqual(f.copies(), [false, false]);
    const yaml = join(f.request.path, 'sketch.yaml');
    await fs.writeFile(yaml, (await fs.readFile(yaml, 'utf8')).replace(/    libraries:[\s\S]*/, '    libraries: []\n'));
    const discover = () => discoverArduinoSimulationDependencies(f.home, f.request.path, cli, f.offline);
    const dependencies = await discover();
    assert.equal(dependencies.find(tool => tool.name === 'dfu-util').path, f.source);
    const capture = () => captureArduinoSimulationInputs({ projectPath: f.request.path, dependencies,
        producerVersion: '2.1.0', cliVersion: '1.5.1', coreVersion: '3.3.12', idfVersion: '5.5.5' });
    assert.ok((await capture()).dependencyDigest);
    await fs.writeFile(f.source, 'edit');
    await assert.rejects(capture(), /校验和不匹配/);
    await fs.appendFile(join(f.home, 'data/package_index.json'), ' ');
    await assert.rejects(discover(), /索引校验失败/);
});

async function targets(t) {
    const f = await fixture(t, true);
    const project = await createSourceProject(parseProjectRequest({ parent: f.dir, name: 'StorageS3', chip: 'esp32s3', template: 'hello' }));
    return { ...f, c3: f.request, s3: { path: project.path, operationId: 's3' } };
}
for (const first of ['c3', 's3']) {
    test('first ' + first + ' install stages only its target, peer adds two packages, restart uses neither', async t => {
        const f = await targets(t), other = first === 'c3' ? 's3' : 'c3';
        const tools = { c3: ['esp-rv32.zip', 'esp32c3-libs.zip'], s3: ['esp-x32.zip', 'esp32s3-libs.zip'] };
        const server = f.start();
        assert.equal((await server.inspect(f[first].path)).ready, true);
        assert.equal(f.staged[0].length, 10);
        for (const file of tools[other]) { assert.equal(f.staged[0].includes(file), false); }
        const result = await server.compile(f[other]); assert.ok(result.ok, result.error);
        assert.deepEqual(f.staged.at(-1), tools[other]);
        assert.ok((await f.start().prepare(f[first])).ok);
        assert.deepEqual(f.staged.at(-1), []);
        assert.deepEqual(await fs.readdir(join(f.home, 'downloads/packages')), []);
        assert.deepEqual(JSON.parse(await fs.readFile(join(f.home, '.environment-ready.json'))).targets, ['esp32c3', 'esp32s3']);
    });
}
test('unavailable S3 package never blocks C3 or silently falls back to the network', async t => {
    const f = await targets(t);
    await fs.unlink(join(f.offline.root, host, 'package/esp-x32.zip'));
    assert.equal((await f.start().prepare(f.c3)).ok, true);
    const bad = await f.start().prepare(f.s3);
    assert.equal(bad.ok, false); assert.match(bad.error, /修复 Nodu/);
    assert.equal(f.staged.length, 1);
    assert.equal((await f.start().prepare(f.c3)).ok, true);
    assert.deepEqual(JSON.parse(await fs.readFile(join(f.home, '.environment-ready.json'))).targets, ['esp32c3']);
});
test('two simultaneous opens do not share a bootstrap for different chips', async t => {
    const f = await targets(t), server = f.start();
    const both = await Promise.all([server.inspect(f.c3.path), server.inspect(f.s3.path)]);
    assert.ok(both.every(p => p.ready));
    assert.deepEqual(f.staged.map(files => files.length), [10, 2]);
});
test('a modified original profile is rejected before a compiler can run', async t => {
    const f = await targets(t);
    const original = join(f.offline.root, host, 'profile/installed.json');
    const data = await fs.readFile(original);
    data[0] ^= 1; await fs.writeFile(original, data);
    const result = await f.start().prepare(f.c3);
    assert.equal(result.ok, false); assert.match(result.error, /修复 Nodu/);
    assert.equal(f.staged.length, 0);
});
test('profile lock refuses active owners and recovers a dead owner without deleting another marker', async t => {
    const { lockArduinoHome } = require('../lib/node/nodu-arduino-lock');
    const f = await targets(t); await fs.mkdir(f.home);
    const release = await lockArduinoHome(f.home);
    const denied = await f.start().compile(f.c3); assert.match(denied.error, /其他窗口/);
    await release();
    const lock = join(f.home, '.arduino-operation');
    await fs.mkdir(lock); await fs.writeFile(join(lock, '2147483646-' + require('node:crypto').randomUUID()), '');
    const current = await lockArduinoHome(f.home);
    await release(); await assert.rejects(lockArduinoHome(f.home), /其他窗口/);
    await current();
    assert.equal(existsSync(lock), false);
});

test('language service cannot start a different board on C3 readiness alone', async t => {
    const f = await targets(t), server = f.start();
    const { arduinoLanguageSpec } = require('../lib/node/nodu-arduino-language');
    await server.inspect(f.c3.path);
    const cli = server.binary(), env = { home: f.home, cli, als: cli, clangd: cli, launcher: cli, managedRoot: f.offline.root };
    assert.equal((await arduinoLanguageSpec(f.c3.path, env)).ok, true);
    assert.match((await arduinoLanguageSpec(f.s3.path, env)).error, /ESP32S3/);
    await server.inspect(f.s3.path);
    assert.equal((await arduinoLanguageSpec(f.s3.path, env)).ok, true);
    await fs.unlink(join(f.home, 'data/internal/esp32_esp32s3-libs_1_hash/flags/cpp_flags'));
    assert.equal((await arduinoLanguageSpec(f.s3.path, env)).ok, false);
});
