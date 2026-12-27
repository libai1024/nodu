// SPDX-License-Identifier: MIT
const assert = require('node:assert/strict');
const { test } = require('node:test');
const { createHash } = require('node:crypto');
const fs = require('node:fs/promises');
const { join } = require('node:path');
const { tmpdir } = require('node:os');
const { downloadArduinoPack } = require('../lib/node/nodu-arduino-download');
const host = process.platform + '-' + process.arch;
const supported = ['darwin-arm64', 'win32-x64'].includes(host);
const packTest = supported ? test : test.skip;
const sha = value => createHash('sha256').update(value).digest('hex');
const bytes = Buffer.from('PK-test-fixture');
const pack = { name: 'Nodu-2.1.0-esp32-' + host + '.zip', size: bytes.length, sha256: sha(bytes), data: {},
    entries: [{ file: { path: 'cli/test.zip', size: bytes.length, sha256: sha(bytes) }, start: 0 }] };
const redirect = location => new Response(null, { status: 302, headers: { location } });

async function fixture(t) {
    const home = await fs.realpath(await fs.mkdtemp(join(tmpdir(), 'nodu-download-')));
    t.after(() => fs.rm(home, { recursive: true, force: true }));
    const abort = new AbortController(), lines = [];
    const download = (request, target = pack) => downloadArduinoPack(home, target, abort.signal, line => lines.push(line), request);
    return { download, home, abort, lines };
}

test('pack URLs cannot be supplied by a caller or inferred for the wrong version, host or legacy format', async t => {
    const { download, home } = await fixture(t);
    let calls = 0;
    for (const change of [{ name: '../../outside' }, { name: pack.name + '?redirect=1' },
        { name: 'Nodu-2.1.0-esp32-' + (host === 'win32-x64' ? 'darwin-arm64' : 'win32-x64') + '.zip' },
        { name: 'Nodu-latest-esp32-' + host + '.zip' }, { data: undefined }]) {
        await assert.rejects(download(async () => { calls++; }, { ...pack, ...change }), /本地导入/);
    }
    assert.equal(calls, 0); assert.deepEqual(await fs.readdir(home), []);
});

packTest('GitHub asset redirects use manual HTTPS, stream progress and keep only verified resources', async t => {
    const { download, home, lines } = await fixture(t), urls = [];
    const asset = 'https://release-assets.githubusercontent.com/github-production-release-asset/123?token=secret';
    await download(async (url, opts) => {
        urls.push(url);
        assert.equal(opts.redirect, 'manual'); assert.equal(opts.credentials, 'omit');
        if (urls.length === 1) { return redirect(asset); }
        return new Response(new ReadableStream({ start(c) {
            c.enqueue(bytes.subarray(0, 3)); c.enqueue(bytes.subarray(3)); c.close();
        } }), { headers: { 'Content-Length': String(bytes.length) } });
    });
    assert.deepEqual(urls, ['https://github.com/libai1024/nodu/releases/download/v2.1.0/' + pack.name, asset]);
    assert.match(lines.join(' '), /20%.*100%.*校验.*导入/);
    assert.doesNotMatch(lines.join(' '), /token|secret/);
    assert.deepEqual(await fs.readdir(home), ['offline-packs']);
    assert.deepEqual(await fs.readFile(join(home, 'offline-packs', pack.sha256, 'cli/test.zip')), bytes);
});

packTest('redirect loops, other hosts, credentials, non-HTTPS schemes and missing locations are rejected', async t => {
    const { download, home } = await fixture(t);
    for (const location of ['https://release-assets.githubusercontent.com.ev.il', 'http://objects.githubusercontent.com',
        'https://user@objects.githubusercontent.com', 'https://objects.githubusercontent.com:8080',
        'file:///bad', 'https://github.com/other', '/local', '']) {
        let calls = 0;
        await assert.rejects(download(async () => { calls++; return redirect(location); }), /地址异常/);
        assert.equal(calls, 1);
    }
    let calls = 0;
    await assert.rejects(download(async () => { calls++; return redirect('https://objects.githubusercontent.com/a'); }), /地址异常/);
    assert.equal(calls, 4); assert.deepEqual(await fs.readdir(home), []);
});

packTest('connection, HTTP, streaming-size and digest failures remove temporary files and leave installed files alone', async t => {
    const { download, home } = await fixture(t);
    await download(async () => new Response(bytes));
    const file = join(home, 'offline-packs', pack.sha256, 'cli/test.zip'), before = await fs.stat(file);
    for (const [respond, message] of [
        [() => new Response(bytes, { status: 404 }), /尚未提供/],
        [() => new Response(bytes, { status: 403 }), /网络/],
        [() => new Response(bytes, { status: 206 }), /网络/],
        [() => new Response(bytes, { headers: { 'content-length': '1' } }), /不匹配/],
        [() => new Response(bytes.subarray(1)), /不匹配/],
        [() => new Response(Buffer.concat([bytes, bytes])), /不匹配/],
        [() => new Response(Buffer.alloc(bytes.length)), /不匹配/],
        [() => { throw Error('a private URL with token'); }, /网络/],
        [() => new Response(new ReadableStream({ start(c) { c.error(Error('token')); } })), /网络/]
    ]) {
        await assert.rejects(download(async () => respond()), e => message.test(e.message) && !e.message.includes('token'));
        assert.deepEqual(await fs.readdir(home), ['offline-packs']);
        assert.equal((await fs.stat(file)).ino, before.ino);
    }
});

packTest('a stalled connection is cancelled, and disk checks happen before network access', async t => {
    const { download, home } = await fixture(t);
    let fire, calls = 0;
    const mock = t.mock.method(globalThis, 'setTimeout', (fn, ms, ...args) => {
        if (ms !== 60_000) { return mock.mock.original(fn, ms, ...args); }
        fire = fn; return { refresh() {} };
    });
    await assert.rejects(download(async (_url, opts) => {
        calls++; fire(); opts.signal.throwIfAborted();
    }), /超时/);
    mock.mock.restore();
    t.mock.method(fs, 'statfs', async () => ({ bsize: 1, bavail: 2 * bytes.length + 63 }));
    await assert.rejects(download(async () => { calls++; }), /磁盘空间不足/);
    assert.equal(calls, 1);
    assert.deepEqual(await fs.readdir(home), []);
});

packTest('abort while streaming deletes the incomplete ZIP without installing or requesting another asset', async t => {
    const { download, abort, home } = await fixture(t);
    const ready = Promise.withResolvers();
    const work = download(async (_url, { signal }) => new Response(new ReadableStream({ start(c) {
        signal.addEventListener('abort', () => c.error(signal.reason), { once: true });
        c.enqueue(bytes.subarray(0, 1)); ready.resolve();
    } })));
    await ready.promise; abort.abort(); await assert.rejects(work, /已停止/);
    assert.deepEqual(await fs.readdir(home), []);
});
