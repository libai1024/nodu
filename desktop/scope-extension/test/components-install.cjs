// SPDX-License-Identifier: MIT
// listComponents / addComponent through the backend, the shared service and the sidecar:
// the files match the reference installer of scripts/stm32-components.test.cjs for the same
// input, user changes are kept, the lock file records each install, and a project with every
// component builds with the real Arm GCC.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const crypto = require('node:crypto');
const { prepare, start } = require('./observe-harness.cjs');

const skip = prepare();
const sha256 = data => crypto.createHash('sha256').update(data).digest('hex');

// Reference behaviour, as documented in docs/stm32-components.md and implemented by the
// stand-in installer of scripts/stm32-components.test.cjs (same substitution and edit rules).
function reference(componentsRoot, root, plan) {
    const manifest = JSON.parse(fs.readFileSync(path.join(componentsRoot, 'manifest.json'), 'utf8'));
    for (const [id, given] of Object.entries(plan)) {
        const entry = manifest.components.find(c => c.id === id);
        const text = {};
        for (const option of entry.options) {
            const value = given[option.id] ?? option.default;
            text[option.placeholder] = option.type === 'integer' ? String(value) : option.type === 'boolean' ? (value ? '1' : '0') : option.values.find(v => v.value === value).text;
        }
        for (const file of entry.files) {
            let content = fs.readFileSync(path.join(componentsRoot, file.source), 'utf8');
            for (const [name, value] of Object.entries(text)) content = content.split(`{{${name}}}`).join(value);
            const target = path.join(root, ...file.target.split('/'));
            fs.mkdirSync(path.dirname(target), { recursive: true });
            fs.writeFileSync(target, content);
        }
        for (const edit of entry.edits) {
            const target = path.join(root, ...edit.target.split('/'));
            if (!fs.existsSync(target)) continue;
            const raw = fs.readFileSync(target, 'utf8'), before = raw.replace(/\r\n/g, '\n');
            if (before.includes(edit.present ?? edit.replace) || before.split(edit.find).length !== 2) continue;
            const after = before.replace(edit.find, edit.replace);
            fs.writeFileSync(target, raw.includes('\r\n') ? after.replace(/\n/g, '\r\n') : after);
        }
    }
}

const files = root => {
    const out = {};
    const walk = relative => {
        for (const entry of fs.readdirSync(path.join(root, relative), { withFileTypes: true })) {
            const name = path.posix.join(relative, entry.name);
            if (['.nodu', 'build', 'MDK-ARM', 'nodu.lock.json', 'nodu.json'].includes(name)) continue;
            if (entry.isDirectory()) walk(name); else out[name] = sha256(fs.readFileSync(path.join(root, name)));
        }
    };
    walk('');
    return out;
};

