// SPDX-License-Identifier: MIT
'use strict';
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { createHash } = require('node:crypto');
const { release, gcc, cortexM, omitWindows } = require('./stm32-arm-multilib.json');
const { checkArmLibraries, skipDarwinLibrary, unusedWindowsLibrary } = require('./stm32-arm-multilib.cjs');
const { profiles, checkLibrary, inspectProjects, inspectF103Templates } = require('./stm32-arm-smoke.cjs');
const { copyToolkit, validateToolkit } = require('./package-stm32.cjs');

const gccRoot = 'arm-gnu/lib/gcc/arm-none-eabi/' + gcc;
const newlib = 'arm-gnu/arm-none-eabi/lib';
const cpp = 'arm-gnu/arm-none-eabi/include/c++/' + gcc + '/arm-none-eabi';
const dirs = ['thumb/v6-m/nofp', 'thumb/v7-m/nofp', 'thumb/v7e-m/nofp',
    'thumb/v7e-m+fp/hard', 'thumb/v7e-m+fp/softfp', 'thumb/v7e-m+dp/hard', 'thumb/v7e-m+dp/softfp'];

function temporary(t) {
    const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-arm-targets-')));
    t.after(() => fs.rmSync(root, { recursive: true, force: true }));
    return root;
}

function fixture(windows = true) {
    const files = [];
    const add = (root, names) => names.forEach(name => files.push({ path: root + '/' + name }));
    for (const tool of ['gcc', 'gdb', 'nm', 'objcopy', 'size', ...(windows ? ['g++'] : [])]) {
        add('arm-gnu/bin', ['arm-none-eabi-' + tool + (windows ? '.exe' : '')]);
    }
    for (const dir of [...dirs, ...(windows ? ['thumb/nofp'] : [])]) {
        add(gccRoot + '/' + dir, ['libgcc.a', 'crtbegin.o', 'crtend.o']);
        add(newlib + '/' + dir, ['libc.a', 'libm.a', 'libnosys.a', 'crt0.o', 'nano.specs', 'nosys.specs']);
        add((windows ? gccRoot : newlib) + '/' + dir, ['libc_nano.a', 'libg_nano.a']);
        if (windows) {
            add(gccRoot + '/' + dir, ['libstdc++.a', 'libstdc++_nano.a', 'libsupc++.a']);
            add(cpp + '/' + dir, ['bits/c++config.h']);
        }
    }
    return { id: 'nodu-stm32-toolkit', schema: 1, version: 'fixture', platform: windows ? 'win32' : 'darwin',
        hostArch: windows ? 'x64' : 'arm64', profile: 'release', components: { armGnu: { version: release, path: 'arm-gnu' } }, files };
}

test('target list and filtering distinguish exact GCC directories from other files', () => {
    assert.deepEqual([...cortexM].sort(), [...dirs].sort());
    assert.equal(new Set(omitWindows).size, 30);
    for (const prefix of [gccRoot, newlib, cpp]) {
        for (const dir of omitWindows) {
            assert.ok(unusedWindowsLibrary(prefix + '/' + dir + '/file'));
            assert.ok(!unusedWindowsLibrary(prefix + '/' + dir + '-other/file'));
        }
        for (const name of ['libc.a', 'thumb/nofp/libm.a', 'thumb/v9/future', ...dirs.map(dir => dir + '/file')]) {
            assert.ok(!unusedWindowsLibrary(prefix + '/' + name));
        }
    }
    for (const root of ['licenses', 'sdk', 'arm-gnu/share/doc', gccRoot + '-new']) {
        assert.ok(!unusedWindowsLibrary(root + '/thumb/v7-a/nofp/libm.a'));
    }
    assert.equal(profiles(path.resolve(__dirname, '../scope-extension/resources/stm32/chips')).length, 14);
});

test('both GNU layouts require every declared target, including Nano and the Windows C++ headers', () => {
    for (const kit of [fixture(), fixture(false)]) {
        checkArmLibraries(kit);
        for (const file of kit.files) {
            const damaged = { ...kit, files: kit.files.filter(item => item !== file) };
            assert.throws(() => checkArmLibraries(damaged), error => error.message.includes(file.path));
        }
        kit.components.armGnu.version = 'unknown';
        assert.throws(() => checkArmLibraries(kit), /Arm GNU/);
    }
});

