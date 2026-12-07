// SPDX-License-Identifier: MIT
// Linked (Nodu + DACIR) projects build in the shared service's snapshot of the project. The
// snapshot carries the declared libraries, build.includeDirs and the Flash tail reserve; hooks
// and font generation would run in the snapshot instead of the project, so they are refused
// before anything runs.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { prepare, start } = require('./observe-harness.cjs');

const skip = prepare();

test('linked snapshot builds take libraries, include directories and the reserve along', { skip, timeout: 600_000 }, async t => {
    const h = await start(t);
    const created = await h.call('createWorkspace', { parent: h.root, name: 'linked', chip: 'STM32F103C8Tx', template: 'linked-hal72' });
    const project = created.path;
    const pulse = () => h.server.call('editorPulse', { path: project, clientId: 'components-linked-test', generation: 1, dirty: [] });
    await pulse();
    const heartbeat = setInterval(() => void pulse().catch(() => {}), 500);
    t.after(() => clearInterval(heartbeat));

    fs.mkdirSync(path.join(project, 'ThirdParty/minilib'), { recursive: true });
    fs.writeFileSync(path.join(project, 'ThirdParty/minilib/minilib.h'), '#ifndef MINILIB_H\n#define MINILIB_H\nint minilib_twice(int value);\n#endif\n');
    fs.writeFileSync(path.join(project, 'ThirdParty/minilib/minilib.c'), '#include "minilib.h"\nint minilib_twice(int value) { int unused; return value * 2; }\n');
    fs.mkdirSync(path.join(project, 'Config'), { recursive: true });
    fs.writeFileSync(path.join(project, 'Config/app_config.h'), '#define APP_FACTOR 21\n');
    fs.writeFileSync(path.join(project, 'App/linked_use.c'), '#include "app_config.h"\n#include "minilib.h"\nint linked_answer(void) { return minilib_twice(APP_FACTOR); }\n');
    const manifest = JSON.parse(fs.readFileSync(path.join(project, 'nodu.json'), 'utf8'));
    assert.deepEqual(manifest.build.libraries?.scan, ['ThirdParty', 'Lib'], 'new projects scan the library folders');
    await h.call('setProjectOptions', { path: project, options: { includeDirs: ['Config'], reserveTailKiB: 1 } });

    const built = await h.call('build', { path: project });
    assert.equal(built.ok, true, JSON.stringify(built.diagnostics ?? built));
    assert.ok(built.snapshotPath, 'built in the shared snapshot');
    for (const file of ['ThirdParty/minilib/minilib.c', 'Config/app_config.h']) assert.ok(fs.existsSync(path.join(built.snapshotPath, file)), file);
    const snapshot = JSON.parse(fs.readFileSync(path.join(built.snapshotPath, 'nodu.json'), 'utf8'));
    assert.deepEqual(snapshot.flash, { reserveTailKiB: 1 });
    assert.deepEqual(snapshot.build.includeDirs, ['Config']);
    assert.equal(built.capacity.FLASH.reserved, 1024, 'the snapshot build knows the reserve');
    assert.ok(!built.diagnostics.some(d => /minilib/.test(d.file ?? '') && d.severity === 'warning'), 'library warnings are off by default');

    const marker = path.join(project, 'hook-ran');
    await h.call('setProjectOptions', { path: project, options: { hooks: [{ name: 'gen', run: ['/usr/bin/touch', marker] }] } });
    await assert.rejects(h.call('build', { path: project }), { code: 'linkedPrepareUnsupported' });
    assert.ok(!fs.existsSync(marker), 'no hook ran anywhere');
    await h.call('setProjectOptions', { path: project, options: { hooks: null, fonts: [{ name: 'f', font: 'builtin:12', scan: ['App/*.c'], output: 'App/f.c', symbol: 'g_f' }] } });
    await assert.rejects(h.call('build', { path: project }), { code: 'linkedPrepareUnsupported' });
    assert.ok(!fs.existsSync(path.join(project, 'App/f.c')));
});
