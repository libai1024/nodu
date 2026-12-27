// SPDX-License-Identifier: MIT
const { test } = require('node:test');
const assert = require('node:assert/strict');
const { component, deferred } = require('./fixtures/gui-harness.cjs');
const stubs = { '../../style/arduino-storage.css': {} };

async function panel(t, visible = true) {
    const data = { bytes: 1024 ** 3, shared: 20, retained: 10, cache: { bytes: 4096, files: 2, preview: 'stamp' },
        chips: { esp32c3: { state: 'absent', bytes: 0 }, esp32s3: { state: 'ready', bytes: 56789 } }, bundle: 'available' };
    const actions = [], cancellations = [];
    let reads = 0, output, disposed = false;
    const service = { storage: async () => { ++reads; return data; },
        maintain: async action => { actions.push(action); return { removed: 4096, repaired: 0 }; },
        cancel: async id => { cancellations.push(id); } };
    const completed = [];
    const model = { service, async maintenanceCompleted(action) { completed.push(action); }, onDidOutput(fn) { output = fn; return { dispose() { disposed = true; } }; } };
    const props = { model, visible };
    const c = component('browser/nodu-arduino-storage.js', 'ArduinoStoragePanel', props, stubs);
    c.render(); await c.flush(2);
    const click = label => {
        const node = c.button(label); assert.ok(node, label); assert.ok(!node.props.disabled, label);
        node.props.onClick({ currentTarget: { focus() {} } }); c.render();
    };
    t.after(() => { if (!disposed) c.unmount(); });
    return { c, click, props, actions, completed, cancellations, data, service, output, get reads() { return reads; }, get disposed() { return disposed; } };
}

test('history is broken out of retained only once, including with older backends', async t => {
    const p = await panel(t);
    p.data.retained = 9 * 1024 ** 2;
    p.c.render();
    assert.match(p.c.text(), /包含构建记录、下载和用户文件/);
    assert.match(p.c.text(), /9\.0 MiB/);
    p.data.historyBytes = 7 * 1024 ** 2;
    p.c.render();
    assert.match(p.c.text(), /构建历史/);
    assert.match(p.c.text(), /清理编译缓存时保留/);
    assert.match(p.c.text(), /7\.0 MiB/);
    assert.match(p.c.text(), /2\.0 MiB/);
    assert.doesNotMatch(p.c.text(), /9\.0 MiB/);
    assert.equal(p.actions.length, 0);
    p.data.historyBytes = 0;
    p.c.render();
    assert.doesNotMatch(p.c.text(), /构建历史/);
    assert.match(p.c.text(), /9\.0 MiB/);
});

test('storage is lazy and only the confirmed preview can remove files', async t => {
    const p = await panel(t, false);
    assert.equal(p.reads, 0);
    p.props.visible = true; p.c.render(); await p.c.flush();
    assert.equal(p.reads, 1); assert.match(p.c.text(), /1.00 GiB/);
    p.click('清理编译缓存'); assert.equal(p.actions.length, 0);
    assert.match(p.c.text(), /4.0 KiB/);
    const group = p.c.find(node => node.props.role === 'group');
    group.props.onKeyDown({ key: 'Escape', preventDefault() {}, stopPropagation() {} });
    p.c.render(); assert.equal(p.c.button('确认清理编译缓存'), undefined);
    p.click('清理编译缓存'); p.click('确认清理编译缓存');
    await p.c.flush();
    assert.equal(p.actions.length, 1);
    assert.equal(p.actions[0].preview, 'stamp');
    assert.deepEqual(Object.keys(p.actions[0]).sort(), ['kind', 'operationId', 'preview']);
    assert.equal(p.reads, 2); assert.match(p.c.text(), /已清理 4.0 KiB/);
});

test('an active repair filters foreign events, supports stop and refreshes after interruption', async t => {
    const p = await panel(t), work = deferred();
    p.service.maintain = action => { p.actions.push(action); return work.promise; };
    p.click('校验与修复 ESP32-S3'); p.click('确认校验并修复 ESP32-S3');
    const [{ operationId, kind, chip }] = p.actions;
    assert.equal(kind, 'repair'); assert.equal(chip, 'esp32s3');
    assert.equal(p.c.button('清理编译缓存').props.disabled, true);
    p.output({ operationId: 'unrelated', phase: 'preparing', line: 'other project' });
    p.c.render(); assert.doesNotMatch(p.c.text(), /other project/);
    p.output({ operationId, phase: 'preparing', line: '正在校验工具' });
    p.c.render(); assert.match(p.c.text(), /正在校验工具/);
    p.click('停止'); assert.deepEqual(p.cancellations, [operationId]);
    work.reject(new Error('已停止')); await p.c.flush();
    assert.equal(p.reads, 2); assert.match(p.c.text(), /已停止/);
    p.click('重试'); await p.c.flush(); assert.equal(p.reads, 3);
});

