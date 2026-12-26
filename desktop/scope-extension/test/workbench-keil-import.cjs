// SPDX-License-Identifier: MIT
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const path = require('node:path');
const os = require('node:os');
const crypto = require('node:crypto');
const { parseKeilProject, parseKeilScatter, splitKeilList } = require('../lib/node/nodu-keil-import-model');
const { handleKeilImport } = require('../lib/node/nodu-keil-import');
const resources = path.resolve(__dirname, '../resources/stm32');
const toolkit = process.env.NODU_TEST_TOOLKIT || path.resolve(__dirname, '../../.tools/stm32/darwin');
const gcc = path.join(toolkit, 'arm-gnu/bin', process.platform === 'win32' ? 'arm-none-eabi-gcc.exe' : 'arm-none-eabi-gcc');

function xml({ chip = 'STM32F103C8', startup = 'startup_stm32f103xb.s', macro = 'GLOBAL=7', flags = '', files = '', hook = '' } = {}) {
    const f4 = chip.startsWith('STM32F407');
    return `<?xml version="1.0"?><Project><Targets><Target><TargetName>中文 Target</TargetName><uAC6>1</uAC6><TargetOption>
<TargetCommonOption><Device>${chip}</Device><Cpu>IRAM(0x20000000,${f4 ? '0x20000' : '0x5000'}) IROM(0x08000000,${f4 ? '0x100000' : '0x10000'})</Cpu>${hook}</TargetCommonOption>
<TargetArmAds><Cads><Optim>1</Optim><EnumInt>1</EnumInt><PlainCh>0</PlainCh><uC99>1</uC99><VariousControls><Define>${macro}</Define><IncludePath>..\\Core</IncludePath><MiscControls>${flags}</MiscControls></VariousControls></Cads><LDads><umfTarg>1</umfTarg></LDads></TargetArmAds></TargetOption>
<Groups><Group><GroupName>Application</GroupName><GroupOption><GroupArmAds><Cads><VariousControls><Define>GROUP=3</Define></VariousControls></Cads></GroupArmAds></GroupOption><Files>
<File><FileName>main.c</FileName><FileType>1</FileType><FilePath>..\\Core\\main.c</FilePath><FileOption><FileArmAds><Cads><VariousControls><Define>LOCAL=5</Define></VariousControls></Cads></FileArmAds></FileOption></File>
${files}<File><FileName>${startup}</FileName><FileType>2</FileType><FilePath>${startup}</FilePath></File>
</Files></Group></Groups></Target></Targets></Project>`;
}

async function fixture(t, chip = 'STM32F103C8', realToolkit = false) {
    const root = await fs.mkdtemp(path.join(os.tmpdir(), 'nodu-keil-import-'));
    t.after(() => fs.rm(root, { recursive: true, force: true }));
    const source = path.join(root, '原工程'), file = path.join(source, 'MDK-ARM/app.uvprojx');
    const startup = chip.startsWith('STM32F407') ? 'startup_stm32f407xx.s' : 'startup_stm32f103xb.s';
    await fs.mkdir(path.dirname(file), { recursive: true }); await fs.mkdir(path.join(source, 'Core'));
    await fs.copyFile(path.join(resources, 'keil', startup), path.join(source, 'MDK-ARM', startup));
    await fs.writeFile(file, xml({ chip, startup, flags: chip.startsWith('STM32F407') ? '-mfloat-abi=hard -mfpu=fpv4-sp-d16' : '' }));
    await fs.writeFile(path.join(source, 'Core/contract.h'), '#if GLOBAL != 7 || GROUP != 3 || LOCAL != 5\n#error macro mapping failed\n#endif\n');
    await fs.writeFile(path.join(source, 'Core/main.c'), '#include "contract.h"\nvolatile unsigned counter;\nvoid SystemInit(void) {}\nint main(void) { for (;;) { counter++; } }\n');
    const fixtureToolkit = path.join(root, 'toolkit');
    const gccStartup = path.join(fixtureToolkit, 'sdk', chip.startsWith('STM32F407') ? 'cube-f4' : 'cube-f1', 'Drivers/CMSIS/Device/ST', chip.startsWith('STM32F407') ? 'STM32F4xx' : 'STM32F1xx', 'Source/Templates/gcc', startup);
    await fs.mkdir(path.dirname(gccStartup), { recursive: true });
    await fs.copyFile(path.resolve(__dirname, '../../examples', chip.startsWith('STM32F407') ? 'stm32-sht30-tutor' : 'stm32f103-uart-tutor', 'Startup', startup), gccStartup);
    const host = { project: { path: root }, resources, toolkit: realToolkit ? toolkit : fixtureToolkit, dataDir: root, request: async () => { throw new Error('unexpected host request'); }, emit() {} };
    const inspect = (args = {}) => handleKeilImport('keilImport.inspect', { file, ...args }, host);
    return { root, source, file, host, inspect, destination: path.join(root, '导入结果'), startup };
}

