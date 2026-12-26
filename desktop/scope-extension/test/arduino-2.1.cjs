// SPDX-License-Identifier: MIT
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const os = require('node:os');
const path = require('node:path');
const { randomUUID } = require('node:crypto');
const { inspectSketch, importSketch, exportSketch } = require('../lib/node/nodu-arduino-import');
const { arduinoDiagnostics, arduinoCapacity, arduinoInputDigest, readArduinoProject } = require('../lib/node/nodu-arduino-project');
const { captureBuild, publishBuild, buildsForProject } = require('../lib/node/nodu-arduino-records');
const { configureArduinoProject, inspectArduinoProject } = require('../lib/node/nodu-arduino-boards');
const { crashAddresses, resolveCrash } = require('../lib/node/nodu-arduino-crash');
const { serialSamples, serialCsv, espRuntime } = require('../lib/common/nodu-serial-samples');

async function temporary(t) {
    const root = await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(), 'nodu21-test-')));
    t.after(() => fs.rm(root, { recursive: true, force: true }));
    return root;
}

for (const chip of ['esp32c3', 'esp32s3']) {
    test(chip + ' imports JSONC and local libraries, exports a portable profile and preserves the original', async t => {
        const root = await temporary(t);
        const source = path.join(root, 'lesson'), project = path.join(root, 'Blink');
        await fs.mkdir(path.join(source, '.vscode'), { recursive: true });
        await fs.mkdir(path.join(source, 'libraries', 'Demo', 'src'), { recursive: true });
        await fs.writeFile(path.join(source, 'libraries/Demo/src/Demo.h'), '#define NUMBER 3');
        const config = '{"sketch": "old.ino","board":"esp32:esp32:' + chip + '","configuration":"CDCOnBoot=cdc", // ignored script\n"port":"COM7","output":"/tmp/ignore","prebuild":"exit 1",}';
        await fs.writeFile(path.join(source, '.vscode/arduino.json'), config);
        await fs.writeFile(path.join(source, 'old.ino'), '#include <Demo.h>\nvoid loop() {}\nvoid setup() {}');
        const plan = await inspectSketch(source);
        assert.equal(plan.chip, chip);
        assert.equal(plan.port, 'COM7');
        assert.equal(await importSketch(source, root, chip, 'Blink'), project);
        assert.equal((await readArduinoProject(project)).fqbn, 'esp32:esp32:' + chip + ':CDCOnBoot=cdc');
        assert.match(await fs.readFile(path.join(project, 'sketch.yaml'), 'utf8'), /dir: libraries\/Demo/);
        const id = { path: 'COM5', vid: 12346, pid: 1, serialNumber: 'board-1' };
        const digest = await arduinoInputDigest(project);
        await configureArduinoProject(root, { path: project, port: id.path, identity: id });
        assert.deepEqual((await inspectArduinoProject(root, project)).identity, id);
        assert.equal(await arduinoInputDigest(project), digest);
        const dest = path.join(root, 'clean');
        await fs.mkdir(dest);
        const copy = await exportSketch(project, dest, digest, () => false);
        assert.equal((await readArduinoProject(copy)).fqbn, plan.fqbn);
        assert.match(await fs.readFile(path.join(copy, 'sketch.yaml'), 'utf8'), /dir: libraries\/Demo/);
        assert.equal(await fs.readFile(path.join(copy, 'libraries/Demo/src/Demo.h'), 'utf8'), '#define NUMBER 3');
        const old = await fs.readFile(path.join(source, '.vscode/arduino.json'), 'utf8');
        assert.equal(old, config);
        const options = await fs.readFile(path.join(copy, '.vscode/arduino.json'), 'utf8');
        assert.doesNotMatch(options, /prebuild|COM7|output|board-1/);
        await assert.rejects(fs.stat(path.join(copy, '.nodu/arduino.local.json')), { code: 'ENOENT' });
        await assert.rejects(exportSketch(project, dest, digest, () => false), /已存在/);
    });
    test(chip + ' errors are actionable and successful recompilation removes markers', () => {
        const root = '/tmp/sketch';
        for (const [msg, rule] of [
            ['app.ino:7: undefined reference to \'missing()\'', 'undefined-reference'],
            ['C:\\lab\\foo.cpp:23: multiple definition of \'n\'; other.o: first defined here', 'multiple-definition'],
            ['Sketch too big', 'overflow'],
            ['app.ino:5:2: fatal error: Foo.h: No such file or directory', 'missing-header'],
        ]) {
            const rows = arduinoDiagnostics(chip + '-ld: ' + msg + '\nError during build: exit status 1', root, true);
            assert.equal(rows.length, 1);
            assert.equal(rows[0].explanation.rule, rule);
            if (rule === 'multiple-definition') assert.equal(rows[0].absolute, 'C:\\lab\\foo.cpp');
        }
        assert.equal(arduinoDiagnostics('unrecognized error', root, true).length, 1);
        assert.deepEqual(arduinoDiagnostics('built OK', root), []);
        assert.equal(arduinoCapacity('Sketch uses 115 bytes (11%). Maximum is 1000 bytes.').FLASH.size, 1000);
    });
    test(chip + ' panic addresses require a unique, untampered ELF and application', async t => {
        const home = await temporary(t);
        const project = { path: path.join(home, 'Demo'), chip, coreVersion: '3.3.12', fqbn: 'esp32:esp32:' + chip };
        const cache = path.join(home, 'cache');
        await fs.mkdir(cache);
        await fs.writeFile(path.join(cache, 'Demo.ino.bin'), Buffer.alloc(256));
        await fs.writeFile(path.join(cache, 'Demo.ino.elf'), Buffer.alloc(128));
        const saved = await captureBuild(home, project, randomUUID(), cache, 'input');
        assert.equal((await buildsForProject(home, project.path)).length, 0);
        await publishBuild(home, saved.receipt);
        const trace = chip === 'esp32c3' ? 'MEPC : 0x42000123  RA : 0x42000022' : 'Core  1 panic\nBacktrace: 0x42000123:0x3ffa0040 0x42000022:0x3ffa0060';
        const log = trace + '\nELF file SHA256: ' + saved.receipt.elfSha256.slice(0,16);
        const parsed = crashAddresses(chip, log);
        assert.deepEqual(parsed.frames.map(f => f.address), ['0x42000123','0x42000022']);
        assert.throws(() => crashAddresses(chip, trace), /SHA256/);
        assert.throws(() => crashAddresses(chip, log + '\nELF file SHA256: aaaaaaaa'), /SHA256/);
        await fs.appendFile(path.join(saved.directory, 'Demo.ino.elf'), 'tampered');
        await assert.rejects(resolveCrash(home, project, log), /拒绝定位/);
        await assert.rejects(resolveCrash(home, project, trace + '\nELF file SHA256: deadbeef'), /没有唯一/);
    });
}

