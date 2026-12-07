// SPDX-License-Identifier: MIT
// Font tables in the build's preparation phase and host unit tests (`test`), through the
// backend, the shared service and the sidecar with the real Arm GCC and the host compiler.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const { prepare, start } = require('./observe-harness.cjs');

const skip = prepare();
const hostCompiler = ['cc', 'clang', 'gcc'].some(c => spawnSync(c, ['--version'], { stdio: 'ignore' }).status === 0);

const UI = `#include "main.h"
#include "oled_font12.h"

const char *const kTitle = "温度 ℃ 已连接";
const char *const kLimit = "≤ 上限";

unsigned ui_glyph_count(void)
{
    return (unsigned)g_font12.count;
}
`;

test('fonts are generated before configure and their warnings reach the build diagnostics', { skip, timeout: 600_000 }, async t => {
    const h = await start(t);
    const project = (await h.createProject('fonts_demo')).path;
    fs.mkdirSync(path.join(project, 'App'), { recursive: true });
    fs.writeFileSync(path.join(project, 'App/ui.c'), UI);
    const font = { name: 'font12', font: 'builtin:12', scan: ['App/*.c'], output: 'App/oled_font12.c', symbol: 'g_font12' };
    await assert.rejects(h.call('setProjectOptions', { path: project, options: { fonts: [{ ...font, colour: 'red' }] } }), { code: 'badManifest' });
    await h.call('setProjectOptions', { path: project, options: { fonts: [font] } });

    await t.test('standalone generateKeil prepares fonts before CMake configures an unbuilt project', async () => {
        const keilProj = (await h.createProject('fonts_keil_only')).path;
        fs.mkdirSync(path.join(keilProj, 'App'), { recursive: true });
        fs.writeFileSync(path.join(keilProj, 'App/ui.c'), UI);
        await h.call('setProjectOptions', { path: keilProj, options: { fonts: [font] } });
        assert.equal(fs.existsSync(path.join(keilProj, 'App/oled_font12.c')), false);
        const generatedKeil = await h.call('generateKeil', { path: keilProj });
        assert.equal(generatedKeil.created, true);
        assert.ok(fs.existsSync(path.join(keilProj, 'App/oled_font12.c')), 'generateKeil ran prepare: true');
        const uvprojx = fs.readFileSync(path.join(keilProj, 'MDK-ARM/Nodu.uvprojx'), 'utf8');
        assert.ok(uvprojx.includes('..\\App\\oled_font12.c'), 'generated font source entered .uvprojx on first generation');
    });

    await t.test('generateFonts writes the table and reports missing glyphs', async () => {
        const generated = await h.call('generateFonts', { path: project });
        const [item] = generated.fonts;
        assert.equal(item.name, 'font12');
        assert.equal(item.output, 'App/oled_font12.c');
        assert.equal(item.changed, true);
        assert.ok(item.glyphs >= 9 && item.bytes > 0, JSON.stringify(item));
        assert.ok(item.warnings.some(w => w.code === 'missingGlyphs'), 'builtin:12 has no ≤');
        assert.ok(fs.existsSync(path.join(project, 'App/oled_font12.h')));
        assert.equal((await h.call('generateFonts', { path: project })).fonts[0].changed, false);
    });

    await t.test('a build regenerates the table after a source change and links it', async () => {
        fs.writeFileSync(path.join(project, 'App/ui.c'), UI.replace('已连接', '已断开'));
        const built = await h.call('build', { path: project });
        assert.equal(built.ok, true, JSON.stringify(built.diagnostics));
        assert.equal(built.fonts?.[0]?.changed, true, 'the new character 断 was added before configure');
        assert.match(fs.readFileSync(path.join(project, 'App/oled_font12.c'), 'utf8'), /U\+65AD/);
        const warning = built.diagnostics.find(d => d.source === 'font');
        assert.equal(warning?.severity, 'warning');
        assert.equal(warning.code, 'missingGlyphs');
        assert.ok(built.warnings >= 1);
    });

    await t.test('a font that cannot be loaded fails the build in phase font', async () => {
        await h.call('setProjectOptions', { path: project, options: { fonts: [{ ...font, font: 'fonts/missing.bdf' }] } });
        const failed = await h.call('build', { path: project });
        assert.equal(failed.ok, false);
        assert.equal(failed.phase, 'font');
        assert.equal(failed.code, 'fontNotFound');
        assert.ok(failed.diagnostics.some(d => d.source === 'font' && d.severity === 'error'));
    });
});

test('host unit tests return structured results', { skip: skip || (!hostCompiler && 'no host C compiler'), timeout: 600_000 }, async t => {
    const h = await start(t);
    const project = (await h.createProject('host_tests')).path;
    const none = await h.call('test', { path: project });
    assert.equal(none.ok, false);
    assert.equal(none.unavailable.code, 'noTests');

    await h.call('addComponent', { path: project, id: 'host-test', apply: true });
    fs.writeFileSync(path.join(project, 'tests/test_math.c'), `#include "nodu_test.h"
NODU_TEST(math_adds)
{
    NODU_EXPECT_EQ_INT(1 + 1, 2);
}
NODU_TEST(math_fails)
{
    NODU_EXPECT_EQ_INT(2 * 2, 5);
}
`);
    const result = await h.call('test', { path: project });
    assert.equal(result.ok, false);
    const byName = Object.fromEntries(result.cases.map(c => [c.name, c]));
    assert.equal(byName.math_adds.ok, true);
    assert.equal(byName.math_fails.ok, false);
    assert.match(byName.math_fails.failures[0].file, /tests\/test_math\.c$/);
    assert.equal(byName.math_fails.failures[0].line, 8);
    assert.equal(result.failed, 1);
    assert.equal(result.total, result.cases.length);
    assert.ok(Array.isArray(result.sanitizers));
    assert.ok(h.events.some(e => e.event === 'test.output' && e.data.phase === 'run' && e.data.path === project));

    const filtered = await h.call('test', { path: project, filter: 'math_adds' });
    assert.equal(filtered.ok, true);
    assert.deepEqual(filtered.cases.map(c => c.name), ['math_adds']);
    await assert.rejects(h.call('test', { path: project, filter: 'a; rm -rf /' }), { code: 'badRequest' });

    fs.writeFileSync(path.join(project, 'tests/test_crash.c'), `#include <stdlib.h>
#include <string.h>
#include "nodu_test.h"
NODU_TEST(zz_crash)
{
    volatile int *p = NULL;
    *p = 1;
}
`);
    const crashed = await h.call('test', { path: project });
    const crash = crashed.cases.find(c => c.name === 'zz_crash');
    assert.equal(crash?.ok, false, JSON.stringify(crashed));
    assert.equal(crash.crashed, true);
    assert.equal(crashed.phase, 'run');
});
