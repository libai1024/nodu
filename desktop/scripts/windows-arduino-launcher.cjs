// SPDX-License-Identifier: MIT
// Build input for both the full installer and the version-pinned ESP32 ZIP.
'use strict';
const fs = require('node:fs');
const path = require('node:path');
const { createHash } = require('node:crypto');
const { execFileSync } = require('node:child_process');

const source = path.join(__dirname, 'arduino-clangd-launcher.c');
const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const compiler = cc => path.win32.basename(cc).toLowerCase().replace(/\.exe$/, '');

function launcherArgs(cc, input, output, stage) {
    switch (compiler(cc)) {
        case 'cl': return ['/nologo', '/O2', input, '/Fo:' + stage + '\\', '/Fe:' + output];
        // A wall-clock PE timestamp would invalidate the entire optional package.
        case 'clang': return ['-O2', '-fuse-ld=lld', '-Wl,/timestamp:0', input, '-o', output];
        default: return ['-O2', input, '-o', output];
    }
}

function launcherMetadata(file, cc = process.env.CC || 'clang') {
    // Compare effective compiler options, excluding host and staging paths.
    const recipe = [compiler(cc), ...launcherArgs(cc, 'input', 'output', 'stage')];
    return {
        sha256: hash(fs.readFileSync(source)),
        binarySha256: hash(fs.readFileSync(file)),
        recipeSha256: hash(JSON.stringify(recipe))
    };
}

function launcherCurrent(file, cached, cc) {
    if (!cached?.recipeSha256 || !fs.existsSync(file)) { return false; }
    const actual = launcherMetadata(file, cc);
    return Object.keys(actual).every(key => cached[key] === actual[key]);
}

function buildLauncher(output, stage) {
    const cc = process.env.CC || 'clang';
    execFileSync(cc, launcherArgs(cc, source, output, stage), { stdio: 'inherit' });
    return launcherMetadata(output, cc);
}

// The Windows repeatability check supplies a fresh editor directory.
if (require.main === module) {
    const stage = process.argv[2];
    if (process.platform !== 'win32' || !stage || !path.isAbsolute(stage)) {
        throw new Error('Expected an absolute Windows staging directory');
    }
    const file = path.join(stage, 'arduino-clangd-launcher.exe');
    if (fs.existsSync(file)) { throw new Error('Refusing to overwrite an existing launcher'); }
    buildLauncher(file, stage);
}

module.exports = { buildLauncher, launcherArgs, launcherCurrent, launcherMetadata };
