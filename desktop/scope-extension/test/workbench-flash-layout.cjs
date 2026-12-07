// SPDX-License-Identifier: MIT
// Actual ARM GCC builds through the native service. No device command is issued.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const path = require('node:path');
const os = require('node:os');
const { spawn } = require('node:child_process');
const { createInterface } = require('node:readline');

const toolkit = process.env.NODU_TEST_TOOLKIT || path.resolve(__dirname, '../../.tools/stm32/darwin');
const binary = process.env.NODU_PERIPHERAL_NATIVE || path.resolve(__dirname, '../../native/target/release/nodu-embedded');

test('native artifact validation rejects real offset F103/F407 BINs and preserves same-base reserved layouts', { timeout: 120000 }, async t => {
    if (!await fs.access(path.join(toolkit, 'arm-gnu/bin/arm-none-eabi-gcc' + (process.platform === 'win32' ? '.exe' : ''))).then(() => true, () => false)) {
        return t.skip('Set NODU_TEST_TOOLKIT to a runnable ARM GCC toolkit');
    }
    const root = await fs.mkdtemp(path.join(os.tmpdir(), 'nodu-flash-layout-'));
    const resources = path.resolve(__dirname, '../resources/stm32');
    const child = spawn(binary, ['--resources', resources, '--toolkit', toolkit, '--data-dir', path.join(root, 'data')]);
    const pending = new Map();
    let next = 0, stderr = '';
    child.stderr.on('data', bytes => { stderr += bytes; });
    const reader = createInterface({ input: child.stdout });
    reader.on('line', line => {
        const message = JSON.parse(line), callback = pending.get(message.id);
        if (!callback) return;
        pending.delete(message.id);
        clearTimeout(callback.timer);
        if (message.error) callback.reject(Object.assign(Error(message.error), { code: message.code, detail: message.detail }));
        else callback.resolve(message.result);
    });
    child.on('error', error => { for (const callback of pending.values()) callback.reject(error); });
    child.on('exit', code => { for (const callback of pending.values()) callback.reject(Error(`native exit ${code} ${stderr}`)); });
    const request = (method, args) => new Promise((resolve, reject) => {
        assert(['createProject', 'build', 'openProject'].includes(method), 'The layout regression is compile-only');
        const id = ++next;
        const timer = setTimeout(() => { pending.delete(id); reject(Error(`timeout ${method}`)); }, 60000);
        pending.set(id, { resolve, reject, timer });
        child.stdin.write(JSON.stringify({ id, method, args }) + '\n');
    });
    t.after(async () => {
        child.kill();
        reader.close();
        for (const callback of pending.values()) clearTimeout(callback.timer);
        await fs.rm(root, { recursive: true, force: true });
    });
    for (const board of ['chip-f103c8@1', 'chip-f407zg@1']) {
        const project = await request('createProject', { parent: root, name: board.split('@')[0], board, template: 'uart-hello', method: 'stlink' });
        const linkFile = path.join(project.path, `Linker/${project.chip.id}_FLASH.ld`);
        const original = await fs.readFile(linkFile, 'utf8');
        const replaceFlash = (base, length) => original.replace(/FLASH\s*\(rx\)\s*:\s*ORIGIN\s*=\s*[^,]+,\s*LENGTH\s*=\s*[^\r\n}]+/, `FLASH (rx) : ORIGIN = 0x${base.toString(16)}, LENGTH = 0x${length.toString(16)}`);
        const normal = await request('build', { path: project.path });
        assert.equal(normal.ok, true, JSON.stringify(normal));
        const firstArtifact = JSON.parse(await fs.readFile(path.join(project.path, '.nodu/artifacts', normal.artifact.bundleSha256, 'artifact.json'), 'utf8'));
        assert.equal(firstArtifact.flashStart, '0x08000000');

        await fs.writeFile(linkFile, replaceFlash(0x08000000, project.chip.flash.size - (board.includes('f407') ? 0x20000 : 0x800)));
        const reserved = await request('build', { path: project.path });
        assert.equal(reserved.ok, true, JSON.stringify(reserved));

        await fs.writeFile(linkFile, replaceFlash(0x08004000, project.chip.flash.size - 0x4000));
        await assert.rejects(request('build', { path: project.path }), error => error.code === 'flashLayout' && /08004000/.test(error.message));
        assert((await fs.stat(path.join(project.path, 'build/debug/firmware.elf'))).size > 0, 'GCC produced an ELF before artifact validation rejected it');
        assert((await fs.stat(path.join(project.path, 'build/debug/firmware.bin'))).size > 0);
        await assert.rejects(fs.stat(path.join(project.path, '.nodu/current-build.json')), { code: 'ENOENT' });
        const rejected = await request('openProject', { path: project.path });
        assert.equal(rejected.currentBuild, null);

        await fs.writeFile(linkFile, original);
        const recovered = await request('build', { path: project.path });
        assert.equal(recovered.ok, true, JSON.stringify(recovered));
        t.diagnostic(`${board} default, reduced application region and recovery passed; real 0x08004000 ELF/BIN was rejected`);
    }
});
