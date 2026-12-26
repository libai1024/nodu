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
const { profiles, checkLibrary } = require('./stm32-arm-smoke.cjs');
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
