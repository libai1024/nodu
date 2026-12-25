// SPDX-License-Identifier: MIT
// Capacity reserve, size list and project settings (preset, Flash reserve, libraries, hooks,
// board facts) through the compiled views with a model double. No sidecar is started.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const path = require('node:path');
const { component, lib } = require('./fixtures/gui-harness.cjs');
const rules = require(path.join(lib, 'browser/nodu-settings-rules.js'));

const formatBytes = bytes => bytes >= 1024 * 1024 ? `${(bytes / 1024 / 1024).toFixed(1)} MB` : bytes >= 1024 ? `${(bytes / 1024).toFixed(bytes < 10 * 1024 ? 1 : 0)} KB` : `${bytes} B`;
const model = { formatBytes, NoduEmbeddedModel: class {} };
const F103 = { size: 65536, base: 0x08000000, pageSize: 1024, eraseUnit: '1 KB 页' };
const F407 = { size: 1048576, base: 0x08000000, eraseUnit: '扇区', sectors: [16384, 16384, 16384, 16384, 65536, 131072, 131072, 131072, 131072, 131072, 131072, 131072] };

test('reserve sizes follow the erase unit like the sidecar (F103 pages, F407 whole tail sectors)', () => {
    const f103 = rules.reserveOptions(F103);
    assert.equal(f103[0], 1); assert.equal(f103.at(-1), 63); assert.equal(f103.length, 63);
    assert.deepEqual(rules.reserveOptions({ size: 512 * 1024, pageSize: 2048 }).slice(0, 3), [2, 4, 6]);
    assert.deepEqual(rules.reserveOptions(F407), [128, 256, 384, 512, 640, 768, 896, 960, 976, 992, 1008]);
    assert.equal(rules.hex32(rules.reserveStart(F103, 1)), '0x0800FC00');
    assert.equal(rules.hex32(rules.reserveStart(F407, 128)), '0x080E0000');
});

test('libraries are listed like CMake resolves them: sorted scanned directories, then declared items', async () => {
    const dirs = { ThirdParty: ['MQTTPacket', '.git', 'cJSON'], Lib: [] };
    const listDirs = async dir => { if (!(dir in dirs)) throw new Error('missing'); return dirs[dir]; };
    const config = { scan: ['ThirdParty', 'Lib', 'Missing'], items: [{ path: 'ThirdParty/cJSON', warnings: 'on' }, { path: 'Vendor/sensor', optimize: 's' }] };
    const rows = await rules.scanLibraries(config, config.scan, listDirs);
    assert.deepEqual(rows.map(r => [r.path, r.scanned, r.warnings, r.optimize]), [
        ['ThirdParty/MQTTPacket', true, 'off', 'default'], ['ThirdParty/cJSON', true, 'on', 'default'], ['Vendor/sensor', false, 'off', 's']]);
    assert.deepEqual(await rules.scanLibraries(undefined, [], listDirs), []);
});

test('library edits keep other item fields, drop reset scanned items and never touch unchanged manifests', () => {
    const config = { scan: ['ThirdParty'], items: [{ path: 'ThirdParty/MQTT', sources: ['src/*.c'], warnings: 'on' }, { path: 'ThirdParty/cJSON', optimize: 's' }, { path: 'Vendor/x' }] };
    const rows = [
        { path: 'ThirdParty/MQTT', name: 'MQTT', scanned: true, warnings: 'off', optimize: '2' },
        { path: 'ThirdParty/cJSON', name: 'cJSON', scanned: true, warnings: 'off', optimize: 'default' },
        { path: 'ThirdParty/lwip', name: 'lwip', scanned: true, warnings: 'on', optimize: 'default' },
        { path: 'Vendor/x', name: 'x', scanned: false, warnings: 'off', optimize: 'default' },
    ];
    const next = rules.nextLibraries(config, config.scan, rows);
    assert.deepEqual(next, { scan: ['ThirdParty'], items: [{ path: 'ThirdParty/MQTT', sources: ['src/*.c'], optimize: '2' }, { path: 'Vendor/x' }, { path: 'ThirdParty/lwip', warnings: 'on' }] });
    assert.equal(rules.librariesChanged(config, next), true);
    const same = rules.nextLibraries(config, config.scan, [{ path: 'ThirdParty/MQTT', scanned: true, warnings: 'on', optimize: 'default' }, { path: 'ThirdParty/cJSON', scanned: true, warnings: 'off', optimize: 's' }, { path: 'Vendor/x', scanned: false, warnings: 'off', optimize: 'default' }]);
    assert.equal(rules.librariesChanged(config, same), false);
    assert.equal(rules.nextLibraries(undefined, [], []), undefined, 'an old project without libraries stays without them');
    assert.equal(rules.librariesChanged(undefined, rules.nextLibraries(undefined, [], [])), false);
    const enabled = rules.nextLibraries(undefined, ['ThirdParty', 'Lib'], []);
    assert.deepEqual(enabled, { scan: ['ThirdParty', 'Lib'] }); assert.equal(rules.librariesChanged(undefined, enabled), true);
});

