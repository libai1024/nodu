// SPDX-License-Identifier: MIT
// For an isolated, network-blocked acceptance process. Exercise the real
// packaged RPC and importer without requiring an already published release.
'use strict';
const assert = require('node:assert/strict');
const fs = require('node:fs');
const { Readable } = require('node:stream');

module.exports = async function exerciseDownload({ server, connect, file, home, pin }) {
    assert.equal(fs.statSync(file).size, pin.size);
    const release = 'https://github.com/libai1024/nodu/releases/download/v' + pin.version + '/' + pin.name;
    const target = 'https://release-assets.githubusercontent.com/validation-asset';
    const original = globalThis.fetch, requested = [], progress = [];
    let cancelledAt, cancel;
    const connection = connect(server, { onArduinoOutput(event) {
        if (event.phase !== 'preparing') return;
        const percent = event.line.match(/(\d+)%$/);
        if (!percent) return;
        const value = Number(percent[1]);
        if (event.operationId === 'stop-download' && value >= 14 && !cancel) {
            cancelledAt = value;
            cancel = connection.service.cancel(event.operationId);
        }
        if (event.operationId === 'retry-download') progress.push(value);
    } });
    const service = connection.service;
    const download = operationId => service.maintain({ kind: 'download', operationId });
    const files = () => fs.readdirSync(home).sort();
    try {
        globalThis.fetch = async (url, options) => {
            assert.equal(options.redirect, 'manual');
            assert.equal(options.credentials, 'omit');
            requested.push(url);
            if (requested.length === 1) return new Response(null, { status: 404 });
            if (url === release) return new Response(null, { status: 302, headers: { location: target } });
            assert.equal(url, target);
            const input = fs.createReadStream(file, { signal: options.signal, highWaterMark: Math.min(524288, Math.ceil(pin.size / 256)) });
            return new Response(Readable.toWeb(input), { headers: { 'content-length': String(pin.size) } });
        };
        const before = await service.storage();
        assert.equal(before.bundle, 'import');
        assert.equal(before.pack.installed, false);
        assert.deepEqual(requested, []);
        const entries = files();
        await assert.rejects(download('missing-asset'), /尚未提供/);
        await assert.rejects(download('stop-download'), /已停止/);
        await cancel;
        assert.ok(cancelledAt >= 14 && cancelledAt < 100);
        assert.deepEqual(files(), entries);
        assert.deepEqual(await service.storage(), before);
        await download('retry-download');
        const after = await service.storage();
        assert.equal(after.pack.installed, true);
        assert.equal(after.bytes - before.bytes, before.pack.installedSize);
        assert.deepEqual(files(), [...entries, 'offline-packs'].sort());
        assert.deepEqual(requested, [release, release, target, release, target]);
        assert.deepEqual(progress, Array.from({ length: 101 }, (_, n) => n));
        return { transport: 'simulated GitHub 404 and 302 + 200, local file stream', release, sha256: pin.sha256,
            bytes: pin.size, cancelledAt, unchangedAfterCancel: true, successfulProgressEvents: progress.length };
    } finally {
        globalThis.fetch = original;
        connection.dispose();
    }
};
