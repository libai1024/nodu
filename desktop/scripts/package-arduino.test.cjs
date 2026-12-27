// SPDX-License-Identifier: MIT
'use strict';
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const os = require('node:os');
const vm = require('node:vm');
const crypto = require('node:crypto');
const packaging = require('./package-arduino.cjs');
const hash = bytes => crypto.createHash('sha256').update(bytes).digest('hex');

function fixture(t, compilerScope) {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-arduino-package-')); t.after(() => fs.rmSync(root, { recursive: true, force: true }));
    const cli = Buffer.from('fixture CLI'), filename = 'arduino-cli_1.5.1_macOS_ARM64.tar.gz';
    // Use the production validator with a fixture of the official asset table.
    // Real CLI archives are checked by the cold-start integration test.
    const code = fs.readFileSync(path.join(__dirname, 'package-arduino.cjs'), 'utf8');
    const module = { exports: {} }, assetLock = { hosts: {} }, sourceLock = { schemaVersion: 1, hosts: ['darwin-arm64'] };
    const wrappedFs = { ...fs, readFileSync(file, ...args) {
        if (file.endsWith('/resources/arduino/cli-manifest.json')) { return JSON.stringify({ assets: { 'darwin-arm64': { file: filename, sha256: hash(cli) } } }); }
        return fs.readFileSync(file, ...args);
    } };
    vm.runInNewContext(code, { module, exports: module.exports, __dirname, process, Buffer, require: id => {
        if (id === 'node:fs') return wrappedFs;
        if (id === './arduino-compiler-scope.json' && compilerScope) return compilerScope;
        if (id === './arduino-release.lock.json') return assetLock;
        if (id === './arduino-release-sources.lock.json') return sourceLock;
        return require(id);
    } });
    const api = module.exports, records = [];
    const add = (name, bytes, metadata) => {
        const target = path.join(root, name); fs.mkdirSync(path.dirname(target), { recursive: true }); fs.writeFileSync(target, bytes);
        const record = { path: name, size: Buffer.byteLength(bytes), sha256: hash(bytes), ...metadata }; records.push(record); return record;
    };
    const asset = (name, bytes) => ({ archiveFileName: `${name}.zip`, checksum: `SHA-256:${hash(bytes)}`, size: String(bytes.length), url: `https://example.invalid/${name}.zip` });
    const core = { name: 'esp32', architecture: 'esp32', version: '3.3.12', ...asset('core', 'core'), toolsDependencies: [{ packager: 'esp32', name: 'compiler', version: '1' }] };
    const tool = (name, version) => ({ name, version, systems: [{ host: 'arm64-apple-darwin', ...asset(name, name) }] });
    const indices = { esp32: { packages: [{ name: 'esp32', platforms: [core], tools: [tool('compiler', '1')] }] },
        arduino: { packages: [{ name: 'builtin', tools: Object.entries(packaging.BUILTINS).map(([name, version]) => tool(name, version)) }] } };
    const plan = api.planPackages(indices, 'darwin-arm64');
    assetLock.hosts['darwin-arm64'] = Object.fromEntries(plan.records.map(record => [record.id, { file: record.archiveFileName, sha256: record.checksum.slice(8), size: Number(record.size), url: record.url }]));
    add('data/package_esp32_index.json', JSON.stringify(indices.esp32), { kind: 'index', target: 'data/package_esp32_index.json' });
    add('data/package_index.json', JSON.stringify(indices.arduino), { kind: 'index', target: 'data/package_index.json' });
    add('data/library_index.json', '{"libraries":[]}', { kind: 'index', target: 'data/library_index.json' });
    for (const item of plan.records) {
        const name = item.archiveFileName.slice(0, -4), target = `downloads/packages/${item.archiveFileName}`;
        add(target, name, { kind: 'package', target });
    }
    add(`cli/${filename}`, cli, { kind: 'cli', target: `downloads/${filename}` });
    for (const file of ['boards.txt', 'platform.txt', 'installed.json']) {
        const target = `data/internal/${packaging.PROFILE_ID}/${file}`; add(target, 'fixture', { kind: 'profile', target, mode: 0o644 });
    }
    add('sources/source.tar.gz', 'fixture sources', { kind: 'source' });
    add('sources/LICENSE.txt', 'fixture license', { kind: 'license' });
    const native = Buffer.alloc(32); native.writeUInt32LE(0xfeedfacf); native.writeUInt32LE(0x0100000c, 4);
    add('native/ctags', native, { kind: 'native', target: 'tools/ctags/darwin-arm64/ctags', mode: 0o755, version: '5.8-arduino11',
        sourceSha256: hash('fixture sources'), buildBinarySha256: hash(native) });
    add('native/CTAGS-BUILD.json', JSON.stringify({ schemaVersion: 1, version: '5.8-arduino11', host: 'darwin-arm64',
        source: { sha256: hash('fixture sources') }, binary: { sha256: hash(native) } }), { kind: 'source' });
    add('native/CTAGS-COPYING', 'unmodified license', { kind: 'license' });
    add('native/build-arduino-native-ctags.cjs', fs.readFileSync(path.join(__dirname, 'build-arduino-native-ctags.cjs')), { kind: 'source' });
    const override = `data/internal/${packaging.PROFILE_ID}/platform.local.txt`;
    add(override, packaging.NATIVE_CTAGS_OVERRIDE, { kind: 'profile', target: override, mode: 0o644 });
    const manifest = { schemaVersion: 1, id: 'test', host: 'darwin-arm64', cliVersion: '1.5.1', coreVersion: '3.3.12', releaseReady: true, files: records,
        components: [{ id: 'arduino-cli@1.5.1', archive: 'cli/' + filename },
            ...plan.records.map(item => ({ id: item.id, archive: 'downloads/packages/' + item.archiveFileName }))],
        sourceCoverage: ['arduino-cli@1.5.1', ...plan.records.map(record => record.id)].map(component => ({
            component, complete: true, hosts: ['darwin-arm64'], files: ['sources/source.tar.gz', 'sources/LICENSE.txt'] })) };
    sourceLock.files = records.filter(f => f.path.startsWith('sources/')).map(f => ({ ...f, path: f.path.slice(8) }));
    sourceLock.coverage = manifest.sourceCoverage.map(({ component, files }) => ({ component, complete: true, files: files.map(f => f.slice(8)) }));
    const license = sourceLock.files.find(item => item.kind === 'license');
    sourceLock.licenseInventory = { count: 1, sha256: hash(`${license.sha256} ${license.size} ${license.path}\n`) };
    const save = () => fs.writeFileSync(path.join(root, 'manifest.json'), JSON.stringify(manifest)); save();
    return { root, api, manifest, save, add, plan, indices, sourceLock };
}