test('Keil lists preserve quoted macro values and Target, group, file configuration', () => {
    assert.deepEqual(splitKeilList('A=1, TEXT="a b,c"; FLAG', true), ['A=1', 'TEXT="a b,c"', 'FLAG']);
    assert.deepEqual(splitKeilList('"..\\with space";..\\Core'), ['..\\with space', '..\\Core']);
    const target = parseKeilProject(xml())[0];
    assert.equal(target.name, '中文 Target'); assert.equal(target.chip, 'STM32F103C8Tx');
    assert.deepEqual(target.units[0].defines, ['GLOBAL=7', 'GROUP=3', 'LOCAL=5']);
    assert(target.units[0].flags.includes('-fno-short-enums'));
    assert.throws(() => splitKeilList('NAME="broken', true));
});

test('XML entities, unknown flags, build hooks, and unsupported chips cannot import silently', () => {
    assert.throws(() => parseKeilProject('<!DOCTYPE Project [<!ENTITY data SYSTEM "file:///etc/passwd">]>' + xml()), /实体/);
    assert(parseKeilProject(xml({ flags: '--unknown-linker-magic' }))[0].issues.some(issue => issue.code === 'compilerOption'));
    assert(parseKeilProject(xml({ chip: 'STM32H743ZI' }))[0].issues.some(issue => issue.code === 'chip'));
    assert(parseKeilProject(xml({ hook: '<BeforeMake><RunUserProg1>1</RunUserProg1><UserProg1Name>script.cmd</UserProg1Name></BeforeMake>' }))[0].issues.some(issue => issue.code === 'buildHook'));
});

test('conflicting macros and per-file ABI changes are reported without affecting the Target ABI', () => {
    const macros = parseKeilProject(xml().replace('LOCAL=5', 'GLOBAL=9'))[0];
    assert(macros.issues.some(issue => issue.code === 'macroOverride'));
    const project = xml({ chip: 'STM32F407ZG', flags: '-mfloat-abi=hard' }).replace('<Define>LOCAL=5</Define>', '<Define>LOCAL=5</Define><MiscControls>-mfloat-abi=softfp</MiscControls>');
    const target = parseKeilProject(project)[0];
    assert(target.issues.some(issue => issue.code === 'fileAbi'));
    assert(target.cpuFlags.includes('-mfloat-abi=hard'));
});

test('explicit C90 mode, CPU mismatch and unsupported Armclang modes are handled explicitly', () => {
    assert(parseKeilProject(xml().replace('<uC99>1</uC99>', '<uC99>0</uC99>'))[0].units[0].flags.includes('-std=c90'));
    assert(parseKeilProject(xml().replace('</Cpu>', ' CPUTYPE("Cortex-M7")</Cpu>'))[0].issues.some(issue => issue.code === 'cpu'));
    assert(parseKeilProject(xml().replace('<uC99>1</uC99>', '<uC99>1</uC99><v6Lang>99</v6Lang>'))[0].issues.some(issue => issue.code === 'language'));
});

