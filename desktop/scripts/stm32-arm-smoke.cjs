// SPDX-License-Identifier: MIT
// Link real Arm programs and inspect local ELF files. No target session, probe or serial port.
'use strict';
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const os = require('node:os');
const { execFileSync } = require('node:child_process');
const { createHash } = require('node:crypto');
const { cortexM, gcc } = require('./stm32-arm-multilib.json');
const chips = path.resolve(__dirname, '../scope-extension/resources/stm32/chips');

function profiles(directory) {
    const targets = [];
    for (const filename of fs.readdirSync(directory).filter(f => f.endsWith('.json')).sort()) {
        const { id, cpuFlags } = JSON.parse(fs.readFileSync(path.join(directory, filename), 'utf8'));
        assert.equal(filename, id + '.json');
        assert.ok(Array.isArray(cpuFlags) && cpuFlags.length && cpuFlags.every(f =>
            /^-m(?:cpu=cortex-m(?:0plus|3|4|7)|fpu=fpv[45](?:-sp)?-d16|float-abi=(?:soft|softfp|hard)|thumb)$/.test(f)), 'Unexpected CPU flags for ' + id);
        targets.push({ id, flags: cpuFlags });
    }
    assert.ok(targets.some(t => t.id === 'STM32F103C8Tx') && targets.some(t => t.id === 'STM32F407ZGTx'), 'Missing STM32 targets');
    // Extra ABI combinations accepted by the Cortex-M compile target model.
    return targets.concat([
        { id: 'm4-soft', flags: ['-mcpu=cortex-m4', '-mfloat-abi=soft'] },
        { id: 'm4-softfp', flags: ['-mcpu=cortex-m4', '-mfpu=fpv4-sp-d16', '-mfloat-abi=softfp'] },
        { id: 'm7-softfp', flags: ['-mcpu=cortex-m7', '-mfpu=fpv5-d16', '-mfloat-abi=softfp'] },
        { id: 'm7-sp-hard', flags: ['-mcpu=cortex-m7', '-mfpu=fpv5-sp-d16', '-mfloat-abi=hard'] },
    ]);
}

function checkLibrary(root, dir, file, resolved) {
    assert.ok(path.isAbsolute(resolved), 'Missing ' + file + ' for ' + dir + ': ' + resolved);
    const relative = path.relative(root, fs.realpathSync(resolved)).split(path.sep).join('/');
    assert.ok(['arm-none-eabi/lib', 'lib/gcc/arm-none-eabi/' + gcc].some(prefix =>
        relative === prefix + '/' + dir + '/' + file), 'Wrong library for ' + dir + ': ' + relative);
}