test('Core profile identity is portable and matches the official CLI cache identity', () => {
    assert.equal(packaging.PROFILE_ID, 'esp32_esp32_3.3.12_feadd113249efafd');
});
test('host selection prefers native arm64 and includes every official dependency plus builtin discovery tools', t => {
    const f = fixture(t); const tool = f.indices.esp32.packages[0].tools[0];
    tool.systems.unshift({ ...tool.systems[0], host: 'x86_64-apple-darwin', archiveFileName: 'intel.zip' });
    assert.equal(packaging.planPackages(f.indices, 'darwin-arm64').records.find(item => item.id === 'esp32:compiler@1').archiveFileName, 'compiler.zip');
    assert.equal(f.plan.records.length, 7);
    assert.throws(() => packaging.planPackages(f.indices, 'win32-x64'), /索引缺少/);
    tool.systems = [{ ...tool.systems[0], host: 'aarch64-apple-darwin', archiveFileName: 'unrecognized-native.zip' }, { ...tool.systems[0], host: 'x86_64-apple-darwin', archiveFileName: 'intel.zip' }];
    assert.equal(packaging.planPackages(f.indices, 'darwin-arm64').records.find(item => item.id === 'esp32:compiler@1').archiveFileName, 'intel.zip');
});
test('complete bundle validates and copies only the immutable manifest payload with required host marker', t => {
    const f = fixture(t); assert.equal(f.api.validateBundle(f.root, 'darwin-arm64').id, 'test');
    fs.writeFileSync(path.join(f.root, 'private-unlisted.txt'), 'must not copy');
    const resources = path.join(f.root, 'app-resources'); f.api.copyBundle(f.root, resources, 'darwin-arm64', ['darwin-x64', 'darwin-arm64']);
    const output = path.join(resources, 'arduino/offline/darwin-arm64');
    assert.equal(fs.existsSync(path.join(output, 'private-unlisted.txt')), false);
    assert.equal(fs.existsSync(path.join(output, 'sources/source.tar.gz')), false);
    assert.equal(fs.existsSync(path.join(output, 'sources/CORRESPONDING-SOURCES.json')), true);
    assert.deepEqual(JSON.parse(fs.readFileSync(path.join(resources, 'arduino/offline/required.json'))).hosts, ['darwin-arm64', 'darwin-x64']);
    const copied = f.api.validateBundle(output, 'darwin-arm64');
    assert.equal(copied.sourceDelivery, 'external-offer');
    assert.equal(copied.externalSources.length, 3);
});
test('unopened ESP32 chip libraries and debuggers are excluded from package planning', t => {
    const f = fixture(t);
    f.indices.esp32.packages[0].platforms[0].toolsDependencies.push(
        { packager: 'esp32', name: 'esp32p4-libs', version: '3.3.12' },
        { packager: 'esp32', name: 'riscv32-esp-elf-gdb', version: '17.1' },
    );
    const planned = f.api.planPackages(f.indices, 'darwin-arm64');
    assert.equal(planned.records.some(r => r.id.includes('esp32p4') || r.id.includes('gdb')), false);
});
test('source coverage reviewed for another host cannot authorize release', t => {
    const f = fixture(t);
    f.manifest.sourceCoverage[0].hosts = ['win32-x64']; f.save();
    assert.throws(() => f.api.validateBundle(f.root, 'darwin-arm64'), /对应源码/);
    f.manifest.sourceCoverage[0].hosts = ['darwin-arm64']; f.save();
    assert.doesNotThrow(() => f.api.validateBundle(f.root, 'darwin-arm64'));
});

