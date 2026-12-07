// SPDX-License-Identifier: MIT
// PATH installation of the `nodu` command: no elevation, never overwrite
// anything that is not a Nodu launcher link; Windows only reports the directory.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { cliShimStatus, installCliShim } = require('../lib/node/cli/install');

const posixOnly = { skip: process.platform === 'win32' ? 'symlink scenarios run on macOS/Linux' : false };

function fixture(t, { local = true, localOnPath = true } = {}) {
    const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-cli-install-')));
    t.after(() => { try { fs.chmodSync(path.join(root, 'system'), 0o755); } catch { /* absent */ } fs.rmSync(root, { recursive: true, force: true }); });
    const cliDir = path.join(root, 'App.app/Contents/Resources/app/node_modules/@scope/studio-extension/resources/cli');
    fs.mkdirSync(cliDir, { recursive: true });
    fs.writeFileSync(path.join(cliDir, 'nodu'), '#!/bin/sh\necho nodu\n', { mode: 0o755 });
    fs.writeFileSync(path.join(cliDir, 'nodu.cmd'), '@echo off\r\n');
    const home = path.join(root, 'home'), localBin = path.join(home, '.local/bin'), system = path.join(root, 'system'), other = path.join(root, 'other-bin');
    fs.mkdirSync(home, { recursive: true }); fs.mkdirSync(system); fs.mkdirSync(other);
    if (local) fs.mkdirSync(localBin, { recursive: true });
    const pathValue = [other, ...(localOnPath ? [localBin] : []), system, '/usr/bin', '/bin'].join(':');
    return { root, cliDir, home, localBin, system, other, options: { home, cliDir, systemBin: system, pathValue, platform: process.platform, env: { HOME: home } } };
}

test('links into ~/.local/bin when it exists and is on PATH; a second install is a no-op', posixOnly, async t => {
    const f = fixture(t);
    const before = await cliShimStatus(f.options);
    assert.equal(before.installed, false);
    assert.equal(before.launcherReady, true);
    assert.equal(before.target, path.join(f.localBin, 'nodu'));
    const result = await installCliShim(f.options);
    assert.equal(result.action, 'created', result.message);
    assert.equal(fs.readlinkSync(path.join(f.localBin, 'nodu')), path.join(f.cliDir, 'nodu'));
    assert.equal(result.installed, true);
    const after = await cliShimStatus(f.options);
    assert.equal(after.installed, true);
    assert.equal(after.found, path.join(f.localBin, 'nodu'));
    const again = await installCliShim(f.options);
    assert.equal(again.action, 'unchanged');
});

test('falls back to the system directory without elevation and reports when it is not writable', posixOnly, async t => {
    const f = fixture(t, { local: false });
    const created = await installCliShim(f.options);
    assert.equal(created.action, 'created', created.message);
    assert.equal(created.link, path.join(f.system, 'nodu'));
    fs.unlinkSync(created.link);
    if (process.getuid?.() !== 0) {
        fs.chmodSync(f.system, 0o555);
        const roStatus = await cliShimStatus(f.options);
        assert.equal(roStatus.installed, false);
        assert.match(roStatus.message, /无写入权限/);
        const manual = await installCliShim(f.options);
        assert.equal(manual.action, 'manual');
        assert.match(manual.message, /管理员/);
        assert.ok(manual.manual.some(line => line.includes(path.join(f.cliDir, 'nodu'))));
        assert.equal(fs.existsSync(path.join(f.system, 'nodu')), false);
    }
    const hidden = fixture(t, { localOnPath: false });
    const offPath = await installCliShim(hidden.options);
    assert.equal(offPath.link, path.join(hidden.system, 'nodu'), '~/.local/bin is used only when it is on PATH');
});