function inspectArm(root, directory = chips) {
    const arm = fs.realpathSync(root);
    const work = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-arm-')));
    const windows = process.platform === 'win32';
    const env = Object.fromEntries(Object.entries(process.env).filter(([key]) =>
        !/^(?:GCC_EXEC_PREFIX|COMPILER_PATH|LIBRARY_PATH|CPATH|C_INCLUDE_PATH|CPLUS_INCLUDE_PATH|GDBINIT|PATH|LANG|LC_ALL)$/i.test(key)));
    Object.assign(env, { LC_ALL: 'C', LANG: 'C', HOME: work, PATH: [path.join(arm, 'bin'),
        ...(windows ? [path.join(process.env.SystemRoot, 'System32'), process.env.SystemRoot] : ['/usr/bin', '/bin'])].join(path.delimiter) });
    const run = (tool, args) => execFileSync(path.join(arm, 'bin/arm-none-eabi-' + tool + (windows ? '.exe' : '')), args, {
        cwd: work, env, windowsHide: true, timeout: 60000, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe']
    }).trim();
    const files = ['libgcc.a', 'libc.a', 'libc_nano.a', 'libg_nano.a', 'libnosys.a', 'libm.a', 'nano.specs', 'nosys.specs'];
    const sha = name => createHash('sha256').update(fs.readFileSync(path.join(work, name))).digest('hex');
    try {
        const version = run('gcc', ['-dumpfullversion']);
        assert.equal(version, gcc);
        const results = [];
        fs.writeFileSync(path.join(work, 'probe.c'), [
            '#include <math.h>', '#include <stdio.h>', '#include <stdint.h>',
            'volatile uint64_t divisor = 3;', 'volatile double value = 3.0;', 'char output[48];',
            'int main(void) { value = sin(value); return snprintf(output, sizeof(output), "%lu", (unsigned long)(9999999999ULL / divisor)); }', ''
        ].join('\n'));
        if (windows) fs.writeFileSync(path.join(work, 'probe.cpp'), [
            '#include <string>', 'int main() { std::string label("Nodu"); label.append(" STM32"); return int(label.size()); }', ''
        ].join('\n'));
        for (const { id, flags } of profiles(directory)) {
            const target = ['-mthumb', ...flags];
            const dir = run('gcc', [...target, '-print-multi-directory']).replaceAll('\\', '/');
            assert.ok(cortexM.includes(dir), id + ' selected an unsupported library: ' + dir);
            for (const lib of files) checkLibrary(arm, dir, lib, run('gcc', [...target, '-print-file-name=' + lib]));
            const options = [...target, '-Og', '-g', '-ffunction-sections', '-fdata-sections', '-fno-builtin',
                '--specs=nosys.specs', '-Wl,--gc-sections', '-Wl,-Map=probe.map'];
            run('gcc', [...options, '--specs=nano.specs', 'probe.c', '-lm', '-o', 'probe.elf']);
            const map = () => fs.readFileSync(path.join(work, 'probe.map'), 'utf8').replaceAll('\\', '/');
            // With debug info newlib may provide the requested libc objects from libg_nano.
            const linked = map();
            assert.ok(['libc_nano.a', 'libg_nano.a'].some(lib => linked.includes(dir + '/' + lib + '(')),
                id + ' must link target Nano');
            assert.ok(linked.includes(dir + '/libm.a(') && linked.includes(dir + '/libgcc.a('), id + ' must link target math and compiler runtimes');
            assert.match(run('nm', ['probe.elf']), /\bT main\b/);
            assert.match(run('gdb', ['-nx', '-batch', '-iex', 'set auto-load off', 'probe.elf', '-ex', 'info address main']), /main.*0x[\da-f]+/i);
            run('objcopy', ['-O', 'binary', 'probe.elf', 'probe.bin']);
            const bytes = fs.statSync(path.join(work, 'probe.bin')).size;
            assert.ok(bytes > 0);
            const result = { id, directory: dir, bytes, sha256: sha('probe.bin') };
            if (windows) {
                for (const lib of ['libstdc++.a', 'libsupc++.a']) checkLibrary(arm, dir, lib, run('g++', [...target, '-print-file-name=' + lib]));
                run('g++', [...options, '-std=c++17', 'probe.cpp', '-o', 'cpp.elf']);
                assert.ok(map().includes(dir + '/libstdc++.a('), id + ' must link target C++');
                run('objcopy', ['-O', 'binary', 'cpp.elf', 'cpp.bin']);
                result.cppSha256 = sha('cpp.bin');
            }
            results.push(result);
        }
        assert.deepEqual([...new Set(results.map(r => r.directory))].sort(), [...cortexM].sort());
        return { version, results };
    } finally { fs.rmSync(work, { recursive: true, force: true, maxRetries: 4 }); }
}

async function inspectProjects(Server, parent, toolkit) {
    const server = new Server();
    const records = [];
    const call = async (method, args) => {
        const reply = await server.call(method, args);
        assert.ok(reply.ok, method + ': ' + JSON.stringify(reply.error));
        return reply.result;
    };
    try {
        const checked = await call('checkToolkit', { full: true });
        assert.ok(checked.ok && checked.full && checked.fileCount > 0, JSON.stringify(checked.damaged));
        const manifest = fs.readFileSync(path.join(toolkit, 'toolkit.json'));
        const digest = createHash('sha256').update(manifest).digest('hex');
        const shared = path.join(process.env.NODU_DACIR_HOME, 'toolkits', digest);
        const root = fs.realpathSync(checked.root);
        const inPlace = path.relative(fs.realpathSync(toolkit), root) === '';
        if (!inPlace) assert.equal(path.relative(fs.realpathSync(shared), root), '');
        assert.deepEqual(fs.readFileSync(path.join(root, 'toolkit.json')), manifest);
        assert.equal(checked.fileCount, JSON.parse(manifest).files.length);
        const again = await call('checkToolkit', { full: false });
        assert.equal(again.fullCheckedAt, checked.checkedAt);
        // CMake quotes the entire -T argument here. Exercise dependency
        // verification on a real build, even when the runner's path has no spaces.
        fs.mkdirSync(parent, { recursive: true });
        const projectParent = fs.mkdtempSync(path.join(parent, 'Arm '));
        for (const [board, target] of [['chip-f103c8@1', 'STM32F103C8Tx'], ['chip-f407zg@1', 'STM32F407ZGTx']]) {
            // Only create and compile. The project method is configuration data.
            const created = await call('createProject', { parent: projectParent, name: 'verify_' + target, board, template: 'empty', method: 'stlink' });
            assert.equal(path.relative(fs.realpathSync(projectParent), fs.realpathSync(path.dirname(created.path))), '');
            assert.ok(path.basename(path.dirname(created.path)).includes(' '));
            const result = await call('build', { path: created.path });
            assert.ok(result.ok && !result.stale, JSON.stringify([result.phase, result.diagnostics?.slice(0, 2), result.output?.slice(-750)]));
            const { receipt, artifact, capacity } = result;
            assert.equal(receipt.target, target);
            assert.equal(receipt.buildId, result.buildId);
            assert.equal(receipt.bundle, artifact.bundleSha256);
            assert.equal(receipt.toolchain, checked.version);
            assert.ok(capacity.FLASH.used > 0 && capacity.FLASH.used <= capacity.FLASH.size && artifact.binaryBytes > 0);
            assert.match(receipt.dependencyDigest, /^[\da-f]{64}$/);
            assert.match(receipt.elfSha256, /^[\da-f]{64}$/);
            assert.match(receipt.binarySha256, /^[\da-f]{64}$/);
            records.push({ target, flashBytes: capacity.FLASH.used, binaryBytes: artifact.binaryBytes,
                binarySha256: receipt.binarySha256, elfSha256: receipt.elfSha256 });
        }
        return { version: checked.version, fileCount: checked.fileCount, cachedCheck: true, parentContainsSpace: true, inPlace, digest, records };
    } finally { await server.onStop(); }
}


