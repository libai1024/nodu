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
test('Windows release inputs cannot reintroduce the previous Arduino language runtime or plugin', t => {
    const folder = root(t);
    execFileSync(python, ['-c', `
import io, runpy, sys, zipfile
from pathlib import Path
restore = runpy.run_path(sys.argv[1])["restore"]
base = Path(sys.argv[2])
config = restore.__globals__
config.update(DESKTOP=base, RES=base/"res", OUT=base/"out")
bin_dir = config["RESOURCE"] + "bin/win32-x64/"
plugins = config["APP"] + "plugins/"
data = io.BytesIO()
with zipfile.ZipFile(data, "w") as archive:
    for name in ("nodu-device.exe", "arduino-language-server.exe", "ARDUINO-LANGUAGE-TOOLS.json",
                 "arduino-clangd-launcher.exe", "arduino-clangd/bin/clangd.exe", "ffmpeg.exe", "SDL2.dll"):
        archive.writestr(bin_dir + name, "old")
    archive.writestr(plugins + "nodu-arduino-language/extension.cjs", "obsolete")
    archive.writestr(plugins + "other/extension.cjs", "keep")
with zipfile.ZipFile(data) as archive:
    restore(archive)
`, path.join(__dirname, 'windows-release-inputs.py'), folder]);
    assert.deepEqual(fs.readdirSync(path.join(folder, 'res/bin', host)).sort(), ['SDL2.dll', 'ffmpeg.exe']);
    assert.deepEqual(fs.readdirSync(path.join(folder, 'plugins')), ['other']);
});

function root(t) {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-基础版-'));
    t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
    return dir;
}
test('Windows clang pins the linker timestamp and keeps explicit compiler overrides', () => {
    const { launcherArgs } = require('./windows-arduino-launcher.cjs');
    const flags = ['-O2', '-fuse-ld=lld', '-Wl,/timestamp:0', 'source.c', '-o', 'launcher.exe'];
    for (const cc of ['clang', 'C:\\Program Files\\LLVM\\bin\\CLANG.EXE']) {
        assert.deepEqual(launcherArgs(cc, 'source.c', 'launcher.exe', 'obj'), flags);
    }
    assert.deepEqual(launcherArgs('cl', 'source.c', 'launcher.exe', 'obj'),
        ['/nologo', '/O2', 'source.c', '/Fo:obj\\', '/Fe:launcher.exe']);
    assert.deepEqual(launcherArgs('custom-cc', 'source.c', 'launcher.exe', 'obj'),
        ['-O2', 'source.c', '-o', 'launcher.exe']);
});

test('obsolete launcher caches and changed binaries cannot replace a fresh clang build', t => {
    const { launcherMetadata, launcherCurrent } = require('./windows-arduino-launcher.cjs');
    const file = path.join(root(t), 'launcher.exe');
    fs.writeFileSync(file, 'compiler output');
    const current = launcherMetadata(file, 'clang');
    assert.ok(launcherCurrent(file, current, 'clang'));
    assert.equal(launcherCurrent(file, undefined, 'clang'), false);
    const legacy = { sha256: current.sha256, binarySha256: current.binarySha256 };
    assert.equal(launcherCurrent(file, legacy, 'clang'), false);
    assert.equal(launcherCurrent(file, current, 'cl'), false);
    assert.equal(launcherCurrent(file, { ...current, sha256: 'outdated' }, 'clang'), false);
    fs.appendFileSync(file, 'changed');
    assert.equal(launcherCurrent(file, current, 'clang'), false);
});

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
    assert.ok(script.indexOf('-Mode CheckInstall -Profile base') > 0);
    assert.ok(script.indexOf('-Mode CheckInstall') < script.indexOf('SetOutPath "$INSTDIR"'));
    assert.ok(script.includes('-Mode Uninstall'));
    assert.ok(!script.includes('Delete "$INSTDIR\\*') && !script.includes('RMDir /r'));
    assert.ok(script.includes('$1 <= 3'));
    fs.mkdirSync(path.join(portable, 'Data'));
    assert.throws(() => uninstallInventory(portable), /Unsafe/);
});

const shell = process.platform === 'win32' ? 'powershell.exe' : 'pwsh';
const skip = process.platform !== 'win32' && spawnSync(shell, ['-Version']).status !== 0;
test('installer preflight checks profile, file conflicts and junctions before any writes', { skip }, t => {
    const dir = root(t), target = path.join(dir, '安装目录'), inventory = path.join(dir, 'contents.gz');
    const app = path.join(target, 'Nodu.exe'), marker = path.join(target, 'NoduPortable.json');
    const write = profile => fs.writeFileSync(marker, JSON.stringify({ schema: 1, profile, dataDirectory: 'Data' }));
    fs.mkdirSync(path.join(target, 'resources'), { recursive: true });
    fs.writeFileSync(app, 'original');
    write('base');
    fs.writeFileSync(path.join(target, 'resources', 'shipped.txt'), 'app');
    fs.writeFileSync(inventory, uninstallInventory(target));
    const check = (dest = target, digest = sha256(inventory)) => spawnSync(shell, ['-NoProfile', '-NonInteractive', '-File',
        path.join(__dirname, 'windows-uninstall.ps1'), '-Mode', 'CheckInstall', '-Profile', 'base', '-Inventory', inventory,
        '-Destination', dest, '-ExpectedHash', digest], { encoding: 'utf8' });
    assert.equal(check(target, '0'.repeat(64)).status, 1);
    const upgrade = check(); assert.equal(upgrade.status, 0, upgrade.stderr);
    write('full');
    assert.equal(check().status, 1);
    fs.unlinkSync(marker);
    assert.equal(check().status, 1);
    assert.equal(fs.readFileSync(app, 'utf8'), 'original');
    fs.unlinkSync(app);
    assert.equal(check().status, 1, 'nested file conflicts must block an unmarked install');
    fs.renameSync(path.join(target, 'resources'), path.join(dir, 'outside'));
    fs.symlinkSync(path.join(dir, 'outside'), path.join(target, 'resources'), 'junction');
    assert.equal(check().status, 1);
    fs.unlinkSync(path.join(target, 'resources'));
    fs.mkdirSync(path.join(target, 'Data'));
    fs.writeFileSync(path.join(target, 'Data', 'main.c'), 'mine');
    fs.writeFileSync(path.join(target, 'notes.txt'), 'notes');
    assert.equal(check().status, 0, 'user files must survive reinstall');
    fs.symlinkSync(target, path.join(dir, 'redirect'), 'junction');
    assert.equal(check(path.join(dir, 'redirect', 'Data')).status, 1);
    assert.equal(fs.readFileSync(path.join(target, 'Data', 'main.c'), 'utf8'), 'mine');
    assert.equal(fs.readFileSync(path.join(dir, 'outside', 'shipped.txt'), 'utf8'), 'app');
});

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
        path.join(__dirname, 'windows-uninstall.ps1'), '-Mode', 'Uninstall', '-Destination', dir, '-ExpectedHash', expected], { encoding: 'utf8' });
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