test('the release lock binds source bytes and component membership even if the local manifest is rewritten', t => {
    const f = fixture(t);
    const source = f.manifest.files.find(item => item.path === 'sources/source.tar.gz');
    const changed = Buffer.from('changed sources');
    fs.writeFileSync(path.join(f.root, source.path), changed);
    source.sha256 = hash(changed); source.size = changed.length;
    f.manifest.files.find(item => item.kind === 'native').sourceSha256 = source.sha256;
    f.save();
    assert.throws(() => f.api.validateBundle(f.root, 'darwin-arm64'), /对应源码/);
    const next = fixture(t);
    next.manifest.sourceCoverage[0].files.pop();
    next.save();
    assert.throws(() => next.api.validateBundle(next.root, 'darwin-arm64'), /对应源码/);
});

test('an omitted host, conflicting duplicate or unreviewed component cannot be marked release ready', t => {
    for (const change of [
        f => { delete f.manifest.sourceCoverage[0].hosts; },
        f => { f.manifest.sourceCoverage.push({ ...f.manifest.sourceCoverage[0], complete: false }); },
        f => { f.sourceLock.coverage[0].complete = false; },
        f => { f.sourceLock.hosts = ['win32-x64']; }
    ]) {
        const f = fixture(t);
        change(f);
        f.save();
        assert.throws(() => f.api.validateBundle(f.root, 'darwin-arm64'), /对应源码/);
    }
});

test('the complete set of original notices is pinned separately from the coverage arrays', t => {
    const f = fixture(t);
    // An extracted license is not explicitly named in any component's coverage.
    f.sourceLock.files = f.sourceLock.files.filter(item => item.kind === 'source');
    for (const c of f.sourceLock.coverage) c.files.pop();
    for (const c of f.manifest.sourceCoverage) c.files.pop();
    f.save();
    assert.doesNotThrow(() => f.api.validateBundle(f.root, 'darwin-arm64'));
    f.manifest.files = f.manifest.files.filter(item => item.path !== 'sources/LICENSE.txt');
    f.save();
    assert.throws(() => f.api.validateBundle(f.root, 'darwin-arm64'), /许可/);
});

