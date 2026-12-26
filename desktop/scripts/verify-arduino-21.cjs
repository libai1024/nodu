// SPDX-License-Identifier: MIT
// Real CLI, isolated projects, no serial or device calls. Run after compiling scope-extension.
require('reflect-metadata');
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const fs = require('node:fs/promises');
const os = require('node:os');
const path = require('node:path');

async function main() {
    const desktop = path.resolve(__dirname, '..');
    const offline = process.env.NODU_ARDUINO_OFFLINE_BUNDLES || path.join(desktop, '.tools/arduino-release');
    await fs.access(path.join(offline, process.platform + '-' + process.arch, 'manifest.json'));
    const temp = await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(), 'nodu21-arduino-')));
    const home = path.join(temp, 'cli');
    delete process.env.NODU_ARDUINO_CLI;
    Object.assign(process.env, {
        NODU_ARDUINO_HOME: home, NODU_EMBEDDED_HOME: path.join(temp, 'embedded'), NODU_DACIR_HOME: path.join(temp, 'shared'),
        NODU_ARDUINO_RESOURCES: path.join(desktop, 'scope-extension/resources/arduino'), NODU_ARDUINO_OFFLINE_BUNDLES: offline,
    });
    const { NoduArduinoServer } = require('../scope-extension/lib/node/nodu-arduino-server');
    const { createSourceProject, parseProjectRequest } = require('../scope-extension/lib/node/nodu-project-generator');
    const { readArduinoFlashPlan } = require('../scope-extension/lib/node/nodu-arduino-upload');
    const { readArduinoProject } = require('../scope-extension/lib/node/nodu-arduino-project');
    const { importSketch } = require('../scope-extension/lib/node/nodu-arduino-import');
    const service = new NoduArduinoServer();
    let sequence = 0;
    try {
        const copyTo = path.join(temp, 'delivery');
        await fs.mkdir(copyTo);
        for (const chip of ['esp32c3','esp32s3']) {
            const name = 'Test_' + chip;
            const { path: project } = await createSourceProject(parseProjectRequest({ parent: temp, name, chip, framework: 'arduino', template: 'hello' }));
            const sketch = path.join(project, name + '.ino'), base = await fs.readFile(sketch, 'utf8');
            const compile = async (dir, label, expected) => {
                const result = await service.compile({ path: dir, operationId: 'check-' + ++sequence });
                const errors = result.diagnostics.filter(row => row.severity === 'error');
                if (expected) {
                    assert.ok(!result.ok && !result.buildToken && errors.some(e => e.explanation?.rule === expected), JSON.stringify(result));
                } else {
                    assert.ok(result.ok && result.buildToken && result.receipt.elfSha256 && !errors.length, JSON.stringify(result));
                    const plan = await readArduinoFlashPlan(result.buildPath, await readArduinoProject(dir));
                    assert.ok(plan.segments.length >= 2);
                }
                console.log(chip, label, expected || 'OK');
                return result;
            };
            await compile(project, 'hello');
            for (const [error, code] of [
                ['undefined-reference', base.replace('void loop() {', 'extern void missing_nodu();\nvoid loop() { missing_nodu();')],
                ['multiple-definition', base + '\nint duplicate=1;\n'],
                ['missing-header', '#include <MissingNoduTest.h>\n' + base],
                ['overflow', 'const unsigned char big[3300000] = {1,2,3};\n' + base.replace('void loop() {', 'void loop() { Serial.println(big[millis() % sizeof(big)]);')],
            ]) {
                await fs.writeFile(sketch, code);
                await fs.writeFile(path.join(project, 'other.cpp'), error === 'multiple-definition' ? 'int duplicate=2;' : '');
                await compile(project, 'diagnostic', error);
            }
            await fs.writeFile(sketch, base);
            const fixed = await compile(project, 'repaired');
            const copy = await service.exportSource({ path: project, buildToken: fixed.buildToken, operationId: 'copy-' + ++sequence, destination: copyTo });
            const built = await compile(copy, 'relocated');
            const internal = path.join(home, 'data/internal');
            const prefix = chip === 'esp32c3' ? 'riscv32-esp-elf-' : 'xtensa-esp-elf-';
            const pkg = (await fs.readdir(internal)).find(n => n.startsWith(chip === 'esp32c3' ? 'esp32_esp-rv32_' : 'esp32_esp-x32_'));
            const nm = path.join(internal, pkg, 'bin', prefix + (process.platform === 'win32' ? 'nm.exe' : 'nm'));
            const symbols = execFileSync(nm, ['-C', path.join(built.buildPath, name + '.ino.elf')], { encoding: 'utf8', maxBuffer: 10000000 });
            const address = /^([a-f0-9]+) [Tt] loop\(\)\r?$/im.exec(symbols)[1];
            const digest = built.receipt.elfSha256.slice(0, 16);
            const trace = 'ELF file SHA256: ' + digest + '\n' + (chip === 'esp32c3' ? 'MEPC : 0x' + address : 'Backtrace: 0x' + address + ':0x3ffc6200');
            const decoded = await service.decodeCrash(copy, trace);
            assert.equal(decoded.sourceChanged, false);
            assert.equal(decoded.locations[0].file, path.join(copy, name + '.ino'));
            await assert.rejects(service.decodeCrash(copy, trace.replace(digest, 'deadbeefdecafbad')), /唯一匹配/);
            console.log(chip, 'synthetic panic resolved', decoded.locations[0].line, 'wrong ELF refused');
            const external = path.join(temp, 'vscode-' + chip);
            await fs.mkdir(path.join(external, '.vscode'), { recursive: true });
            await fs.writeFile(path.join(external, '.vscode/arduino.json'), JSON.stringify({ board: 'esp32:esp32:' + chip, sketch: 'Lesson.ino', port: 'COM8' }));
            const local = path.join(external, 'libraries', 'Demo');
            await fs.mkdir(path.join(local, 'src'), { recursive: true });
            await fs.writeFile(path.join(local, 'library.properties'), 'name=Demo\nversion=1.0.0\nauthor=Demo\nmaintainer=Demo\nsentence=Test\nparagraph=Test local library\ncategory=Other\nurl=https://example.org\narchitectures=*\n');
            await fs.writeFile(path.join(local, 'src/Demo.h'), '#define LOCAL_VERSION 21');
            await fs.writeFile(path.join(external, 'Lesson.ino'), '#include <Demo.h>\nstatic_assert(LOCAL_VERSION == 21);\n' + base);
            const imported = await importSketch(external, temp, chip, 'Lesson_' + chip);
            const localBuild = await compile(imported, 'imported with local library');
            const delivered = await service.exportSource({ path: imported, buildToken: localBuild.buildToken,
                operationId: 'copy-' + ++sequence, destination: copyTo });
            await compile(delivered, 'relocated with local library');
        }
    } finally {
        await service.onStop();
        await fs.rm(temp, { recursive: true, force: true, maxRetries: 3 });
    }
}
main().catch(error => { console.error(error); process.exitCode = 1; });