test('hook argv reads as one line and board facts tolerate older packs', () => {
    assert.equal(rules.commandLine(['python3', 'tools/gen font.py', '--size', '12']), 'python3 "tools/gen font.py" --size 12');
    assert.deepEqual(rules.preBuildHooks({ manifest: {} }), []);
    assert.deepEqual(rules.boardFacts({ board: { id: 'x', name: 'y' } }).sources, undefined);
});

/* ---------- capacity and size list ---------- */

const sizeStubs = { './nodu-embedded-model': model };
const size = component('browser/nodu-size-view.js', 'SizeSection', {}, sizeStubs).exports;
const report = {
    flash: { used: 52000, size: 64512, total: 65536, reserved: 1024, percent: 80.6 }, ram: { used: 4000, size: 20480, percent: 19.5 },
    accounted: { flash: 0, ram: 0 }, padding: { flash: 0, ram: 0 }, sections: [],
    topSymbols: [
        { name: 'g_font12', bytes: 12000, section: '.rodata', file: 'App/oled_font12.c', address: '0x08001000', region: 'FLASH', aliases: [] },
        { name: 'HAL_RCC_OscConfig', bytes: 1400, section: '.text', file: 'Drivers/STM32F1xx_HAL_Driver/Src/stm32f1xx_hal_rcc.c', address: '0x08002000', region: 'FLASH', aliases: [] },
        { name: '_printf_float', bytes: 900, section: '.text', file: 'libc_nano.a(lib_a-nano-vfprintf_float.o)', address: '0x08003000', region: 'FLASH', aliases: [] },
        { name: 'g_rx', bytes: 512, section: '.bss', file: 'ThirdParty/MQTTPacket/src/MQTTPacket.c', address: '0x20000000', region: 'RAM', aliases: [] },
        { name: '_heap', bytes: 512, section: '.heap', file: null, address: '0x20001000', region: 'RAM', aliases: [] },
    ],
    topFiles: [
        { file: 'App/oled_font12.c', flash: 12000, ram: 0, library: '工程代码' },
        { file: 'Drivers/STM32F1xx_HAL_Driver/Src/stm32f1xx_hal_rcc.c', flash: 3000, ram: 0, library: 'HAL' },
        { file: 'ThirdParty/MQTTPacket/src/MQTTPacket.c', flash: 2000, ram: 512, library: 'MQTTPacket' },
    ],
    libraries: [{ name: '工程代码', kind: 'project', flash: 30000, ram: 2000 }, { name: 'HAL', kind: 'hal', flash: 15000, ram: 100 }, { name: 'MQTTPacket', kind: 'library', flash: 2000, ram: 512 }],
};
const capacity = { FLASH: report.flash, RAM: report.ram };

test('the Flash meter separates used, free and the reserved tail', () => {
    assert.deepEqual(size.capacitySegments({ used: 32768, size: 64512, total: 65536, reserved: 1024, percent: 50.8 }), { used: 50, reserved: 1.5625 });
    assert.deepEqual(size.capacitySegments({ used: 100, size: 200, percent: 50 }), { used: 50, reserved: 0 });
    const c = component('browser/nodu-size-view.js', 'CapacityMeters', { capacity }, sizeStubs); c.render();
    const meter = c.find(n => n.props?.role === 'meter' && n.props['aria-label'].startsWith('Flash'));
    assert.equal(meter.props['aria-label'], 'Flash 已用 80.6%，末尾 1.0 KB 保留');
    assert.ok(c.find(n => n.props?.className === 'nodu-c-meter-reserved'));
    assert.ok(c.text().includes('保留 1.0 KB'));
    const ram = c.find(n => n.props?.role === 'meter' && n.props['aria-label'].startsWith('RAM'));
    assert.equal(ram.props['aria-label'], 'RAM 已用 19.5%');
});

