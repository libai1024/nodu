// SPDX-License-Identifier: MIT
const { test } = require('node:test');
const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const fs = require('node:fs/promises');
const { join } = require('node:path');
const { tmpdir } = require('node:os');
const { freshEvidence, cloneSeed, privateLibrary } = require('./fixtures/arduino-simulation.cjs');

async function fixture(t) {
    const root = await fs.mkdtemp(join(tmpdir(), 'nodu-sim-check-'));
    t.after(() => fs.rm(root, { recursive: true, force: true }));
    const seed = join(root, 'seed'), output = join(root, 'new evidence');
    for (const name of ['data', 'downloads']) await fs.mkdir(join(seed, name), { recursive: true });
    return { root, seed, output };
}

test('both real simulation runners reject reused evidence without writing any exit report', async t => {
    const { seed, output } = await fixture(t);
    await fs.mkdir(output);
    const files = ['result.json', 'events.json'];
    for (const file of files) await fs.writeFile(join(output, file), 'prior run');
    for (const script of ['arduino-simulation-package.cjs', 'arduino-simulation-service.e2e.cjs']) {
        const result = spawnSync(process.execPath, [join(__dirname, script), '--nodu-only'], {
            env: { ...process.env, NODU_SIM_SEED_HOME: seed, NODU_SIM_SERVICE_EVIDENCE_DIR: output, NODU_SIM_EVIDENCE_DIR: output },
            encoding: 'utf8', timeout: 30000,
        });
        assert.equal(result.status, 1, result.stderr);
        assert.match(result.stderr, /EEXIST/);
        assert.deepEqual((await fs.readdir(output)).sort(), [...files].sort());
        for (const file of files) assert.equal(await fs.readFile(join(output, file), 'utf8'), 'prior run');
    }
});

test('simulation evidence is exclusive and clones the bundled ctags helper even with no user directory', async t => {
    const { seed, output } = await fixture(t);
    await fs.mkdir(join(seed, 'tools/ctags'), { recursive: true });
    await fs.writeFile(join(seed, 'tools/ctags/ctags'), 'test tool');
    await assert.rejects(freshEvidence(join(seed, 'data', 'nested'), seed), /inside the seed/);
    const directories = await freshEvidence(output, seed);
    await assert.rejects(freshEvidence(output, seed), { code: 'EEXIST' });
    const home = await cloneSeed(output, directories, async (exe, [flags, from, to]) => {
        assert.equal(exe, '/bin/cp');
        assert.equal(flags, '-cR');
        await fs.cp(from, to, { recursive: true });
        return { code: 0 };
    });
    assert.equal((await fs.lstat(join(home, 'user'))).isDirectory(), true);
    assert.equal(await fs.readFile(join(home, 'tools/ctags/ctags'), 'utf8'), 'test tool');
});

test('negative dependency tests must never modify a library outside their own clone', async t => {
    const { seed, output } = await fixture(t);
    const home = join(output, 'home'), file = 'library.properties';
    await fs.mkdir(home, { recursive: true });
    await fs.writeFile(join(seed, file), 'original');
    await assert.rejects(privateLibrary(output, { path: seed }), /private clone/);
    await fs.link(join(seed, file), join(home, file));
    await assert.rejects(privateLibrary(output, { path: home }), /private clone/);
    await fs.unlink(join(home, file));
    await fs.writeFile(join(home, file), 'copied');
    assert.equal(await privateLibrary(output, { path: home }), join(home, file));
    assert.equal(await fs.readFile(join(seed, file), 'utf8'), 'original');
});