test('scatter conversion retains application range, RAM, stack and RAM functions', () => {
    const memory = { stack: 0x800, heap: 0x200 };
    const text = `LR_IROM1 0x08002000 0xC000 { ER_IROM1 0x08002000 0xC000 { startup.o (RESET, +First) *(InRoot$$Sections) .ANY (+RO) }
RW_IRAM1 0x20000000 0x4800 { *(.RamFunc*) .ANY (+RW +ZI) }
ARM_STACK 0x20004800 UNINIT 0x800 { startup.o (STACK) } }`;
    assert.deepEqual(parseKeilScatter(text, memory), { ...memory, flashBase: 0x08002000, flashSize: 0xC000, ramBase: 0x20000000, ramSize: 0x5000, ramFunctions: true, ramVectors: false });
    assert.throws(() => parseKeilScatter(text.replace('*(.RamFunc*)', '* (CUSTOM_SECTION)'), memory));
    assert.throws(() => parseKeilScatter(text.replace('0x20004800 UNINIT', '0x20004000 UNINIT'), memory));
});

for (const chip of ['STM32F103C8', 'STM32F407ZG']) {
    test(`${chip} preflight rejects IROM and scatter offsets before creating an import`, async t => {
        const f = await fixture(t, chip);
        const original = await fs.readFile(f.file, 'utf8');
        const f4 = chip.startsWith('STM32F407');
        const length = f4 ? '0xfc000' : '0xc000';
        await fs.writeFile(f.file, original.replace(/IROM\(0x08000000,0x[\da-f]+\)/i, `IROM(0x08004000,${length})`));
        const offset = await f.inspect();
        assert.equal(offset.ready, false);
        assert(offset.selected.issues.some(issue => issue.code === 'flashOrigin' && /08004000/.test(issue.message)));
        await assert.rejects(handleKeilImport('keilImport.import', { file: f.file, destination: f.destination, fingerprint: offset.fingerprint, operationId: 'offset' }, f.host));
        await assert.rejects(fs.stat(f.destination), { code: 'ENOENT' });
        await fs.writeFile(path.join(f.source, 'MDK-ARM/offset.sct'), `LR_IROM1 0x08004000 ${length} { ER_IROM1 0x08004000 ${length} { startup.o (RESET, +First) *(InRoot$$Sections) .ANY (+RO) } RW_IRAM1 0x20000000 ${f4 ? '0x20000' : '0x5000'} { .ANY (+RW +ZI) } }`);
        await fs.writeFile(f.file, original.replace('<umfTarg>1</umfTarg>', '<umfTarg>0</umfTarg><ScatterFile>offset.sct</ScatterFile>'));
        const scatter = await f.inspect();
        assert.equal(scatter.ready, false);
        assert(scatter.selected.issues.some(issue => issue.code === 'flashOrigin'));
    });
    test(`${chip} preflight accepts the native Flash base with reserved top-of-flash space`, async t => {
        const f = await fixture(t, chip);
        const text = await fs.readFile(f.file, 'utf8');
        await fs.writeFile(f.file, text.replace(/IROM\(0x08000000,0x[\da-f]+\)/i, `IROM(0x08000000,${chip.startsWith('STM32F407') ? '0xe0000' : '0xf800'})`));
        const result = await f.inspect();
        assert.equal(result.ready, true, JSON.stringify(result.selected.issues));
    });
}

test('preflight reports missing dependencies and custom startup while keeping source bytes', async t => {
    const f = await fixture(t), original = await fs.readFile(f.file);
    const first = await f.inspect(); assert.equal(first.ready, true);
    await fs.unlink(path.join(f.source, 'Core/main.c'));
    const missing = await f.inspect(); assert.equal(missing.ready, false); assert(missing.selected.issues.some(issue => issue.code === 'path'));
    await fs.appendFile(path.join(f.source, 'MDK-ARM', f.startup), '\nCUSTOM_RESET NOP\n');
    const custom = await f.inspect(); assert(custom.selected.issues.some(issue => issue.code === 'startup'));
    assert.deepEqual(await fs.readFile(f.file), original);
});

test('preflight rejects symlinks and dependencies outside the selected source root', async t => {
    const f = await fixture(t);
    await fs.writeFile(f.file, xml().replace('..\\Core\\main.c', '..\\..\\outside.c'));
    const outside = await f.inspect(); assert.equal(outside.ready, false); assert(outside.selected.issues.some(issue => /根目录之外/.test(issue.message)));
    if (process.platform !== 'win32') {
        await fs.symlink(f.file, path.join(f.source, 'linked.uvprojx'));
        await assert.rejects(f.inspect(), { code: 'keilImportPath' });
    }
});

