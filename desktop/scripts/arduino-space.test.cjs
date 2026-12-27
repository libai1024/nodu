// SPDX-License-Identifier: MIT
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const { tmpdir } = require('node:os');
const { dirname, join } = require('node:path');
const { size, measureSpace, measureInstallation } = require('./arduino-space.cjs');

function fixture(t) {
    const root = fs.mkdtempSync(join(tmpdir(), 'nodu-space-'));
    t.after(() => fs.rmSync(root, { recursive: true, force: true }));
    const data = join(root, 'Data');
    function put(name, n) {
        const file = join(data, name);
        fs.mkdirSync(dirname(file), { recursive: true }); fs.writeFileSync(file, Buffer.alloc(n));
    }
    return { data, root, put };
}
test('reports exact non-overlapping totals for either measurement root', t => {
    const { data, put } = fixture(t);
    assert.equal(measureSpace(data).bytes, 0);
    const files = { c3Compiler: 'data/internal/esp32_esp-rv32_2601_test/bin/gcc.exe',
        s3Compiler: 'data/internal/esp32_esp-x32_2601_test/bin/gcc.exe', c3Sdk: 'data/internal/esp32_esp32c3-libs_3/lib.a',
        s3Sdk: 'data/internal/esp32_esp32s3-libs_3/lib.a', sharedTools: 'data/internal/esp32_esptool_py_5/tool',
        core: 'data/internal/esp32_esp32_3/boards.txt', libraries: 'data/internal/ArduinoJson_7/library.properties',
        libraryDownloads: 'downloads/libraries/ArduinoJson.zip', otherDownloads: 'downloads/packages/gcc.zip',
        indexes: 'data/package_index.json', builds: 'builds/token/app.elf', cache: 'cache/core.a', user: 'user/example.ino',
        offlinePacks: 'offline-packs/verified/cli/cli.zip', otherArduino: '.test' };
    for (const [index, name] of Object.values(files).entries()) put('arduino/' + name, index + 1);
    put('temp/cli-staging/tmp', 101); put('Projects/示例/test.ino', 32);
    const { bytes, breakdown } = measureSpace(data);
    assert.equal(bytes, size(data));
    assert.equal(bytes, Object.values(breakdown).reduce((a, b) => a + b, 0));
    assert.equal(breakdown.temporary, 101); assert.equal(breakdown.otherData, 32);
    const mac = measureSpace(join(data, 'arduino'), 'arduino');
    for (const [index, name] of Object.keys(files).entries()) {
        assert.equal(breakdown[name], index + 1, name); assert.equal(mac.breakdown[name], index + 1, name);
    }
    assert.equal(mac.bytes, bytes - 133);
});
test('installed bytes separate compilers, offline archives, editor and drivers from the writable profile', t => {
    const { data, put } = fixture(t);
    const resources = 'resources/app/node_modules/@scope/studio-extension/resources/';
    const inputs = { armGnu: 'toolkits/stm32/win32-x64/arm-gnu/bin/arm-none-eabi-gcc.exe',
        stm32Other: 'toolkits/stm32/win32-x64/openocd/bin/openocd.exe', esp32Archives: 'arduino/offline/win32-x64/downloads/packages/rv32.zip',
        arduinoResources: 'arduino/offline/win32-x64/data/package_index.json', arduinoLanguage: 'bin/win32-x64/arduino-clangd/bin/clangd.exe',
        noduBinaries: 'bin/win32-x64/nodu-device.exe', media: 'bin/win32-x64/ffmpeg.exe' };
    for (const [index, file] of Object.values(inputs).entries()) put(resources + file, index + 1);
    put('resources/app/lib/backend/main.js', 11); put('drivers/CH343/driver.inf', 12);
    put('Nodu.exe', 13); put('Uninstall.exe', 14); put('Data/Projects/mine.c', 5000);
    const { breakdown, bytes } = measureInstallation(data);
    assert.equal(bytes, size(data) - 5000);
    assert.equal(bytes, Object.values(breakdown).reduce((total, n) => total + n, 0));
    assert.equal(breakdown.application, 11); assert.equal(breakdown.drivers, 12);
    assert.equal(breakdown.electronAndInstaller, 27);
    for (const [index, name] of Object.keys(inputs).entries()) assert.equal(breakdown[name], index + 1, name);
});

test('space accounting skips redirected directories and rejects a redirected root', t => {
    const { data, root, put } = fixture(t); put('temp/file', 9);
    const link = join(data, 'arduino');
    fs.symlinkSync(root, link, process.platform === 'win32' ? 'junction' : 'dir');
    assert.equal(measureSpace(data).bytes, 9); assert.equal(size(data), 9);
    assert.throws(() => measureSpace(link), /real directory/);
});