test('sketch import refuses ambiguous mains and links, and rolls back the staging directory', { skip: process.platform === 'win32' }, async t => {
    const root = await temporary(t), lesson = path.join(root, 'course');
    await fs.mkdir(lesson);
    for (const file of ['main.ino','other.ino']) await fs.writeFile(path.join(lesson, file), '//');
    await assert.rejects(inspectSketch(lesson), /多个/);
    await fs.symlink(path.join(lesson, 'main.ino'), path.join(lesson,'external.h'));
    await assert.rejects(importSketch(path.join(lesson, 'main.ino'), root, 'esp32c3'), /链接/);
    assert.deepEqual(await fs.readdir(root), ['course']);
});
test('serial plot separates resets, excludes echo and exports time and named samples', () => {
    const data = serialSamples([
        { at: 1, kind: 'data', text: '温度=1.2 heat:-3e2' }, { at: 2, kind: 'sent', text: 'bad=1' },
        { at: 3, kind: 'separator', text: 'disconnected' }, { at: 4, kind: 'data', text: '温度=2.3' }
    ]);
    assert.equal(serialCsv(data), 'time_ms,segment,温度,heat\r\n1,0,1.2,-300\r\n4,1,2.3,\r\n');
});
test('only a new firmware banner from the current connection can confirm its runtime report', () => {
    const id = 'a'.repeat(64);
    const lines = [{ at: 11, kind: 'data', text: 'ELF file SHA256: ' + id }, { at: 12, kind: 'data', text: 'flash=4194304 psram=0 heap=1000 uptime=1' }];
    assert.equal(espRuntime(lines, 10, id).memory.heap, 1000);
    assert.equal(espRuntime(lines, 10, 'other').matches, false);
    assert.equal(espRuntime(lines, 11, id), undefined);
    assert.equal(espRuntime([...lines, { at: 13, kind: 'separator', text: 'reset' }],10,id), undefined);
});