test('the external offer and recorded source list must agree, including host and duplicate paths', t => {
    const f = fixture(t);
    const resources = path.join(f.root, 'external');
    f.api.copyBundle(f.root, resources, 'darwin-arm64');
    const directory = path.join(resources, 'arduino/offline/darwin-arm64');
    const file = path.join(directory, 'manifest.json');
    const manifest = JSON.parse(fs.readFileSync(file));
    const offer = manifest.files.find(item => item.path === 'sources/CORRESPONDING-SOURCES.json');
    const offerFile = path.join(directory, offer.path);
    manifest.externalSources.push(manifest.externalSources[0]);
    fs.writeFileSync(file, JSON.stringify(manifest));
    assert.throws(() => f.api.validateBundle(directory, 'darwin-arm64'), /重复/);
    manifest.externalSources.pop();
    const changed = JSON.stringify({ ...JSON.parse(fs.readFileSync(offerFile)), host: 'win32-x64' });
    fs.writeFileSync(offerFile, changed);
    offer.size = Buffer.byteLength(changed); offer.sha256 = hash(changed);
    fs.writeFileSync(file, JSON.stringify(manifest));
    assert.throws(() => f.api.validateBundle(directory, 'darwin-arm64'), /外部源码/);
});

test('Apple Silicon must retain the build recipe, source record and native license', t => {
    for (const name of ['CTAGS-BUILD.json', 'CTAGS-COPYING', 'build-arduino-native-ctags.cjs']) {
        const f = fixture(t);
        f.manifest.files = f.manifest.files.filter(item => item.path !== 'native/' + name);
        f.save();
        assert.throws(() => f.api.validateBundle(f.root, 'darwin-arm64'), /ctags/);
    }
});