test('source changes after review and existing destinations are protected', async t => {
    const f = await fixture(t), initial = await f.inspect();
    await fs.appendFile(path.join(f.source, 'Core/main.c'), '\n/* changed after review */\n');
    await assert.rejects(handleKeilImport('keilImport.import', { file: f.file, target: initial.selected.name, destination: f.destination, fingerprint: initial.fingerprint, operationId: 'changed' }, f.host), { code: 'keilImportChanged' });
    await fs.mkdir(f.destination); await fs.writeFile(path.join(f.destination, 'keep'), 'existing');
    const current = await f.inspect();
    await assert.rejects(handleKeilImport('keilImport.import', { file: f.file, destination: f.destination, fingerprint: current.fingerprint, operationId: 'exists' }, f.host), { code: 'exists' });
    assert.equal(await fs.readFile(path.join(f.destination, 'keep'), 'utf8'), 'existing');
});

for (const chip of ['STM32F103C8', 'STM32F407ZG']) test(`real GCC ${chip} imports mapped sources and produces portable verified artifacts`, async t => {
    if (!await fs.access(gcc).then(() => true, () => false)) return t.skip('Set NODU_TEST_TOOLKIT to a runnable native toolkit');
    const f = await fixture(t, chip, true), before = crypto.createHash('sha256').update(await fs.readFile(f.file)).digest('hex');
    const report = await f.inspect(); assert.equal(report.ready, true, JSON.stringify(report.selected.issues));
    const result = await handleKeilImport('keilImport.import', { file: f.file, destination: f.destination, target: report.selected.name, fingerprint: report.fingerprint, operationId: `build-${chip}` }, f.host);
    assert.equal(result.build.status, 'passed'); assert(result.build.firmwareBytes > 100);
    assert.equal(crypto.createHash('sha256').update(await fs.readFile(f.file)).digest('hex'), before);
    assert.equal(JSON.parse(await fs.readFile(path.join(f.destination, 'nodu.json'))).build.external, true);
    assert(await fs.stat(path.join(f.destination, 'ImportVerification/firmware.elf')));
    assert.equal(await fs.access(path.join(f.destination, 'build')).then(() => true, () => false), false);
    assert((await fs.readFile(path.join(f.destination, 'CMakeLists.txt'), 'utf8')).includes('GLOBAL=7'));
    assert(!(await fs.readdir(f.root)).some(name => name.includes('.nodu-import-') || name.endsWith('.lock')));
});

test('F103 SPL-style import checks driver macros and links the original sources with the verified startup', async t => {
    if (!await fs.access(gcc).then(() => true, () => false)) return t.skip('native toolkit unavailable');
    const f = await fixture(t, 'STM32F103C8', true);
    const files = '<File><FileName>stm32f10x_gpio.c</FileName><FileType>1</FileType><FilePath>..\\Core\\stm32f10x_gpio.c</FilePath></File>';
    await fs.writeFile(path.join(f.source, 'Core/stm32f10x_gpio.c'),
        '#if !defined(STM32F10X_MD) || !defined(USE_STDPERIPH_DRIVER)\n#error missing driver macro\n#endif\nvoid GPIO_Init(void) {}\n');
    await fs.writeFile(path.join(f.source, 'Core/main.c'), '#include "contract.h"\nvoid GPIO_Init(void);\nvoid SystemInit(void) {}\nint main(void) { GPIO_Init(); for (;;) {} }\n');
    await fs.writeFile(f.file, xml({ files }));
    const warnings = (await f.inspect()).selected.issues.filter(issue => issue.code === 'splMacro');
    assert.equal(warnings.length, 2);
    assert(warnings.every(issue => issue.severity === 'warning'));
    const source = xml({ files, macro: 'GLOBAL=7,STM32F10X_MD,USE_STDPERIPH_DRIVER=1' });
    await fs.writeFile(f.file, source);
    const report = await f.inspect();
    assert(report.ready && !report.selected.issues.some(issue => issue.code === 'splMacro'));
    const result = await handleKeilImport('keilImport.import', { file: f.file, destination: f.destination,
        fingerprint: report.fingerprint, operationId: 'spl' }, f.host);
    assert.equal(result.build.status, 'passed');
    assert.equal(await fs.readFile(f.file, 'utf8'), source);
});

