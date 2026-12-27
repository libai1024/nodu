// SPDX-License-Identifier: MIT
// Only the disposable hosted Windows runner may install and uninstall this tiny fixture.
'use strict';
const { execFileSync, spawnSync } = require('node:child_process');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { scriptFor, uninstallInventory, sha256 } = require('./package-windows-installer.cjs');

if (process.platform !== 'win32' || process.env.GITHUB_ACTIONS !== 'true' || process.env.RUNNER_ENVIRONMENT !== 'github-hosted') {
    throw new Error('The installer smoke test requires a disposable GitHub-hosted Windows runner');
}
const temp = fs.mkdtempSync('D:\\NoduSmoke-');
const portable = path.join(temp, 'Nodu-Base-win32-x64');
const installed = path.join(temp, 'Nodu-安装测试');
const archive = path.join(temp, 'fixture.zip'), inventory = path.join(temp, 'inventory.gz');
const output = path.join(temp, 'test-setup.exe'), script = path.join(temp, 'test.nsi');
const application = path.join(installed, 'Nodu.exe');
const marker = path.join(installed, 'NoduPortable.json');
const profile = name => JSON.stringify({ schema: 1, profile: name, dataDirectory: 'Data' });
const setup = () => spawnSync(output, ['/S', '/NO_DRIVERS', '/D=' + installed], { timeout: 120000, windowsHide: true });
try {
    fs.mkdirSync(path.join(portable, 'resources'), { recursive: true });
    fs.writeFileSync(path.join(portable, 'Nodu.exe'), 'installer fixture');
    fs.writeFileSync(path.join(portable, 'NoduPortable.json'), profile('base'));
    fs.writeFileSync(path.join(portable, 'resources', '中文.txt'), 'test');
    execFileSync('python', ['-m', 'zipfile', '-c', archive, portable]);
    fs.writeFileSync(inventory, uninstallInventory(portable));
    const nsi = scriptFor({ inventory, archive, inventorySha256: sha256(inventory), archiveSha256: sha256(archive),
        output, version: '0.0.0', profile: 'base' });
    fs.writeFileSync(script, '\uFEFF' + nsi);
    execFileSync(process.env.NODU_NSIS, ['/V2', script], { stdio: 'inherit' });
    const run = setup();
    console.log('Tiny installer exit', run.status, run.error?.message, 'destination exists', fs.existsSync(installed));
    if (fs.existsSync(installed)) console.log('Installed files', fs.readdirSync(installed));
    const log = path.join(installed, 'install-error.log');
    if (fs.existsSync(log)) console.log(fs.readFileSync(log, 'utf8'));
    assert.equal(run.status, 0);
    assert.equal(fs.readFileSync(application, 'utf8'), 'installer fixture');
    assert.equal(fs.readFileSync(path.join(installed, 'resources', '中文.txt'), 'utf8'), 'test');
    assert.equal(sha256(path.join(installed, 'Nodu-contents.gz')), sha256(inventory));
    fs.mkdirSync(path.join(installed, 'Data'));
    const mine = path.join(installed, 'Data', 'main.c'), extra = path.join(installed, 'resources', '个人.txt');
    fs.writeFileSync(mine, 'source'); fs.writeFileSync(extra, 'extra');
    fs.writeFileSync(marker, profile('full'));
    fs.writeFileSync(application, 'existing installation');
    assert.equal(setup().status, 17, 'Mixed profiles must be rejected');
    assert.equal(fs.readFileSync(application, 'utf8'), 'existing installation');
    assert.equal(fs.existsSync(path.join(installed, '.nodu-payload.zip')), false);
    fs.writeFileSync(marker, profile('base'));
    assert.equal(setup().status, 0, 'Same-profile upgrade failed');
    assert.equal(fs.readFileSync(application, 'utf8'), 'installer fixture');
    // _?= keeps the uninstaller in this process so the asserts cannot race a child copy.
    for (const reinstall of [true, false]) {
        const uninstaller = path.join(installed, 'Uninstall.exe');
        const remove = spawnSync(uninstaller, ['/S', '_?=' + installed], { timeout: 120000, windowsHide: true, cwd: temp });
        assert.equal(remove.status, 0, 'Uninstall failed');
        fs.rmSync(uninstaller, { force: true }); // _?= keeps the running EXE locked.
        assert.equal(fs.existsSync(application), false);
        assert.equal(fs.readFileSync(mine, 'utf8'), 'source');
        assert.equal(fs.readFileSync(extra, 'utf8'), 'extra');
        if (reinstall) assert.equal(setup().status, 0, 'Reinstall alongside preserved files failed');
    }
    console.log('Verified fresh install, profile isolation, upgrade, reinstall and uninstall preserving user data.');
} finally { fs.rmSync(temp, { force: true, recursive: true, maxRetries: 4 }); }
