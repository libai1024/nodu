// SPDX-License-Identifier: MIT
// Exercise the actual bundled GDB parser and MI context handling without USB, a TCP stub or a live target.
'use strict';
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const { existsSync } = require('node:fs');
const { execFileSync } = require('node:child_process');
const { tmpdir } = require('node:os');
const { join } = require('node:path');
const { MiProcess } = require('../scope-extension/lib/node/nodu-debug-mi');
const { DebugController } = require('../scope-extension/lib/node/nodu-debug-controller');

const bin = process.env.NODU_TEST_ARM_BIN || join(__dirname, '..', '.tools/stm32-release',
    process.platform + '-' + process.arch, 'arm-gnu/bin');
const tool = name => join(bin, 'arm-none-eabi-' + name + (process.platform === 'win32' ? '.exe' : ''));
const ready = ['gcc', 'gdb', 'nm'].every(name => existsSync(tool(name)));
function words(...values) {
    const data = Buffer.alloc(4 * values.length);
    values.forEach((value, index) => data.writeUInt32LE(value, index * 4));
    return data;
}

// Synthetic ARM ELF32 core with one NT_PRSTATUS note and the two stack frames emitted by
// the bundled GCC for this -O0 fixture. The PC and LR come from labels, not assumed code addresses.
function core(pc, resume, sp) {
    const header = Buffer.alloc(52);
    header.set([0x7f, 69, 76, 70, 1, 1, 1]);
    header.set(words(4 | 40 << 16, 1, 0, 52, 0, 0x05000000, 52 | 32 << 16, 2), 16);
    const registers = Array(18).fill(0);
    registers[7] = registers[13] = sp;
    registers[14] = resume | 1;
    registers[15] = pc;
    registers[16] = 0x01000000;
    const status = Buffer.concat([Buffer.alloc(24), words(1), Buffer.alloc(44), words(...registers, 0)]);
    const note = Buffer.concat([words(5, status.length, 1), Buffer.from('CORE\0\0\0\0'), status]);
    const stack = Buffer.concat([words(0, 22, 0, sp + 16, 0, 11, 0, 0), Buffer.alloc(64)]);
    const noteHeader = words(4, 116, 0, 0, note.length, 0, 0, 4);
    const stackHeader = words(1, 116 + note.length, sp, 0, stack.length, stack.length, 6, 4);
    return Buffer.concat([header, noteHeader, stackHeader, note, stack]);
}

test('bundled ARM GDB reads two counter variables and a live register set in an offline core',
    { skip: ready ? false : 'Set NODU_TEST_ARM_BIN to the bundled GCC, nm and GDB directory', timeout: 30000 }, async t => {
        const cwd = await fs.mkdtemp(join(tmpdir(), 'nodu-debug-core-'));
        t.after(() => fs.rm(cwd, { recursive: true, force: true }));
        await fs.writeFile(join(cwd, 'main.c'), [
            '__attribute__((noinline)) unsigned child(void) {',
            '    volatile unsigned counter = 22;',
            '    __asm volatile("child_stop: nop");',
            '    return counter;',
            '}',
            '__attribute__((noinline)) unsigned parent(void) {',
            '    volatile unsigned counter = 11;',
            '    child();',
            '    __asm volatile("parent_next: nop");',
            '    return counter;',
            '}',
        ].join('\n'));
        const env = { ...process.env, HOME: cwd, TMPDIR: cwd, TEMP: cwd, TMP: cwd };
        execFileSync(tool('gcc'), ['-g', '-O0', '-mcpu=cortex-m3', '-mthumb', '-nostdlib',
            '-Wl,-Ttext=0x08000000,-e,parent', 'main.c', '-o', 'sample.elf'], { cwd, env });
        const symbols = execFileSync(tool('nm'), ['sample.elf'], { cwd, env, encoding: 'utf8' });
        function label(name) {
            const line = symbols.trim().split(/\r?\n/).find(line => line.endsWith(' ' + name));
            assert.ok(line, name);
            return Number.parseInt(line, 16);
        }
        const pc = label('child_stop'), sp = 0x20000000;
        await fs.writeFile(join(cwd, 'target.core'), core(pc, label('parent_next'), sp));
        const gdb = new MiProcess(tool('gdb'), cwd, undefined, env);
        try {
            await gdb.command('-gdb-set auto-load off');
            await gdb.command('-gdb-set may-call-functions off');
            await gdb.command('-file-exec-and-symbols sample.elf');
            await gdb.command('-target-select core target.core');
            const controller = new DebugController();
            // Bind only a test snapshot. No debug.start, debugAcquire or external port is involved.
            controller.gdb = gdb;
            controller.lease = { sessionId: 'offline' };
            controller.state = { path: cwd, state: 'stopped', verified: true, sessionId: 'offline', pauseId: 1 };
            const inspect = (name, args = {}) => controller.handle('debug.' + name, args, { project: { path: cwd } });
            assert.deepEqual((await inspect('stack')).slice(0, 2).map(f => f.func), ['child', 'parent']);
            for (const [frame, expected] of [[0, '22'], [1, '11'], [0, '22']]) {
                const locals = await inspect('locals', { frame });
                assert.equal(locals.find(v => v.name === 'counter').value, expected);
                const watch = await inspect('watch', { expression: 'counter', frame });
                assert.equal(watch.value, expected);
                assert.equal((await gdb.command('-stack-info-frame')).results.frame.level, '0');
            }
            assert.equal((await inspect('watch', { expression: 'counter' })).value, '22');
            const registers = await inspect('cpuRegisters');
            assert.equal(registers.find(r => r.name === 'pc').value, pc);
            assert.equal(registers.find(r => r.name === 'sp').value, sp);
            await assert.rejects(inspect('watch', { expression: 'counter', frame: 15 }));
            await assert.rejects(inspect('watch', { expression: 'child()' }), /只读/);
        } finally { await gdb.close(); }
    });
