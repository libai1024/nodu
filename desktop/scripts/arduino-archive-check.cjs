// SPDX-License-Identifier: MIT
// Shared by the isolated macOS run and the installed Windows smoke test.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');

module.exports = function archiveCheck(home, manifest) {
    assert.equal(manifest.host, `${process.platform}-${process.arch}`);
    const files = manifest.files.filter(file => file.kind === 'package' || file.kind === 'cli');
    assert.ok(files.some(file => file.kind === 'cli') && files.some(file => file.kind === 'package'));
    for (const file of files) {
        assert.match(file.target, /^downloads\/(?:packages\/)?[^/\\:]+$/);
        assert.ok(Number.isSafeInteger(file.size) && file.size > 0);
    }
    const report = { count: files.length, bytes: files.reduce((sum, file) => sum + file.size, 0), samples: [] };
    const components = new Map(manifest.components.map(c => [c.archive, c.id.split('@')[0]]));
    const chips = { esp32c3: ['esp32:esp-rv32', 'esp32:esp32c3-libs'], esp32s3: ['esp32:esp-x32', 'esp32:esp32s3-libs'] };
    const common = ['arduino-cli', 'esp32:esptool_py', 'esp32:mklittlefs', 'esp32:mkspiffs', 'builtin:ctags',
        'builtin:dfu-discovery', 'builtin:mdns-discovery', 'builtin:serial-discovery', 'builtin:serial-monitor'];
    const installed = new Set();
    let current;
    function measure(stage, expected) {
        let bytes = 0, count = 0;
        for (const file of files) {
            const copy = fs.lstatSync(path.join(home, file.target), { throwIfNoEntry: false });
            if (copy) { assert.ok(copy.isFile()); bytes += copy.size; ++count; }
            assert.equal(copy?.size, expected.includes(components.get(file.path)) ? file.size : undefined, `${stage}: ${file.target}`);
        }
        assert.equal(count, expected.length, 'Missing archive records: ' + stage);
        report.samples.push({ stage, count, bytes });
    }
    return {
        report,
        invalidateEvidence() { installed.clear(); },
        // Observe the downloads before a CLI call as well as after success. Checking only the
        // final size would miss a full re-copy followed by another cleanup on every build.
        beforeCli(operation, chip) {
            assert.ok(Object.hasOwn(chips, chip));
            current = chip;
            measure('before-' + operation, [...(installed.size ? [] : common), ...(installed.has(chip) ? [] : chips[chip])]);
        },
        afterSuccess(stage) {
            assert.ok(report.samples.length > 0, 'Missing cold installation sample');
            installed.add(current);
            measure(stage, []);
        },
        checkInstalled({ breakdown }) {
            for (const [chip, prefix] of [['esp32c3', 'c3'], ['esp32s3', 's3']]) {
                for (const suffix of ['Compiler', 'Sdk']) {
                    assert.equal(breakdown[prefix + suffix] > 0, installed.has(chip), chip + ' ' + suffix);
                }
            }
        },
    };
};