test('only project and library sources are offered for opening', () => {
    assert.equal(size.sourceFile('App/oled_font12.c', report), 'App/oled_font12.c');
    assert.equal(size.sourceFile('ThirdParty/MQTTPacket/src/MQTTPacket.c', report), 'ThirdParty/MQTTPacket/src/MQTTPacket.c');
    assert.equal(size.sourceFile('Drivers/STM32F1xx_HAL_Driver/Src/stm32f1xx_hal_rcc.c', report), undefined);
    assert.equal(size.sourceFile('libc_nano.a(x.o)', report), undefined);
    assert.equal(size.sourceFile('/abs/main.c', report), undefined);
    assert.equal(size.sourceFile(null, report), undefined);
});

test('the size list opens by itself at 80 % Flash and lists symbols and files with source links', () => {
    const opened = [], toggles = [];
    const props = { capacity, report, loading: false, error: '', open: undefined, toggle: value => toggles.push(value), reveal: file => opened.push(file) };
    const c = component('browser/nodu-size-view.js', 'SizeSection', props, sizeStubs); c.render();
    const toggle = c.find(n => n.type === 'button' && n.props['aria-controls'] === 'nodu-size-details');
    assert.equal(toggle.props['aria-expanded'], true);
    assert.ok(c.text().includes('最大符号') && c.text().includes('最大文件'));
    c.button('打开 App/oled_font12.c').props.onClick();
    c.button('打开 ThirdParty/MQTTPacket/src/MQTTPacket.c').props.onClick();
    assert.deepEqual(opened, ['App/oled_font12.c', 'ThirdParty/MQTTPacket/src/MQTTPacket.c']);
    assert.equal(c.button('打开 Drivers/STM32F1xx_HAL_Driver/Src/stm32f1xx_hal_rcc.c'), undefined, 'SDK files are not links');
    assert.ok(c.text().includes('链接脚本'), 'linker fill has no file');
    toggle.props.onClick(); assert.deepEqual(toggles, [false]);
    const low = component('browser/nodu-size-view.js', 'SizeSection', { ...props, capacity: { FLASH: { ...report.flash, percent: 40 }, RAM: report.ram }, report: undefined }, sizeStubs); low.render();
    assert.equal(low.find(n => n.props?.['aria-controls'] === 'nodu-size-details').props['aria-expanded'], false);
    assert.equal(low.find(n => n.props?.id === 'nodu-size-details'), undefined);
    const failed = component('browser/nodu-size-view.js', 'SizeSection', { ...props, report: undefined, error: '没有可用的编译结果' }, sizeStubs); failed.render();
    assert.ok(failed.find(n => n.props?.role === 'alert' && failed.text(n) === '没有可用的编译结果'));
});

/* ---------- project settings ---------- */

const dialogStubs = {
    '@theia/core/lib/browser/dialogs/react-dialog': { ReactDialog: class { addClass() {} } },
    './nodu-embedded-model': model, './nodu-select': { NoduSelect: 'nodu-select' },
    './nodu-project-target': { renderProjectFamilyNavigation: () => null },
    './nodu-settings-rules': rules,
};
function settings({ manifest = {}, chip = F103, board = {}, dirs = {}, setResult, status = {} } = {}) {
    const calls = [], opened = [], external = [];
    const project = {
        path: '/work/demo', name: 'demo', preset: 'debug', trusted: true,
        manifest: { target: { mcu: 'STM32F103C8Tx', board: 'bluepill', vendor: 'st' }, ...manifest },
        chip: { id: 'STM32F103C8Tx', name: 'STM32F103C8T6', flash: chip, ram: { size: 20480 } },
        board: { id: 'bluepill', name: 'Blue Pill', ...board }, ...status,
    };
    const m = {
        project, busy: false, keilError: '', changed: [],
        call: async (method, args) => { calls.push([method, args]); return setResult ?? project; },
        settingsChanged(next) { this.changed.push(next); },
    };
    let closed = 0;
    const c = component('browser/nodu-project-dialogs.js', 'ProjectSettings', {
        model: m, close: () => { closed++; }, openManifest: async () => { opened.push('nodu.json'); },
        listDirs: async dir => dirs[dir] ?? [], openExternal: url => external.push(url), upgradeBuildFiles: async () => { opened.push('upgrade'); },
    }, dialogStubs);
    c.render();
    const page = name => { c.find(n => n.props?.role === 'tab' && c.text(n) === name).props.onClick(); c.render(); };
    const submit = async () => { c.find(n => n.type === 'form').props.onSubmit({ preventDefault() {} }); await c.flush(); };
    return { c, calls, opened, external, page, submit, closed: () => closed, model: m };
}

