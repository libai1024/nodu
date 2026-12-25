// SPDX-License-Identifier: MIT
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const path = require('node:path');
const os = require('node:os');
const { DOMParser, XMLSerializer } = require('@xmldom/xmldom');
const { generateKeil } = require('../lib/node/nodu-keil-project');
const { affectsKeil, keilLibraryOf, keilLibraryRoots } = require('../lib/common/nodu-keil');
const resources = path.resolve(__dirname, '../resources/stm32');

const kids = (node, tag) => Array.from(node.childNodes).filter(n => n.nodeType === 1 && n.nodeName === tag);
const at = (node, p) => p.split('/').reduce((n, tag) => n && kids(n, tag)[0], node);
const text = (node, p) => at(node, p)?.textContent;
function cads(node) {
    return node && { optim: text(node, 'Optim'), oTime: text(node, 'oTime'), wLevel: text(node, 'wLevel'), misc: text(node, 'VariousControls/MiscControls'),
        defines: text(node, 'VariousControls/Define'), includes: text(node, 'VariousControls/IncludePath') };
}
function model(xml) {
    const doc = new DOMParser().parseFromString(xml, 'text/xml');
    return kids(at(doc.documentElement, 'Targets'), 'Target').map(t => ({
        name: text(t, 'TargetName'), cads: cads(at(t, 'TargetOption/TargetArmAds/Cads')),
        groups: kids(at(t, 'Groups'), 'Group').map(g => ({ name: text(g, 'GroupName'),
            files: kids(at(g, 'Files') ?? g, 'File').map(f => ({ path: text(f, 'FilePath'), cads: cads(at(f, 'FileOption/FileArmAds/Cads')) })) })),
    }));
}
const file = (target, name) => target.groups.flatMap(g => g.files).find(f => f.path === name);
const groupNames = target => target.groups.map(g => g.name);

const libraries = { scan: ['ThirdParty', 'Lib'], items: [
    { path: 'Lib/Fast', sources: ['src/*.c'], includeDirs: ['include'], defines: ['FAST_LIB=1'], warnings: 'on', optimize: '2' },
    { path: 'vendor/sensor' },
] };