test('components install like the reference, keep user changes and build with real GCC', { skip, timeout: 600_000 }, async t => {
    const h = await start(t);
    const project = (await h.createProject('components_demo', 'uart-hello')).path;
    const copy = path.join(h.root, 'reference');
    fs.cpSync(project, copy, { recursive: true });

    await t.test('listComponents reports availability for the chip family', async () => {
        const listed = await h.call('listComponents', { path: project });
        const byId = Object.fromEntries(listed.components.map(c => [c.id, c]));
        assert.deepEqual(Object.keys(byId).sort(), ['clock-hse72', 'host-test', 'printf-lite', 'rtt']);
        assert.ok(Object.values(byId).every(c => c.installed === false && c.available === true));
        assert.equal(byId.rtt.options.find(o => o.id === 'upSize').default, 1024);
        assert.equal(byId.rtt.options[0].placeholder, undefined, 'file placeholders are not part of the interface');
    });

    const plan = { 'printf-lite': { float: true, output: 'board' }, rtt: { upSize: 512, mode: 'trim', printf: 'lite' }, 'host-test': {}, 'clock-hse72': {} };
    await t.test('preview writes nothing; apply writes what the reference installer writes', async () => {
        const before = files(project);
        const preview = await h.call('addComponent', { path: project, id: 'rtt', options: plan.rtt, apply: false }).catch(e => e);
        assert.equal(preview.code, 'componentRequires', 'printf: lite needs the printf-lite component first');
        assert.match(preview.message, /printf-lite/);
        const dry = await h.call('addComponent', { path: project, id: 'printf-lite', options: plan['printf-lite'], apply: false });
        assert.equal(dry.applied, false);
        assert.deepEqual(dry.files.map(f => [f.path, f.action]), [['App/nodu_printf.h', 'create'], ['App/nodu_printf.c', 'create']]);
        assert.deepEqual(files(project), before);
        for (const [id, options] of Object.entries(plan)) {
            const added = await h.call('addComponent', { path: project, id, options, apply: true });
            assert.equal(added.applied, true);
            if (id === 'clock-hse72') {
                const actions = Object.fromEntries(added.files.map(f => [f.path, f.action]));
                assert.equal(actions['Board/board_clock.c'], 'replace', 'the untouched template file is replaced');
                assert.equal(actions['Core/Src/stm32f1xx_it.c'], 'current', 'new projects already call HAL_RCC_NMI_IRQHandler');
            }
        }
        reference(path.join(h.ext, 'resources/stm32/components'), copy, plan);
        assert.deepEqual(files(project), files(copy));
        const lock = JSON.parse(fs.readFileSync(path.join(project, 'nodu.lock.json'), 'utf8'));
        assert.equal(lock.components.rtt.options.upSize, 512);
        assert.equal(lock.components.rtt.files['App/nodu_rtt.h'], sha256(fs.readFileSync(path.join(project, 'App/nodu_rtt.h'))));
        assert.ok(lock.template.files, 'the template record is kept');
    });

    await t.test('a changed component file is kept and the new version goes to .nodu/components', async () => {
        const lockBefore = JSON.parse(fs.readFileSync(path.join(project, 'nodu.lock.json'), 'utf8'));
        const origHeaderDigest = lockBefore.components.rtt.files['App/nodu_rtt.h'];
        const file = path.join(project, 'App/nodu_rtt.h');
        fs.appendFileSync(file, '/* mine */\n');
        const listed = await h.call('listComponents', { path: project });
        assert.equal(listed.components.find(c => c.id === 'rtt').modified, true);
        const again = await h.call('addComponent', { path: project, id: 'rtt', options: { ...plan.rtt, upSize: 1024 }, apply: true });
        const actions = Object.fromEntries(again.files.map(f => [f.path, f]));
        assert.equal(actions['App/nodu_rtt.h'].action, 'keepModified');
        assert.equal(actions['App/nodu_rtt.h'].proposal, '.nodu/components/rtt/App/nodu_rtt.h');
        assert.equal(actions['App/nodu_rtt.c'].action, 'current');
        assert.match(fs.readFileSync(file, 'utf8'), /\/\* mine \*\//);
        const proposalPath = path.join(project, '.nodu/components/rtt/App/nodu_rtt.h');
        assert.match(fs.readFileSync(proposalPath, 'utf8'), /1024/);
        const lockAfter = JSON.parse(fs.readFileSync(path.join(project, 'nodu.lock.json'), 'utf8'));
        assert.equal(lockAfter.components.rtt.files['App/nodu_rtt.h'], origHeaderDigest, 'keepModified preserves the previously installed digest in nodu.lock.json');
        assert.notEqual(lockAfter.components.rtt.files['App/nodu_rtt.h'], sha256(fs.readFileSync(proposalPath)));
        fs.copyFileSync(proposalPath, file);
    });

    await t.test('the project with every component builds without warnings in its own code', async () => {
        const built = await h.call('build', { path: project });
        assert.equal(built.ok, true, JSON.stringify(built.diagnostics));
        assert.deepEqual(built.diagnostics.filter(d => d.severity === 'warning' && !d.inSdk), []);
        assert.equal(built.keil?.compatibility, 'passed');
    });

    await t.test('unsupported families, unknown options, untrusted apply and escaping .nodu symlinks are refused', async () => {
        const f407 = (await h.createProject('components_f407', 'empty', 'chip-f407zg@1')).path;
        await h.call('trustProject', { path: f407 });
        const listed = await h.call('listComponents', { path: f407 });
        assert.equal(listed.components.find(c => c.id === 'clock-hse72').available, false);
        await assert.rejects(h.call('addComponent', { path: f407, id: 'clock-hse72', apply: true }), { code: 'componentUnsupported' });
        await assert.rejects(h.call('addComponent', { path: f407, id: 'rtt', options: { upSize: 8 }, apply: true }), { code: 'badRequest' });
        await assert.rejects(h.call('addComponent', { path: f407, id: 'rtt', options: { nope: 1 }, apply: true }), { code: 'badRequest' });
        await assert.rejects(h.call('addComponent', { path: 'relative/path', id: 'rtt', apply: true }), { code: 'badRequest' });

        // Untrusted project: preview (`apply: false`) is allowed, `apply: true` is refused with `untrusted`.
        const untrusted = path.join(h.root, 'untrusted_comp');
        const outside = path.join(h.root, 'outside_target');
        fs.mkdirSync(path.join(untrusted, 'App'), { recursive: true });
        fs.mkdirSync(outside, { recursive: true });
        fs.writeFileSync(path.join(untrusted, 'nodu.json'), JSON.stringify({ schema: 2, kind: 'stm32-hal', name: 'u', target: { mcu: 'STM32F103C8Tx', board: 'chip-f103c8@1' } }));
        fs.writeFileSync(path.join(untrusted, 'App/nodu_rtt.c'), '// user edit\n');
        if (process.platform !== 'win32') fs.symlinkSync(outside, path.join(untrusted, '.nodu'));

        const preview = await h.call('addComponent', { path: untrusted, id: 'rtt', apply: false });
        assert.equal(preview.applied, false);
        await assert.rejects(h.call('addComponent', { path: untrusted, id: 'rtt', apply: true }), { code: 'untrusted' });
        assert.deepEqual(fs.readdirSync(outside), [], 'untrusted apply never writes through .nodu');

        await h.call('trustProject', { path: untrusted });
        if (process.platform !== 'win32') {
            await assert.rejects(h.call('addComponent', { path: untrusted, id: 'rtt', apply: true }), { code: 'badPath' });
            assert.deepEqual(fs.readdirSync(outside), [], 'trusted apply also refuses .nodu symlink escape');
            fs.unlinkSync(path.join(untrusted, '.nodu'));
        }
        const applied = await h.call('addComponent', { path: untrusted, id: 'rtt', apply: true });
        assert.equal(applied.applied, true);
    });
});
