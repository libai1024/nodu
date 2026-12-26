// SPDX-License-Identifier: MIT
// The two opt-in real CLI tests must never reuse evidence or edit their seed.
const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const path = require('node:path');

const local = process.argv.includes('--nodu-only');
async function freshEvidence(root, seed = process.env.NODU_SIM_SEED_HOME) {
    assert.ok(path.isAbsolute(root), 'Evidence path must be absolute');
    assert.ok(seed && path.isAbsolute(seed), 'Supply an absolute read-only seed directory');
    const source = await fs.realpath(seed);
    const directories = [];
    for (const name of ['data', 'downloads', 'user', 'tools']) {
        const directory = path.join(source, name);
        const stat = await fs.lstat(directory).catch(error => {
            if (error.code !== 'ENOENT' || !['user', 'tools'].includes(name)) throw error;
        });
        if (stat) {
            assert.ok(stat.isDirectory(), 'Expected real seed directory ' + name);
            directories.push(directory);
        }
    }
    // Resolve ancestors before accepting an output located through a directory alias.
    const parent = await fs.realpath(path.dirname(root));
    assert.ok(parent !== source && !parent.startsWith(source + path.sep), 'Evidence cannot be inside the seed');
    await fs.mkdir(root, { mode: 0o700 });
    return directories;
}
async function cloneSeed(root, directories, command) {
    const home = path.join(root, 'home');
    await fs.mkdir(home);
    for (const src of directories) {
        const cloned = await command('/bin/cp', ['-cR', src, path.join(home, path.basename(src))], root);
        assert.equal(cloned.code, 0, cloned.output);
    }
    await fs.mkdir(path.join(home, 'user'), { recursive: true });
    return home;
}
async function privateLibrary(root, dependency) {
    const file = path.join(dependency.path, 'library.properties');
    const home = await fs.realpath(path.join(root, 'home'));
    const stat = await fs.lstat(file);
    assert.ok(stat.isFile() && stat.nlink === 1 && (await fs.realpath(file)).startsWith(home + path.sep),
        'Dependency mutation must stay in the private clone');
    return file;
}
async function checkExport(command, root, mode) {
    const verifier = path.resolve(__dirname, '../../../scripts/verify-arduino-simulation.py');
    const result = await command('python3', ['-I', verifier, root, mode], root);
    assert.equal(result.code, 0, result.output);
    const summary = JSON.parse(result.output);
    assert.deepEqual(summary.map(s => s.chip), ['esp32c3', 'esp32s3']);
    return summary;
}
module.exports = { local, freshEvidence, cloneSeed, privateLibrary, checkExport };
