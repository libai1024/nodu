// SPDX-License-Identifier: MIT
// Logical file sizes for acceptance runs. Never follow junctions or report workspace names.
'use strict';
const fs = require('node:fs');
const path = require('node:path');

function walk(directory, visit, prefix = '') {
    const stat = fs.lstatSync(directory, { throwIfNoEntry: false });
    if (!stat) return;
    if (!stat.isDirectory() || stat.isSymbolicLink()) throw new Error('Expected a real directory for space accounting');
    let entries;
    try { entries = fs.readdirSync(directory, { withFileTypes: true }); }
    catch (error) { if (error.code === 'ENOENT' && prefix) return; throw error; }
    for (const entry of entries) {
        const name = prefix + entry.name, file = path.join(directory, entry.name);
        if (entry.isDirectory() && !entry.isSymbolicLink()) {
            walk(file, visit, name + '/');
        } else if (entry.isFile()) {
            const current = fs.lstatSync(file, { throwIfNoEntry: false });
            if (current?.isFile()) visit(name, current.size);
        }
    }
}

function size(directory) {
    let total = 0;
    walk(directory, (_, bytes) => { total += bytes; });
    return total;
}

function bucket(file) {
    if (file.startsWith('temp/')) return 'temporary';
    if (!file.startsWith('arduino/')) return 'otherData';
    const name = file.slice(8);
    if (name.startsWith('data/internal/')) {
        const folder = name.split('/')[2];
        if (folder.startsWith('esp32_esp-rv32_')) return 'c3Compiler';
        if (folder.startsWith('esp32_esp-x32_')) return 's3Compiler';
        if (folder.startsWith('esp32_esp32c3-libs_')) return 'c3Sdk';
        if (folder.startsWith('esp32_esp32s3-libs_')) return 's3Sdk';
        if (folder.startsWith('esp32_esp32_')) return 'core';
        return /^(esp32|arduino)_/.test(folder) ? 'sharedTools' : 'libraries';
    }
    if (/^(bin|tools|data\/packages)\//.test(name)) return 'sharedTools';
    if (/^(cache|prepare)\//.test(name)) return 'cache';
    if (name.startsWith('builds/')) return 'builds';
    if (name.startsWith('offline-packs/')) return 'offlinePacks';
    if (name.startsWith('downloads/libraries/')) return 'libraryDownloads';
    if (name.startsWith('downloads/')) return 'otherDownloads';
    if (name.startsWith('user/')) return 'user';
    if (/^data\/[^/]*index[^/]*$/.test(name)) return 'indexes';
    if (/^(bootstrap|tmp|data\/tmp)\//.test(name)) return 'temporary';
    return 'otherArduino';
}

// The macOS sandbox hands us the Arduino home directly. The Windows installer has a Data root.
function measureSpace(root, kind = 'data') {
    if (kind !== 'data' && kind !== 'arduino') throw new Error('Unknown measurement root');
    const breakdown = { c3Compiler: 0, c3Sdk: 0, s3Compiler: 0, s3Sdk: 0, core: 0, sharedTools: 0,
        libraries: 0, libraryDownloads: 0, otherDownloads: 0, indexes: 0, cache: 0, builds: 0,
        temporary: 0, user: 0, offlinePacks: 0, otherArduino: 0, otherData: 0 };
    let bytes = 0;
    walk(root, (name, count) => {
        breakdown[bucket(kind === 'arduino' ? 'arduino/' + name : name)] += count;
        bytes += count;
    });
    return { bytes, breakdown };
}

module.exports = { size, measureSpace };