test('settings are three keyboard-reachable pages; arrows move between them', () => {
    const s = settings();
    const tabs = s.c.all(n => n.props?.role === 'tab');
    assert.deepEqual(tabs.map(t => s.c.text(t)), ['常规', '构建', '下载与调试']);
    assert.deepEqual(tabs.map(t => t.props.tabIndex), [0, -1, -1]);
    tabs[0].props.onKeyDown({ key: 'ArrowDown', preventDefault() {}, currentTarget: { parentElement: null } }); s.c.render();
    assert.equal(s.c.find(n => n.props?.role === 'tab' && n.props['aria-selected']).props.id, 'nodu-settings-tab-build');
});

test('the build page offers the size-first debug preset and saves it', async () => {
    const s = settings();
    s.page('构建');
    const preset = s.c.labelled('构建配置');
    assert.deepEqual(preset.props.options.map(o => o.value), ['debug', 'size-debug', 'release']);
    assert.deepEqual(preset.props.options[1], { value: 'size-debug', label: '体积优先调试', detail: '-Os -g3' });
    preset.props.onChange('size-debug'); s.c.render();
    await s.submit();
    const [method, args] = s.calls[0];
    assert.equal(method, 'setProjectOptions');
    assert.equal(args.options.preset, 'size-debug');
    assert.equal('libraries' in args.options, false, 'unchanged libraries are not sent');
    assert.equal('reserveTailKiB' in args.options, false, 'an unchanged reserve is not sent');
    assert.equal(s.closed(), 1); assert.equal(s.model.changed.length, 1);
});

test('the Flash reserve uses erase-unit choices with start addresses and is sent only when changed', async () => {
    const s = settings();
    s.page('下载与调试');
    const select = s.c.labelled('Flash 末尾保留区');
    assert.equal(select.props.options[0].label, '不保留');
    assert.deepEqual(select.props.options[1], { value: 1, label: '1 KB', detail: '0x0800FC00' });
    select.props.onChange('2'); s.c.render();
    assert.ok(s.c.text().includes('0x0800F800 – 0x0800FFFF'));
    assert.ok(s.c.text().includes('程序可用 62 KB'));
    await s.submit();
    assert.equal(s.calls[0][1].options.reserveTailKiB, 2);
    const clear = settings({ manifest: { flash: { reserveTailKiB: 1 } } });
    clear.page('下载与调试'); clear.c.labelled('Flash 末尾保留区').props.onChange('0'); clear.c.render();
    await clear.submit();
    assert.equal(clear.calls[0][1].options.reserveTailKiB, null, 'removing the reserve deletes the field');
    const f407 = settings({ chip: F407 });
    f407.page('下载与调试');
    assert.deepEqual(f407.c.labelled('Flash 末尾保留区').props.options.slice(1, 3).map(o => [o.value, o.detail]), [[128, '0x080E0000'], [256, '0x080C0000']]);
});