test('Darwin dev filter walks every selected parent and excludes unrelated libraries, even inside target directories', () => {
    for (const dir of dirs) {
        const parts = dir.split('/');
        for (let i = 1; i <= parts.length; i++) assert.ok(!skipDarwinLibrary(parts.slice(0, i).join('/')));
        assert.ok(!skipDarwinLibrary(dir + '/libg_nano.a'));
        for (const name of ['libstdc++.a', 'libsupc++_nano.a', 'libcaf_single.a', 'libgfortran.a', 'finclude']) {
            assert.ok(skipDarwinLibrary(dir + '/' + name));
        }
    }
    assert.ok(!skipDarwinLibrary('thumb'));
    for (const dir of [...omitWindows, 'thumb/v7-m/nofp2', 'arm', 'plugin', 'install-tools']) assert.ok(skipDarwinLibrary(dir));
});

test('installed SDK keeps licenses, C++, checksums and the complete source offer while leaving the original intact', t => {
    const root = temporary(t), source = path.join(root, 'source'), output = path.join(root, 'output');
    const kit = fixture(), dropped = [gccRoot, newlib, cpp].map(prefix => prefix + '/thumb/v7-a/nofp/unused.a');
    const retained = ['licenses/Arm.txt', 'arm-gnu/share/doc/readme.txt', newlib + '/libc.a', newlib + '/thumb/v7-a/nofp2/other.a'];
    for (const name of [...dropped, ...retained, 'sources/arm.tar']) kit.files.push({ path: name });
    for (const f of kit.files) {
        const file = path.join(source, f.path), bytes = Buffer.from(f.path);
        fs.mkdirSync(path.dirname(file), { recursive: true });
        fs.writeFileSync(file, bytes);
        f.size = bytes.length;
        f.sha256 = createHash('sha256').update(bytes).digest('hex');
    }
    kit.sourceArchives = [kit.files.at(-1)];
    fs.writeFileSync(path.join(source, 'toolkit.json'), JSON.stringify(kit));
    assert.throws(() => copyToolkit(source, output, 'darwin', 'arm64'), /平台/);
    assert.throws(() => copyToolkit(source, output, 'win32', 'arm64'), /架构/);
    const dest = copyToolkit(source, output, 'win32', 'x64'), out = validateToolkit(dest);
    assert.equal(out.builtinStorage, 'in-place');
    assert.equal(validateToolkit(source).builtinStorage, undefined);
    assert.equal(out.totalBytes, out.files.reduce((sum, f) => sum + f.size, 0));
    assert.deepEqual(out.sourceArchives, kit.sourceArchives);
    assert.deepEqual(JSON.parse(fs.readFileSync(path.join(dest, 'licenses/CORRESPONDING-SOURCES.json'))).sourceArchives, kit.sourceArchives);
    const kept = new Map(out.files.map(f => [f.path, f]));
    for (const f of kit.files) {
        if (dropped.includes(f.path) || f.path === 'sources/arm.tar') {
            assert.ok(!kept.has(f.path) && !fs.existsSync(path.join(dest, f.path)));
        } else assert.deepEqual(kept.get(f.path), f);
    }
    assert.throws(() => copyToolkit(source, output, 'win32', 'x64'), /为空/);
    assert.deepEqual(validateToolkit(source), kit);
    fs.writeFileSync(path.join(source, dropped[0]), 'invalid even if not shipped');
    assert.throws(() => copyToolkit(source, path.join(root, 'new'), 'win32', 'x64'), /损坏/);
});

test('probe rejects unresolved names, a default library or a matching path in another toolchain', t => {
    const root = temporary(t), arm = path.join(root, 'arm-gnu'), dir = 'thumb/v6-m/nofp';
    const create = rel => {
        const name = path.join(root, rel, 'libm.a');
        fs.mkdirSync(path.dirname(name), { recursive: true });
        fs.writeFileSync(name, 'test');
        return name;
    };
    checkLibrary(arm, dir, 'libm.a', create(newlib + '/' + dir));
    for (const name of ['libm.a', create(newlib), create('other/' + newlib + '/' + dir)]) {
        assert.throws(() => checkLibrary(arm, dir, 'libm.a', name), /Wrong library|Missing/);
    }
    for (const id of ['STM32F103C8Tx', 'STM32F407ZGTx']) {
        fs.writeFileSync(path.join(root, id + '.json'), JSON.stringify({ id, cpuFlags: ['-mcpu=cortex-m3', '-B/custom'] }));
    }
    assert.throws(() => profiles(root), /Unexpected CPU flags/);
});