test('release packaging fails closed when any source coverage is incomplete; development validation remains explicit', t => {
    const f = fixture(t); f.manifest.sourceCoverage[0].complete = false; f.manifest.releaseReady = false; f.save();
    assert.throws(() => f.api.validateBundle(f.root, 'darwin-arm64'), /对应源码.*arduino-cli/);
    assert.equal(f.api.validateBundle(f.root, 'darwin-arm64', { allowUnreleased: true }).releaseReady, false);
    const resources = path.join(f.root, 'validation');
    assert.throws(() => f.api.copyBundle(f.root, resources, 'darwin-arm64'), /对应源码/);
    f.api.copyBundle(f.root, resources, 'darwin-arm64', ['darwin-arm64'], { allowUnreleased: true });
    const output = path.join(resources, 'arduino/offline/darwin-arm64');
    assert.equal(f.api.validateBundle(output, 'darwin-arm64', { allowUnreleased: true }).releaseReady, false);
    assert.throws(() => f.api.validateBundle(output, 'darwin-arm64'), /对应源码/);
});
test('missing official dependency cannot be hidden by deleting its manifest entry', t => {
    const f = fixture(t); f.manifest.files = f.manifest.files.filter(item => item.target !== 'downloads/packages/compiler.zip'); f.save();
    assert.throws(() => f.api.validateBundle(f.root, 'darwin-arm64'), /缺少或不匹配.*compiler/);
});
test('component selection cannot silently repeat one package or swap two archive identities', t => {
    const f = fixture(t);
    const first = f.plan.records[0];
    assert.throws(() => f.api.verifyPlan({ records: f.plan.records.map(() => first) }, 'darwin-arm64'), /依赖闭包/);
    const [a, b] = f.manifest.components.slice(1, 3);
    [a.archive, b.archive] = [b.archive, a.archive];
    f.save();
    assert.throws(() => f.api.validateBundle(f.root, 'darwin-arm64'), /组件/);
});
test('resource preparation never consumes its input or replaces an unrelated directory', async t => {
    const { bundleDestination, prepareBundle } = require('./prepare-arduino-release.cjs');
    const f = fixture(t), host = 'darwin-arm64';
    assert.throws(() => bundleDestination(f.root, host, [f.root]), /覆盖输入/);
    assert.throws(() => bundleDestination(f.root, host, [path.join(f.root, 'data')]), /覆盖输入/);
    assert.throws(() => bundleDestination(path.join(f.root, 'data'), host, []), /已有其他文件/);
    assert.throws(() => bundleDestination(f.root, 'win32-x64', []), /已有其他文件/);
    assert.equal(bundleDestination(f.root, host, []), f.root);
    await assert.rejects(prepareBundle({ host: 'win32-x64', cacheHomes: [f.root], slimCompilers: true }), /仅支持/);
});
test('only the approved compiler derives a different profile, with the original index unchanged', t => {
    const host = 'darwin-arm64', id = 'esp32:compiler@1', prefixes = ['compiler/unused/'];
    const pin = { sha256: hash('thin'), size: 4 };
    const f = fixture(t, { [id]: { prunedPrefixes: prefixes, [host]: pin } });
    const change = { upstreamSize: 8, upstreamSha256: hash('compiler'), slimmedSize: 4, slimmedSha256: pin.sha256, prunedPrefixes: prefixes };
    const index = JSON.stringify(f.indices);
    f.manifest.slimmedPackages = { [id]: change };
    function replace(target, bytes) {
        const file = f.manifest.files.find(r => r.target === target);
        fs.writeFileSync(path.join(f.root, file.path), bytes);
        Object.assign(file, { size: Buffer.byteLength(bytes), sha256: hash(bytes) });
        f.save();
    }
    const profile = f.api.installProfile(f.plan, f.manifest.slimmedPackages);
    assert.equal(JSON.stringify(f.indices), index);
    assert.equal(profile.packages[0].tools[0].systems[0].checksum, 'SHA-256:' + pin.sha256);
    replace('downloads/packages/compiler.zip', 'thin');
    const pathToProfile = 'data/internal/' + packaging.PROFILE_ID + '/installed.json';
    replace(pathToProfile, JSON.stringify(profile));
    assert.equal(f.api.validateBundle(f.root, host).releaseReady, true);
    replace(pathToProfile, JSON.stringify(f.api.installProfile(f.plan)));
    assert.throws(() => f.api.validateBundle(f.root, host), /installed.json/);
    replace(pathToProfile, JSON.stringify(profile));
    for (const delta of [{ slimmedSize: 8 }, { upstreamSha256: hash('foreign') }, { prunedPrefixes: ['compiler/'] }]) {
        f.manifest.slimmedPackages = { [id]: { ...change, ...delta } }; f.save();
        assert.throws(() => f.api.validateBundle(f.root, host), /裁剪/);
    }
    f.manifest.slimmedPackages = { [id]: { ...change, slimmedSha256: hash('evil') } };
    replace('downloads/packages/compiler.zip', 'evil');
    assert.throws(() => f.api.validateBundle(f.root, host), /裁剪/);
});
test('no self-declared or partial compiler scopes even when the original archives are intact', t => {
    const f = fixture(t);
    for (const invalid of [[], 'x', { 'esp32:esp-rv32@2601': {} }, { 'esp32:esp32@3.3.12': {} }]) {
        f.manifest.slimmedPackages = invalid;
        f.save();
        assert.throws(() => f.api.validateBundle(f.root, 'darwin-arm64'), /裁剪/);
    }
});
test('corrupt payload, wrong host, duplicate targets and path traversal are rejected', t => {
    const f = fixture(t); assert.throws(() => f.api.validateBundle(f.root, 'darwin-x64'), /主机不匹配/);
    const core = f.manifest.files.find(item => item.target === 'downloads/packages/core.zip');
    fs.writeFileSync(path.join(f.root, core.path), 'bad!'); assert.throws(() => f.api.validateBundle(f.root, 'darwin-arm64'), /损坏/);
    fs.writeFileSync(path.join(f.root, core.path), 'core');
    const original = core.target; core.target = 'data/package_index.json'; f.save(); assert.throws(() => f.api.validateBundle(f.root, 'darwin-arm64'), /无效或重复/);
    core.target = original; core.path = '../outside'; f.save(); assert.throws(() => f.api.validateBundle(f.root, 'darwin-arm64'), /清单无效/);
});
test('symlink payloads and targets outside the intended profile Core are rejected', t => {
    const f = fixture(t), source = f.manifest.files.find(item => item.kind === 'source'), full = path.join(f.root, source.path);
    fs.renameSync(full, full + '.original'); fs.symlinkSync(full + '.original', full);
    assert.throws(() => f.api.validateBundle(f.root, 'darwin-arm64'), /符号链接/);
    fs.rmSync(full); fs.renameSync(full + '.original', full);
    const profile = f.manifest.files.find(item => item.kind === 'profile'); profile.target = 'data/internal/foreign/file'; f.save();
    assert.throws(() => f.api.validateBundle(f.root, 'darwin-arm64'), /不在约定目录/);
});
test('a source claim cannot reference missing source files or license-only material', t => {
    const f = fixture(t); f.manifest.sourceCoverage[0].files = ['sources/LICENSE.txt']; f.save();
    assert.throws(() => f.api.validateBundle(f.root, 'darwin-arm64'), /对应源码/);
    f.manifest.sourceCoverage[0].files = ['missing.tar.gz']; f.save(); assert.throws(() => f.api.validateBundle(f.root, 'darwin-arm64'), /对应源码/);
});
test('Apple Silicon release requires native ctags and its portable platform override', t => {
    const f = fixture(t), native = f.manifest.files.find(item => item.kind === 'native');
    native.sourceSha256 = '0'.repeat(64); f.save(); assert.throws(() => f.api.validateBundle(f.root, 'darwin-arm64'), /原生 ctags/);
    native.sourceSha256 = hash('fixture sources');
    const bytes = fs.readFileSync(path.join(f.root, native.path)); bytes.writeUInt32LE(0x01000007, 4); fs.writeFileSync(path.join(f.root, native.path), bytes); native.sha256 = hash(bytes); f.save();
    assert.throws(() => f.api.validateBundle(f.root, 'darwin-arm64'), /不是原生 arm64/);
    bytes.writeUInt32LE(0x0100000c, 4); fs.writeFileSync(path.join(f.root, native.path), bytes); native.sha256 = hash(bytes);
    f.manifest.files = f.manifest.files.filter(item => !item.target?.endsWith('/platform.local.txt')); f.save(); assert.throws(() => f.api.validateBundle(f.root, 'darwin-arm64'), /平台配置/);
});
test('post-signing refresh updates native bytes only and retains the original build identity', t => {
    const f = fixture(t), resources = path.join(f.root, 'app'); f.api.copyBundle(f.root, resources, 'darwin-arm64');
    const output = path.join(resources, 'arduino/offline/darwin-arm64'), manifestFile = path.join(output, 'manifest.json');
    const original = JSON.parse(fs.readFileSync(manifestFile)), native = original.files.find(item => item.kind === 'native');
    fs.appendFileSync(path.join(output, native.path), 'signature');
    const unrelated = path.join(output, 'other/manifest.json'); fs.mkdirSync(path.dirname(unrelated)); fs.writeFileSync(unrelated, '{"upstream":true}');
    f.api.refreshManifests(resources);
    const signed = f.api.validateBundle(output, 'darwin-arm64'), updated = signed.files.find(item => item.kind === 'native');
    assert.equal(updated.buildBinarySha256, native.sha256); assert.notEqual(updated.sha256, native.sha256);
    assert.deepEqual(JSON.parse(fs.readFileSync(unrelated)), { upstream: true });
    for (const record of signed.files.filter(item => item.kind !== 'native')) { assert.equal(record.sha256, original.files.find(item => item.path === record.path).sha256); }
});
test('packager keeps upstream files covered by the Arduino bundle manifest', () => {
    const { ignorePackagedPath } = require('./package-electron.cjs');
    for (const name of ['package-lock.json', 'source.o', 'path/.git/config']) {
        assert.equal(ignorePackagedPath(`/node_modules/@scope/studio-extension/resources/arduino/offline/darwin-arm64/${name}`), false);
    }
    assert.equal(ignorePackagedPath('/node_modules/example/package-lock.json'), true);
});