test('scanned libraries list with warning and optimisation choices; edits save as build.libraries', async () => {
    const s = settings({ manifest: { build: { libraries: { scan: ['ThirdParty', 'Lib'] } } }, dirs: { ThirdParty: ['MQTTPacket'], Lib: ['oled'] } });
    s.page('构建'); await s.c.flush();
    assert.deepEqual(s.c.all(n => n.type === 'th' && n.props.scope === 'row').map(n => n.props.title), ['ThirdParty/MQTTPacket', 'Lib/oled']);
    s.c.labelled('MQTTPacket 编译警告').props.onChange('on');
    s.c.labelled('oled 优化').props.onChange('s'); s.c.render();
    await s.submit();
    assert.deepEqual(s.calls[0][1].options.libraries, { scan: ['ThirdParty', 'Lib'], items: [{ path: 'ThirdParty/MQTTPacket', warnings: 'on' }, { path: 'Lib/oled', optimize: 's' }] });
});

test('an old project can turn on the convention directories', async () => {
    const s = settings({ dirs: { ThirdParty: ['cJSON'] } });
    s.page('构建'); await s.c.flush();
    const toggle = s.c.find(n => n.type === 'input' && n.props.type === 'checkbox');
    assert.match(s.c.text(s.c.find(n => n.type === 'label' && s.c.text(n).includes('自动识别'))), /ThirdParty\/、Lib\//);
    assert.equal(toggle.props.checked, false);
    assert.ok(s.c.text().includes('未启用'));
    toggle.props.onChange({ currentTarget: { checked: true } }); await s.c.flush();
    assert.ok(s.c.find(n => n.type === 'th' && n.props.title === 'ThirdParty/cJSON'));
    await s.submit();
    assert.deepEqual(s.calls[0][1].options.libraries, { scan: ['ThirdParty', 'Lib'] });
});

test('hooks are read-only with their command; editing goes to nodu.json', async () => {
    const s = settings({ manifest: { build: { hooks: { preBuild: [{ name: 'font', run: ['python3', 'tools/generate_font12.py'], timeoutSec: 60 }] } } } });
    s.page('构建');
    assert.ok(s.c.text().includes('python3 tools/generate_font12.py'));
    assert.ok(s.c.text().includes('60 秒超时'));
    assert.equal(s.c.all(n => n.type === 'input' && n.props.value === 'python3 tools/generate_font12.py').length, 0, 'no editable hook fields');
    s.c.button('在 nodu.json 中编辑').props.onClick(); await s.c.flush();
    assert.deepEqual(s.opened, ['nodu.json']);
});

test('board facts show clock and BOOT notes, unverified marks and source links', () => {
    const s = settings({ board: {
        clock: { source: 'HSE × 9', note: '晶振失效时切到 HSI', verified: null },
        boot: { note: 'BOOT0 接 1 后复位', verified: '2026-12-06 原理图核对' },
        sources: [{ title: '核心板原理图', url: 'https://example.invalid/schematic.pdf', checked: '2026-12-06' }, { title: 'RM0008' }],
    } });
    const text = s.c.text();
    assert.ok(text.includes('HSE × 9') && text.includes('晶振失效时切到 HSI') && text.includes('BOOT0 接 1 后复位'));
    assert.ok(text.includes('未核对') && text.includes('已核对'));
    s.c.button('核心板原理图').props.onClick();
    assert.deepEqual(s.external, ['https://example.invalid/schematic.pdf']);
    assert.equal(s.c.button('RM0008'), undefined, 'a source without a link is plain text');
});

test('upgradable build files and a manifest error are visible in settings', async () => {
    const s = settings({ status: { buildFiles: { version: 1, latest: 2, upgradable: true, modified: [], outdated: ['flash.reserveTailKiB'] },
        manifestError: { code: 'buildFilesOutdated', message: 'nodu.json 用到了 flash.reserveTailKiB，需要新版构建文件。' } } });
    assert.ok(s.c.find(n => n.props?.role === 'alert' && /需要新版构建文件/.test(s.c.text(n))));
    s.page('构建');
    assert.ok(s.c.text().includes('构建文件 v1，可升级到 v2'));
    s.c.button('升级构建文件…').props.onClick(); await s.c.flush();
    assert.deepEqual(s.opened, ['upgrade']);
});

test('a rejected save keeps the dialog open with the sidecar message', async () => {
    const s = settings();
    s.model.call = async () => { throw new Error('nodu.json：flash.reserveTailKiB = 3 不在擦除单元边界上。'); };
    await s.submit();
    assert.ok(s.c.find(n => n.props?.role === 'alert' && /擦除单元/.test(s.c.text(n))));
    assert.equal(s.closed(), 0);
});
