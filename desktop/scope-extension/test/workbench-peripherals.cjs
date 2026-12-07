// SPDX-License-Identifier: MIT
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const os = require('node:os');
const path = require('node:path');
const { handlePeripherals, integratePeripheralMain } = require('../lib/node/nodu-peripherals');
const { parseWiring, validateWiring, detectPeripheralResources, generatePeripheralConfig } = require('../lib/node/nodu-peripheral-wiring');
const { newPeripheral } = require('../lib/common/nodu-peripheral');
const main = '#include "main.h"\nint main(void)\n{\n    HAL_Init();\n    SystemClock_Config();\n    while (1) { }\n}\n';
const wiring = (...components) => parseWiring({ schema: 1, components, reservations: [] });
async function fixture(t) {
    const root = await fs.mkdtemp(path.join(os.tmpdir(), 'nodu-peripheral-'));
    t.after(() => fs.rm(root, { recursive: true, force: true }));
    await fs.mkdir(path.join(root, 'Core/Src'), { recursive: true });
    await fs.mkdir(path.join(root, 'Board'));
    await fs.writeFile(path.join(root, 'Core/Src/main.c'), main);
    const host = { project: { path: root, chip: { id: 'STM32F103C8Tx' }, manifest: { target: { board: 'chip-f103c8@1' }, monitor: { baud: 115200 } }, flashMethod: 'stlink' },
        resources: path.resolve(__dirname, '../resources/stm32'), dataDir: path.join(root, 'data'), toolkit: '', emit() {}, request: async () => { throw Error('unexpected request'); } };
    return { root, host, call: (action, args = {}) => handlePeripherals(`peripherals.${action}`, { path: root, ...args }, host) };
}
test('I2C components share one bus with distinct addresses and no hardware timer claim', () => {
    const config = wiring(newPeripheral('ssd1306', 1), newPeripheral('bh1750', 1));
    const result = validateWiring('STM32F103C8Tx', config);
    assert.deepEqual(result.errors, []);
    assert.equal(result.resources.filter(r => r.resource === 'GPIO:PB6').length, 1);
    assert(!result.resources.some(r => r.resource.startsWith('TIMER:')));
    assert.match(generatePeripheralConfig(config.components), /NODU_BH1750/);
});
test('GPIO, address, bus wiring, package, UART and timer resource conflicts are reported', () => {
    const display = newPeripheral('ssd1306', 1);
    const duplicate = { ...display, id: 'second' };
    assert(validateWiring('STM32F103C8Tx', wiring(display, duplicate)).errors.some(e => /地址/.test(e.message)));
    assert(validateWiring('STM32F103C8Tx', wiring(display, { ...newPeripheral('bh1750', 1), scl: 'PB10' })).errors.some(e => /不一致/.test(e.message)));
    assert(validateWiring('STM32F103C8Tx', wiring({ ...newPeripheral('relay', 1), pin: 'PA13' })).errors.some(e => /冲突/.test(e.message)));
    assert(validateWiring('STM32F103C8Tx', wiring({ ...newPeripheral('relay', 1), pin: 'PE2' })).errors.some(e => /封装/.test(e.message)));
    const config = wiring(newPeripheral('dht11', 1));
    config.reservations = [{ resource: 'TIMER:TIM2', owner: 'motor' }, { resource: 'UART:USART1', owner: 'modem' }];
    const detected = [{ resource: 'TIMER:TIM2', owner: 'encoder' }, { resource: 'UART:USART1', owner: 'console' }, { resource: 'GPIO:PB8', owner: 'button' }];
    assert.equal(validateWiring('STM32F103C8Tx', config, detected).errors.length, 3);
});
test('component inputs reject C injection, unreviewed versions and invalid signal/frequency configuration', () => {
    assert.throws(() => wiring({ ...newPeripheral('relay', 1), id: 'x";evil()' }));
    assert.throws(() => wiring({ ...newPeripheral('relay', 1), version: '999' }));
    assert.throws(() => wiring({ ...newPeripheral('buzzer', 1), frequencyHz: 0 }));
    assert(validateWiring('STM32F407ZGTx', wiring({ ...newPeripheral('relay', 1), signal3v3: false })).errors.length);
    assert.equal(wiring({ ...newPeripheral('relay', 1), bus: 'unexpected' }).components[0].bus, undefined);
});
test('resource scan follows standard HAL pin macros, UART and timer instances', async t => {
    const f = await fixture(t);
    await fs.writeFile(path.join(f.root, 'Board/board.h'), '#define SENSOR_PIN GPIO_PIN_8\n#define SENSOR_PORT GPIOB\n');
    await fs.writeFile(path.join(f.root, 'Board/board.c'), 'huart.Instance = USART1;\nhtim.Instance = TIM2;\nGPIO_InitTypeDef init;\ninit.Pin = SENSOR_PIN;\nHAL_GPIO_Init(SENSOR_PORT, &init);');
    const detected = await detectPeripheralResources(f.root);
    assert.deepEqual(detected.map(r => r.resource).sort(), ['GPIO:PB8', 'TIMER:TIM2', 'UART:USART1']);
});
test('main integration is idempotent, preserves surrounding edits, and refuses edited generated blocks', () => {
    const integrated = integratePeripheralMain(main, true);
    assert.equal(integratePeripheralMain(integrated, true), integrated);
    const userEdit = integrated.replace('while (1)', '/* business code */\n    while (1)');
    assert.match(integratePeripheralMain(userEdit, true), /business code/);
    assert.throws(() => integratePeripheralMain(integrated.replace('Error_Handler();', 'custom_error();'), true), /已修改/);
    assert(!integratePeripheralMain(userEdit, false).includes('NODU PERIPHERALS'));
});
test('preview/apply writes versioned drivers, keeps a backup, and updates around user main edits', async t => {
    const f = await fixture(t);
    const config = wiring(newPeripheral('dht11', 1));
    const preview = await f.call('preview', { wiring: config });
    assert.deepEqual(preview.errors, []);
    const applied = await f.call('apply', { wiring: config, token: preview.token });
    assert.equal(applied.integrated, true);
    assert.deepEqual(applied.modifiedFiles, []);
    assert.equal(await fs.readFile(path.join(applied.backup, 'Core/Src/main.c'), 'utf8'), main);
    const mainPath = path.join(f.root, 'Core/Src/main.c');
    await fs.appendFile(mainPath, '\n/* user business code */\n');
    const updated = wiring({ ...config.components[0], pin: 'PB9' });
    const next = await f.call('preview', { wiring: updated });
    await f.call('apply', { wiring: updated, token: next.token });
    assert.match(await fs.readFile(mainPath, 'utf8'), /user business code/);
    assert.match(await fs.readFile(path.join(f.root, 'App/NoduPeripherals/nodu_peripheral_config.c'), 'utf8'), /GPIO_PIN_9/);
});
test('stale preview and modified generated source never overwrite user changes', async t => {
    const f = await fixture(t), config = wiring(newPeripheral('relay', 1));
    const preview = await f.call('preview', { wiring: config });
    await fs.appendFile(path.join(f.root, 'Core/Src/main.c'), '\n/* edit */');
    await assert.rejects(f.call('apply', { wiring: config, token: preview.token }), /重新预览/);
    const fresh = await f.call('preview', { wiring: config });
    await f.call('apply', { wiring: config, token: fresh.token });
    const driver = path.join(f.root, 'App/NoduPeripherals/nodu_peripherals.c');
    await fs.appendFile(driver, '\n/* customized */');
    const blocked = await f.call('preview', { wiring: config });
    assert(blocked.errors.some(e => /已被编辑/.test(e.message)));
    await assert.rejects(f.call('apply', { wiring: config, token: blocked.token }), /已被编辑/);
    assert.match(await fs.readFile(driver, 'utf8'), /customized/);
});
test('previous component versions remain readable and upgrade through an explicit preview', async t => {
    const f = await fixture(t), config = wiring(newPeripheral('relay', 1));
    const preview = await f.call('preview', { wiring: config });
    await f.call('apply', { wiring: config, token: preview.token });
    const previous = structuredClone(config);
    previous.components[0].version = '0.9.0';
    await fs.writeFile(path.join(f.root, 'nodu-peripherals.json'), JSON.stringify(previous, null, 2) + '\n');
    assert.equal((await f.call('status')).wiring.components[0].version, '0.9.0');
    await assert.rejects(f.call('prepareTest', { component: config.components[0].id }), /版本更新/);
    const upgrade = await f.call('preview', { wiring: config });
    assert.deepEqual(upgrade.errors, []);
    const result = await f.call('apply', { wiring: config, token: upgrade.token });
    assert.equal(result.wiring.components[0].version, '1.0.0');
});
test('symlinks cannot redirect generated writes outside the project', async t => {
    const f = await fixture(t), outside = await fs.mkdtemp(path.join(os.tmpdir(), 'nodu-peripheral-outside-'));
    t.after(() => fs.rm(outside, { recursive: true, force: true }));
    await fs.symlink(outside, path.join(f.root, 'App'), 'dir');
    await assert.rejects(f.call('preview', { wiring: wiring(newPeripheral('relay', 1)) }), /符号链接/);
    assert.deepEqual(await fs.readdir(outside), []);
});
test('interrupted application rolls back from its journal before the next operation', async t => {
    const f = await fixture(t);
    await fs.mkdir(path.join(f.root, '.nodu'));
    const after = main + '\n/* transaction write */';
    await fs.writeFile(path.join(f.root, 'Core/Src/main.c'), after);
    await fs.writeFile(path.join(f.root, '.nodu/peripheral-transaction.json'), JSON.stringify({ schema: 1, id: 'test', files: [{ path: 'Core/Src/main.c', before: main, after }] }));
    await f.call('status');
    assert.equal(await fs.readFile(path.join(f.root, 'Core/Src/main.c'), 'utf8'), main);
    await assert.rejects(fs.stat(path.join(f.root, '.nodu/peripheral-transaction.json')), { code: 'ENOENT' });
});
test('a crashed empty lock is recovered while a live owner blocks concurrent updates', async t => {
    const f = await fixture(t);
    await fs.mkdir(path.join(f.root, '.nodu'));
    const lock = path.join(f.root, '.nodu/peripheral-write.lock');
    await fs.writeFile(lock, '');
    const old = new Date(Date.now() - 60000);
    await fs.utimes(lock, old, old);
    assert.equal((await f.call('status')).wiring.schema, 1);
    await fs.writeFile(lock, JSON.stringify({ pid: process.pid, token: 'other-window' }));
    await assert.rejects(f.call('status'), /另一个窗口/);
    assert.equal(JSON.parse(await fs.readFile(lock, 'utf8')).token, 'other-window');
});
test('recovery preserves user edits made after an interrupted transaction', async t => {
    const f = await fixture(t);
    await fs.mkdir(path.join(f.root, '.nodu'));
    const user = main + '\n/* later user edit */';
    await fs.writeFile(path.join(f.root, 'Core/Src/main.c'), user);
    await fs.writeFile(path.join(f.root, '.nodu/peripheral-transaction.json'), JSON.stringify({ schema: 1, id: 'test', files: [{ path: 'Core/Src/main.c', before: main, after: main + '\n/* transaction */' }] }));
    await assert.rejects(f.call('status'), /人工合并/);
    assert.equal(await fs.readFile(path.join(f.root, 'Core/Src/main.c'), 'utf8'), user);
});
test('test preparation creates a separate project, builds through the host, and never flashes', async t => {
    const f = await fixture(t), config = wiring(newPeripheral('buzzer', 1));
    const preview = await f.call('preview', { wiring: config });
    await f.call('apply', { wiring: config, token: preview.token });
    const originalMain = await fs.readFile(path.join(f.root, 'Core/Src/main.c'), 'utf8');
    const calls = [];
    f.host.request = async (method, args) => {
        calls.push(method);
        if (method === 'createProject') {
            const root = path.join(args.parent, args.name);
            await fs.mkdir(path.join(root, 'Core/Src'), { recursive: true });
            await fs.writeFile(path.join(root, 'Core/Src/main.c'), main);
            return { path: root };
        }
        assert.equal(method, 'build');
        assert.notEqual(args.path, f.root);
        return { ok: true, artifact: { bundleSha256: 'a'.repeat(64) } };
    };
    const prepared = await f.call('prepareTest', { component: config.components[0].id });
    assert.deepEqual(calls, ['createProject', 'build']);
    assert.equal(prepared.build.ok, true);
    assert.match(await fs.readFile(path.join(prepared.path, 'Core/Src/main.c'), 'utf8'), /Nodu_PeripheralTest\(0/);
    assert.equal(await fs.readFile(path.join(f.root, 'Core/Src/main.c'), 'utf8'), originalMain);
});
