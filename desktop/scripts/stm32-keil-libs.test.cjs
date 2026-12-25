// SPDX-License-Identifier: MIT
// Real CMake/GCC compile database -> Keil library groups. Never opens a probe or flashes hardware.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawn } = require('node:child_process');
const readline = require('node:readline');
const { DOMParser } = require('@xmldom/xmldom');
const desktop = path.resolve(__dirname, '..');
const resources = path.join(desktop, 'scope-extension/resources/stm32');
const toolkit = process.env.NODU_STM32_TOOLKIT_DEV || process.env.NODU_STM32_TOOLKIT;
const binary = process.env.NODU_EMBEDDED_BIN || path.join(desktop, 'native/target/debug/nodu-embedded');
const template = path.join(resources, 'templates/common/cmake/nodu.cmake');

function skipReason() {
    if (!toolkit || !fs.existsSync(path.join(toolkit, 'toolkit.json'))) return '设置 NODU_STM32_TOOLKIT_DEV 指向 STM32 工具包后运行';
    if (!/^\s*set\(NODU_BUILD_FILES\s+2\)/m.test(fs.readFileSync(template, 'utf8'))) return 'cmake/nodu.cmake 尚无 set(NODU_BUILD_FILES 2)，库构建未落地';
    if (!fs.existsSync(binary)) return `找不到侧车 ${binary}；先构建 nodu-embedded 或设置 NODU_EMBEDDED_BIN`;
    return undefined;
}
const reason = skipReason();
if (reason) console.log(`# stm32-keil-libs 跳过：${reason}`);