test('missing or external packages do not allow installation, closing cancels owned work', async t => {
    const p = await panel(t);
    for (const state of ['invalid', 'missing', 'external']) {
        p.data.bundle = state; p.c.render();
        assert.equal(p.c.button('准备 ESP32-C3').props.disabled, true);
        assert.equal(p.c.button('校验与修复 ESP32-S3').props.disabled, true);
    }
    p.data.bundle = 'available'; p.c.render();
    const work = deferred();
    p.service.maintain = action => { p.actions.push(action); return work.promise; };
    p.click('准备 ESP32-C3'); p.click('确认准备 ESP32-C3'); p.c.unmount();
    assert.deepEqual(p.cancellations, [p.actions[0].operationId]);
    assert.equal(p.disposed, true);
    work.resolve({ repaired: 0, removed: 0 }); await p.c.flush();
    assert.equal(p.reads, 1);
});

test('only the base package offers local import, requires confirmation and refreshes on success', async t => {
    const p = await panel(t);
    assert.equal(p.c.button('选择文件…'), undefined);
    p.data.bundle = 'import'; p.data.pack = { name: 'expected.zip', size: 102400, installedSize: 102464, canDownload: false, installed: false, bytes: 0 };
    p.props.choosePack = async () => undefined;
    p.c.render(); assert.equal(p.c.button('准备 ESP32-C3').props.disabled, true);
    p.click('选择文件…'); await p.c.flush(); assert.equal(p.actions.length, 0);
    assert.equal(p.c.button('确认导入 ESP32 离线包'), undefined);
    p.props.choosePack = async () => '/user/离线文档/ESP32.zip'; p.c.render();
    p.click('选择文件…'); await p.c.flush(); assert.equal(p.actions.length, 0);
    assert.match(p.c.text(), /ESP32.zip/); assert.doesNotMatch(p.c.text(), /离线文档/);
    p.data.bundle = 'available'; p.data.pack.installed = true;
    p.click('确认导入 ESP32 离线包'); await p.c.flush();
    assert.equal(p.actions[0].kind, 'import'); assert.equal(p.actions[0].file, '/user/离线文档/ESP32.zip');
    assert.deepEqual(p.completed, p.actions);
    assert.match(p.c.text(), /离线包已导入/); assert.ok(p.c.button('重新导入…'));
    assert.equal(p.c.button('准备 ESP32-C3').props.disabled, false);
});

test('optional ESP32 download shows transfer and required space, requires consent and forwards no URL or filename', async t => {
    const p = await panel(t);
    assert.equal(p.c.button('下载并安装…'), undefined);
    p.data.bundle = 'import'; p.data.pack = { name: 'matched.zip', size: 1024 ** 3, installedSize: 2 * 1024 ** 3,
        installed: false, bytes: 0, canDownload: false };
    p.c.render(); assert.equal(p.c.button('下载并安装…'), undefined);
    p.data.pack.canDownload = true; p.c.render();
    p.click('下载并安装…'); assert.equal(p.actions.length, 0);
    assert.match(p.c.text(), /GitHub.*matched.zip.*1.00 GiB.*3.00 GiB.*2.00 GiB/);
    p.click('取消'); assert.equal(p.actions.length, 0);
    p.click('下载并安装…'); p.data.pack.installed = true; p.data.bundle = 'available';
    p.click('确认下载并安装 ESP32'); await p.c.flush();
    assert.equal(p.actions.length, 1); assert.equal(p.actions[0].kind, 'download');
    assert.deepEqual(Object.keys(p.actions[0]).sort(), ['kind', 'operationId']);
    assert.deepEqual(p.completed, p.actions);
    assert.match(p.c.text(), /离线包已安装/); assert.ok(p.c.button('重新下载…'));
    assert.equal(p.c.button('准备 ESP32-C3').props.disabled, false);
});

test('partial packs explain recovery without offering a download to legacy installations', async t => {
    const p = await panel(t);
    p.data.bundle = 'import';
    p.data.pack = { name: 'local.zip', size: 1000, installedSize: 2000, installed: false, canDownload: true, bytes: 100 };
    p.c.render(); assert.match(p.c.text(), /不完整|已变化/); assert.ok(p.c.button('重新下载…'));assert.ok(p.c.button('重新导入…'));
    p.data.pack.canDownload = false; p.c.render(); assert.ok(p.c.button('重新导入…'));
    assert.equal(p.c.button('重新下载…'), undefined);
    assert.doesNotMatch(p.c.text(), /重新下载|下载并安装|下载大小/);
});
