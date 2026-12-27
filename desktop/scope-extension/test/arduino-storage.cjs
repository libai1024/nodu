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
const { captureArduinoSimulationInputs, discoverArduinoSimulationDependencies,
    verifyArduinoSimulationDependencies } = require('../lib/node/nodu-arduino-simulation-package');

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
        async run(operation, _request, args, cwd, config) {
            const activeHome = dirname(config);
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
                const metadata = JSON.parse(await fs.readFile(join(activeHome, core, 'installed.json')));
                const deps = metadata.packages[0].platforms[0].toolsDependencies.map(d => d.name);
                assert.ok(deps.includes(name) && deps.includes(chip + '-libs'));
                binary = join(activeHome, 'data/internal/esp32_' + name + '_1_hash/bin/test-g++' + suffix);
                const flags = join(activeHome, 'data/internal/esp32_' + chip + '-libs_1_hash/flags/cpp_flags');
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

for (const platform of ['win32-x64', 'darwin-arm64']) {
    test(`slim ${platform} compilers cannot collide with upstream 2601 in the default index`, t => checkSlim(t, platform));
}

async function checkSlim(t, platform) {
    const { planArduinoTarget } = require('../lib/node/nodu-arduino-target');
    const { damagedArduinoTools } = require('../lib/node/nodu-arduino-repair');
    const { home, offline } = await fixture(t, true), { manifest, root } = offline;
    if (host !== platform) await fs.rename(join(root, host), join(root, platform));
    manifest.host = platform;
    const record = manifest.files.find(f => f.path.endsWith('/installed.json'));
    const source = join(root, platform, record.path), json = JSON.parse(await fs.readFile(source, 'utf8'));
    const pack = json.packages[0], compilers = ['esp-rv32', 'esp-x32'];
    for (const entry of [...pack.tools, ...pack.platforms[0].toolsDependencies]) {
        if (compilers.includes(entry.name)) entry.version = '2601';
    }
    const bytes = JSON.stringify(json);
    record.sha256 = sha(bytes); record.size = Buffer.byteLength(bytes);
    await fs.writeFile(source, bytes);
    manifest.slimmedPackages = {};
    for (const name of compilers) {
        const component = manifest.components.find(c => c.id === 'esp32:' + name + '@1');
        component.id = 'esp32:' + name + '@2601';
        const file = manifest.files.find(f => f.path === component.archive);
        manifest.slimmedPackages[component.id] = { slimmedSize: file.size, slimmedSha256: file.sha256 };
    }
    const { arduinoProfileToolVersion } = require('../lib/node/nodu-arduino-target');
    assert.throws(() => arduinoProfileToolVersion({ ...manifest, host: 'linux-arm64' }, compilers[0], '2601'), /裁剪工具/);
    const inputs = structuredClone(manifest);
    for (const [chip, other] of [['esp32c3', 'esp32s3'], ['esp32s3', 'esp32c3']]) {
        const plan = await planArduinoTarget(offline, chip, [other]);
        const actual = JSON.parse(plan.profile.bytes).packages[0];
        assert.equal(plan.archives.size, 2);
        for (const name of compilers) {
            const version = actual.platforms[0].toolsDependencies.find(d => d.name === name).version;
            assert.equal(version, '2601.0.0-nodu.1');
            assert.equal(actual.tools.find(d => d.name === name).version, version);
        }
    }
    const folder = 'esp32_esp-x32_2601.0.0-nodu.1_94516a4ff9e54483';
    for (const dir of [folder, folder.replace('2601.0.0-nodu.1', '2601')]) {
        await fs.mkdir(join(home, 'data/internal', dir), { recursive: true });
    }
    const missing = await damagedArduinoTools(home, manifest, 'esp32s3');
    assert.equal(missing.length, 5);
    assert.ok(missing.every(file => file.includes(folder)));
    assert.equal(await fs.readFile(source, 'utf8'), bytes);
    assert.deepEqual(manifest, inputs);
    manifest.slimmedPackages['esp32:esp-rv32@2601'].slimmedSha256 = 'a'.repeat(64);
    await assert.rejects(planArduinoTarget(offline, 'esp32c3', []), /裁剪工具/);
    delete manifest.slimmedPackages;
    const plain = await planArduinoTarget(offline, 'esp32c3', []);
    assert.equal(JSON.parse(plain.profile.bytes).packages[0].tools.find(t => t.name === 'esp-rv32').version, '2601');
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
    test(first + ' simulation lock accepts only the verified peer expansion, with original build evidence', async t => {
        const f = await targets(t), server = f.start(), projectPath = f[first].path, yaml = join(projectPath, 'sketch.yaml');
        await fs.writeFile(yaml, (await fs.readFile(yaml, 'utf8')).replace(/    libraries:[\s\S]*/, '    libraries: []\n'));
        assert.ok((await server.prepare(f[first])).ok);
        await fs.mkdir(join(f.home, 'data/internal/esp32_esptool_py_1_hash'));
        const file = join(f.home, core, 'installed.json'), single = await fs.readFile(file);
        const discover = () => discoverArduinoSimulationDependencies(f.home, projectPath, server.binary(), f.offline);
        const capture = dependencies => captureArduinoSimulationInputs({ projectPath, dependencies,
            producerVersion: '2.1.0', cliVersion: '1.5.1', coreVersion: '3.3.12', idfVersion: '5.5.5' });
        const deps = await discover(), snapshot = await capture(deps), original = snapshot.dependencyDigest;
        await verifyArduinoSimulationDependencies(snapshot);
        assert.ok((await server.prepare(f[first === 'c3' ? 's3' : 'c3'])).ok);
        const both = await fs.readFile(file);
        assert.notDeepEqual(single, both);
        await verifyArduinoSimulationDependencies(snapshot);
        assert.equal(snapshot.dependencyDigest, original);
        await assert.rejects(capture(deps), /依赖内容已修改/);
        const expanded = await capture(await discover());
        await fs.appendFile(file, ' ');
        await assert.rejects(verifyArduinoSimulationDependencies(snapshot), /依赖内容已修改/);
        await assert.rejects(discover(), /安装记录与离线清单不匹配/);
        await fs.writeFile(file, single);
        await assert.rejects(verifyArduinoSimulationDependencies(expanded), /依赖内容已修改/);
        await fs.writeFile(file, both);
        await fs.appendFile(join(f.home, core, 'platform.txt'), ' ');
        await assert.rejects(verifyArduinoSimulationDependencies(snapshot), /依赖内容已修改/);
    });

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
    const profile = join(f.home, core, 'installed.json'), before = await fs.readFile(profile);
    const bad = await f.start().prepare(f.s3);
    assert.deepEqual(await fs.readFile(profile), before);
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

test('partial tool repair is cancellable, scoped to pinned versions and never replaces a directory', async t => {
    const { damagedArduinoTools, restoreArduinoTools } = require('../lib/node/nodu-arduino-repair');
    const f = await targets(t), clean = join(f.dir, 'scratch');
    const folder = 'data/internal/esp32_esp-rv32_1_0123456789abcdef/bin/';
    const file = folder + 'riscv32-esp-elf-g++' + suffix;
    await fs.mkdir(join(f.home, folder), { recursive: true });
    await fs.mkdir(join(f.home, folder.replace('_1_', '_old_')), { recursive: true });
    await fs.writeFile(join(f.home, folder, 'private'), 'keep');
    await fs.mkdir(join(clean, folder), { recursive: true });
    await fs.writeFile(join(clean, file), 'verified', { mode: 0o755 });
    const scan = target => damagedArduinoTools(f.home, f.offline.manifest, target);
    assert.deepEqual(await scan('esp32s3'), []);
    const missing = await scan('esp32c3');
    assert.ok(missing.includes(file) && missing.every(name => name.startsWith(folder)));
    await assert.rejects(restoreArduinoTools(f.home, clean, [file], AbortSignal.abort()), /abort/i);
    assert.ok(!existsSync(join(f.home, file)));
    await restoreArduinoTools(f.home, clean, [file], new AbortController().signal);
    assert.equal(await fs.readFile(join(f.home, folder, 'private'), 'utf8'), 'keep');
    assert.equal((await scan('esp32c3')).includes(file), false);
    await fs.unlink(join(f.home, file));
    await fs.symlink(join(clean, folder), join(f.home, file), 'junction');
    await assert.rejects(scan('esp32c3'), /资源文件/);
    await assert.rejects(restoreArduinoTools(f.home, clean, [file], new AbortController().signal), /资源文件/);
    assert.equal(await fs.readFile(join(clean, file), 'utf8'), 'verified');
});

test('storage inspection is read-only, accounts for disjoint categories and never initializes CLI', async t => {
    const f = await targets(t), server = f.start();
    const empty = await server.storage();
    assert.equal(empty.bytes, 0); assert.equal(empty.historyBytes, 0); assert.equal(empty.chips.esp32c3.state, 'absent');
    assert.equal(empty.bundle, 'available');
    assert.ok(!existsSync(f.home)); assert.equal(f.staged.length, 0);
    assert.equal((await server.inspect(f.c3.path)).ready, true);
    await fs.mkdir(join(f.home, 'user'), { recursive: true });
    await fs.writeFile(join(f.home, 'user/my-lib.h'), 'private');
    const current = await server.storage();
    assert.equal(current.chips.esp32c3.state, 'ready'); assert.ok(current.chips.esp32c3.bytes > 0);
    assert.deepEqual(current.chips.esp32s3, { state: 'absent', bytes: 0 });
    assert.equal(current.bytes, current.shared + current.chips.esp32c3.bytes + current.cache.bytes + current.retained);
    assert.ok(current.retained >= 7 && current.shared > 0);
    assert.equal(f.staged.length, 1);
    await fs.unlink(join(f.offline.root, host, 'manifest.json'));
    assert.equal((await server.storage()).bundle, 'invalid');
    process.env.NODU_ARDUINO_CLI = join(f.dir, 'external');
    assert.equal((await server.storage()).bundle, 'external');
});

async function cacheFixture(t) {
    const f = await targets(t), server = f.start(), sketch = arduinoBuildPath(f.home, f.c3.path);
    const put = async (path, data) => { await fs.mkdir(dirname(path), { recursive: true }); await fs.writeFile(path, data); };
    const options = JSON.stringify({ sketchLocation: f.c3.path, fqbn: 'esp32:esp32:esp32c3' });
    await put(join(sketch, 'build.options.json'), options);
    const core = join(f.home, 'cache/cores', 'a'.repeat(32));
    await put(join(core, '.last-used'), '');
    const deletable = [join(core, 'core.a'), join(sketch, basename(f.c3.path) + '.ino.bin'), join(sketch, 'libraries/lcd/a.cpp.o')];
    for (const file of deletable) { await put(file, 'generated'); }
    const wrong = join(f.home, 'cache/sketches', '1'.repeat(32));
    await put(join(wrong, 'build.options.json'), options);
    const retained = [join(sketch, 'sketch/notes.cpp'), join(sketch, 'custom.bin'), join(wrong, 'compile_commands.json'),
        join(f.home, 'builds/123/program.ino.bin'), join(f.home, 'projects/current.json'), join(f.home, 'user/libraries/a/lib.h'),
        join(f.home, 'downloads/packages/extra.zip'), join(f.home, 'cache/cores/user/core.a'), join(f.dir, 'outside/hidden.o')];
    for (const file of retained) { await put(file, 'keep'); }
    await fs.symlink(join(f.dir, 'outside'), join(sketch, 'libraries/redirect'), 'junction');
    await fs.link(retained[0], join(sketch, 'libraries/hardlink.o'));
    const clean = preview => server.maintain({ operationId: 'clean-storage', kind: 'clean', preview });
    return { ...f, server, clean, retained, deletable };
}

test('cache cleanup never removes user files, links, inactive profiles, published binaries or stale previews', async t => {
    const f = await cacheFixture(t), { server } = f;
    await fs.symlink(join(f.dir, 'outside'), join(f.home, 'builds/redirect'), 'junction');
    const before = await server.storage();
    assert.equal(before.historyBytes, 8);
    assert.ok(before.retained >= before.historyBytes);
    assert.equal(before.cache.files, 3); assert.equal(before.cache.bytes, 27);
    await assert.rejects(f.clean('../../outside'), /重新确认/);
    await fs.writeFile(f.deletable[1], 'different');
    await assert.rejects(f.clean(before.cache.preview), /重新确认/);
    assert.ok(f.deletable.every(existsSync));
    const preview = await server.storage();
    assert.notEqual(preview.cache.preview, before.cache.preview);
    const result = await f.clean(preview.cache.preview);
    assert.deepEqual(result, { removed: 27, repaired: 0 });
    for (const file of f.retained) { assert.equal(await fs.readFile(file, 'utf8'), 'keep'); }
    assert.ok(!f.deletable.some(existsSync));
    assert.ok(!existsSync(join(f.home, 'arduino-cli.yaml')));
    const after = await server.storage();
    assert.equal(after.bytes, before.bytes - result.removed); assert.equal(after.cache.bytes, 0);
    assert.equal(after.historyBytes, before.historyBytes);
    assert.equal(after.retained, before.retained);
    await assert.rejects(f.clean(preview.cache.preview), /重新确认/);
});

test('cleanup refuses active profile locks, replaced cache directories, and cancelled operations', async t => {
    const { lockArduinoHome } = require('../lib/node/nodu-arduino-lock');
    const { clearArduinoCache } = require('../lib/node/nodu-arduino-storage');
    const f = await cacheFixture(t);
    const { cache } = await f.server.storage();
    const release = await lockArduinoHome(f.home);
    try { await assert.rejects(f.clean(cache.preview), /其他窗口/); } finally { await release(); }
    await assert.rejects(clearArduinoCache(f.home, cache.preview, AbortSignal.abort()), /abort/i);
    assert.ok(f.deletable.every(existsSync));
    const old = join(f.dir, 'was-cache');
    await fs.rename(join(f.home, 'cache'), old);
    await fs.symlink(old, join(f.home, 'cache'), 'junction');
    assert.equal((await f.server.storage()).cache.bytes, 0);
    await assert.rejects(f.clean(cache.preview), /重新确认/);
    assert.ok(f.deletable.every(existsSync));
});

test('maintenance runs without a project, repairs same-size damage and is owned by the requesting connection', async t => {
    const { arduinoConnection } = require('../lib/node/nodu-arduino-server');
    const f = await targets(t), server = f.start(), events = [];
    const connection = arduinoConnection(server, { onArduinoOutput(event) { events.push(event); } });
    t.after(() => connection.dispose());
    const { service } = connection;
    assert.equal((await service.storage()).bytes, 0);
    await assert.rejects(service.maintain({ kind: 'prepare', chip: '../../unsupported', operationId: 'invalid' }), /无效/);
    assert.ok(!existsSync(f.home));
    const req = { operationId: 'setup', kind: 'prepare', chip: 'esp32s3' };
    const source = await fs.readFile(join(f.s3.path, 'nodu.json'));
    await service.maintain(req);
    const report = await service.storage();
    assert.equal(report.chips.esp32s3.state, 'ready');
    assert.equal(report.chips.esp32c3.state, 'absent');
    const flags = join(f.home, 'data/internal/esp32_esp32s3-libs_1_hash/flags/cpp_flags');
    await fs.writeFile(flags, 'bad');
    const privateFile = join(dirname(flags), 'extra');
    await fs.writeFile(privateFile, 'keep');
    const result = await service.maintain({ ...req, kind: 'repair' });
    assert.equal(result.repaired, 1); assert.equal(await fs.readFile(flags, 'utf8'), '-Os');
    assert.equal(await fs.readFile(privateFile, 'utf8'), 'keep');
    assert.equal((await service.storage()).chips.esp32s3.state, 'ready');
    assert.ok(events.length > 0 && events.every(e => e.operationId === 'setup'));
    assert.ok(!(await fs.readdir(f.home)).some(name => /^\.(maintenance|repair)-/.test(name)));
    assert.deepEqual(await fs.readFile(join(f.s3.path, 'nodu.json')), source);
    assert.equal((await service.maintain({ ...req, kind: 'repair' })).repaired, 0);
    connection.dispose();
    await assert.rejects(async () => service.storage(), /关闭/);
    await assert.rejects(service.maintain(req), /关闭/);
});

test('repair respects legitimate archive hard links without writing through linked copies', async t => {
    const { changedArduinoTools, restoreArduinoTools } = require('../lib/node/nodu-arduino-repair');
    const f = await targets(t), clean = join(f.dir, 'clean'), signal = new AbortController().signal;
    const group = 'data/internal/esp32_esp-x32_1_0123456789abcdef/lib';
    for (const [root, value] of [[f.home, 'old'], [clean, 'new']]) {
        const dir = join(root, group);
        await fs.mkdir(dir, { recursive: true }); await fs.writeFile(join(dir, 'libc.a'), value);
        await fs.link(join(dir, 'libc.a'), join(dir, 'libg.a'));
    }
    const changes = await changedArduinoTools(f.home, clean, signal);
    assert.equal(changes.length, 2);
    await restoreArduinoTools(f.home, clean, [group + '/libc.a'], signal);
    assert.equal(await fs.readFile(join(f.home, group, 'libg.a'), 'utf8'), 'old');
    await restoreArduinoTools(f.home, clean, [group + '/libg.a'], signal);
    assert.deepEqual(await changedArduinoTools(f.home, clean, signal), []);
    await fs.link(join(f.home, group, 'libc.a'), join(f.dir, 'external'));
    await fs.link(join(f.home, group, 'libc.a'), join(f.dir, 'outside'));
    await assert.rejects(changedArduinoTools(f.home, clean, signal), /共享/);
});

test('a cancelled repair, missing bundle and external CLI cannot report successful setup', async t => {
    const f = await targets(t), server = f.start();
    const action = { kind: 'repair', operationId: 'fix', chip: 'esp32c3' };
    server.cancelled = true;
    await assert.rejects(server.maintain(action), /停止|abort/i);
    assert.ok(!(await fs.readdir(f.home)).some(name => /^\.(maintenance|repair)-/.test(name)));
    server.cancelled = false;
    await server.maintain({ ...action, kind: 'prepare' });
    await fs.unlink(join(f.offline.root, host, 'manifest.json'));
    await assert.rejects(server.maintain(action), /修复 Nodu/);
    process.env.NODU_ARDUINO_CLI = 'external';
    await assert.rejects(server.maintain(action), /外部/);
});

// The pack reader uses pinned offsets, not the selected file's directory. Actual ZIP structure is
// verified with the release builder in scripts/windows-esp32-pack.test.cjs.
async function optionalPack(t) {
    const f = await targets(t), { manifest, root } = f.offline;
    const version = require('../package.json').version, name = 'Nodu-' + version + '-esp32-' + host + '.zip';
    const entries = [], parts = [Buffer.from('PK')];
    let length = 2;
    for (const item of manifest.files.filter(x => ['cli', 'package'].includes(x.kind))) {
        const original = join(root, host, item.path), bytes = await fs.readFile(original);
        const component = manifest.components.find(c => c.archive === item.path);
        item.path = item.kind === 'cli' ? 'cli/arduino-cli.zip' : item.target;
        if (component) { component.archive = item.path; }
        entries.push({ path: item.path, start: length });
        parts.push(bytes); length += bytes.length;
        await fs.unlink(original);
    }
    const contents = JSON.stringify(manifest), buffer = Buffer.concat(parts);
    const file = join(f.dir, '离线资源.zip'), index = join(root, 'required.json');
    const pack = { schema: 1, version, host, name, size: length, sha256: sha(buffer), manifestSha256: sha(contents), entries };
    await fs.writeFile(join(root, host, 'manifest.json'), contents);
    await fs.writeFile(index, JSON.stringify({ optionalPack: pack }));
    await fs.writeFile(file, buffer);
    return { ...f, file, index, buffer, pack, receipt: join(f.home, 'offline-packs', pack.sha256, '.verified'),
        action: { kind: 'import', file, operationId: 'pack' } };
}

test('base installation blocks silent downloads, imports from disk and can restart, switch targets and repair', async t => {
    const f = await optionalPack(t), server = f.start();
    const before = await server.storage();
    assert.equal(before.bundle, 'import'); assert.equal(before.pack.name, f.pack.name);
    assert.equal(before.pack.installed, false);
    const unprepared = await server.inspect(f.c3.path);
    assert.equal(unprepared.ready, false); assert.equal(unprepared.missingPack, f.pack.name);
    assert.equal(unprepared.boardName, 'C3'); assert.equal(unprepared.monitor.baud, 115200);
    assert.equal(f.seen.length, 0);
    const rejected = await server.prepare(f.c3);
    assert.equal(rejected.ok, false); assert.ok(rejected.error.includes(f.pack.name)); assert.equal(f.seen.length, 0);
    await server.maintain(f.action);
    assert.equal((await server.storage()).pack.installed, true);
    assert.deepEqual(await fs.readFile(f.file), f.buffer);
    await fs.rm(f.file);
    const result = await server.compile(f.c3); assert.ok(result.ok, result.error);
    assert.equal(f.staged[0].length, 10);
    const second = f.start(), peer = await second.compile(f.s3);
    assert.ok(peer.ok, peer.error); assert.deepEqual(f.staged.at(-1), ['esp-x32.zip', 'esp32s3-libs.zip']);
    const storage = await second.storage();
    assert.ok(storage.pack.bytes > 0); assert.equal(storage.bundle, 'available');
    await second.maintain({ kind: 'clean', preview: storage.cache.preview, operationId: 'clean' });
    const binary = join(f.home, 'data/internal/esp32_esp-rv32_1_hash/bin/test-g++' + suffix);
    await fs.unlink(binary);
    await second.maintain({ kind: 'repair', chip: 'esp32c3', operationId: 'restore' });
    assert.equal(await fs.readFile(binary, 'utf8'), 'compiler');
    assert.equal((await second.storage()).pack.installed, true);
    assert.ok((await f.start().compile(f.c3)).ok);
    assert.deepEqual(f.staged.at(-1), []);
});

test('a damaged or interrupted import cannot replace a valid pack, and a damaged copy can be reimported', async t => {
    const f = await optionalPack(t), server = f.start();
    await server.maintain(f.action);
    const proof = await fs.readFile(f.receipt);
    const bad = Buffer.from(f.buffer); bad[3] ^= 1;
    for (const bytes of [bad, f.buffer.subarray(1)]) {
        await fs.writeFile(f.file, bytes);
        await assert.rejects(server.maintain(f.action), /不匹配/);
        assert.deepEqual(await fs.readFile(f.receipt), proof);
    }
    await fs.writeFile(f.file, f.buffer);
    const { importArduinoPack } = require('../lib/node/nodu-arduino-pack');
    const { readArduinoOfflineManifest } = require('../lib/node/nodu-arduino-offline');
    const { pack } = await readArduinoOfflineManifest(f.offline.root, host);
    const cancel = new AbortController();
    await assert.rejects(importArduinoPack(f.home, f.file, pack, cancel.signal, line => {
        if (line.includes('2 /')) { cancel.abort(); }
    }), { name: 'AbortError' });
    assert.equal((await fs.readdir(f.home)).some(n => n.startsWith('.esp32-install-')), false);
    assert.deepEqual(await fs.readFile(f.receipt), proof);
    const original = join(dirname(f.receipt), 'downloads/packages/tool.zip');
    await fs.writeFile(original, 'edit');
    assert.equal((await server.storage()).bundle, 'import');
    await server.maintain(f.action);
    assert.equal(await fs.readFile(original, 'utf8'), 'tool');
    assert.equal((await server.storage()).bundle, 'available');
});

test('base pack descriptor, selected file and destination cannot redirect the import', async t => {
    const f = await optionalPack(t), server = f.start();
    for (const change of [{ version: '0' }, { host: 'other' }, { manifestSha256: '0'.repeat(64) },
        { entries: f.pack.entries.map((item, i) => i ? item : { ...item, start: -1 }) },
        { entries: f.pack.entries.map((item, i) => i ? item : { ...item, path: '../bad' }) }]) {
        await fs.writeFile(f.index, JSON.stringify({ optionalPack: { ...f.pack, ...change } }));
        assert.equal((await server.storage()).bundle, 'invalid');
        await assert.rejects(server.maintain(f.action), /离线包描述/);
    }
    await fs.writeFile(f.index, JSON.stringify({ optionalPack: f.pack }));
    for (const file of ['example.zip', '//server/path.zip', f.file + '.exe']) {
        await assert.rejects(server.maintain({ ...f.action, file }), /不匹配/);
    }
    const redirected = join(f.dir, 'outside');
    await fs.mkdir(redirected); await fs.symlink(redirected, join(f.home, 'offline-packs'), 'junction');
    await assert.rejects(server.maintain(f.action), /资源目录/);
    assert.deepEqual(await fs.readdir(redirected), []);
});

async function compressedPack(t) {
    const f = await optionalPack(t), { pack, offline } = f;
    const data = [], ranges = [], editor = [], { deflateRawSync } = require('node:zlib');
    let pos = 0;
    for (const item of offline.manifest.files.filter(x => ['index', 'profile', 'native'].includes(x.kind))) {
        const file = join(offline.root, host, item.path);
        const compressed = deflateRawSync(await fs.readFile(file));
        ranges.push([pos, compressed.length]); data.push(compressed); pos += compressed.length;
        await fs.unlink(file);
    }
    pack.schema = 2;
    pack.data = { path: 'Arduino-Data.zip', start: f.buffer.length, size: pos, sha256: sha(Buffer.concat(data)), ranges };
    const parts = [f.buffer, ...data];
    pos += f.buffer.length;
    for (const path of ['ARDUINO-LANGUAGE-TOOLS.json', 'arduino-language-server' + suffix, 'arduino-clangd/bin/clangd' + suffix,
        ...(suffix ? ['arduino-clangd-launcher.exe'] : []), 'arduino-clangd/lib/clang/20/include/math.h']) {
        const bytes = Buffer.from(path.repeat(4)), compressed = deflateRawSync(bytes);
        editor.push({ path, start: pos, packed: compressed.length, sha256: sha(bytes), size: bytes.length, executable: !/\.(json|h)$/.test(path) });
        parts.push(compressed); pos += compressed.length;
    }
    f.buffer = Buffer.concat(parts);
    Object.assign(pack, { size: pos, sha256: sha(f.buffer), editor });
    f.receipt = join(f.home, 'offline-packs', pack.sha256, '.verified');
    await fs.writeFile(f.index, JSON.stringify({ optionalPack: pack })); await fs.writeFile(f.file, f.buffer);
    return f;
}
const packTest = ['win32-x64', 'darwin-arm64'].includes(host) ? test : test.skip;

packTest('a repacked release reuses installed ESP32 tools but still rejects the previous ZIP', async t => {
    const { verifiedPackEditor } = require('../lib/node/nodu-arduino-pack');
    const { readArduinoOfflineManifest } = require('../lib/node/nodu-arduino-offline');
    const f = await compressedPack(t);
    const key = p => sha(JSON.stringify(['nodu-esp32-storage-v1', p.host, p.manifestSha256,
        p.data.size, p.data.sha256, p.data.ranges, p.editor.map(e => [e.path, e.size, e.sha256, e.executable])]));
    const write = pin => fs.writeFile(f.index, JSON.stringify({ optionalPack: pin }));
    const read = () => readArduinoOfflineManifest(f.offline.root, host);
    const storageKey = key(f.pack);
    await write({ ...f.pack, storageKey });
    await f.start().maintain(f.action);
    const directory = join(f.home, 'offline-packs', storageKey);
    const receipt = join(directory, '.verified');
    const original = await fs.stat(receipt);
    const next = { ...f.pack, storageKey, sha256: sha(Buffer.concat([f.buffer, Buffer.of(1)])), size: f.buffer.length + 1 };
    await write(next);
    const service = f.start();
    const report = await service.storage();
    assert.ok(report.pack.installed);
    assert.equal(report.pack.bytes, report.pack.installedSize);
    assert.equal(await verifiedPackEditor(f.home, (await read()).pack), join(directory, 'editor'));
    await assert.rejects(service.maintain(f.action), /不匹配或已损坏/);
    assert.equal((await service.compile(f.s3)).ok, true);
    assert.deepEqual(await fs.readdir(dirname(directory)), [storageKey]);
    const after = await fs.stat(receipt);
    assert.deepEqual([after.ino, after.ctimeMs], [original.ino, original.ctimeMs]);
    for (const tamper of [
        p => { p.storageKey = '../outside'; },
        p => { p.storageKey = 'a'.repeat(64); },
        p => { p.editor[0].sha256 = 'b'.repeat(64); },
        p => { p.data.sha256 = 'c'.repeat(64); },
        p => { p.storageKey = null; },
    ]) {
        const bad = structuredClone(next);
        tamper(bad);
        await write(bad);
        await assert.rejects(read(), /修复 Nodu/);
    }
    const changed = structuredClone(next);
    changed.editor[0].sha256 = 'd'.repeat(64);
    changed.storageKey = key(changed);
    await write(changed);
    assert.equal((await f.start().storage()).pack.installed, false);
    assert.deepEqual(await fs.readdir(dirname(directory)), [storageKey]);
});

packTest('release download acceptance streams the matching file through the real RPC and restores transport', async t => {
    const f = await compressedPack(t), server = f.start(), original = globalThis.fetch;
    const connect = require('../lib/node/nodu-arduino-server').arduinoConnection;
    const exercise = require('../../scripts/esp32-download-smoke.cjs');
    await fs.mkdir(f.home, { recursive: true });
    await fs.writeFile(join(f.home, 'notes.txt'), 'private');
    const options = { server, connect, file: f.file, home: f.home, pin: f.pack };
    const report = await exercise(options);
    assert.equal(report.sha256, f.pack.sha256);
    assert.equal(report.successfulProgressEvents, 101);
    assert.equal(globalThis.fetch, original);
    assert.equal(f.seen.length, 0);
    assert.equal(await fs.readFile(join(f.home, 'notes.txt'), 'utf8'), 'private');
    await assert.rejects(exercise(options), /import/);
    assert.equal(globalThis.fetch, original);
});

packTest('compressed ESP32 data seeds both targets, detects damage and verifies editor binaries before launch', async t => {
    const { verifiedPackEditor } = require('../lib/node/nodu-arduino-pack');
    const { readArduinoOfflineManifest } = require('../lib/node/nodu-arduino-offline');
    const f = await compressedPack(t), server = f.start(), dir = dirname(f.receipt);
    const { pack } = await readArduinoOfflineManifest(f.offline.root, host);
    assert.equal((await server.storage()).pack.canDownload, true);
    await assert.rejects(verifiedPackEditor(f.home, pack), /下载或导入/);
    await server.maintain(f.action);
    const installed = await server.storage();
    assert.equal(installed.pack.bytes, installed.pack.installedSize);
    assert.equal(installed.pack.bytes, pack.entries.reduce((sum, e) => sum + e.file.size, 64));
    assert.equal(existsSync(join(dir, 'profile')), false);
    assert.equal(existsSync(join(f.home, core)), false);
    const editor = await verifiedPackEditor(f.home, pack);
    assert.equal(editor, join(dir, 'editor'));
    const binary = join(editor, 'arduino-language-server' + suffix);
    if (!suffix) { assert.equal((await fs.stat(binary)).mode & 0o777, 0o700); }
    for (const chip of ['s3', 'c3']) {
        const result = await f.start().compile(f[chip]); assert.ok(result.ok, result.error);
    }
    const original = await fs.readFile(binary);
    await fs.writeFile(binary, Buffer.alloc(original.length));
    await assert.rejects(verifiedPackEditor(f.home, pack), /下载或导入/);
    // Test content verification even if a valid receipt accompanies a changed descriptor.
    const other = structuredClone(pack);
    other.entries.find(x => x.executable).file.sha256 = '1'.repeat(64);
    await server.maintain(f.action);
    await assert.rejects(verifiedPackEditor(f.home, other), /编辑工具已损坏/);
    assert.deepEqual(await fs.readFile(binary), original);
    await fs.truncate(join(dir, 'Arduino-Data.zip'), 10);
    assert.equal((await server.storage()).bundle, 'import');
    await fs.unlink(f.receipt);
    await server.maintain(f.action);
    await server.maintain({ kind: 'repair', operationId: 'refresh', chip: 'esp32c3' });
    assert.equal((await server.storage()).bundle, 'available');
});

packTest('pinned compressed ranges cannot point at another component, grow without limits or name arbitrary files', async t => {
    const f = await compressedPack(t), server = f.start();
    for (const change of [
        p => p.data.ranges.pop(), p => p.data.ranges[0][0] = -1, p => p.data.ranges[1][0] = 0,
        p => p.data.ranges[0][1] = p.data.size + 1, p => p.data.start = 0, p => p.data.path = '../bad',
        p => p.editor.splice(1, 1), p => p.editor[0].path = 'bad.dll', p => p.editor[1].executable = false,
        p => p.editor.at(-1).path = 'arduino-clangd/lib/clang/20/include/../bad',
        p => p.editor.at(-1).path = p.editor[0].path, p => p.editor[1].packed = 0,
        p => p.editor[0].start = 0, p => p.editor[0].size = 2 ** 30, p => p.editor.at(-1).packed += 1,
    ]) {
        const changed = structuredClone(f.pack); change(changed);
        await fs.writeFile(f.index, JSON.stringify({ optionalPack: changed }));
        await assert.rejects(server.maintain(f.action), /离线包描述/, String(change));
    }
    for (const change of [p => p.editor[0].size = 3, p => p.editor.at(-1).sha256 = 'a'.repeat(64),
        p => p.editor[0].packed = 1, p => p.data.sha256 = 'b'.repeat(64)]) {
        const changed = structuredClone(f.pack); change(changed);
        await fs.writeFile(f.index, JSON.stringify({ optionalPack: changed }));
        await assert.rejects(server.maintain(f.action), /编辑工具校验失败|不匹配/);
        assert.equal(existsSync(f.receipt), false);
        assert.equal((await fs.readdir(f.home)).some(n => n.startsWith('.esp32-install-')), false);
    }
});

packTest('compressed profile verification limits inflation and rejects a wrong digest even with matching ZIP size', async t => {
    const f = await compressedPack(t);
    await f.start().maintain(f.action);
    const { readArduinoOfflineManifest } = require('../lib/node/nodu-arduino-offline');
    const { readPackData } = require('../lib/node/nodu-arduino-pack-data');
    const { installedArduinoPack } = require('../lib/node/nodu-arduino-pack');
    const { pack, manifest } = await readArduinoOfflineManifest(f.offline.root, host);
    const entry = manifest.files.find(x => x.kind === 'profile'), src = await installedArduinoPack(f.home, pack);
    assert.equal(sha(await readPackData(src, entry)), entry.sha256);
    for (const delta of [{ size: 2 }, { sha256: '1'.repeat(64) }]) {
        await assert.rejects(readPackData(src, { ...entry, ...delta }), /平台文件已损坏/);
    }
    await assert.rejects(readPackData(src, { ...entry, path: '../evil' }), /离线包描述/);
    const stop = new AbortController(); stop.abort();
    await assert.rejects(readPackData(src, entry, stop.signal), { name: 'AbortError' });
});

packTest('download is explicit, locked across windows, cancellable and retryable, and prepares no compiler', async t => {
    const f = await compressedPack(t), server = f.start(), peer = f.start();
    const action = { kind: 'download', operationId: 'download', url: 'https://wrong.invalid' };
    const calls = [], started = Promise.withResolvers();
    t.mock.method(globalThis, 'fetch', (url, opts) => {
        calls.push(url);
        if (calls.length === 1) {
            started.resolve();
            return new Promise((_, reject) => opts.signal.addEventListener('abort', () => reject(Error('cancelled')), { once: true }));
        }
        return Promise.resolve(new Response(f.buffer));
    });
    await server.storage(); await server.inspect(f.c3.path); await server.prepare(f.c3);
    assert.equal(calls.length, 0);
    const active = server.maintain(action);
    await started.promise;
    await assert.rejects(server.maintain(f.action), /正在进行/);
    await assert.rejects(peer.maintain(f.action), /其他|占用|正在/);
    await server.cancel(action.operationId);
    await assert.rejects(active, /已停止/);
    assert.equal((await server.storage()).pack.installed, false);
    assert.equal((await fs.readdir(f.home)).some(n => n.startsWith('.esp32-')), false);
    await peer.maintain(action);
    assert.deepEqual(calls, Array(2).fill('https://github.com/libai1024/nodu/releases/download/v' + f.pack.version + '/' + f.pack.name));
    assert.equal((await server.storage()).pack.installed, true); assert.equal(f.seen.length, 0);
    assert.equal(existsSync(join(f.home, core)), false);
    assert.equal((await server.compile(f.c3)).ok, true); assert.equal(calls.length, 2);
});

async function externalSetup(t, f) {
    for (const key of ['NODU_ARDUINO_HOME', 'NODU_ARDUINO_LANGUAGE_SERVER', 'NODU_ARDUINO_CLANGD', 'NODU_ARDUINO_CLANGD_LAUNCHER']) {
        const prior = process.env[key];
        t.after(() => { if (prior === undefined) delete process.env[key]; else process.env[key] = prior; });
    }
    process.env.NODU_ARDUINO_HOME = f.home;
    await fs.mkdir(join(f.home, 'downloads/packages'), { recursive: true });
    await fs.mkdir(join(f.home, core), { recursive: true });
    for (const key of ['CLI', 'LANGUAGE_SERVER', 'CLANGD', 'CLANGD_LAUNCHER']) {
        const binary = join(f.dir, 'custom-' + key + suffix);
        process.env['NODU_ARDUINO_' + key] = binary;
        await fs.writeFile(binary, key, { mode: 0o755 });
    }
    const index = f.offline.manifest.files.filter(x => ['index', 'profile', 'native'].includes(x.kind))
        .findIndex(x => x.target.endsWith('/installed.json'));
    const range = f.pack.data.ranges[index], start = f.pack.data.start + range[0];
    await fs.writeFile(join(f.home, core, 'installed.json'), require('node:zlib').inflateRawSync(f.buffer.subarray(start, start + range[1])));
}

packTest('explicit CLI on a base install uses a separately prepared profile and never requires an unavailable import', async t => {
    const f = await compressedPack(t), server = f.start();
    await externalSetup(t, f);
    const initial = await server.storage();
    assert.equal(initial.bundle, 'external'); assert.equal(initial.pack, undefined);
    const profile = join(f.home, core, 'installed.json'), before = await fs.readFile(profile);
    const opened = await server.inspect(f.c3.path);
    assert.equal(opened.missingPack, undefined); assert.equal(f.seen.length, 0); assert.equal(f.staged.length, 0);
    const built = await server.compile(f.c3);
    assert.ok(built.ok, built.error);
    assert.deepEqual(f.staged, [[]]);
    assert.deepEqual(await fs.readFile(profile), before);
    assert.equal(existsSync(join(f.home, 'offline-packs')), false);
    assert.equal(existsSync(join(f.home, '.offline-receipts')), false);
    const { NoduArduinoLanguageServer } = require('../lib/node/nodu-arduino-language');
    const editor = new NoduArduinoLanguageServer(), spec = await editor.spec({ path: f.c3.path });
    assert.equal(spec.ok, true, spec.error);
    assert.equal(spec.command, process.env.NODU_ARDUINO_LANGUAGE_SERVER);
    assert.equal(spec.args[spec.args.indexOf('-cli') + 1], process.env.NODU_ARDUINO_CLI);
    if (suffix) assert.equal(spec.args[spec.args.indexOf('-clangd') + 1], process.env.NODU_ARDUINO_CLANGD_LAUNCHER);
    process.env.NODU_ARDUINO_CLANGD = 'not-an-absolute-path';
    const bad = await editor.spec({ path: f.c3.path });
    assert.equal(bad.ok, false); assert.match(bad.error, /外部/); assert.doesNotMatch(bad.error, /存储中下载/);
    delete process.env.NODU_ARDUINO_CLANGD;
    assert.match((await editor.spec({ path: f.c3.path })).error, /外部/);
    await assert.rejects(server.maintain({ kind: 'download', operationId: 'not-managed' }), /无需导入|外部/);
    server.run = async () => ({ code: 0, output: '{"VersionString":"1.0.9"}' });
    assert.match((await server.compile(f.c3)).error, /指定的 Arduino CLI 无效/);
});

packTest('base builds reject absent and relative external CLI paths before starting a process', async t => {
    const f = await compressedPack(t), server = f.start();
    await externalSetup(t, f);
    for (const cli of ['arduino-cli' + suffix, join(f.dir, 'does-not-exist'), f.dir]) {
        process.env.NODU_ARDUINO_CLI = cli;
        const result = await server.compile(f.c3);
        assert.equal(result.ok, false);
        assert.match(result.error, /外部 Arduino CLI.*绝对路径/);
        assert.equal(f.seen.length, 0);
        assert.equal(f.staged.length, 0);
        assert.equal(existsSync(join(f.home, 'offline-packs')), false);
    }
});

packTest('reimport repairs only changed files and does not replace an in-use language server', async t => {
    const f = await compressedPack(t), server = f.start(), editor = join(dirname(f.receipt), 'editor');
    await server.maintain(f.action);
    const bin = join(editor, 'arduino-language-server' + suffix);
    const header = join(editor, f.pack.editor.at(-1).path);
    const original = await fs.readFile(header), stat = await fs.stat(bin);
    const untouched = join(editor, 'notes.txt');
    await fs.writeFile(untouched, 'personal');
    await fs.writeFile(header, Buffer.alloc(original.length));
    const rename = fs.rename, refresh = [];
    t.mock.method(fs, 'rename', async (from, to) => {
        if (to === bin) throw Object.assign(Error('in use'), { code: 'EBUSY' });
        if (to.startsWith(dirname(f.receipt)) && to !== f.receipt) refresh.push(to);
        return rename(from, to);
    });
    await server.maintain(f.action);
    assert.deepEqual(refresh, [header]); assert.deepEqual(await fs.readFile(header), original);
    assert.equal((await fs.stat(bin)).ino, stat.ino); assert.equal(await fs.readFile(untouched, 'utf8'), 'personal');
    assert.equal((await server.storage()).pack.installed, true);
    await fs.unlink(header);
    await server.maintain(f.action);
    assert.deepEqual(refresh, [header, header]); assert.deepEqual(await fs.readFile(header), original);
    await server.maintain(f.action);
    assert.equal(refresh.length, 2);
});