async function fixture(t, { manifest = { build: { libraries } }, preset = 'debug' } = {}) {
    const temp = await fs.mkdtemp(path.join(os.tmpdir(), 'nodu-keil-libs-'));
    t.after(() => fs.rm(temp, { recursive: true, force: true }));
    const root = path.join(temp, '库 project'), toolkit = path.join(temp, 'toolkit'), sdk = path.join(toolkit, 'sdk/cube-f1');
    const write = async (name, content = '') => { const full = path.resolve(root, name); await fs.mkdir(path.dirname(full), { recursive: true }); await fs.writeFile(full, content); return full; };
    const gccStartup = await fs.readFile(path.resolve(__dirname, '../../examples/stm32f103-uart-tutor/Startup/startup_stm32f103xb.s'), 'utf8');
    for (const name of ['Core/Inc/main.h', 'ThirdParty/MQTTPacket/src/MQTTPacket.h', 'ThirdParty/HeaderOnly/ring.h', 'Lib/Fast/include/fast.h', 'vendor/sensor/sensor.h']) await write(name);
    await write('Core/Src/main.c', 'int main(void) { return 0; }');
    await write('App/app.c', 'int app(void) { return 0; }');
    await write('Core/Src/syscalls.c', await fs.readFile(path.join(resources, 'templates/common/Core/Src/syscalls.c'), 'utf8'));
    await write('Startup/startup_stm32f103xb.s', gccStartup);
    await write('Linker/FLASH.ld', 'ENTRY(Reset_Handler)\n_estack = ORIGIN(RAM) + LENGTH(RAM);\n_Min_Heap_Size = 0x200;\n_Min_Stack_Size = 0x800;\nMEMORY {\nFLASH (rx): ORIGIN = 0x08000000, LENGTH = 64K\nRAM (xrw): ORIGIN = 0x20000000, LENGTH = 20K\n}\nSECTIONS { .text : { *(.text*) } > FLASH }');
    for (const [name, content] of [['Drivers/CMSIS/Device/ST/STM32F1xx/Source/Templates/gcc/startup_stm32f103xb.s', gccStartup], ['Drivers/STM32F1xx_HAL_Driver/Src/stm32f1xx_hal.c', ''], ['Drivers/STM32F1xx_HAL_Driver/Inc/stm32f1xx_hal.h', ''],
        ...['cmsis_compiler.h', 'cmsis_armcc.h', 'cmsis_armclang.h', 'core_cm3.h'].map(n => [`Drivers/CMSIS/Include/${n}`, '/* fixture */'])]) {
        await fs.mkdir(path.dirname(path.join(sdk, name)), { recursive: true }); await fs.writeFile(path.join(sdk, name), content);
    }
    const inc = name => '-I' + path.join(root, name), halInc = '-I' + path.join(sdk, 'Drivers/STM32F1xx_HAL_Driver/Inc');
    const common = ['arm-none-eabi-gcc', '-DSTM32F103xB', '-DUSE_HAL_DRIVER'], level = preset === 'release' ? '-Os' : '-Og';
    const application = [...common, inc('Core/Inc'), inc('ThirdParty/MQTTPacket/src'), inc('Lib/Fast/include'), inc('ThirdParty/HeaderOnly'), inc('vendor/sensor'), '-isystem', path.join(sdk, 'Drivers/STM32F1xx_HAL_Driver/Inc'), level, '-g3', '-Wall', '-Wextra'];
    const library = (own, ...flags) => [...common, ...flags.filter(f => f.startsWith('-D')), inc('Core/Inc'), ...own.map(inc), halInc, '-w', level, '-g3', ...flags.filter(f => !f.startsWith('-D'))];
    const sources = {
        'Core/Src/main.c': application, 'App/app.c': application, 'ThirdParty/loose.c': application,
        'Core/Src/syscalls.c': application, 'Startup/startup_stm32f103xb.s': application,
        'ThirdParty/MQTTPacket/src/MQTTPacket.c': library(['ThirdParty/MQTTPacket/src'], '-DMQTT_CLIENT'),
        'Lib/Fast/src/fast.c': [...common, '-DFAST_LIB=1', inc('Core/Inc'), inc('Lib/Fast/include'), inc('Lib/Fast/src'), halInc, level, '-g3', '-O2', '-Wall', '-Wextra'],
        'vendor/sensor/sensor.c': library(['vendor/sensor']),
        'ThirdParty/util/u.c': library(['ThirdParty/util']), 'Lib/util/u.c': library(['Lib/util']),
        [path.join(sdk, 'Drivers/STM32F1xx_HAL_Driver/Src/stm32f1xx_hal.c')]: [...common, inc('Core/Inc'), halInc, '-w', level, '-g3'],
    };
    for (const name of Object.keys(sources)) if (!path.isAbsolute(name) && !/startup|syscalls/.test(name) && !name.startsWith('Core/Src/main')) await write(name, `int ${name.replace(/\W/g, '_')}(void) { return 0; }`);
    const entries = Object.entries(sources).map(([name, args]) => ({ file: name, directory: root, arguments: args }));
    const db = path.join(root, 'build/debug/compile_commands.json');
    const save = () => fs.mkdir(path.dirname(db), { recursive: true }).then(() => fs.writeFile(db, JSON.stringify(entries)));
    await save();
    const project = { path: root, chip: { id: 'STM32F103C8Tx', flash: { size: 65536 }, ram: { size: 20480 }, sdk: { dir: 'cube-f1' } }, manifest, trusted: true, preset, toolkit: { root: toolkit } };
    const keil = path.join(root, 'MDK-ARM/Nodu.uvprojx');
    return { root, sdk, project, entries, save, write, keil, generate: () => generateKeil(project, db, resources), read: () => fs.readFile(keil, 'utf8') };
}
/** Paths as written by Keil: relative to MDK-ARM, SDK headers under the bundled Drivers copy. */
function keilPaths(f, args) {
    const out = [];
    for (let i = 0; i < args.length; i++) {
        const value = args[i] === '-isystem' || args[i] === '-I' ? args[++i] : args[i].startsWith('-I') ? args[i].slice(2) : undefined;
        if (value === undefined) continue;
        out.push((value.startsWith(f.sdk) ? path.relative(f.sdk, value) : path.relative(path.join(f.root, 'MDK-ARM'), value)).replace(/[\\/]/g, '\\'));
    }
    return out.join(';');
}

