// SPDX-License-Identifier: MIT
// Build model with the real toolkit (contracts §1–§3.1): external CMake, libraries,
// preBuild hooks, the reserved Flash tail, size-debug, size reports and build-file
// upgrades. Talks to the sidecar over stdio JSON lines; never touches hardware.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const readline = require('node:readline');
const { spawn, spawnSync, execFileSync } = require('node:child_process');

const desktop = path.resolve(__dirname, '..');
const resources = path.join(desktop, 'scope-extension/resources/stm32');
const fixtures = path.join(desktop, 'native/crates/nodu-embedded/fixtures');
const toolkit = process.env.NODU_STM32_TOOLKIT_DEV;
const binary = process.env.NODU_EMBEDDED_BIN || ['debug', 'release'].map(p => path.join(desktop, 'native/target', p, 'nodu-embedded' + (process.platform === 'win32' ? '.exe' : ''))).find(p => fs.existsSync(p));
const exe = process.platform === 'win32' ? '.exe' : '';
const unix = process.platform !== 'win32';
const skip = !toolkit ? 'NODU_STM32_TOOLKIT_DEV is not set'
    : !fs.existsSync(path.join(toolkit, 'toolkit.json')) ? `no toolkit at ${toolkit}`
        : !binary ? 'nodu-embedded is not built (cargo build -p nodu-embedded)' : false;

const sha256 = data => crypto.createHash('sha256').update(data).digest('hex');
const readJson = file => JSON.parse(fs.readFileSync(file, 'utf8'));
const writeJson = (file, value) => fs.writeFileSync(file, JSON.stringify(value, null, 2) + '\n');
const write = (file, text, mode) => { fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, text); if (mode) fs.chmodSync(file, mode); };

/** Only cmake and ninja on PATH and no Nodu variables: what a terminal outside Nodu sees. */
function outsideEnv() {
    const env = { PATH: [path.join(toolkit, 'cmake/bin'), path.join(toolkit, 'ninja/bin')].concat(unix ? ['/usr/bin', '/bin'] : [path.join(process.env.SystemRoot || 'C:\\Windows', 'System32')]).join(path.delimiter) };
    for (const key of ['HOME', 'TMPDIR', 'TEMP', 'TMP', 'USERPROFILE', 'LOCALAPPDATA', 'SystemRoot']) if (process.env[key]) env[key] = process.env[key];
    return env;
}
const outsideCmake = (cwd, args) => spawnSync(path.join(toolkit, 'cmake/bin/cmake' + exe), args, { cwd, env: outsideEnv(), encoding: 'utf8' });
function cmakeOk(cwd, args) {
    const run = outsideCmake(cwd, args);
    assert.equal(run.status, 0, `cmake ${args.join(' ')}\n${run.stdout}\n${run.stderr}`);
    return run.stdout + run.stderr;
}
function symbol(elf, name) {
    const text = execFileSync(path.join(toolkit, 'arm-gnu/bin/arm-none-eabi-nm' + exe), [elf], { encoding: 'utf8' });
    const line = text.split('\n').find(l => l.trim().endsWith(' ' + name));
    return line ? parseInt(line.split(' ')[0], 16) : undefined;
}
const commands = (project, preset = 'debug') => readJson(path.join(project, 'build', preset, 'compile_commands.json'));
/** A constructor keeps `bytes` of constant data in the image without touching main.c. */
/** Compiles only when both reserve macros carry the expected values. */
const reserveCheck = (name, start, size) => `#if !defined(NODU_FLASH_RESERVE_START) || !defined(NODU_FLASH_RESERVE_SIZE)\n#error "reserve macros are missing"\n#endif\n`
    + `#if NODU_FLASH_RESERVE_START != ${start} || NODU_FLASH_RESERVE_SIZE != ${size}\n#error "reserve macros have unexpected values"\n#endif\n`
    + `unsigned int ${name}(int size) { return size ? NODU_FLASH_RESERVE_SIZE : NODU_FLASH_RESERVE_START; }\n`;
const filler = (name, bytes, section) => `${section ? `__attribute__((section("${section}"), used)) ` : ''}const unsigned char ${name}[${bytes}] = {1};\n`
    + `__attribute__((constructor)) static void ${name}_keep(void) { const unsigned char *volatile p = ${name}; (void)p; }\n`;