const kids = (node, tag) => Array.from(node.childNodes).filter(n => n.nodeType === 1 && n.nodeName === tag);
const at = (node, p) => p.split('/').reduce((n, tag) => n && kids(n, tag)[0], node);
function targets(file) {
    const doc = new DOMParser().parseFromString(fs.readFileSync(file, 'utf8'), 'text/xml');
    const cads = node => node && { optim: at(node, 'Optim').textContent, oTime: at(node, 'oTime').textContent, wLevel: at(node, 'wLevel').textContent,
        misc: at(node, 'VariousControls/MiscControls').textContent, defines: at(node, 'VariousControls/Define').textContent, includes: at(node, 'VariousControls/IncludePath').textContent };
    return kids(at(doc.documentElement, 'Targets'), 'Target').map(t => ({ cads: cads(at(t, 'TargetOption/TargetArmAds/Cads')),
        groups: kids(at(t, 'Groups'), 'Group').map(g => ({ name: at(g, 'GroupName').textContent,
            files: kids(at(g, 'Files'), 'File').map(f => ({ path: at(f, 'FilePath').textContent, cads: cads(at(f, 'FileOption/FileArmAds/Cads')) })) })) }));
}
function tokens(entry) {
    if (entry.arguments) return entry.arguments;
    return (entry.command.match(/"(?:\\"|[^"])*"|'[^']*'|\S+/g) || []).map(t => t.replace(/^"|"$/g, '').replace(/\\"/g, '"'));
}
/** The compile database expressed the way Keil stores it: MDK-ARM-relative paths, SDK under the bundled Drivers copy. */
function expected(entry, root, sdk) {
    const keil = value => {
        const full = fs.realpathSync(path.resolve(entry.directory, value)), drivers = path.join(sdk, 'Drivers');
        return (full.startsWith(drivers + path.sep) ? path.join('Drivers', path.relative(drivers, full)) : path.relative(path.join(root, 'MDK-ARM'), full)).replace(/[\\/]/g, '\\');
    };
    const args = tokens(entry), includes = [], defines = [];
    for (let i = 0; i < args.length; i++) {
        if (args[i] === '-I' || args[i] === '-isystem') includes.push(keil(args[++i]));
        else if (args[i].startsWith('-isystem')) includes.push(keil(args[i].slice(8)));
        else if (args[i].startsWith('-I')) includes.push(keil(args[i].slice(2)));
        else if (args[i] === '-D') defines.push(args[++i]);
        else if (args[i].startsWith('-D')) defines.push(args[i].slice(2));
    }
    return { file: keil(entry.file), includes: [...new Set(includes)], defines, args };
}

test('libraries and the Flash reserve configured by the real nodu.cmake produce matching Keil groups, options and scatter', { skip: reason, timeout: 180000 }, async t => {
    const { generateKeil } = require('../scope-extension/lib/node/nodu-keil-project');
    const temp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-keil-libs-real-')));
    const child = spawn(binary, ['--resources', resources, '--toolkit', toolkit, '--data-dir', path.join(temp, 'data')]);
    const pending = new Map(); let sequence = 0;
    const reader = readline.createInterface({ input: child.stdout });
    reader.on('line', line => {
        const m = JSON.parse(line), p = pending.get(m.id); if (!p) return;
        clearTimeout(p.timer); pending.delete(m.id);
        m.error ? p.reject(Object.assign(new Error(m.error), { code: m.code, detail: m.detail })) : p.resolve(m.result);
    });
    t.after(() => { child.kill(); reader.close(); for (const p of pending.values()) clearTimeout(p.timer); fs.rmSync(temp, { recursive: true, force: true }); });
    const call = (method, args = {}) => new Promise((resolve, reject) => {
        const id = ++sequence, timer = setTimeout(() => reject(new Error(`timeout: ${method}`)), 120000);
        pending.set(id, { resolve, reject, timer }); child.stdin.write(JSON.stringify({ id, method, args }) + '\n');
    });
    const created = await call('createProject', { parent: temp, name: 'libs', board: 'chip-f103c8', template: 'uart-hello' });
    const root = created.path, write = (name, text) => { fs.mkdirSync(path.dirname(path.join(root, name)), { recursive: true }); fs.writeFileSync(path.join(root, name), text); };
    write('ThirdParty/Quiet/quiet.h', 'int quiet_value(int unused);\n');
    write('ThirdParty/Quiet/quiet.c', '#include "quiet.h"\nint quiet_value(int unused) { int spare; return 3; }\n');
    write('ThirdParty/HeaderOnly/ring.h', '#define RING_SIZE 8\n');
    write('Lib/Fast/include/fast.h', 'int fast_value(void);\n');
    write('Lib/Fast/src/fast.c', '#include "fast.h"\n#ifndef FAST_LIB\n#error FAST_LIB\n#endif\nint fast_value(void) { return FAST_LIB; }\n');
    write('Lib/Fast/samples/demo.c', '#error samples are excluded\n');
    write('App/use_libs.c', '#include "quiet.h"\n#include "fast.h"\n#include "ring.h"\nint use_libs(void) { return quiet_value(0) + fast_value() + RING_SIZE; }\n');
    const manifestFile = path.join(root, 'nodu.json'), manifest = JSON.parse(fs.readFileSync(manifestFile, 'utf8'));
    manifest.schema = 2;
    manifest.build = { ...manifest.build, libraries: { scan: ['ThirdParty', 'Lib'], items: [{ path: 'Lib/Fast', sources: ['src/*.c'], exclude: ['samples/**'], includeDirs: ['include'], defines: ['FAST_LIB=1'], warnings: 'on', optimize: '2' }] } };
    manifest.flash = { ...manifest.flash, reserveTailKiB: 1 };
    fs.writeFileSync(manifestFile, JSON.stringify(manifest, null, 2) + '\n');

    let config = await call('configure', { path: root, force: true }); assert(config.ok, JSON.stringify(config));
    let project = await call('openProject', { path: root });
    const result = await generateKeil(project, config.compileCommands, resources); assert(result.created);
    const scatter = fs.readFileSync(path.join(root, 'MDK-ARM/STM32F103C8.sct'), 'utf8');
    assert(scatter.includes('LR_IROM1 0x08000000 0x0000FC00 {') && scatter.includes('ER_IROM1 0x08000000 0x0000FC00 {'), scatter);
    assert.equal(JSON.parse(fs.readFileSync(path.join(root, 'MDK-ARM/compatibility.json'), 'utf8')).layout.reserve, 1024);
    const sdk = fs.realpathSync(path.join(toolkit, 'sdk', project.chip.sdk.dir));
    const entries = JSON.parse(fs.readFileSync(config.compileCommands, 'utf8')).filter(e => /\.c$/.test(e.file) && !/syscalls\.c$/.test(e.file)).map(e => expected(e, root, sdk));
    const unit = name => entries.find(e => e.file === name);
    assert(unit('..\\ThirdParty\\Quiet\\quiet.c').args.includes('-w'), 'warnings default to off for libraries');
    assert(!unit('..\\Lib\\Fast\\src\\fast.c').args.includes('-w'));
    assert(!entries.some(e => e.file.includes('samples')));
    const application = entries.filter(e => /^\.\.\\(Core|App|Board)\\/.test(e.file));
    let prefix = application[0].includes.length;
    for (const e of application) { let n = 0; while (n < prefix && e.includes[n] === application[0].includes[n]) n++; prefix = n; }
    for (const target of targets(result.path)) {
        const names = target.groups.map(g => g.name);
        assert.deepEqual(names.slice(names.indexOf('Nodu Application'), names.indexOf('Nodu HAL') + 1), ['Nodu Application', 'Lib Fast', 'Lib Quiet', 'Nodu HAL']);
        assert.deepEqual(target.groups.find(g => g.name === 'Lib Fast').files.map(f => f.path), ['..\\Lib\\Fast\\src\\fast.c']);
        assert(!names.some(n => n.includes('HeaderOnly')));
        assert.equal(target.cads.includes, application[0].includes.slice(0, prefix).join(';'));
        for (const dir of ['..\\Lib\\Fast\\include', '..\\ThirdParty\\HeaderOnly', '..\\ThirdParty\\Quiet']) assert(target.cads.includes.split(';').includes(dir), dir);
        assert(!target.cads.defines.includes('FAST_LIB'));
        for (const e of entries) {
            const file = target.groups.flatMap(g => g.files).find(f => f.path === e.file);
            assert(file, e.file);
            assert.equal(file.cads.includes, e.includes.join(';'), e.file);
            assert.equal(file.cads.defines, e.defines.join(','), e.file);
        }
    }
    const [ac6, ac5] = targets(result.path), find = (target, name) => target.groups.flatMap(g => g.files).find(f => f.path === name).cads;
    assert.match(find(ac6, '..\\ThirdParty\\Quiet\\quiet.c').misc, / -w$/);
    assert.equal(find(ac5, '..\\ThirdParty\\Quiet\\quiet.c').wLevel, '1');
    assert.deepEqual([find(ac6, '..\\Lib\\Fast\\src\\fast.c').optim, find(ac5, '..\\Lib\\Fast\\src\\fast.c').oTime], ['3', '1']);
    assert.match(find(ac6, '..\\Lib\\Fast\\src\\fast.c').misc, / -O2 /);
    assert.equal(find(ac6, '..\\App\\use_libs.c').misc, ac6.cads.misc);
    for (const name of ['..\\App\\use_libs.c', '..\\Lib\\Fast\\src\\fast.c', '..\\ThirdParty\\Quiet\\quiet.c']) {
        const defs = find(ac6, name).defines.split(',');
        assert(defs.includes('NODU_FLASH_RESERVE_START=0x0800FC00u') && defs.includes('NODU_FLASH_RESERVE_SIZE=1024u'), name);
    }
    const built = await call('build', { path: root });
    assert.equal(built.ok, true, JSON.stringify(built.diagnostics));
    assert(!(built.diagnostics || []).some(d => /quiet\.c/.test(d.file || '')), 'quiet library compiles without warnings');
    assert.equal((await generateKeil(project, config.compileCommands, resources)).changed, false);
    const reserveLd = path.join(path.dirname(config.compileCommands), 'nodu-reserve.ld');
    fs.appendFileSync(reserveLd, '\nASSERT(__nodu_reserve_start == 0x0800FC00, "extra check");\n');
    assert.equal((await generateKeil(project, config.compileCommands, resources)).changed, false);
    const driftedDb = path.join(path.dirname(config.compileCommands), 'drifted-compile_commands.json');
    fs.writeFileSync(driftedDb, fs.readFileSync(config.compileCommands, 'utf8').replace('NODU_FLASH_RESERVE_SIZE=1024u', 'NODU_FLASH_RESERVE_SIZE=2048u'));
    await assert.rejects(generateKeil(project, driftedDb, resources), { code: 'keilLayout' });
    fs.rmSync(driftedDb);

    fs.rmSync(path.join(root, 'ThirdParty/Quiet'), { recursive: true });
    write('App/use_libs.c', '#include "fast.h"\n#include "ring.h"\nint use_libs(void) { return fast_value() + RING_SIZE; }\n');
    config = await call('configure', { path: root, force: true }); assert(config.ok, JSON.stringify(config));
    project = await call('openProject', { path: root });
    assert.equal((await generateKeil(project, config.compileCommands, resources)).changed, true);
    for (const target of targets(result.path)) assert(!target.groups.some(g => g.name === 'Lib Quiet'));
    assert.equal((await call('build', { path: root })).ok, true);

    const { buildWithKeil } = require('../scope-extension/lib/node/nodu-keil-build');
    const staleMarker = path.join(root, 'build/debug/stale.marker'), hookMarker = path.join(root, 'build/debug/keil-clean.marker');
    fs.writeFileSync(staleMarker, 'old');
    await call('setProjectOptions', { path: root, options: { hooks: [
        { name: 'mkdir', run: ['cmake', '-E', 'make_directory', 'build/debug'] },
        { name: 'touch', run: ['cmake', '-E', 'touch', 'build/debug/keil-clean.marker'] },
    ] } });
    project = await call('openProject', { path: root });
    const cleanBuilt = await buildWithKeil(project, true, { resources, signal: new AbortController().signal, request: call, progress() {} }, { hostPath: path.join(toolkit, 'cmake/bin') });
    assert.equal(cleanBuilt.ok, true, JSON.stringify(cleanBuilt.diagnostics));
    assert.equal(cleanBuilt.hooks?.length, 2);
    assert(!fs.existsSync(staleMarker), 'configure {clean, prepare} cleaned the old build directory before hooks');
    assert(fs.existsSync(hookMarker), 'build {prepared} did not wipe hook outputs written to the build directory');
});