test('declared and scanned libraries get stable Lib groups between application and HAL', async t => {
    const f = await fixture(t), result = await f.generate(), targets = model(await f.read());
    assert(result.created);
    assert.deepEqual(targets.map(x => x.name), ['Nodu AC6', 'Nodu AC5']);
    for (const target of targets) {
        assert.deepEqual(groupNames(target), ['Nodu Application', 'Lib Fast', 'Lib Lib/util', 'Lib MQTTPacket', 'Lib ThirdParty/util', 'Lib sensor', 'Nodu HAL', 'Nodu Startup']);
        const files = Object.fromEntries(target.groups.map(g => [g.name, g.files.map(x => x.path)]));
        assert.deepEqual(files['Nodu Application'], ['..\\App\\app.c', '..\\Core\\Src\\main.c', '..\\ThirdParty\\loose.c']);
        assert.deepEqual(files['Lib Fast'], ['..\\Lib\\Fast\\src\\fast.c']);
        assert.deepEqual(files['Lib MQTTPacket'], ['..\\ThirdParty\\MQTTPacket\\src\\MQTTPacket.c']);
        assert.deepEqual(files['Lib sensor'], ['..\\vendor\\sensor\\sensor.c']);
        assert(!target.groups.some(g => g.name.includes('HeaderOnly')));
    }
    assert.equal((await f.generate()).changed, false);
});