test('STM32 build model: external CMake, libraries, hooks, reserved Flash, size and upgrades', { skip, timeout: 900000 }, async t => {
    const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-build-model-')));
    const env = { ...process.env, NODU_DACIR_HOME: path.join(root, 'dacir-home'), NODU_EMBEDDED_HOME: path.join(root, 'embedded-home') };
    delete env.NODU_STM32_TOOLKIT;
    const child = spawn(binary, ['--resources', resources, '--toolkit', toolkit, '--data-dir', path.join(root, 'data')], { env });
    const pending = new Map(); const events = []; let sequence = 0;
    readline.createInterface({ input: child.stdout }).on('line', line => {
        const message = JSON.parse(line);
        if (message.event) { events.push(message); return; }
        const p = pending.get(message.id); if (!p) return;
        clearTimeout(p.timer); pending.delete(message.id);
        if (message.error) p.reject(Object.assign(new Error(message.error), { code: message.code, detail: message.detail })); else p.resolve(message.result);
    });
    child.stderr.on('data', data => process.stderr.write(data));
    const call = (method, args = {}) => new Promise((resolve, reject) => {
        const id = ++sequence;
        const timer = setTimeout(() => { pending.delete(id); reject(new Error(`timeout: ${method}`)); }, 300000);
        pending.set(id, { resolve, reject, timer }); child.stdin.write(JSON.stringify({ id, method, args }) + '\n');
    });
    t.after(() => { child.stdin.end(); fs.rmSync(root, { recursive: true, force: true }); });
    const create = async (name, board) => (await call('createProject', { parent: root, name, board, template: 'uart-hello' })).path;
    const build = async (project, args = {}) => {
        const result = await call('build', { path: project, ...args });
        return result;
    };
    const buildOk = async (project, args) => { const r = await build(project, args); assert.equal(r.ok, true, JSON.stringify({ phase: r.phase, diagnostics: r.diagnostics, output: r.output?.slice(-3000) })); return r; };
    const options = (project, value) => call('setProjectOptions', { path: project, options: value });

    const ping = await call('ping');
    for (const capability of ['build.libraries', 'build.hooks', 'flash.reserve', 'size.report', 'project.upgrade']) assert(ping.capabilities.includes(capability), `sidecar ${binary} lacks ${capability}; rebuild it`);

    const f103 = await create('model-f103', 'chip-f103c8');
    await t.test('new projects use build files version 2 and scan ThirdParty/ and Lib/', async () => {
        const status = await call('openProject', { path: f103 });
        assert.equal(status.manifest.schema, 2);
        assert.deepEqual(status.manifest.build.libraries, { scan: ['ThirdParty', 'Lib'] });
        assert.deepEqual(status.buildFiles, { version: 2, latest: 2, upgradable: false, modified: [], outdated: [] });
        assert.equal(status.reserve, null);
        assert.equal(status.manifestError, null);
        assert.match(fs.readFileSync(path.join(f103, 'cmake/nodu.cmake'), 'utf8').split('\n')[1], /^set\(NODU_BUILD_FILES 2\)$/);
        assert.equal(readJson(path.join(f103, 'nodu.lock.json')).template.buildFiles, 2);
        const delivery = path.join(desktop, 'scope-extension/lib/node/nodu-delivery.js');
        if (fs.existsSync(delivery)) {
            const { absoluteBuildReferences } = require(delivery);
            for (const file of ['cmake/nodu.cmake', 'cmake/arm-gcc.cmake', 'CMakePresets.json']) {
                assert.equal(absoluteBuildReferences(fs.readFileSync(path.join(f103, file), 'utf8')), false, `${file} must pass the delivery path check`);
            }
        }
    });

    await t.test('cmake --preset debug works outside Nodu after one Nodu build', async () => {
        const first = await buildOk(f103);
        assert.equal(first.warnings, 0, JSON.stringify(first.diagnostics));
        assert.match(fs.readFileSync(path.join(f103, 'Core/Src/stm32f1xx_it.c'), 'utf8'), /void NMI_Handler\(void\)\n\{\n    HAL_RCC_NMI_IRQHandler\(\);\n\}/);
        assert.deepEqual(Object.keys(first.capacity.FLASH).sort(), ['percent', 'reserved', 'size', 'total', 'used']);
        assert.equal(first.capacity.FLASH.reserved, 0);
        const bin = path.join(f103, 'build/debug/firmware.bin');
        const nodu = fs.readFileSync(bin);
        cmakeOk(f103, ['--preset', 'debug']);
        cmakeOk(f103, ['--build', '--preset', 'debug']);
        assert.deepEqual(fs.readFileSync(bin), nodu);
        // A fresh build directory resolves the toolchain and SDK from .nodu/configure.json alone.
        fs.rmSync(path.join(f103, 'build'), { recursive: true, force: true });
        cmakeOk(f103, ['--preset', 'debug']);
        const output = cmakeOk(f103, ['--build', '--preset', 'debug']);
        assert.match(output, /FLASH:/);
        assert.deepEqual(fs.readFileSync(bin), nodu);
        // Without a recorded toolkit the error names every way to provide one.
        const copy = path.join(root, 'no-toolkit');
        fs.cpSync(f103, copy, { recursive: true, filter: source => !/[\\/](build|\.nodu)$/.test(source) });
        const failed = outsideCmake(copy, ['--preset', 'debug']);
        assert.notEqual(failed.status, 0);
        assert.match(failed.stdout + failed.stderr, /NODU_STM32_TOOLKIT/);
        assert.match(failed.stdout + failed.stderr, /configure\.json/);
        // The Nodu build after the outside build reuses the same configuration.
        await buildOk(f103);
    });

    await t.test('libraries compile as nodu_lib_<name> with -w and feed the size report', async () => {
        write(path.join(f103, 'ThirdParty/MQTTPacket/src/MQTTPacket.h'), '#define MQTT_LEVEL 4\nint MQTTPacket_len(int rem);\n');
        write(path.join(f103, 'ThirdParty/MQTTPacket/src/MQTTPacket.c'), '#include "MQTTPacket.h"\n#include "board_config.h"\nint MQTTPacket_len(int rem) { int unused_variable; return rem + MQTT_LEVEL + BOARD_EXTRA; }\n');
        write(path.join(f103, 'ThirdParty/MQTTPacket/samples/broken.c'), 'this is not C\n');
        write(path.join(f103, 'Lib/fontdata/include/fontdata.h'), '#define FONT_HEIGHT 12\n');
        write(path.join(f103, 'Config/board_config.h'), '#define BOARD_EXTRA 1\n');
        write(path.join(f103, 'App/net.c'), '#include "MQTTPacket.h"\n#include "fontdata.h"\n#include "board_config.h"\n'
            + '__attribute__((constructor)) static void net_init(void) { volatile int x = MQTTPacket_len(FONT_HEIGHT + BOARD_EXTRA); (void)x; }\n');
        await assert.rejects(options(f103, { libraries: { scan: ['ThirdParty'], items: [{ path: '../outside' }] } }), { code: 'badManifest' });
        await assert.rejects(options(f103, { libraries: { items: [{ path: 'ThirdParty/MQTTPacket', warnings: 'loud' }] } }), { code: 'badManifest' });
        // Keil separates defines with commas: neither the sidecar nor CMake accepts one in a value.
        await assert.rejects(options(f103, { libraries: { items: [{ path: 'ThirdParty/MQTTPacket', defines: ['PINS=1,2'] }] } }), { code: 'badManifest' });
        const comma = path.join(root, 'comma-copy');
        fs.cpSync(f103, comma, { recursive: true, filter: source => !/[\\/]build$/.test(source) });
        const commaManifest = readJson(path.join(comma, 'nodu.json'));
        commaManifest.build.libraries = { scan: ['ThirdParty'], items: [{ path: 'ThirdParty/MQTTPacket', defines: ['PINS=1,2'] }] };
        writeJson(path.join(comma, 'nodu.json'), commaManifest);
        const rejected = outsideCmake(comma, ['--preset', 'debug']);
        assert.notEqual(rejected.status, 0);
        assert.match(rejected.stdout + rejected.stderr, /PINS=1,2/);
        assert.deepEqual(readJson(path.join(f103, 'nodu.json')).build.libraries, { scan: ['ThirdParty', 'Lib'] });
        const library = { path: 'ThirdParty/MQTTPacket', exclude: ['samples/**'], defines: ['MQTT_CLIENT'] };
        await options(f103, { includeDirs: ['Config'], libraries: { scan: ['ThirdParty', 'Lib'], items: [library] } });
        const result = await buildOk(f103);
        assert.equal(result.warnings, 0, JSON.stringify(result.diagnostics));
        const list = commands(f103);
        const lib = list.find(c => c.file.endsWith('ThirdParty/MQTTPacket/src/MQTTPacket.c'));
        assert(lib, 'library source compiled');
        assert.match(lib.command, / -w( |$)/);
        assert.match(lib.command, /-DMQTT_CLIENT/);
        assert.match(lib.command, /nodu_lib_MQTTPacket\.dir/);
        assert.match(lib.command, /Config/);
        assert(!list.some(c => c.file.includes('samples')), 'excluded files are not compiled');
        const app = list.find(c => c.file.endsWith('App/net.c'));
        assert.match(app.command, /ThirdParty\/MQTTPacket\/src/);
        assert.match(app.command, /-isystem \S*Lib\/fontdata\/include/);
        assert.match(app.command, /-Wall -Wextra/);
        const report = await call('sizeReport', { path: f103 });
        const mqtt = report.libraries.find(l => l.name === 'MQTTPacket');
        assert(mqtt && mqtt.kind === 'library' && mqtt.flash > 0 && mqtt.path === 'ThirdParty/MQTTPacket', JSON.stringify(report.libraries));
        await options(f103, { libraries: { scan: ['ThirdParty', 'Lib'], items: [{ ...library, warnings: 'on' }] } });
        const loud = await buildOk(f103);
        assert(loud.diagnostics.some(d => d.severity === 'warning' && d.file === 'ThirdParty/MQTTPacket/src/MQTTPacket.c'), JSON.stringify(loud.diagnostics));
        await options(f103, { libraries: { scan: ['ThirdParty', 'Lib'], items: [library] } });
    });

    await t.test('preBuild hooks run once per build in Nodu and in an outside cmake --build', { skip: !unix && 'hooks use /bin/sh' }, async () => {
        write(path.join(f103, 'tools/count.sh'), '#!/bin/sh\necho "$NODU_PRESET" >> "$NODU_BUILD_DIR/hook-count.txt"\nprintf "int generated_value = 7;\\n" > App/generated.c\n');
        write(path.join(f103, 'tools/fail.sh'), '#!/bin/sh\necho "generator broke" >&2\nexit 3\n');
        write(path.join(f103, 'tools/slow.sh'), '#!/bin/sh\nsleep 30 & echo $! > grandchild.pid\nsleep 30\n');
        await assert.rejects(options(f103, { hooks: { preBuild: [{ name: 'bad', run: [] }] } }), { code: 'badManifest' });
        for (const badRun of [['tools\\gen.bat'], ['sh', ''], ['sh', '[a'], ['sh', 'b]'], ['[a/../../outside]'], ['x[/../../y']]) {
            await assert.rejects(options(f103, { hooks: { preBuild: [{ name: 'bad', run: badRun }] } }), { code: 'badManifest' }, JSON.stringify(badRun));
        }
        // `cmake -P` on `nodu.cmake` enforces the same path, bracket, empty-arg and backslash rules.
        const cmakeScriptDir = path.join(root, 'cmake-script-check');
        fs.mkdirSync(cmakeScriptDir, { recursive: true });
        for (const badRun of [['[a/../../outside]'], ['x[/../../y'], ['tools\\gen.bat'], ['sh', ''], ['sh', '[a', 'b]']]) {
            writeJson(path.join(cmakeScriptDir, 'nodu.json'), { build: { hooks: { preBuild: [{ name: 'bad', run: badRun }] } } });
            const res = spawnSync(path.join(toolkit, 'cmake/bin/cmake' + exe), [
                `-DNODU_PROJECT_DIR=${cmakeScriptDir}`, `-DNODU_BUILD_DIR=${cmakeScriptDir}/build/debug`, '-DNODU_PRESET=debug',
                '-P', path.join(f103, 'cmake/nodu.cmake'),
            ], { env: outsideEnv(), encoding: 'utf8' });
            assert.notEqual(res.status, 0, `cmake -P must reject ${JSON.stringify(badRun)}`);
        }
        const badIncludeCopy = path.join(root, 'bad-include-copy');
        fs.cpSync(f103, badIncludeCopy, { recursive: true, filter: source => !/[\\/]build$/.test(source) });
        for (const badDir of ['[a/../../outside]', 'x[/../../y']) {
            const m = readJson(path.join(badIncludeCopy, 'nodu.json'));
            m.build.includeDirs = [badDir];
            writeJson(path.join(badIncludeCopy, 'nodu.json'), m);
            const res = outsideCmake(badIncludeCopy, ['--preset', 'debug']);
            assert.notEqual(res.status, 0, `cmake --preset must reject includeDir ${badDir}`);
        }
        await options(f103, { hooks: { preBuild: [{ name: 'count', run: ['sh', 'tools/count.sh'], inputs: ['App/*.c'], outputs: ['App/generated.c'] }] } });
        const counter = path.join(f103, 'build/debug/hook-count.txt');
        fs.rmSync(counter, { force: true });
        const before = events.length;
        const result = await buildOk(f103);
        assert.deepEqual(result.hooks.map(h => [h.name, h.ok]), [['count', true]]);
        assert(path.isAbsolute(result.hooks[0].program), `expected absolute program path, got ${result.hooks[0].program}`);
        assert.equal(fs.readFileSync(counter, 'utf8'), 'debug\n');
        const hookEvents = events.slice(before).filter(e => e.event === 'build.hook' && e.data.buildId === result.buildId);
        assert.deepEqual(hookEvents.map(e => e.data.state), ['started', 'done']);
        assert(hookEvents.every(e => e.data.program === result.hooks[0].program));
        assert(commands(f103).some(c => c.file.endsWith('App/generated.c')), 'hook output compiled');
        assert.equal(result.stale, false, 'inputs are taken after hooks ran');
        cmakeOk(f103, ['--build', '--preset', 'debug']);
        assert.equal(fs.readFileSync(counter, 'utf8'), 'debug\ndebug\n');

        await options(f103, { hooks: { preBuild: [{ name: 'gen', run: ['sh', 'tools/fail.sh'] }, { name: 'count', run: ['sh', 'tools/count.sh'] }] } });
        const failed = await build(f103);
        assert.equal(failed.ok, false);
        assert.equal(failed.phase, 'hook');
        assert.equal(failed.code, 'hookFailed');
        assert.deepEqual(failed.hooks.map(h => [h.name, h.ok]), [['gen', false]]);
        assert.equal(failed.diagnostics[0].explanation.rule, 'hook-failed');
        assert.match(failed.output, /generator broke/);
        assert.equal(fs.readFileSync(counter, 'utf8'), 'debug\ndebug\n', 'later hooks and the build did not run');
        assert.equal((await call('openProject', { path: f103 })).currentBuild, null);

        fs.rmSync(path.join(f103, 'grandchild.pid'), { force: true });
        await options(f103, { hooks: [{ name: 'slow', run: ['sh', 'tools/slow.sh'], timeoutSec: 1 }] });
        const started = Date.now();
        const slow = await build(f103);
        assert.equal(slow.code, 'hookTimeout');
        assert.equal(slow.diagnostics[0].explanation.rule, 'hook-timeout');
        assert(Date.now() - started < 15000);
        const grandchildPid = Number(fs.readFileSync(path.join(f103, 'grandchild.pid'), 'utf8').trim());
        assert(Number.isInteger(grandchildPid) && grandchildPid > 0);
        const waitReap = Date.now() + 2000;
        for (;;) {
            try {
                process.kill(grandchildPid, 0);
                if (Date.now() >= waitReap) assert.fail(`grandchild ${grandchildPid} still alive after hook timeout`);
                await new Promise(r => setTimeout(r, 20));
            } catch (err) {
                assert.equal(err.code, 'ESRCH');
                break;
            }
        }
        fs.rmSync(path.join(f103, 'grandchild.pid'), { force: true });

        // `hostPath` selects bare hook programs from the caller's PATH and reports the resolved absolute path.
        const binA = path.join(root, 'host-bin-a'), binB = path.join(root, 'host-bin-b');
        write(path.join(binA, 'nodu-pick-tool'), '#!/bin/sh\necho alpha > "$NODU_BUILD_DIR/picked.txt"\n', 0o755);
        write(path.join(binB, 'nodu-pick-tool'), '#!/bin/sh\necho beta > "$NODU_BUILD_DIR/picked.txt"\n', 0o755);
        await options(f103, { hooks: [{ name: 'pick', run: ['nodu-pick-tool'] }] });
        for (const [dir, expected] of [[binA, 'alpha'], [binB, 'beta']]) {
            const picked = await call('configure', { path: f103, prepare: true, hostPath: `${dir}${path.delimiter}/bin` });
            assert.equal(picked.ok, true, JSON.stringify(picked));
            assert.equal(picked.hooks[0].program, path.join(dir, 'nodu-pick-tool'));
            assert.equal(fs.readFileSync(path.join(f103, 'build/debug/picked.txt'), 'utf8').trim(), expected);
        }
        // A copied, untrusted project never runs its hooks.
        const stranger = path.join(root, 'untrusted-copy');
        fs.cpSync(f103, stranger, { recursive: true, filter: source => !/[\\/](build|\.nodu)$/.test(source) });
        writeJson(path.join(stranger, 'nodu.json'), { ...readJson(path.join(stranger, 'nodu.json')), build: { ...readJson(path.join(stranger, 'nodu.json')).build,
            hooks: { preBuild: [{ name: 'marker', run: ['sh', '-c', 'touch hook-ran'] }] } } });
        await assert.rejects(build(stranger), { code: 'untrusted' });
        await assert.rejects(call('configure', { path: stranger, prepare: true }), { code: 'untrusted' });
        assert(!fs.existsSync(path.join(stranger, 'hook-ran')));

        // Keil gate order: configure {prepare, clean} cleans first, then runs hooks and fonts;
        // build {clean, prepared, expectedInputDigest} ignores `clean` so build-dir hook outputs and fonts survive.
        write(path.join(f103, 'tools/gen.sh'), '#!/bin/sh\necho prepared >> "$NODU_BUILD_DIR/hook-count.txt"\necho marker > "$NODU_BUILD_DIR/gen.marker"\nprintf "int prepared_value = 3;\\n" > App/prepared_gen.c\n');
        write(path.join(f103, 'App/chinese_ui.c'), 'const char *nodu_ui_label(void) { return "温度"; }\n');
        fs.rmSync(path.join(f103, 'App/prepared_gen.c'), { force: true });
        fs.rmSync(path.join(f103, 'App/oled_font12.c'), { force: true });
        fs.rmSync(path.join(f103, 'App/oled_font12.h'), { force: true });
        write(path.join(f103, 'build/debug/stale-before-clean.txt'), 'old\n');
        await options(f103, {
            hooks: [{ name: 'gen', run: ['sh', 'tools/gen.sh'], outputs: ['App/prepared_gen.c'] }],
            fonts: [{ name: 'font12', font: 'builtin:12', scan: ['App/chinese_ui.c'], output: 'App/oled_font12.c', symbol: 'g_font12' }],
        });
        fs.rmSync(counter, { force: true });
        const configured = await call('configure', { path: f103, prepare: true, clean: true });
        assert.equal(configured.ok, true, JSON.stringify(configured));
        assert(!fs.existsSync(path.join(f103, 'build/debug/stale-before-clean.txt')), 'clean wiped pre-existing build files before prepare');
        assert.equal(fs.readFileSync(path.join(f103, 'build/debug/gen.marker'), 'utf8'), 'marker\n');
        assert(fs.existsSync(path.join(f103, 'App/oled_font12.c')), 'font generated during prepare');
        assert.deepEqual(configured.hooks.map(h => [h.name, h.ok]), [['gen', true]]);
        assert(commands(f103).some(c => c.file.endsWith('App/prepared_gen.c')), 'the new hook output is in this configure\'s compile_commands.json');
        assert(commands(f103).some(c => c.file.endsWith('App/oled_font12.c')), 'the generated font is in this configure\'s compile_commands.json');
        const gated = await buildOk(f103, { clean: true, prepared: true, expectedInputDigest: configured.inputDigest });
        assert.deepEqual([gated.hooks, gated.prepared], [[], true]);
        assert.equal(fs.readFileSync(path.join(f103, 'build/debug/gen.marker'), 'utf8'), 'marker\n', 'build{clean,prepared} preserved hook output in build dir');
        assert(fs.existsSync(path.join(f103, 'App/oled_font12.c')), 'font output preserved');
        assert.equal(fs.readFileSync(counter, 'utf8'), 'prepared\n', 'one hook run for configure and build together');
        assert.equal((await call('openProject', { path: f103 })).currentBuild.inputDigest, configured.inputDigest);
        const unpinned = await buildOk(f103, { prepared: true });
        assert.deepEqual([unpinned.hooks.map(h => h.name), unpinned.prepared], [['gen'], false], 'prepared without a pinned digest is ignored');
        assert.equal(fs.readFileSync(counter, 'utf8'), 'prepared\nprepared\n');
        await options(f103, { hooks: [{ name: 'gen', run: ['sh', 'tools/fail.sh'] }], fonts: null });
        const stopped = await call('configure', { path: f103, prepare: true });
        assert.deepEqual([stopped.ok, stopped.phase, stopped.code, stopped.diagnostics[0].explanation.rule], [false, 'hook', 'hookFailed', 'hook-failed']);
        for (const generated of ['App/prepared_gen.c', 'App/chinese_ui.c', 'App/oled_font12.c', 'App/oled_font12.h']) {
            fs.rmSync(path.join(f103, generated), { force: true });
        }

        await options(f103, { hooks: null });
        assert.equal(readJson(path.join(f103, 'nodu.json')).build.hooks, undefined);
        await buildOk(f103);
    });

    await t.test('size-debug builds with -Os -g3 in build/size-debug and sizes add up', async () => {
        await call('setProjectOption', { path: f103, key: 'preset', value: 'size-debug' });
        const result = await buildOk(f103, { size: true });
        const list = commands(f103, 'size-debug');
        assert(list.every(c => / -Os /.test(c.command) && / -g3( |$)/.test(c.command)), 'every unit, HAL and libraries included, uses -Os');
        assert(fs.existsSync(path.join(f103, 'build/size-debug/firmware.elf')));
        assert(result.size.topSymbols.length > 0 && result.size.topSymbols.length <= 5);
        assert.equal(result.size.flash.used, result.capacity.FLASH.used);
        cmakeOk(f103, ['--preset', 'size-debug']);
        cmakeOk(f103, ['--build', '--preset', 'size-debug']);
        await call('setProjectOption', { path: f103, key: 'preset', value: 'debug' });
        const debug = await buildOk(f103);
        const report = await call('sizeReport', { path: f103, top: 50 });
        assert.equal(report.flash.used, debug.capacity.FLASH.used);
        assert.equal(report.ram.used, debug.capacity.RAM.used);
        const sum = (items, key) => items.reduce((total, item) => total + item[key], 0);
        assert.equal(sum(report.libraries, 'flash'), report.accounted.flash);
        assert.equal(sum(report.libraries, 'ram'), report.accounted.ram);
        assert.equal(report.accounted.flash + report.padding.flash, report.flash.used, 'only alignment between output sections is unattributed');
        assert(report.padding.flash < 64, `padding ${report.padding.flash}`);
        assert.equal(report.accounted.ram + report.padding.ram, report.ram.used);
        const data = report.sections.find(s => s.name === '.data');
        assert.deepEqual([data.flash, data.ram, data.loadRegion], [data.bytes, data.bytes, 'FLASH']);
        assert(report.topSymbols.every(s => s.file && s.section), JSON.stringify(report.topSymbols.slice(0, 3)));
        assert(report.topFiles.some(f => f.file === 'Core/Src/main.c'));
        assert(report.libraries.some(l => l.kind === 'hal') && report.libraries.some(l => l.kind === 'project'));
        // Default `sizeReport` validates `current-build.json` bundle format just like explicit `bundle`.
        const currentBuildFile = path.join(f103, '.nodu/current-build.json');
        const savedCurrent = fs.readFileSync(currentBuildFile);
        writeJson(currentBuildFile, { ...JSON.parse(savedCurrent), bundle: '../escape' });
        await assert.rejects(call('sizeReport', { path: f103 }), { code: 'badRequest' });
        fs.writeFileSync(currentBuildFile, savedCurrent);
    });

    await t.test('flash.reserveTailKiB is enforced by the linker, the artifact store and downloads', async () => {
        assert(!commands(f103).some(c => c.command.includes('NODU_FLASH_RESERVE')), 'no reserve macros without a reserve');
        await options(f103, { reserveTailKiB: 1 });
        write(path.join(f103, 'App/reserve_check.c'), reserveCheck('app_reserve', '0x0800FC00u', '1024u'));
        write(path.join(f103, 'ThirdParty/MQTTPacket/src/reserve_lib.c'), reserveCheck('lib_reserve', '0x0800FC00u', '1024u'));
        const status = await call('openProject', { path: f103 });
        assert.deepEqual(status.reserve, { bytes: 1024, start: 0x0800fc00, startHex: '0x0800fc00' });
        const fits = await buildOk(f103);
        assert.deepEqual([fits.capacity.FLASH.total, fits.capacity.FLASH.reserved, fits.capacity.FLASH.size], [65536, 1024, 64512]);
        assert.equal(fits.capacity.FLASH.percent, Math.round(fits.capacity.FLASH.used * 10000 / 64512) / 100);
        assert.equal(symbol(path.join(f103, 'build/debug/firmware.elf'), '__nodu_reserve_start'), 0x0800fc00);
        assert.equal(fits.artifact.reserve.start, 0x0800fc00);
        assert.equal(fits.artifact.erase.reserved, 1024);
        for (const unit of ['App/reserve_check.c', 'ThirdParty/MQTTPacket/src/reserve_lib.c', 'Core/Src/main.c']) {
            const entry = commands(f103).find(c => c.file.endsWith(unit));
            assert.match(entry.command, /-DNODU_FLASH_RESERVE_START=0x0800FC00u/, unit);
            assert.match(entry.command, /-DNODU_FLASH_RESERVE_SIZE=1024u/, unit);
        }
        const used = fits.capacity.FLASH.used;

        write(path.join(f103, 'App/big.c'), filler('big_table', 64512 - used + 300));
        const linked = await build(f103);
        assert.equal(linked.ok, false);
        assert.equal(linked.phase, 'build');
        const reserved = linked.diagnostics.find(d => d.explanation?.rule === 'flash-reserved');
        assert(reserved, JSON.stringify(linked.diagnostics));
        assert.match(reserved.explanation.title, /1 KB/);
        fs.rmSync(path.join(f103, 'App/big.c'));

        // Content placed after .data passes the link-time assertion; the artifact store still refuses it.
        const script = path.join(f103, 'Linker/STM32F103C8Tx_FLASH.ld');
        const original = fs.readFileSync(script, 'utf8');
        fs.writeFileSync(script, original.replace('  .bss (NOLOAD)', '  .tail : { KEEP(*(.nodu_tail)) } > FLASH\n  .bss (NOLOAD)'));
        write(path.join(f103, 'App/tail.c'), filler('tail_blob', 64512 - used + 300, '.nodu_tail'));
        await assert.rejects(build(f103), { code: 'flashReserved' });
        assert.equal((await call('openProject', { path: f103 })).currentBuild, null);
        fs.writeFileSync(script, original);
        fs.rmSync(path.join(f103, 'App/tail.c'));
        // A FLASH length written as an expression cannot give the macros a trustworthy value; editing the script reconfigures.
        assert.match(original, /LENGTH = 64K\n/);
        const checks = ['App/reserve_check.c', 'ThirdParty/MQTTPacket/src/reserve_lib.c'].map(file => [path.join(f103, file), fs.readFileSync(path.join(f103, file))]);
        for (const [file] of checks) fs.rmSync(file);
        fs.writeFileSync(script, original.replace('LENGTH = 64K\n', 'LENGTH = 63K + 1K\n'));
        const region = await build(f103);
        assert.equal(region.ok, false);
        assert(region.diagnostics.some(d => d.source === 'cmake' && /LENGTH/.test(d.message)), JSON.stringify(region.diagnostics));
        fs.writeFileSync(script, original);
        for (const [file, data] of checks) fs.writeFileSync(file, data);
        await buildOk(f103);

        // At 80 % of the usable Flash the build result names the largest symbols and files.
        write(path.join(f103, 'App/big.c'), filler('big_table', Math.ceil(64512 * 0.85) - used));
        const crowded = await buildOk(f103);
        assert(crowded.capacity.FLASH.percent >= 80 && crowded.capacity.FLASH.percent < 100, JSON.stringify(crowded.capacity));
        assert.equal(crowded.size.topSymbols[0].name, 'big_table');
        assert.equal(crowded.size.topFiles[0].file, 'App/big.c');
        assert.equal(crowded.size.flash.reserved, 1024);
        fs.rmSync(path.join(f103, 'App/big.c'));
        assert.equal((await buildOk(f103)).size, undefined);

        // The bridge download refuses an image that reaches the tail before any probe access.
        const image = Buffer.alloc(65536, 0xff);
        image.writeUInt32LE(0x20005000, 0); image.writeUInt32LE(0x08000101, 4);
        const journal = await call('flashImage', { method: 'stlink', probe: 'usb:9-9', operationId: 'a'.repeat(32), uid: 'b'.repeat(24),
            sha256: sha256(image), data: image.toString('base64'), projectPath: f103 });
        assert.equal(journal.state, 'failed');
        assert.equal(journal.error.code, 'flashReserved');
        assert.equal(journal.reserveChecked, true);
        // Unopenable projectPath and invalid reserveTailKiB fail closed; missing projectPath marks reserveChecked: false.
        await assert.rejects(call('flashImage', { method: 'stlink', probe: 'invalid!probe', operationId: 'b'.repeat(32), uid: 'b'.repeat(24),
            sha256: sha256(image), data: image.toString('base64'), projectPath: path.join(root, 'no-such-project') }), { code: 'notProject' });
        const badReserveDir = path.join(root, 'bad-reserve-proj');
        fs.mkdirSync(badReserveDir, { recursive: true });
        writeJson(path.join(badReserveDir, 'nodu.json'), { kind: 'stm32-hal', target: { mcu: 'STM32F103C8Tx', board: 'future-board@99' }, flash: { reserveTailKiB: '1' } });
        await assert.rejects(call('flashImage', { method: 'stlink', probe: 'invalid!probe', operationId: 'c'.repeat(32), uid: 'b'.repeat(24),
            sha256: sha256(image), data: image.toString('base64'), projectPath: badReserveDir }), { code: 'badManifest' });
        const unchecked = await call('flashImage', { method: 'stlink', probe: 'invalid!probe', operationId: 'd'.repeat(32), uid: 'b'.repeat(24),
            sha256: sha256(image), data: image.toString('base64') });
        assert.equal(unchecked.reserveChecked, false);
        await options(f103, { reserveTailKiB: 64 }).then(() => assert.fail('64 KiB leaves no program space'), error => assert.equal(error.code, 'badManifest'));
    });

    await t.test('F407 reserves whole tail sectors only', async () => {
        const f407 = await create('model-f407', 'chip-f407zg');
        const error = await options(f407, { reserveTailKiB: 1 }).catch(e => e);
        assert.equal(error.code, 'badManifest');
        assert.match(error.message, /128、256/);
        const plain = await buildOk(f407);
        assert.equal(plain.warnings, 0, JSON.stringify(plain.diagnostics));
        assert.match(fs.readFileSync(path.join(f407, 'Core/Src/stm32f4xx_it.c'), 'utf8'), /HAL_RCC_NMI_IRQHandler\(\);/);
        await options(f407, { reserveTailKiB: 128 });
        write(path.join(f407, 'App/reserve_check.c'), reserveCheck('app_reserve', '0x080E0000u', '131072u'));
        const result = await buildOk(f407);
        assert.equal(result.warnings, 0, JSON.stringify(result.diagnostics));
        const check = commands(f407).find(c => c.file.endsWith('App/reserve_check.c')).command;
        assert.match(check, /-DNODU_FLASH_RESERVE_START=0x080E0000u/);
        assert.match(check, /-DNODU_FLASH_RESERVE_SIZE=131072u/);
        assert.deepEqual([result.capacity.FLASH.reserved, result.capacity.FLASH.size], [131072, 1048576 - 131072]);
        assert.equal(symbol(path.join(f407, 'build/debug/firmware.elf'), '__nodu_reserve_start'), 0x080e0000);
        assert.equal(result.artifact.reserve.startHex, '0x080e0000');
        assert.match(result.artifact.erase.reservedLabel, /128 KB/);
    });

    await t.test('old projects keep building and upgrade without overwriting edited files', async () => {
        const legacy = await create('legacy-f103', 'chip-f103c8');
        const old = { 'cmake/nodu.cmake': 'nodu.v1.cmake', 'cmake/arm-gcc.cmake': 'arm-gcc.v1.cmake', 'CMakePresets.json': 'CMakePresets.v1.json' };
        const lock = readJson(path.join(legacy, 'nodu.lock.json'));
        for (const [file, fixture] of Object.entries(old)) {
            const text = fs.readFileSync(path.join(fixtures, fixture));
            fs.writeFileSync(path.join(legacy, file), text);
            lock.template.files[file] = sha256(text);
        }
        delete lock.template.buildFiles;
        writeJson(path.join(legacy, 'nodu.lock.json'), lock);
        const manifest = readJson(path.join(legacy, 'nodu.json'));
        manifest.schema = 1; delete manifest.build.libraries;
        writeJson(path.join(legacy, 'nodu.json'), manifest);

        const status = await call('openProject', { path: legacy });
        assert.deepEqual(status.buildFiles, { version: 1, latest: 2, upgradable: true, modified: [], outdated: [] });
        await buildOk(legacy);
        // Observation and font settings do not depend on the build files.
        const debug = { watch: ['g_cs', 'g_scale.raw'], framebuffers: [
            { name: 'oled', symbol: 'g_fb', width: 128, height: 64, format: 'ssd1306' },
            { name: 'gram', symbol: 'OLED_GRAM', width: 128, height: 64, format: 'ssd1306-col' },
        ],
            fonts: [{ name: 'font12', font: 'builtin:12', scan: ['App/*.c'], extra: '℃', output: 'App/oled_font12.c', symbol: 'g_font12' }] };
        const saved = await options(legacy, debug);
        assert.deepEqual([saved.manifest.debug.watch, saved.manifest.debug.framebuffers, saved.manifest.fonts], [debug.watch, debug.framebuffers, debug.fonts]);
        await assert.rejects(options(legacy, { framebuffers: [{ ...debug.framebuffers[0], format: 'bmp' }] }), { code: 'badManifest' });
        await assert.rejects(options(legacy, { fonts: [{ ...debug.fonts[0], output: '../escape.c' }] }), { code: 'badManifest' });
        const cleared = await options(legacy, { watch: null, framebuffers: null, fonts: null });
        assert.deepEqual([cleared.manifest.debug, cleared.manifest.fonts], [{}, undefined]);
        writeJson(path.join(legacy, 'nodu.json'), manifest);
        const v1bin = fs.readFileSync(path.join(legacy, 'build/debug/firmware.bin'));
        await assert.rejects(options(legacy, { reserveTailKiB: 1 }), { code: 'buildFilesOutdated' });
        await assert.rejects(call('setProjectOption', { path: legacy, key: 'preset', value: 'size-debug' }), { code: 'buildFilesOutdated' });
        writeJson(path.join(legacy, 'nodu.json'), { ...manifest, build: { ...manifest.build, includeDirs: ['Config'] } });
        await assert.rejects(build(legacy), error => error.code === 'buildFilesOutdated' && /升级构建文件/.test(error.message));
        writeJson(path.join(legacy, 'nodu.json'), manifest);

        const edited = fs.readFileSync(path.join(legacy, 'cmake/arm-gcc.cmake'), 'utf8') + '# 学生自己加的注释\n';
        fs.writeFileSync(path.join(legacy, 'cmake/arm-gcc.cmake'), edited);
        const before = Object.fromEntries(Object.keys(old).map(file => [file, fs.readFileSync(path.join(legacy, file))]));
        const preview = await call('upgradeProject', { path: legacy, apply: false });
        assert.deepEqual([preview.from, preview.to, preview.applied, preview.notes], [1, 2, false, []]);
        assert.deepEqual(preview.files.map(f => [f.path, f.action]), [['cmake/nodu.cmake', 'replace'], ['cmake/arm-gcc.cmake', 'keepModified'], ['CMakePresets.json', 'replace']]);
        assert.equal(preview.files[1].proposal, '.nodu/upgrade/cmake/arm-gcc.cmake');
        for (const [file, data] of Object.entries(before)) assert.deepEqual(fs.readFileSync(path.join(legacy, file)), data, `preview wrote ${file}`);
        assert(!fs.existsSync(path.join(legacy, '.nodu/upgrade')));

        const applied = await call('upgradeProject', { path: legacy, apply: true });
        assert.equal(applied.applied, true);
        const template = file => fs.readFileSync(path.join(resources, 'templates/common', file));
        assert.deepEqual(fs.readFileSync(path.join(legacy, 'cmake/nodu.cmake')), template('cmake/nodu.cmake'));
        assert.deepEqual(fs.readFileSync(path.join(legacy, 'CMakePresets.json')), template('CMakePresets.json'));
        assert.equal(fs.readFileSync(path.join(legacy, 'cmake/arm-gcc.cmake'), 'utf8'), edited);
        assert.deepEqual(fs.readFileSync(path.join(legacy, '.nodu/upgrade/cmake/arm-gcc.cmake')), template('cmake/arm-gcc.cmake'));
        const upgradedLock = readJson(path.join(legacy, 'nodu.lock.json'));
        assert.equal(upgradedLock.template.files['cmake/nodu.cmake'], sha256(template('cmake/nodu.cmake')));
        assert.equal(upgradedLock.template.files['cmake/arm-gcc.cmake'], lock.template.files['cmake/arm-gcc.cmake']);
        assert.equal(readJson(path.join(legacy, 'nodu.json')).schema, 2);
        const after = await call('openProject', { path: legacy });
        assert.deepEqual([after.buildFiles.version, after.buildFiles.upgradable, after.buildFiles.modified], [2, false, ['cmake/arm-gcc.cmake']]);
        await buildOk(legacy);
        assert.deepEqual(fs.readFileSync(path.join(legacy, 'build/debug/firmware.bin')), v1bin, 'same sources give the same program after the upgrade');
        await options(legacy, { reserveTailKiB: 1 });
        assert.equal((await buildOk(legacy)).capacity.FLASH.reserved, 1024);

        // Untrusted copies cannot call `upgradeProject`; edited CMakePresets.json explains manual merge for size-debug.
        const untrustedUpgrade = path.join(root, 'untrusted-legacy');
        fs.cpSync(legacy, untrustedUpgrade, { recursive: true, filter: source => !/[\\/](build|\.nodu)$/.test(source) });
        await assert.rejects(call('upgradeProject', { path: untrustedUpgrade, apply: false }), { code: 'untrusted' });

        const editedPresets = await create('edited-presets-f103', 'chip-f103c8');
        fs.writeFileSync(path.join(editedPresets, 'cmake/nodu.cmake'), fs.readFileSync(path.join(fixtures, 'nodu.v1.cmake')));
        fs.writeFileSync(path.join(editedPresets, 'CMakePresets.json'), fs.readFileSync(path.join(fixtures, 'CMakePresets.v1.json'), 'utf8') + '\n');
        // Make CMakePresets.json user-modified so upgrade writes `.nodu/upgrade/CMakePresets.json`.
        const customPresets = readJson(path.join(editedPresets, 'CMakePresets.json'));
        customPresets.configurePresets[0].displayName = 'Custom Debug';
        writeJson(path.join(editedPresets, 'CMakePresets.json'), customPresets);
        const up = await call('upgradeProject', { path: editedPresets, apply: true });
        assert.equal(up.to, 2);
        assert(fs.existsSync(path.join(editedPresets, '.nodu/upgrade/CMakePresets.json')));
        await assert.rejects(
            call('setProjectOption', { path: editedPresets, key: 'preset', value: 'size-debug' }),
            err => err.code === 'buildFilesOutdated' && err.message.includes('已是版本 2，需要手动合并 .nodu/upgrade/CMakePresets.json'),
        );
    });

    await t.test('upgrading the oldest templates explains the C standard change', async () => {
        const oldest = await create('oldest-f103', 'chip-f103c8');
        const text = fs.readFileSync(path.join(fixtures, 'nodu.c11.cmake'));
        fs.writeFileSync(path.join(oldest, 'cmake/nodu.cmake'), text);
        const preview = await call('upgradeProject', { path: oldest, apply: false });
        assert.deepEqual(preview.files.map(f => f.action), ['replace', 'current', 'current']);
        assert.equal(preview.notes.length, 1);
        assert.match(preview.notes[0], /C99/);
        const applied = await call('upgradeProject', { path: oldest, apply: true });
        assert.deepEqual(applied.notes, preview.notes);
        await buildOk(oldest);
    });

    await t.test('linked 72 MHz projects stay recognizable; external projects are not upgraded', async () => {
        const linked = await create('linked-f103', 'dacir-f103-72mhz@1');
        const manifest = readJson(path.join(linked, 'nodu.json'));
        manifest.build.adapter = 'nodu-hal-f103-72mhz-v1'; manifest.build.clockHz = 72000000;
        writeJson(path.join(linked, 'nodu.json'), manifest);
        const preview = await call('upgradeProject', { path: linked, apply: false });
        assert(preview.files.every(f => f.action === 'current'));
        const hal72 = readJson(path.join(desktop, 'scope-extension/resources/embedded-core/profiles.json')).hal72;
        for (const [file, expected] of Object.entries(hal72)) {
            assert((Array.isArray(expected) ? expected : [expected]).includes(sha256(fs.readFileSync(path.join(linked, file)))), `profiles.json hal72 lacks the new ${file}`);
        }
        manifest.build.external = true; delete manifest.build.adapter;
        writeJson(path.join(linked, 'nodu.json'), manifest);
        await assert.rejects(call('upgradeProject', { path: linked, apply: true }), { code: 'upgradeConflict' });
        assert.equal((await call('openProject', { path: linked })).buildFiles.upgradable, false);
    });

    await t.test('upgrade hardening, snapshot append-only digests and server hostPath', async () => {
        // Symlinks outside the project are refused; concurrent manifest edits are preserved; `to` reflects actual version.
        if (unix) {
            const extDir = path.join(root, 'outside-symlink-target');
            fs.mkdirSync(extDir, { recursive: true });
            const symProj = await create('symlink-f103', 'chip-f103c8');
            fs.rmSync(path.join(symProj, '.nodu'), { recursive: true, force: true });
            fs.symlinkSync(extDir, path.join(symProj, '.nodu'));
            fs.writeFileSync(path.join(symProj, 'cmake/nodu.cmake'), '# student modified v1\n');
            await assert.rejects(call('upgradeProject', { path: symProj, apply: true }), { code: 'upgradeConflict' });
            assert(!fs.existsSync(path.join(extDir, 'upgrade')));
        }
        const editedV1 = await create('edited-v1-f103', 'chip-f103c8');
        fs.writeFileSync(path.join(editedV1, 'cmake/nodu.cmake'), '# student modified v1\n');
        const editedManifest = readJson(path.join(editedV1, 'nodu.json'));
        editedManifest.schema = 1;
        editedManifest.extraCustomField = 'preserved';
        writeJson(path.join(editedV1, 'nodu.json'), editedManifest);
        const keptV1 = await call('upgradeProject', { path: editedV1, apply: true });
        assert.equal(keptV1.to, 1);
        assert.equal(readJson(path.join(editedV1, 'nodu.json')).schema, 1);
        fs.writeFileSync(path.join(editedV1, 'cmake/nodu.cmake'), fs.readFileSync(path.join(fixtures, 'nodu.v1.cmake')));
        const bumped = await call('upgradeProject', { path: editedV1, apply: true });
        assert.equal(bumped.to, 2);
        assert.equal(readJson(path.join(editedV1, 'nodu.json')).schema, 2);
        assert.equal(readJson(path.join(editedV1, 'nodu.json')).extraCustomField, 'preserved');

        // Snapshot append-only check (skipped when git or the snapshot ref is unavailable).
        const repoRoot = path.resolve(desktop, '..');
        const snapRef = 'refs/nodu/snapshots/2026-12-06-pre-field-feedback';
        const snapProfilesRun = spawnSync('git', ['show', `${snapRef}:desktop/scope-extension/resources/embedded-core/profiles.json`], { cwd: repoRoot, encoding: 'utf8' });
        if (snapProfilesRun.status === 0) {
            const snapProfiles = JSON.parse(snapProfilesRun.stdout);
            const curProfiles = readJson(path.join(desktop, 'scope-extension/resources/embedded-core/profiles.json'));
            const curTemplates = readJson(path.join(resources, 'templates/templates.json'));
            const list = v => Array.isArray(v) ? v : (typeof v === 'string' ? [v] : []);
            for (const [file, snapVal] of Object.entries(snapProfiles.hal72)) {
                const curList = list(curProfiles.hal72[file]);
                for (const d of list(snapVal)) assert(curList.includes(d), `profiles.json hal72[${file}] lost ${d}`);
            }
            for (const file of ['cmake/nodu.cmake', 'cmake/arm-gcc.cmake', 'CMakePresets.json']) {
                const v2List = list(curTemplates.buildFiles.files[file]['2']);
                const halList = list(curProfiles.hal72[file]);
                for (const d of v2List) assert(halList.includes(d), `profiles.json hal72[${file}] lacks v2 digest ${d}`);
            }
        }

        // `NoduEmbeddedServer` attaches `hostPath` (caching `loginShellPath()` once on macOS).
        const serverJs = path.join(desktop, 'scope-extension/lib/node/nodu-embedded-server.js');
        if (fs.existsSync(serverJs)) {
            const vm = require('node:vm');
            const { EventEmitter } = require('node:events');
            const { PassThrough, Writable } = require('node:stream');
            let loginCalls = 0;
            const sent = [], modExports = {};
            const fakeProc = { ...process, platform: 'darwin', env: { PATH: '/custom/bin:/usr/bin:/bin' } };
            const libDir = path.dirname(serverJs);
            const sandbox = {
                exports: modExports, process: fakeProc, setTimeout, clearTimeout, __filename: serverJs, __dirname: libDir,
                require(name) {
                    if (name.includes('inversify')) return { injectable: () => target => target };
                    if (name === './cli/install') return { cliShimStatus: async () => ({}), installCliShim: async () => ({}), loginShellPath: () => { loginCalls++; return '/opt/homebrew/bin:/usr/bin:/bin'; } };
                    if (name === 'child_process') return { spawn() {
                        const c = new EventEmitter();
                        c.stdout = new PassThrough(); c.stderr = new PassThrough();
                        c.stdin = new Writable({ write(chunk, _enc, cb) { const req = JSON.parse(chunk.toString()); sent.push(req); c.stdout.write(JSON.stringify({ id: req.id, result: { ok: true, ran: false, diagnostics: [] } }) + '\n'); cb(); } });
                        return c;
                    } };
                    if (['./nodu-build-location', './nodu-monitor-encoding', './nodu-project-generator', './nodu-daxin-project'].includes(name)) return {};
                    return name.startsWith('.') ? require(path.resolve(libDir, name)) : require(name);
                },
            };
            vm.runInNewContext(fs.readFileSync(serverJs, 'utf8'), sandbox);
            const srv = new modExports.NoduEmbeddedServer();
            srv.binary = () => '/unused/sidecar'; srv.extensionDir = () => '/unused';
            srv.toolkitRoot = () => '/unused/toolkit'; srv.dataDir = () => '/unused/data';
            await srv.call('configure', { path: f103 });
            fakeProc.env.PATH = '/usr/bin:/bin';
            await srv.call('configure', { path: f103 });
            assert.equal(loginCalls, 1, 'loginShellPath() is cached after first call');
            assert.equal(sent[0].args.hostPath, '/custom/bin:/opt/homebrew/bin:/usr/bin:/bin');
            assert.equal(sent[1].args.hostPath, '/opt/homebrew/bin:/usr/bin:/bin');
            await srv.onStop();
        }
    });
});
