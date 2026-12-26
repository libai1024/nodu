// SPDX-License-Identifier: MIT
const { test } = require('node:test');
const assert = require('node:assert/strict');
const { createHash, randomUUID } = require('node:crypto');
const { promises: fs } = require('node:fs');
const { tmpdir } = require('node:os');
const { join } = require('node:path');
const { captureBuild, publishBuild, buildsForProject, projectRecord, lastUploadRecord } = require('../lib/node/nodu-arduino-records');

const bytes = Buffer.from('test output');
const digest = createHash('sha256').update(bytes).digest('hex');

async function fixture(t) {
    const root = await fs.mkdtemp(join(tmpdir(), 'nodu-history-'));
    t.after(() => fs.rm(root, { recursive: true, force: true }));
    const home = join(root, 'data'), cache = join(root, 'cache');
    const project = { path: join(root, 'Hello'), fqbn: 'esp32:esp32:esp32c3', chip: 'esp32c3', coreVersion: '3.3.12' };
    const index = projectRecord(home, project.path);
    const pointer = join(index, 'last-upload.json');
    await fs.mkdir(cache);
    for (const file of ['Hello.ino.bin', 'Hello.ino.elf', 'flash_args', 'build.options.json']) {
        await fs.writeFile(join(cache, file), bytes);
    }
    const records = () => buildsForProject(home, project.path);
    async function add(age = 0) {
        const saved = await captureBuild(home, project, randomUUID(), cache, digest);
        const { receipt, directory } = saved;
        const record = join(index, receipt.buildId + '.json'), manifest = join(directory, 'receipt.json');
        if (age) {
            receipt.createdAt = new Date(Date.now() - age * 3600000).toISOString();
            await fs.writeFile(manifest, JSON.stringify(receipt));
            await fs.writeFile(record, JSON.stringify(receipt));
        } else {
            await publishBuild(home, receipt);
        }
        return { receipt, record, directory, manifest, bin: join(directory, 'Hello.ino.bin') };
    }
    async function fill() {
        const history = [];
        for (let i = 0; i < 8; i++) history.push(await add(40 - i));
        return history;
    }
    return { home, index, cache, pointer, project, add, fill, records };
}

test('age and count are separate protections, and uploads keep their own immutable build', async t => {
    const f = await fixture(t);
    const previous = await f.add(120), discard = await f.add(110);
    const keep = await f.fill();
    const link = { buildId: previous.receipt.buildId, operationId: 'previous_op' };
    await fs.writeFile(f.pointer, JSON.stringify(link));
    await fs.writeFile(join(f.cache, 'Hello.ino.bin'), 'next version');
    const current = await f.add();
    assert.deepEqual(await lastUploadRecord(f.home, f.project.path), link);
    assert.deepEqual(await fs.readFile(previous.bin), bytes);
    assert.equal(await fs.readFile(current.bin, 'utf8'), 'next version');
    for (const old of [discard, keep[0]]) {
        await assert.rejects(fs.stat(old.record), { code: 'ENOENT' });
        await assert.rejects(fs.stat(old.directory), { code: 'ENOENT' });
    }
    assert.equal((await f.records()).length, 9);
    for (let i = 0; i < 9; i++) await f.add(1);
    await f.add();
    assert.equal((await f.records()).length, 12);
    assert.deepEqual(await fs.readFile(previous.bin), bytes);
});

test('healthy cleanup works even with no upload pointer, and never changes another sketch', async t => {
    const f = await fixture(t);
    const [expired] = await f.fill();
    assert.equal(await lastUploadRecord(f.home, f.project.path), undefined);
    const other = { ...f.project, path: join(f.home, 'other', 'Hello') };
    const first = await captureBuild(f.home, other, randomUUID(), f.cache, digest);
    await publishBuild(f.home, first.receipt);
    await f.add();
    assert.equal((await f.records()).length, 8);
    await assert.rejects(fs.stat(expired.bin), { code: 'ENOENT' });
    assert.deepEqual(await fs.readFile(join(first.directory, 'Hello.ino.bin')), bytes);
    assert.equal((await buildsForProject(f.home, other.path)).length, 1);
});

