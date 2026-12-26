// SPDX-License-Identifier: MIT
'use strict';
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { createHash } = require('node:crypto');
const { execFileSync, spawnSync } = require('node:child_process');
const { scriptFor, sha256, uninstallInventory, verifyBase } = require('./package-windows-installer.cjs');
const python = process.platform === 'win32' ? 'python' : 'python3';
const host = 'win32-x64';
function root(t) {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-基础版-'));
    t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
    return dir;
}
function makePack(t) {
    const dir = root(t), offline = path.join(dir, 'offline'), release = path.join(offline, host);
    const files = Array.from({ length: 14 }, (_, i) => {
        const name = i ? 'downloads/packages/tool-' + i + '.zip' : 'cli/arduino-cli.zip';
        const file = path.join(release, name);
        fs.mkdirSync(path.dirname(file), { recursive: true });
        fs.writeFileSync(file, Buffer.alloc(i + 3, i));
        return { path: name, kind: i ? 'package' : 'cli', size: i + 3, sha256: sha256(file) };
    });
    fs.writeFileSync(path.join(release, 'manifest.json'), JSON.stringify({ host, releaseReady: true, files }));
    const pack = path.join(dir, 'Nodu-2.1.0-esp32-win32-x64.zip');
    const code = 'import pathlib, runpy, sys, json; f=runpy.run_path(sys.argv[1])["write_package"]; print(json.dumps(f(pathlib.Path(sys.argv[2]),pathlib.Path(sys.argv[3]),"2.1.0")))';
    const pinned = JSON.parse(execFileSync(python, ['-c', code, path.join(__dirname, 'windows-esp32-pack.py'), release, pack]));
    fs.writeFileSync(path.join(offline, 'required.json'), JSON.stringify({ optionalPack: pinned }));
    for (const file of files) fs.unlinkSync(path.join(release, file.path));
    return { dir, offline, release, files, pinned, pack, info: { profile: 'base', version: '2.1.0', esp32Package: pinned.sha256 } };
}
test('Windows pack generator pins exact payload ranges and preserves the original bytes', t => {
    const f = makePack(t), bytes = fs.readFileSync(f.pack);
    verifyBase(f.offline, f.info, f.dir);
    assert.equal(f.pinned.entries.length, 14);
    for (const entry of f.pinned.entries) {
        const expected = f.files.find(file => file.path === entry.path);
        assert.equal(createHash('sha256').update(bytes.subarray(entry.start, entry.start + expected.size)).digest('hex'), expected.sha256);
    }
    assert.equal(makePack(t).pinned.sha256, f.pinned.sha256);
    assert.throws(() => verifyBase(f.offline, { ...f.info, version: '2.0.0' }, f.dir), /mismatch/);
    const first = f.pinned.entries[0], start = first.start;
    first.start = Number.MAX_SAFE_INTEGER;
    fs.writeFileSync(path.join(f.offline, 'required.json'), JSON.stringify({ optionalPack: f.pinned }));
    assert.throws(() => verifyBase(f.offline, f.info, f.dir), /entry/);
    first.start = start;
    fs.writeFileSync(path.join(f.offline, 'required.json'), JSON.stringify({ optionalPack: f.pinned }));
    bytes[start] ^= 1; fs.writeFileSync(f.pack, bytes);
    assert.throws(() => verifyBase(f.offline, f.info, f.dir), /mismatch/);
});
test('base has a separate install and registry target, keeps both drivers and never uninstalls wildcard files', t => {
    const portable = root(t);
    fs.mkdirSync(path.join(portable, 'resources'));
    fs.writeFileSync(path.join(portable, 'resources/中文.cfg'), 'config');
    fs.writeFileSync(path.join(portable, 'Nodu.exe'), 'app');
    const script = scriptFor({ archive: 'D:\\Nodu.zip', output: 'D:\\base.exe', version: '2.1.0', portable, profile: 'base', archiveSha256: 'a'.repeat(64) });
    assert.ok(script.includes('InstallDir "D:\\Nodu-Base"') && script.includes('Uninstall\\NoduBase'));
    assert.ok(script.includes('CH343\\*.inf') && script.includes('Arduino 存储'));
    const list = require('node:zlib').gunzipSync(uninstallInventory(portable)).toString();
    assert.ok(list.split('\n').includes('resources/中文.cfg'));
    assert.ok(script.includes('nodu-uninstall.ps1'));
    assert.ok(!script.includes('Delete "$INSTDIR\\*') && !script.includes('RMDir /r'));
    assert.ok(script.includes('$1 <= 3'));
    fs.mkdirSync(path.join(portable, 'Data'));
    assert.throws(() => uninstallInventory(portable), /Unsafe/);
});

const shell = process.platform === 'win32' ? 'powershell.exe' : 'pwsh';
const skip = process.platform !== 'win32' && spawnSync(shell, ['-Version']).status !== 0;
test('PowerShell removal verifies the inventory before removing shipped files and leaves custom contents and Data', { skip }, t => {
    const dir = root(t), file = name => path.join(dir, name);
    fs.mkdirSync(file('resources')); fs.writeFileSync(file('resources/中文.cfg'), 'original');
    fs.writeFileSync(file('Nodu.exe'), 'fixture');
    const inventory = file('Nodu-contents.gz');
    fs.writeFileSync(inventory, uninstallInventory(dir));
    const digest = sha256(inventory);
    fs.mkdirSync(file('Data')); fs.writeFileSync(file('Data/main.c'), 'main');
    fs.writeFileSync(file('settings.json'), 'mine'); fs.writeFileSync(file('resources/other.cfg'), 'mine');
    const run = expected => spawnSync(shell, ['-NoProfile', '-NonInteractive', '-File',
        path.join(__dirname, 'windows-uninstall.ps1'), '-Destination', dir, '-ExpectedHash', expected], { encoding: 'utf8' });
    assert.equal(run('b'.repeat(64)).status, 1);
    assert.equal(fs.readFileSync(file('Nodu.exe'), 'utf8'), 'fixture');
    fs.renameSync(file('resources'), file('before'));
    fs.symlinkSync(file('before'), file('resources'), 'junction');
    assert.equal(run(digest).status, 1);
    assert.ok(fs.existsSync(file('Nodu.exe')));
    fs.unlinkSync(file('resources'));
    fs.renameSync(file('before'), file('resources'));
    const result = run(digest);
    assert.equal(result.status, 0, result.stderr);
    assert.ok(!fs.existsSync(file('Nodu.exe')) && !fs.existsSync(file('resources/中文.cfg')));
    for (const name of ['Data/main.c', 'settings.json', 'resources/other.cfg']) assert.ok(fs.existsSync(file(name)));
});