test('Target and per-file include paths and macros follow the real compile commands', async t => {
    const f = await fixture(t); await f.generate();
    const targets = model(await f.read()), application = f.entries.find(e => e.file === 'App/app.c').arguments;
    for (const target of targets) {
        // Public library headers reach the Target because user code is compiled with them; private ones do not.
        assert.equal(target.cads.includes, keilPaths(f, application));
        assert(target.cads.includes.includes('..\\Lib\\Fast\\include') && target.cads.includes.includes('..\\ThirdParty\\HeaderOnly'));
        assert(!target.cads.includes.includes('..\\Lib\\Fast\\src'));
        assert.equal(target.cads.defines, 'STM32F103xB,USE_HAL_DRIVER');
        for (const entry of f.entries.filter(e => /\.c$/.test(e.file) && !/syscalls/.test(e.file))) {
            const name = path.isAbsolute(entry.file) ? 'Drivers\\STM32F1xx_HAL_Driver\\Src\\stm32f1xx_hal.c' : '..\\' + entry.file.replace(/\//g, '\\');
            const unit = file(target, name);
            assert(unit, name);
            assert.equal(unit.cads.includes, keilPaths(f, entry.arguments), name);
            assert.equal(unit.cads.defines, entry.arguments.filter(a => a.startsWith('-D')).map(a => a.slice(2)).join(','), name);
        }
    }
});

test('-w and library -O map to per-file AC6 and AC5 settings; application and HAL keep Target settings', async t => {
    const f = await fixture(t); await f.generate();
    const [ac6, ac5] = model(await f.read());
    const quiet6 = file(ac6, '..\\ThirdParty\\MQTTPacket\\src\\MQTTPacket.c').cads, quiet5 = file(ac5, '..\\ThirdParty\\MQTTPacket\\src\\MQTTPacket.c').cads;
    assert.equal(quiet6.wLevel, '1'); assert.equal(quiet5.wLevel, '1');
    assert.match(quiet6.misc, / -Oz .* -w$/); assert.equal(quiet6.optim, ac6.cads.optim);
    assert.equal(quiet5.misc, ac5.cads.misc);
    const fast6 = file(ac6, '..\\Lib\\Fast\\src\\fast.c').cads, fast5 = file(ac5, '..\\Lib\\Fast\\src\\fast.c').cads;
    assert.equal(fast6.optim, '3'); assert.match(fast6.misc, / -O2 /); assert(!/-Oz|-w\b/.test(fast6.misc));
    assert.equal(fast5.optim, '3'); assert.equal(fast5.oTime, '1'); assert.match(fast5.misc, /^--gnu -Otime -O2 /);
    for (const name of ['..\\App\\app.c', '..\\ThirdParty\\loose.c', 'Drivers\\STM32F1xx_HAL_Driver\\Src\\stm32f1xx_hal.c']) {
        assert.deepEqual({ ...file(ac6, name).cads, defines: '', includes: '' }, { ...ac6.cads, defines: '', includes: '' }, name);
        assert.deepEqual({ ...file(ac5, name).cads, defines: '', includes: '' }, { ...ac5.cads, defines: '', includes: '' }, name);
    }
    assert(!/-w\b/.test(ac6.cads.misc));
});

test('library optimization is relative to application code and follows the preset', async t => {
    const f = await fixture(t, { preset: 'release' });
    f.entries.find(e => e.file === 'Lib/Fast/src/fast.c').arguments.push('-Os');
    f.entries.find(e => e.file === 'vendor/sensor/sensor.c').arguments.push('-Og');
    f.entries.find(e => e.file === 'Lib/util/u.c').arguments.push('-O');
    await f.save(); await f.generate();
    const [ac6, ac5] = model(await f.read());
    assert.equal(ac6.cads.optim, '4');
    assert.deepEqual([file(ac6, '..\\Lib\\Fast\\src\\fast.c').cads.optim, file(ac5, '..\\Lib\\Fast\\src\\fast.c').cads.optim], ['4', '4']);
    assert.match(file(ac6, '..\\vendor\\sensor\\sensor.c').cads.misc, / -O1 /);
    assert.match(file(ac5, '..\\vendor\\sensor\\sensor.c').cads.misc, /^--gnu -O1 /);
    assert.equal(file(ac6, '..\\Lib\\util\\u.c').cads.optim, '2');
    const debug = await fixture(t);
    debug.entries.find(e => e.file === 'Lib/Fast/src/fast.c').arguments.push('-Os');
    await debug.save(); await debug.generate();
    const [d6, d5] = model(await debug.read());
    assert.equal(file(d6, '..\\Lib\\Fast\\src\\fast.c').cads.optim, '6'); assert.match(file(d6, '..\\Lib\\Fast\\src\\fast.c').cads.misc, / -Os /);
    assert.match(file(d5, '..\\Lib\\Fast\\src\\fast.c').cads.misc, /^--gnu -Ospace -O2 /);
});

test('projects without libraries keep the previous grouping and Target settings', async t => {
    const legacy = await fixture(t, { manifest: {} }), off = await fixture(t, { manifest: { build: { libraries: { scan: [] } } } });
    await legacy.generate(); await off.generate();
    const [a, b] = [await legacy.read(), await off.read()];
    assert.equal(a, b);
    for (const target of model(a)) {
        assert.deepEqual(groupNames(target), ['Nodu Application', 'Nodu HAL', 'Nodu Startup']);
        assert(file(target, '..\\ThirdParty\\MQTTPacket\\src\\MQTTPacket.c'));
        const units = target.groups.flatMap(g => g.files).filter(x => x.cads);
        assert(units.length >= 8 && !units.some(x => / -w$|-Otime/.test(x.cads.misc) || x.cads.optim !== target.cads.optim));
    }
});

test('enabling libraries inserts groups and keeps user groups, debug settings and file options', async t => {
    const f = await fixture(t, { manifest: {} }); await f.generate();
    const doc = new DOMParser().parseFromString(await f.read(), 'text/xml');
    doc.getElementsByTagName('RunToMain')[0].textContent = '0';
    for (const groups of Array.from(doc.getElementsByTagName('Groups'))) {
        const group = doc.createElement('Group'), name = doc.createElement('GroupName'), files = doc.createElement('Files');
        name.textContent = 'User Drivers'; files.appendChild(new DOMParser().parseFromString('<File><FileName>user.c</FileName><FileType>1</FileType><FilePath>..\\User\\user.c</FilePath></File>', 'text/xml').documentElement);
        group.appendChild(name); group.appendChild(files); groups.appendChild(group);
    }
    await fs.writeFile(f.keil, new XMLSerializer().serializeToString(doc));
    f.project.manifest = { build: { libraries } };
    assert.equal((await f.generate()).changed, true);
    const after = await f.read();
    assert(after.includes('<RunToMain>0</RunToMain>') && after.includes('..\\User\\user.c'));
    for (const target of model(after)) {
        assert.deepEqual(groupNames(target), ['Nodu Application', 'Lib Fast', 'Lib Lib/util', 'Lib MQTTPacket', 'Lib ThirdParty/util', 'Lib sensor', 'Nodu HAL', 'Nodu Startup', 'User Drivers']);
        assert(!target.groups[0].files.some(x => x.path.includes('MQTTPacket')));
    }
    assert.equal((await f.generate()).changed, false);
    f.entries.push({ ...f.entries.find(e => e.file === 'ThirdParty/MQTTPacket/src/MQTTPacket.c'), file: 'ThirdParty/MQTTPacket/src/MQTTConnect.c' });
    await f.write('ThirdParty/MQTTPacket/src/MQTTConnect.c', 'int connect(void) { return 0; }'); await f.save(); await f.generate();
    for (const target of model(await f.read())) assert.equal(target.groups.find(g => g.name === 'Lib MQTTPacket').files.length, 2);
});

test('removing a library drops only its generated files; user files keep their group', async t => {
    const f = await fixture(t); await f.generate();
    const doc = new DOMParser().parseFromString(await f.read(), 'text/xml');
    for (const group of Array.from(doc.getElementsByTagName('Group')).filter(g => at(g, 'GroupName').textContent === 'Lib sensor')) {
        at(group, 'Files').appendChild(new DOMParser().parseFromString('<File><FileName>calib.c</FileName><FileType>1</FileType><FilePath>..\\vendor\\calib.c</FilePath></File>', 'text/xml').documentElement);
    }
    await fs.writeFile(f.keil, new XMLSerializer().serializeToString(doc));
    // While the library exists, a hand-edited Nodu group still stops the update.
    await assert.rejects(f.generate(), { code: 'keilConflict' });
    f.entries.splice(f.entries.findIndex(e => e.file === 'vendor/sensor/sensor.c'), 1);
    f.entries.splice(f.entries.findIndex(e => e.file === 'ThirdParty/MQTTPacket/src/MQTTPacket.c'), 1);
    await f.save();
    f.project.manifest = { build: { libraries: { ...libraries, items: libraries.items.slice(0, 1) } } };
    await f.generate();
    for (const target of model(await f.read())) {
        assert.deepEqual(groupNames(target), ['Nodu Application', 'Lib Fast', 'Lib Lib/util', 'Lib ThirdParty/util', 'Lib sensor', 'Nodu HAL', 'Nodu Startup']);
        assert.deepEqual(target.groups.find(g => g.name === 'Lib sensor').files.map(x => x.path), ['..\\vendor\\calib.c']);
    }
    assert.equal((await f.generate()).changed, false);
});

test('a user group with the name of a new library group is never overwritten', async t => {
    const f = await fixture(t, { manifest: {} }); await f.generate();
    const original = (await f.read()).replace(/(<\/Group>)(<\/Groups>)/g, '$1<Group><GroupName>Lib MQTTPacket</GroupName><Files></Files></Group>$2');
    await fs.writeFile(f.keil, original);
    f.project.manifest = { build: { libraries } };
    await assert.rejects(f.generate(), error => error.code === 'keilConflict' && error.message.includes('Lib MQTTPacket'));
    assert.equal(await f.read(), original);
});

test('library roots come from the manifest and library structure changes trigger maintenance', () => {
    assert.deepEqual(keilLibraryRoots({}), { scan: [], items: [] });
    assert.deepEqual(keilLibraryRoots({ build: { libraries: { items: [] } } }), { scan: [], items: [] });
    assert.deepEqual(keilLibraryRoots({ build: { libraries: { scan: ['./Ext/', '../out', '/abs', 'C:/x', 'a\\b', 'x/./y', ''], items: [{ path: 'vendor/pkg/' }, { path: 'a/../b' }, null, {}] } } }), { scan: ['Ext'], items: ['vendor/pkg'] });
    const roots = keilLibraryRoots({ build: { libraries: { scan: ['ThirdParty'], items: [{ path: 'ThirdParty/pkg/core' }, { path: 'vendor/pkg' }] } } });
    assert.equal(keilLibraryOf('ThirdParty/pkg/src/a.c', roots), 'ThirdParty/pkg');
    assert.equal(keilLibraryOf('ThirdParty/pkg/core/a.c', roots), 'ThirdParty/pkg/core');
    assert.equal(keilLibraryOf('thirdparty/Pkg/a.c', roots), 'thirdparty/Pkg');
    assert.equal(keilLibraryOf('ThirdParty/loose.c', roots), undefined);
    assert.equal(keilLibraryOf('vendor/pkg/x/y.c', roots), 'vendor/pkg');
    assert.equal(keilLibraryOf('vendor/other.c', roots), undefined);
    const manifest = { build: { libraries: { scan: ['ThirdParty', 'Lib'], items: [{ path: 'vendor/sensor' }] } } };
    for (const [name, structure] of [['ThirdParty/MQTT', true], ['Lib', true], ['vendor', true], ['vendor/sensor/src', true], ['ThirdParty/MQTT/src/a.c', false], ['Lib/x/y.h', false], ['vendor/sensor/b.s', false], ['nodu.json', false]]) {
        assert(affectsKeil(name, structure, manifest), name);
    }
    for (const [name, structure] of [['Docs/api', true], ['ThirdParty/MQTT/README.md', false], ['MDK-ARM/Lib', true], ['vendorx/a', true]]) assert(!affectsKeil(name, structure, manifest), name);
    assert(!affectsKeil('ThirdParty/MQTT', true, {}));
    assert(affectsKeil('ThirdParty/MQTT', true));
});