test('installed STM32 smoke compiles both targets in a directory with a space and checks input receipts', async t => {
    const root = temporary(t);
    const previous = process.env.NODU_DACIR_HOME;
    process.env.NODU_DACIR_HOME = path.join(root, 'shared');
    t.after(() => {
        if (previous === undefined) delete process.env.NODU_DACIR_HOME;
        else process.env.NODU_DACIR_HOME = previous;
    });
    const toolkit = path.join(root, 'toolkit');
    fs.mkdirSync(toolkit);
    fs.writeFileSync(path.join(toolkit, 'toolkit.json'), '{"files":[{"path":"arm-gcc"}]}');
    let stopped = 0;
    const projects = [], hash = 'a'.repeat(64);
    class Fixture {
        async call(method, args) {
            if (method === 'checkToolkit') {
                return { ok: true, result: { ok: true, root: toolkit, full: args.full, version: 'test',
                    checkedAt: 42, fullCheckedAt: 42, fileCount: 1 } };
            }
            if (method === 'createProject') {
                assert.ok(path.basename(args.parent).includes(' '));
                const dir = path.join(args.parent, args.name);
                fs.mkdirSync(dir);
                projects.push(dir);
                return { ok: true, result: { path: dir } };
            }
            assert.equal(method, 'build');
            assert.equal(args.path, projects.at(-1));
            const target = path.basename(args.path).replace('verify_', '');
            return { ok: true, result: { ok: true, buildId: 'test', capacity: { FLASH: { used: 8, size: 65536 } },
                receipt: { target, toolchain: 'test', buildId: 'test', bundle: hash, binarySha256: hash, elfSha256: hash,
                    dependencyDigest: hash },
                artifact: { binaryBytes: 8, bundleSha256: hash } } };
        }
        async onStop() { stopped++; }
    }
    const result = await inspectProjects(Fixture, root, toolkit);
    assert.equal(result.parentContainsSpace, true);
    assert.deepEqual(result.records.map(row => row.target), ['STM32F103C8Tx', 'STM32F407ZGTx']);
    assert.equal(new Set(projects).size, 2);
    assert.equal(stopped, 1);
    class MissingInputs extends Fixture {
        async call(method, args) {
            const reply = await super.call(method, args);
            if (method === 'build') delete reply.result.receipt.dependencyDigest;
            return reply;
        }
    }
    await assert.rejects(inspectProjects(MissingInputs, root, toolkit), { code: 'ERR_ASSERTION' });
    assert.equal(stopped, 2);
});

test('F103 template smoke checks both memory regions and a second build without editing sources', async t => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-f103-'));
    t.after(() => fs.rmSync(root, { recursive: true, force: true }));
    const digest = 'ab'.repeat(32);
    const pulses = new Set();
    let stopped = 0;
    class Fixture {
        async call(method, args) {
            if (method === 'createWorkspace') {
                assert.equal(args.chip, 'STM32F103C8Tx');
                assert.ok(path.basename(args.parent).includes(' '));
                const folder = path.join(args.parent, args.name);
                fs.mkdirSync(folder);
                return { ok: true, result: { path: folder } };
            }
            if (method === 'editorPulse') {
                assert.deepEqual(args.dirty, []);
                pulses.add(args.path);
                return { ok: true };
            }
            assert.equal(method, 'build');
            assert.ok(pulses.has(args.path));
            return { ok: true, result: {
                ok: true, buildId: 'compiled', artifact: { binaryBytes: 512, bundleSha256: digest },
                receipt: { target: 'STM32F103C8Tx', buildId: 'compiled', dependencyDigest: digest, binarySha256: digest, bundle: digest },
                capacity: { FLASH: { used: 512, size: 65536, percent: 0.78 }, RAM: { used: 256, size: 20480, percent: 1.25 } }
            } };
        }
        async onStop() { stopped++; }
    }
    const valid = await inspectF103Templates(Fixture, root);
    assert.deepEqual(valid.map(x => x.template), ['empty', 'hello', 'linked-hal72',
        'dacir-temperature-humidity', 'dacir-warehouse', 'dacir-esp8266']);
    assert.ok(valid.every(x => x.ramBytes === 256 && x.flashBytes === 512 && x.repeated));
    assert.equal(pulses.size, 6);
    for (const fault of ['noTable', 'badSize', 'changedRam', 'changedFirmware']) {
        class BadBuild extends Fixture {
            builds = 0;
            async call(method, args) {
                const reply = await super.call(method, args);
                if (method !== 'build') return reply;
                if (fault === 'noTable') reply.result.capacity = {};
                if (fault === 'badSize') reply.result.capacity.FLASH.size = 0;
                if (++this.builds === 2) {
                    if (fault === 'changedRam') reply.result.capacity.RAM.used++;
                    if (fault === 'changedFirmware') reply.result.receipt.binarySha256 = 'ef'.repeat(32);
                }
                return reply;
            }
        }
        await assert.rejects(inspectF103Templates(BadBuild, root), { code: 'ERR_ASSERTION' });
    }
    assert.equal(stopped, 5);
});