test('existing files and foreign links are never overwritten; stale Nodu links are updated', posixOnly, async t => {
    const f = fixture(t);
    const link = path.join(f.localBin, 'nodu');
    fs.writeFileSync(link, '#!/bin/sh\necho mine\n', { mode: 0o755 });
    const file = await installCliShim(f.options);
    assert.equal(file.action, 'conflict');
    assert.equal(fs.readFileSync(link, 'utf8'), '#!/bin/sh\necho mine\n');
    fs.unlinkSync(link);
    fs.symlinkSync('/bin/echo', link);
    const foreign = await installCliShim(f.options);
    assert.equal(foreign.action, 'conflict');
    assert.equal(fs.readlinkSync(link), '/bin/echo');
    fs.unlinkSync(link);
    fs.symlinkSync('/Volumes/Old/Nodu.app/Contents/Resources/app/node_modules/@scope/studio-extension/resources/cli/nodu', link);
    const stale = await installCliShim(f.options);
    assert.equal(stale.action, 'replaced', stale.message);
    assert.equal(fs.readlinkSync(link), path.join(f.cliDir, 'nodu'));
});

test('status reports a different nodu earlier on PATH as a conflict', posixOnly, async t => {
    const f = fixture(t);
    fs.writeFileSync(path.join(f.other, 'nodu'), '#!/bin/sh\n', { mode: 0o755 });
    const status = await cliShimStatus(f.options);
    assert.equal(status.installed, false);
    assert.match(status.conflict, /不是当前安装/);
    const result = await installCliShim(f.options);
    assert.equal(result.action, 'created');
    assert.equal(result.installed, false);
    assert.match(result.message, /仍会优先生效/);
});

test('a missing launcher is reported instead of linking', posixOnly, async t => {
    const f = fixture(t);
    fs.rmSync(path.join(f.cliDir, 'nodu'));
    const result = await installCliShim(f.options);
    assert.equal(result.action, 'manual');
    assert.equal(result.launcherReady, false);
    assert.equal(fs.existsSync(path.join(f.localBin, 'nodu')), false);
});

test('Windows reports the directory for the user Path and recognises an existing entry', async t => {
    const f = fixture(t);
    const base = { cliDir: f.cliDir, platform: 'win32', pathValue: 'C:\\Windows\\System32', env: { USERPROFILE: f.home, LOCALAPPDATA: 'C:\\Users\\me\\AppData\\Local' } };
    const missing = await installCliShim({ ...base, readUserPath: () => 'C:\\Tools;%LOCALAPPDATA%\\Programs' });
    assert.equal(missing.action, 'manual');
    assert.equal(missing.installed, false);
    assert.equal(missing.directory, f.cliDir);
    assert.ok(missing.manual.some(line => line.includes(f.cliDir)));
    assert.equal(missing.launcher.endsWith('nodu.cmd'), true);
    const present = await cliShimStatus({ ...base, readUserPath: () => `C:\\Tools;${f.cliDir}\\` });
    assert.equal(present.inUserPath, true);
    assert.equal(present.installed, true);
    const unchanged = await installCliShim({ ...base, readUserPath: () => `C:\\Tools;${f.cliDir}` });
    assert.equal(unchanged.action, 'unchanged');
});

test('macOS App Translocation paths return action manual and prompt moving Nodu to Applications', posixOnly, async t => {
    const f = fixture(t);
    const translocatedDir = path.join(f.root, 'private/var/folders/xx/yy/T/AppTranslocation/1234-ABCD/d/Nodu.app/Contents/Resources/app/node_modules/@scope/studio-extension/resources/cli');
    fs.mkdirSync(translocatedDir, { recursive: true });
    fs.writeFileSync(path.join(translocatedDir, 'nodu'), '#!/bin/sh\necho nodu\n', { mode: 0o755 });
    const opts = { ...f.options, platform: 'darwin', cliDir: translocatedDir };

    const status = await cliShimStatus(opts);
    assert.equal(status.installed, false);
    assert.equal(status.target, undefined);
    assert.match(status.message, /App Translocation/);
    assert.match(status.message, /应用程序/);

    const result = await installCliShim(opts);
    assert.equal(result.action, 'manual');
    assert.equal(result.installed, false);
    assert.match(result.message, /应用程序/);
    assert.ok(result.manual.some(step => step.includes('应用程序')));
    assert.equal(fs.existsSync(path.join(f.localBin, 'nodu')), false, 'never creates a broken link into AppTranslocation');

    const aliasDir = path.join(f.root, 'alias-cli');
    fs.symlinkSync(translocatedDir, aliasDir);
    const viaSymlink = await installCliShim({ ...f.options, platform: 'darwin', cliDir: aliasDir });
    assert.equal(viaSymlink.action, 'manual');
    assert.match(viaSymlink.message, /应用程序/);
});