test('failed real compilation leaves no published directory or lock and retains source', async t => {
    if (!await fs.access(gcc).then(() => true, () => false)) return t.skip('native toolkit unavailable');
    const f = await fixture(t, 'STM32F103C8', true); await fs.appendFile(path.join(f.source, 'Core/main.c'), '\n#error expected_import_failure\n');
    const report = await f.inspect();
    await assert.rejects(handleKeilImport('keilImport.import', { file: f.file, destination: f.destination, fingerprint: report.fingerprint, operationId: 'failed' }, f.host), error => error.code === 'keilImportBuild' && /expected_import_failure/.test(error.detail.log));
    assert.equal(await fs.access(f.destination).then(() => true, () => false), false);
    assert(!(await fs.readdir(f.root)).some(name => name.includes('.nodu-import-') || name.endsWith('.lock')));
    assert((await fs.readFile(path.join(f.source, 'Core/main.c'), 'utf8')).includes('expected_import_failure'));
});

test('cancellation before build cleans the staging directory', async t => {
    const f = await fixture(t), report = await f.inspect();
    const running = handleKeilImport('keilImport.import', { file: f.file, destination: f.destination, fingerprint: report.fingerprint, operationId: 'cancelled' }, f.host);
    const cancellation = await handleKeilImport('keilImport.cancel', { operationId: 'cancelled' }, f.host);
    assert.equal(cancellation.cancelled, true);
    await assert.rejects(running, { code: 'cancelled' });
    assert.equal(await fs.access(f.destination).then(() => true, () => false), false);
});

test('host cancellation stops an import through the normal workbench signal', async t => {
    const f = await fixture(t), report = await f.inspect(), controller = new AbortController();
    f.host.signal = controller.signal;
    const running = handleKeilImport('keilImport.import', { file: f.file, destination: f.destination, fingerprint: report.fingerprint, operationId: 'host-cancel' }, f.host);
    controller.abort();
    await assert.rejects(running, { code: 'cancelled' });
    assert.equal(await fs.access(f.destination).then(() => true, () => false), false);
});

test('concurrent imports to one destination publish one complete project', async t => {
    if (!await fs.access(gcc).then(() => true, () => false)) return t.skip('native toolkit unavailable');
    const f = await fixture(t, 'STM32F103C8', true), report = await f.inspect();
    const results = await Promise.allSettled(['first', 'second'].map(operationId => handleKeilImport('keilImport.import', { file: f.file, destination: f.destination, fingerprint: report.fingerprint, operationId }, f.host)));
    assert.equal(results.filter(result => result.status === 'fulfilled').length, 1);
    const failed = results.find(result => result.status === 'rejected');
    assert(['busy', 'exists'].includes(failed.reason.code));
    assert.equal(JSON.parse(await fs.readFile(path.join(f.destination, 'keil-import-report.json'))).build.status, 'passed');
});

test('cancel during a real compiler process terminates the build and clears the reservation', async t => {
    if (!await fs.access(gcc).then(() => true, () => false)) return t.skip('native toolkit unavailable');
    const f = await fixture(t, 'STM32F103C8', true), report = await f.inspect();
    let cancelled = false;
    f.host.emit = () => {
        if (!cancelled) { cancelled = true; void handleKeilImport('keilImport.cancel', { operationId: 'in-process' }, f.host); }
    };
    await assert.rejects(handleKeilImport('keilImport.import', { file: f.file, destination: f.destination, fingerprint: report.fingerprint, operationId: 'in-process' }, f.host), { code: 'cancelled' });
    assert(cancelled);
    assert.equal(await fs.access(f.destination).then(() => true, () => false), false);
    assert(!(await fs.readdir(f.root)).some(name => name.includes('.nodu-import-') || name.endsWith('.lock')));
});
