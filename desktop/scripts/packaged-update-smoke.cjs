// SPDX-License-Identifier: MIT
// Exercise the installed updater with an empty loopback feed. Never stage an update.
'use strict';
const assert = require('node:assert/strict');
const { execFile } = require('node:child_process');
const fs = require('node:fs');
const http = require('node:http');
const path = require('node:path');
const { promisify } = require('node:util');

module.exports = async function checkPackagedFeed(app) {
    const { version, profile } = JSON.parse(fs.readFileSync(path.join(app, 'build-info.json'), 'utf8'));
    assert.ok(profile === 'base' || profile === 'full');
    const host = process.platform + '-' + process.arch;
    const updater = path.join(app, 'node_modules/@scope/studio-extension/resources/bin', host,
        process.platform === 'win32' ? 'nodu-updater.exe' : 'nodu-updater');
    const expected = '/latest-' + host + (profile === 'base' ? '-base' : '') + '.json';
    const requests = [];
    const server = http.createServer((req, res) => {
        requests.push([req.method, req.url]);
        res.writeHead(404).end();
    });
    await new Promise((resolve, reject) => {
        server.once('error', reject);
        server.listen(0, '127.0.0.1', resolve);
    });
    try {
        const feed = 'http://127.0.0.1:' + server.address().port + '/';
        await assert.rejects(promisify(execFile)(updater, [
            'check', '--app-root', app, '--current-version', version, '--platform', host, '--feed-url', feed, '--json',
        ], {
            env: { ...process.env, NO_PROXY: '127.0.0.1', no_proxy: '127.0.0.1' },
            timeout: 30_000, windowsHide: true,
        }), error => {
            assert.equal(error.code, 1);
            const response = JSON.parse(error.stdout);
            assert.equal(response.ok, false);
            assert.equal(response.code, 'network_error');
            assert.match(response.error, /404/);
            return true;
        });
        assert.deepEqual(requests, [['GET', expected]]);
        return { profile, host, requests, loopbackStatus: 404 };
    } finally {
        server.closeAllConnections();
        await new Promise(resolve => server.close(resolve));
    }
};
