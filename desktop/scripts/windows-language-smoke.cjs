// SPDX-License-Identifier: MIT
// Run against the rebuilt Windows launcher or a native POSIX test build of the same source.
'use strict';
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { execFileSync, spawnSync } = require('node:child_process');
const win = process.platform === 'win32';
const bin = path.resolve(__dirname, '../scope-extension/resources/bin/win32-x64');
const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'Nodu 语言服务 '));
try {
    const launcher = path.join(temp, win ? '本地 启动器.exe' : '本地 启动器');
    if (win) {
        fs.copyFileSync(path.join(bin, 'arduino-clangd-launcher.exe'), launcher);
    } else {
        execFileSync('cc', ['-std=c11', '-Wall', '-Wextra', '-Werror', '-O2', path.join(__dirname, 'arduino-clangd-launcher.c'), '-o', launcher]);
    }
    const data = path.join(temp, '示例 工程', 'Data', 'arduino', 'data');
    const script = path.join(temp, '模拟 clangd.cjs');
    fs.writeFileSync(script, 'process.stdout.write(JSON.stringify(process.argv.slice(2)))');
    const real = path.join(temp, win ? '参数 接收程序.exe' : '参数 接收程序');
    if (win) { fs.copyFileSync(process.execPath, real); }
    else { fs.symlinkSync(process.execPath, real); }
    const env = { ...process.env, NODU_ARDUINO_CLANGD_REAL: real, NODU_ARDUINO_DATA: data };
    const received = ['--compile-commands-dir=' + path.join(temp, '临时 build'), '', 'with "quotes"', 'trailing \\', '-j', '1'];
    const output = execFileSync(launcher, [script, '-query-driver=obsolete', ...received, '--query-driver=duplicate'], { env, encoding: 'utf8' });
    const base = data.replace(/\\/g, '/');
    assert.deepEqual(JSON.parse(output), [...received, '--query-driver=' + base + '/packages/**,' + base + '/internal/**']);
    for (const value of ['', 'invalid,path', 'new\nline']) {
        const result = spawnSync(launcher, [script], { env: { ...env, NODU_ARDUINO_DATA: value } });
        assert.equal(result.status, 2);
    }
    if (win) {
        const actual = path.join(bin, 'arduino-clangd/bin/clangd.exe');
        const version = execFileSync(launcher, ['--version'], { env: { ...env, NODU_ARDUINO_CLANGD_REAL: actual }, encoding: 'utf8' });
        assert.match(version, /clangd version 21\.1\.8\b/);
    }
    console.log(process.platform, 'launcher argument and path checks passed');
} finally {
    fs.rmSync(temp, { recursive: true, force: true, maxRetries: 3 });
}