test('bad upload pointers suspend pruning but still publish a fresh receipt', async t => {
    const f = await fixture(t);
    const [oldest] = await f.fill();
    for (const body of ['{', 'null', '{}', '{"operationId":"new"}', '{"buildId":"id"}', '{"buildId":"legacy","operationId":"previous"}']) {
        await fs.writeFile(f.pointer, body);
        const current = await f.add();
        assert.deepEqual(await fs.readFile(oldest.bin), bytes);
        assert.ok((await f.records()).some(item => item.buildId === current.receipt.buildId));
        if (!body.includes('legacy')) await assert.rejects(lastUploadRecord(f.home, f.project.path));
    }
    assert.equal((await f.records()).length, 14);
    await fs.writeFile(f.pointer, JSON.stringify({ buildId: oldest.receipt.buildId, operationId: 'fixed' }));
    await f.add();
    assert.equal((await f.records()).length, 9);
});

test('bad dates, wrong project, malformed identifiers and mismatched types cannot break ordering', async t => {
    const f = await fixture(t);
    const fields = [{ createdAt: undefined }, { createdAt: 0 }, { createdAt: '2026-02-31T00:00:00.000Z' },
        { project: 'different' }, { elfSha256: 42 }, { bundle: 'partial' }, { buildId: randomUUID() }];
    const invalid = [];
    for (const changes of fields) {
        const old = await f.add(72);
        await fs.writeFile(old.record, JSON.stringify({ ...old.receipt, ...changes }));
        invalid.push(old);
    }
    const now = await f.add();
    assert.deepEqual((await f.records()).map(r => r.buildId), [now.receipt.buildId]);
    for (const old of invalid) assert.deepEqual(await fs.readFile(old.bin), bytes);
});

test('a pointer to a missing receipt suspends cleanup without guessing the last upload', async t => {
    const f = await fixture(t);
    const [oldest] = await f.fill();
    await fs.writeFile(f.pointer, JSON.stringify({ operationId: 'unresolved', buildId: randomUUID() }));
    await f.add();
    assert.equal((await f.records()).length, 9);
    assert.deepEqual(await fs.readFile(oldest.bin), bytes);
});

test('only the exact recorded artifacts of an expired build can be removed', async t => {
    const f = await fixture(t);
    const pinned = [];
    for (const change of [
        old => fs.appendFile(old.bin, 'x'),
        old => fs.writeFile(join(old.directory, 'extra.bin'), bytes),
        old => fs.writeFile(join(old.directory, 'notes.txt'), bytes),
        old => fs.mkdir(join(old.directory, 'logs')),
        old => fs.writeFile(old.manifest, JSON.stringify({ ...old.receipt, binarySha256: '0'.repeat(64) })),
        old => Promise.all([old.manifest, old.record].map(file =>
            fs.writeFile(file, JSON.stringify({ ...old.receipt, elfSha256: '1'.repeat(64) })))),
        old => fs.link(old.bin, join(f.home, 'keep.bin')),
        old => fs.unlink(join(old.directory, 'Hello.ino.elf'))
    ]) {
        const old = await f.add(96);
        await change(old);
        pinned.push([old, await fs.readdir(old.directory), await fs.readFile(old.bin)]);
    }
    const [normal] = await f.fill();
    await f.add();
    await assert.rejects(fs.stat(normal.bin), { code: 'ENOENT' });
    for (const [old, files, expected] of pinned) {
        assert.deepEqual(await fs.readdir(old.directory), files);
        assert.deepEqual(await fs.readFile(old.bin), expected);
        assert.ok((await fs.stat(old.record)).isFile());
    }
});

test('linked build directories and linked project indexes are not treated as managed files', async t => {
    const f = await fixture(t);
    const [old] = await f.fill(), other = join(f.home, 'separate');
    await fs.rename(old.directory, other);
    const kind = process.platform === 'win32' ? 'junction' : 'dir';
    await fs.symlink(other, old.directory, kind);
    await f.add();
    assert.deepEqual(await fs.readFile(join(other, 'Hello.ino.bin')), bytes);
    assert.ok((await fs.stat(old.record)).isFile());
    const separate = join(f.home, 'original-index');
    await fs.rename(f.index, separate);
    await fs.symlink(separate, f.index, kind);
    assert.deepEqual(await f.records(), []);
    const before = await fs.readdir(separate);
    await assert.rejects(f.add());
    assert.deepEqual(await fs.readdir(separate), before);
});