// Exercise the same workspace entry point as the new-project dialog. Model
// an open, saved editor for linked builds. Never talk to the hardware.
async function inspectF103Templates(Server, parent) {
    const chip = 'STM32F103C8Tx';
    const templates = ['empty', 'hello', 'linked-hal72',
        'dacir-temperature-humidity', 'dacir-warehouse', 'dacir-esp8266'];
    const folder = fs.mkdtempSync(path.join(parent, 'F103 '));
    const server = new Server();
    const call = async (method, args) => {
        const reply = await server.call(method, args);
        assert.ok(reply.ok, method + ': ' + JSON.stringify(reply.error));
        return reply.result;
    };
    const records = [];
    try {
        for (const template of templates) {
            const name = 't' + records.length;
            const project = await call('createWorkspace', { parent: folder, chip, template, name });
            assert.equal(fs.realpathSync(project.path), fs.realpathSync(path.join(folder, name)));
            const pulse = () => call('editorPulse', { path: project.path, clientId: 'f103-template-check', generation: 1, dirty: [] });
            await pulse();
            let pulseError;
            const timer = setInterval(() => void pulse().catch(err => { pulseError = err; }), 500);
            try {
                let first;
                for (let i = 0; i < 2; i++) {
                    const result = await call('build', { path: project.path });
                    if (pulseError) throw pulseError;
                    assert.ok(result.ok && !result.stale, template + ': ' + JSON.stringify(result.diagnostics?.slice(0, 2)));
                    const { capacity, receipt, artifact } = result;
                    assert.equal(receipt.target, chip);
                    assert.equal(receipt.buildId, result.buildId);
                    assert.equal(receipt.bundle, artifact.bundleSha256);
                    assert.match(receipt.dependencyDigest, /^[\da-f]{64}$/);
                    assert.match(receipt.binarySha256, /^[\da-f]{64}$/);
                    for (const [key, bytes] of [['FLASH', 65536], ['RAM', 20480]]) {
                        const region = capacity?.[key];
                        assert.equal(region?.size, bytes, template + ': ' + key + ' capacity');
                        assert.ok(Number.isSafeInteger(region.used) && region.used > 0 && region.used <= bytes);
                        assert.ok(Math.abs(region.percent - region.used * 100 / bytes) < 0.011);
                    }
                    assert.ok(artifact.binaryBytes > 0 && artifact.binaryBytes <= capacity.FLASH.size);
                    const row = { template, binaryBytes: artifact.binaryBytes, binarySha256: receipt.binarySha256,
                        flashBytes: capacity.FLASH.used, ramBytes: capacity.RAM.used };
                    if (i === 0) first = row;
                    else assert.deepEqual(row, first, template + ' incremental result');
                }
                records.push({ ...first, repeated: true });
            } finally { clearInterval(timer); }
        }
        return records;
    } finally { await server.onStop(); }
}

module.exports = { profiles, checkLibrary, inspectArm, inspectProjects, inspectF103Templates };
if (require.main === module) {
    assert.ok(process.argv.length === 3, 'Usage: node stm32-arm-smoke.cjs <arm-gnu>');
    console.log(JSON.stringify(inspectArm(process.argv[2]), null, 2));
}
