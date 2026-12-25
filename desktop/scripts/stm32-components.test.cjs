// SPDX-License-Identifier: MIT
// Firmware components and board packs: manifest format, host unit tests (RTT layout and ring
// buffers, printf-lite against the host C library, the host-test scaffold itself) and real Arm GCC
// builds through the staged sidecar. Nothing here opens a probe, a serial port or a board.
'use strict';
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawn, spawnSync } = require('node:child_process');
const readline = require('node:readline');

const desktop = path.resolve(__dirname, '..');
const resources = path.join(desktop, 'scope-extension/resources/stm32');
const componentsRoot = path.join(resources, 'components');
const manifest = JSON.parse(fs.readFileSync(path.join(componentsRoot, 'manifest.json'), 'utf8'));
const exe = process.platform === 'win32' ? '.exe' : '';
const toolkit = process.env.NODU_STM32_TOOLKIT_DEV || process.env.NODU_STM32_TOOLKIT
    || path.join(desktop, '.tools/stm32', process.platform === 'win32' ? 'win32-x64' : process.platform);
const sidecar = process.env.NODU_EMBEDDED_BIN
    || path.join(desktop, 'scope-extension/resources/bin', `${process.platform}-${process.arch}`, `nodu-embedded${exe}`);
const hasToolkit = fs.existsSync(path.join(toolkit, 'toolkit.json'));
const tool = (component, name) => path.join(toolkit, component, 'bin', name + exe);
const NEW_BOARDS = ['bluepill-f103c8', 'lckfb-dkx-f103c8'];
const DATE = /^\d{4}-\d{2}-\d{2}$/;
const SAFE_PATH = /^(?!\/)(?!.*\.\.)(?!.*\/\/)[A-Za-z0-9_][A-Za-z0-9_./-]*$/;

const component = id => {
    const found = manifest.components.find(c => c.id === id);
    assert(found, `unknown component ${id}`);
    return found;
};

function resolveOptions(entry, given = {}) {
    for (const key of Object.keys(given)) assert(entry.options.some(o => o.id === key), `${entry.id}: unknown option ${key}`);
    const text = {}, requires = new Set(entry.requires);
    for (const option of entry.options) {
        const value = given[option.id] ?? option.default;
        if (option.type === 'integer') {
            assert(Number.isInteger(value) && value >= option.min && value <= option.max, `${entry.id}.${option.id}=${value}`);
            text[option.placeholder] = String(value);
        } else if (option.type === 'boolean') {
            assert.equal(typeof value, 'boolean', `${entry.id}.${option.id}`);
            text[option.placeholder] = value ? '1' : '0';
        } else {
            const choice = option.values.find(v => v.value === value);
            assert(choice, `${entry.id}.${option.id}=${value}`);
            text[option.placeholder] = choice.text;
            for (const id of choice.requires ?? []) requires.add(id);
        }
    }
    return { text, requires: [...requires] };
}

// One exact-text edit as documented in docs/stm32-components.md: compare with CRLF read as LF,
// "present" (or the replacement itself) already there means current, a unique anchor is rewritten
// keeping the file's line endings, anything else is left to the user.
function applyEdit(root, edit) {
    const target = path.join(root, ...edit.target.split('/'));
    if (!fs.existsSync(target)) return { target: edit.target, action: 'manual' };
    const raw = fs.readFileSync(target, 'utf8');
    const before = raw.replace(/\r\n/g, '\n');
    if (before.includes(edit.present ?? edit.replace)) return { target: edit.target, action: 'current' };
    if (before.split(edit.find).length !== 2) return { target: edit.target, action: 'manual' };
    const after = before.replace(edit.find, edit.replace);
    fs.writeFileSync(target, raw.includes('\r\n') ? after.replace(/\n/g, '\r\n') : after);
    return { target: edit.target, action: 'edit' };
}

// Minimal stand-in for the sidecar's addComponent: copy files with {{PLACEHOLDER}} substitution and
// apply the exact-text edits.
function install(root, plan) {
    const ids = new Set(Object.keys(plan));
    const report = {};
    for (const [id, given] of Object.entries(plan)) {
        const entry = component(id);
        const { text, requires } = resolveOptions(entry, given);
        for (const needed of requires) assert(ids.has(needed), `${id} requires ${needed}`);
        for (const file of entry.files) {
            let content = fs.readFileSync(path.join(componentsRoot, file.source), 'utf8');
            for (const [name, value] of Object.entries(text)) content = content.split(`{{${name}}}`).join(value);
            assert.doesNotMatch(content, /\{\{[A-Z][A-Z0-9_]*\}\}/, `${file.source} keeps a placeholder`);
            const target = path.join(root, ...file.target.split('/'));
            fs.mkdirSync(path.dirname(target), { recursive: true });
            fs.writeFileSync(target, content);
        }
        report[id] = entry.edits.map(edit => applyEdit(root, edit));
    }
    return report;
}

test('component manifest is self-describing and every referenced file exists', () => {
    assert.equal(manifest.schema, 1);
    const ids = manifest.components.map(c => c.id);
    assert.deepEqual([...ids].sort(), ['clock-hse72', 'host-test', 'printf-lite', 'rtt']);
    assert.equal(new Set(ids).size, ids.length);
    const targets = new Set();
    for (const entry of manifest.components) {
        assert.match(entry.id, /^[a-z][a-z0-9-]*$/);
        assert(Number.isInteger(entry.version) && entry.version >= 1);
        assert(entry.name && entry.description, entry.id);
        assert(entry.families.length > 0 && entry.families.every(f => ['f1', 'f4'].includes(f)), entry.id);
        assert(entry.requires.every(r => ids.includes(r) && r !== entry.id), entry.id);
        assert.equal(typeof entry.manifest, 'object');
        assert(Array.isArray(entry.notes) && entry.notes.length > 0 && entry.notes.every(n => typeof n === 'string' && n));
        const placeholders = new Set();
        for (const option of entry.options) {
            assert.match(option.id, /^[a-z][A-Za-z0-9]*$/);
            assert.match(option.placeholder, /^NODU_[A-Z0-9_]+$/);
            assert(!placeholders.has(option.placeholder), option.placeholder);
            placeholders.add(option.placeholder);
            assert(option.label, option.id);
            assert(['integer', 'boolean', 'enum'].includes(option.type), option.id);
            if (option.type === 'enum') {
                assert.equal(new Set(option.values.map(v => v.value)).size, option.values.length);
                assert(option.values.every(v => /^[a-z]+$/.test(v.value) && /^-?\d+$/.test(v.text) && v.label));
                assert(option.values.every(v => (v.requires ?? []).every(r => ids.includes(r) && r !== entry.id)));
            }
        }
        assert.equal(new Set(entry.options.map(o => o.id)).size, entry.options.length);
        resolveOptions(entry);
        const used = new Set();
        for (const file of entry.files) {
            assert(file.source.startsWith(`${entry.id}/${entry.version}/`), file.source);
            assert.match(file.target, SAFE_PATH);
            assert(!targets.has(file.target), `two components write ${file.target}`);
            targets.add(file.target);
            const text = fs.readFileSync(path.join(componentsRoot, file.source), 'utf8');
            assert.match(text.split('\n')[0], /SPDX-License-Identifier: MIT/, file.source);
            assert(!text.includes('\r'), `${file.source} must use LF`);
            for (const [, name] of text.matchAll(/\{\{([A-Z][A-Z0-9_]*)\}\}/g)) {
                assert(placeholders.has(name), `${file.source} uses undeclared {{${name}}}`);
                used.add(name);
            }
        }
        for (const name of placeholders) assert(used.has(name), `${entry.id}: ${name} is never used`);
        for (const edit of entry.edits) {
            assert.match(edit.target, SAFE_PATH);
            assert(edit.find && edit.replace && edit.find !== edit.replace && edit.note);
            if (edit.present !== undefined) {
                assert(edit.present && edit.replace.includes(edit.present), 'present must be part of replace');
                assert(!edit.find.includes(edit.present), 'present must not match the legacy text');
            }
        }
    }
    // Every file in the components tree is listed, so nothing ships by accident.
    const listed = new Set(manifest.components.flatMap(c => c.files.map(f => f.source)));
    const walk = dir => fs.readdirSync(dir, { withFileTypes: true }).flatMap(e => e.isDirectory() ? walk(path.join(dir, e.name)) : [path.join(dir, e.name)]);
    for (const file of walk(componentsRoot)) {
        const rel = path.relative(componentsRoot, file).split(path.sep).join('/');
        if (rel !== 'manifest.json') assert(listed.has(rel), `${rel} is not referenced by manifest.json`);
    }
});

test('new F103 board packs carry sourced facts and the shared HSE clock implementation', () => {
    const templates = JSON.parse(fs.readFileSync(path.join(resources, 'templates/templates.json'), 'utf8')).templates.map(t => t.id);
    const clock = component('clock-hse72');
    for (const id of NEW_BOARDS) {
        const dir = path.join(resources, 'boards', id, '1');
        const board = JSON.parse(fs.readFileSync(path.join(dir, 'board.json'), 'utf8'));
        assert.equal(board.schema, 1); assert.equal(board.id, id); assert.equal(board.version, 1);
        assert.equal(board.mcu, 'STM32F103C8Tx');
        assert(fs.existsSync(path.join(resources, 'chips', `${board.mcu}.json`)));
        assert.equal(board.clock.sysclk, 72000000); assert.equal(board.clock.hse, 8000000);
        assert(board.clock.verified === null || /^\d{4}-\d{2}-\d{2} /.test(board.clock.verified));
        assert.equal(board.debugUart.instance, 'USART1'); assert.equal(board.debugUart.tx, 'PA9'); assert.equal(board.debugUart.rx, 'PA10');
        assert.match(board.debugUart.verified, /^\d{4}-\d{2}-\d{2} /);
        assert.equal(board.leds.length, 1);
        for (const led of board.leds) {
            assert.match(led.pin, /^P[A-D]\d{1,2}$/); assert.equal(typeof led.activeLow, 'boolean');
            assert.match(led.verified, /^\d{4}-\d{2}-\d{2} /);
        }
        assert(board.templates.every(t => templates.includes(t)));
        assert(board.templates.includes('blink'), `${id}: verified LED offers the blink template`);
        assert(board.sources.length >= 2);
        for (const source of board.sources) {
            assert(source.title);
            if (source.url) { assert.match(source.url, /^https:\/\//); assert.match(source.checked, DATE); }
        }
        for (const file of clock.files) {
            const own = fs.readFileSync(path.join(dir, file.target), 'utf8');
            assert.equal(own, fs.readFileSync(path.join(componentsRoot, file.source), 'utf8'), `${id}/${file.target} drifted from clock-hse72`);
        }
        assert.match(fs.readFileSync(path.join(dir, 'Board/board.h'), 'utf8'), /#include "board_clock.h"/);
    }
    const leds = Object.fromEntries(NEW_BOARDS.map(id => [id, JSON.parse(fs.readFileSync(path.join(resources, 'boards', id, '1/board.json'), 'utf8')).leds[0]]));
    assert.deepEqual([leds['bluepill-f103c8'].pin, leds['bluepill-f103c8'].activeLow], ['PC13', true]);
    assert.deepEqual([leds['lckfb-dkx-f103c8'].pin, leds['lckfb-dkx-f103c8'].activeLow], ['PC13', false]);
});

test('clock-hse72 NMI edit: current templates already comply, legacy and CRLF projects are rewritten', () => {
    const [edit] = component('clock-hse72').edits;
    const template = fs.readFileSync(path.join(resources, 'templates/common/Core/Src/{{SERIES_LOWER}}_it.c'), 'utf8')
        .split('{{SERIES_LOWER}}').join('stm32f1xx');
    assert(template.includes(edit.replace), 'the edit writes exactly what new projects already contain');
    assert(!template.includes(edit.find));
    const legacy = template.replace(edit.replace, edit.find);
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-nmi-edit-'));
    const file = path.join(root, ...edit.target.split('/'));
    const run = text => {
        fs.mkdirSync(path.dirname(file), { recursive: true });
        fs.writeFileSync(file, text);
        return applyEdit(root, edit).action;
    };
    try {
        assert.equal(run(template), 'current');
        assert.equal(fs.readFileSync(file, 'utf8'), template);
        assert.equal(run(legacy), 'edit');
        assert.equal(fs.readFileSync(file, 'utf8'), template, 'a legacy project ends up identical to a new one');
        assert.equal(applyEdit(root, edit).action, 'current', 'applying twice is a no-op');
        assert.equal(run(legacy.replace(/\n/g, '\r\n')), 'edit');
        assert.equal(fs.readFileSync(file, 'utf8'), template.replace(/\n/g, '\r\n'), 'CRLF files keep CRLF');
        const customised = legacy.replace(edit.find, 'void NMI_Handler(void)\n{\n    Led_Error();\n    while (1)\n    {\n    }\n}\n');
        assert.equal(run(customised), 'manual');
        assert.equal(fs.readFileSync(file, 'utf8'), customised, 'a customised handler is never touched');
        assert.equal(run(legacy + edit.find), 'manual', 'an ambiguous anchor is never touched');
        fs.rmSync(file);
        assert.equal(applyEdit(root, edit).action, 'manual');
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

// ---------------------------------------------------------------------------------------------
// Host unit tests: the host-test scaffold builds RTT and printf-lite with the host compiler.

const hostCompiler = ['cc', 'clang', 'gcc'].find(c => spawnSync(c, ['--version'], { stdio: 'ignore' }).status === 0);
const hostCmake = hasToolkit ? tool('cmake', 'cmake') : 'cmake';
const hostAvailable = !!hostCompiler && spawnSync(hostCmake, ['--version'], { stdio: 'ignore' }).status === 0;

const RTT_TESTS = String.raw`// SPDX-License-Identifier: MIT
#include <stddef.h>
#include <string.h>

#include "nodu_rtt.h"
#include "nodu_test.h"

#define PTR sizeof(void *)

static void reset(void)
{
    memset(&_SEGGER_RTT, 0, sizeof _SEGGER_RTT);
    nodu_rtt_init();
}

/* Plays the debugger: drain the up channel the way OpenOCD / J-Link do. */
static unsigned host_take(char *out, unsigned max)
{
    nodu_rtt_buffer_t *up = &_SEGGER_RTT.up[0];
    uint32_t read = up->read;
    unsigned count = 0u;
    while (read != up->write && count < max)
    {
        out[count++] = up->buffer[read];
        read = (read + 1u) % up->size;
    }
    up->read = read;
    return count;
}

static unsigned host_send(const char *data, unsigned len)
{
    nodu_rtt_buffer_t *down = &_SEGGER_RTT.down[0];
    uint32_t write = down->write;
    unsigned count = 0u;
    while (count < len && (write + 1u) % down->size != down->read)
    {
        down->buffer[write] = data[count++];
        write = (write + 1u) % down->size;
    }
    down->write = write;
    return count;
}

static void pattern(char *out, unsigned len, unsigned seed)
{
    for (unsigned i = 0u; i < len; i++)
    {
        out[i] = (char)('A' + (seed + i) % 26u);
    }
}

NODU_TEST(rtt_control_block_layout)
{
    NODU_EXPECT_EQ_UINT(offsetof(nodu_rtt_control_t, id), 0);
    NODU_EXPECT_EQ_UINT(sizeof _SEGGER_RTT.id, 16);
    NODU_EXPECT_EQ_UINT(offsetof(nodu_rtt_control_t, max_up), 16);
    NODU_EXPECT_EQ_UINT(offsetof(nodu_rtt_control_t, max_down), 20);
    NODU_EXPECT_EQ_UINT(offsetof(nodu_rtt_control_t, up), 24);
    NODU_EXPECT_EQ_UINT(offsetof(nodu_rtt_control_t, down), 24 + 2 * PTR + 16);
    NODU_EXPECT_EQ_UINT(offsetof(nodu_rtt_buffer_t, name), 0);
    NODU_EXPECT_EQ_UINT(offsetof(nodu_rtt_buffer_t, buffer), PTR);
    NODU_EXPECT_EQ_UINT(offsetof(nodu_rtt_buffer_t, size), 2 * PTR);
    NODU_EXPECT_EQ_UINT(offsetof(nodu_rtt_buffer_t, write), 2 * PTR + 4);
    NODU_EXPECT_EQ_UINT(offsetof(nodu_rtt_buffer_t, read), 2 * PTR + 8);
    NODU_EXPECT_EQ_UINT(offsetof(nodu_rtt_buffer_t, flags), 2 * PTR + 12);
    NODU_EXPECT_EQ_UINT(sizeof(nodu_rtt_buffer_t), 2 * PTR + 16);
    NODU_EXPECT_EQ_UINT(sizeof(nodu_rtt_control_t), 24 + 2 * (2 * PTR + 16));
}

NODU_TEST(rtt_identifier_and_channels)
{
    static const char expected[16] = {'S', 'E', 'G', 'G', 'E', 'R', ' ', 'R', 'T', 'T', 0, 0, 0, 0, 0, 0};
    char id[16];
    memset(&_SEGGER_RTT, 0, sizeof _SEGGER_RTT);
    NODU_EXPECT_EQ_INT(_SEGGER_RTT.id[0], 0);
    nodu_rtt_init();
    for (unsigned i = 0u; i < 16u; i++)
    {
        id[i] = _SEGGER_RTT.id[i];
    }
    NODU_EXPECT_EQ_MEM(id, expected, 16);
    NODU_EXPECT_EQ_INT(_SEGGER_RTT.max_up, 1);
    NODU_EXPECT_EQ_INT(_SEGGER_RTT.max_down, 1);
    NODU_EXPECT_EQ_STR(_SEGGER_RTT.up[0].name, "Terminal");
    NODU_EXPECT_EQ_UINT(_SEGGER_RTT.up[0].size, NODU_RTT_UP_SIZE);
    NODU_EXPECT_EQ_UINT(_SEGGER_RTT.down[0].size, NODU_RTT_DOWN_SIZE);
    NODU_EXPECT_EQ_UINT(_SEGGER_RTT.up[0].flags, NODU_RTT_MODE);
    NODU_EXPECT(_SEGGER_RTT.up[0].buffer != NULL && _SEGGER_RTT.down[0].buffer != NULL);
    NODU_EXPECT_EQ_UINT(nodu_rtt_write("abc", 3), 3);
    nodu_rtt_init();
    NODU_EXPECT_EQ_UINT(_SEGGER_RTT.up[0].write, 3);
}

NODU_TEST(rtt_first_write_initialises)
{
    memset(&_SEGGER_RTT, 0, sizeof _SEGGER_RTT);
    NODU_EXPECT_EQ_UINT(nodu_rtt_write_str("x"), 1);
    NODU_EXPECT_EQ_INT(_SEGGER_RTT.id[0], 'S');
    NODU_EXPECT_EQ_UINT(_SEGGER_RTT.up[0].write, 1);
}

NODU_TEST(rtt_up_ring_wraps)
{
    char data[64];
    char seen[256];
    int wrapped = 0;
    reset();
    for (unsigned round = 0u; round < 200u; round++)
    {
        unsigned len = round * 7u % 41u + 1u;
        uint32_t before = _SEGGER_RTT.up[0].write;
        pattern(data, len, round);
        NODU_ASSERT_EQ_UINT(nodu_rtt_write(data, len), len);
        wrapped |= _SEGGER_RTT.up[0].write < before;
        NODU_ASSERT_EQ_UINT(host_take(seen, sizeof seen), len);
        NODU_ASSERT_EQ_MEM(seen, data, len);
    }
    NODU_EXPECT(wrapped);
}

NODU_TEST(rtt_full_buffer_modes)
{
    char a[200];
    char b[200];
    char seen[256];
    unsigned capacity = NODU_RTT_UP_SIZE - 1u;
    pattern(a, sizeof a, 0u);
    pattern(b, sizeof b, 13u);
    reset();
    _SEGGER_RTT.up[0].flags = NODU_RTT_MODE_SKIP;
    NODU_EXPECT_EQ_UINT(nodu_rtt_write(a, capacity - 3u), capacity - 3u);
    NODU_EXPECT_EQ_UINT(nodu_rtt_write(b, 10u), 0u);
    NODU_EXPECT_EQ_UINT(nodu_rtt_write(b, 3u), 3u);
    NODU_EXPECT_EQ_UINT(nodu_rtt_write(b, 1u), 0u);
    NODU_ASSERT_EQ_UINT(host_take(seen, sizeof seen), capacity);
    NODU_EXPECT_EQ_MEM(seen, a, capacity - 3u);
    NODU_EXPECT_EQ_MEM(seen + capacity - 3u, b, 3u);

    _SEGGER_RTT.up[0].flags = NODU_RTT_MODE_TRIM;
    NODU_EXPECT_EQ_UINT(nodu_rtt_write(a, capacity - 13u), capacity - 13u);
    NODU_EXPECT_EQ_UINT(nodu_rtt_write(b, 20u), 13u);
    NODU_ASSERT_EQ_UINT(host_take(seen, sizeof seen), capacity);
    NODU_EXPECT_EQ_MEM(seen + capacity - 13u, b, 13u);

    _SEGGER_RTT.up[0].flags = NODU_RTT_MODE_BLOCK;
    NODU_EXPECT_EQ_UINT(nodu_rtt_write(a, capacity), capacity);
    NODU_EXPECT_EQ_UINT(nodu_rtt_write(b, 5u), 0u);
    NODU_ASSERT_EQ_UINT(host_take(seen, sizeof seen), capacity);

    _SEGGER_RTT.up[0].flags = NODU_RTT_MODE_OVERWRITE;
    NODU_EXPECT_EQ_UINT(nodu_rtt_write(a, 40u), 40u);
    NODU_EXPECT_EQ_UINT(nodu_rtt_write(b, 40u), 40u);
    NODU_ASSERT_EQ_UINT(host_take(seen, sizeof seen), capacity);
    NODU_EXPECT_EQ_MEM(seen, a + 40u - (capacity - 40u), capacity - 40u);
    NODU_EXPECT_EQ_MEM(seen + capacity - 40u, b, 40u);
    NODU_EXPECT_EQ_UINT(nodu_rtt_write(a, 150u), 150u);
    NODU_ASSERT_EQ_UINT(host_take(seen, sizeof seen), capacity);
    NODU_EXPECT_EQ_MEM(seen, a + 150u - capacity, capacity);
}

NODU_TEST(rtt_down_channel_reads_and_wraps)
{
    char seen[32];
    char data[16];
    reset();
    NODU_EXPECT_EQ_UINT(nodu_rtt_read(seen, sizeof seen), 0u);
    NODU_ASSERT_EQ_UINT(host_send("hello", 5u), 5u);
    NODU_EXPECT_EQ_UINT(nodu_rtt_available(), 5u);
    NODU_ASSERT_EQ_UINT(nodu_rtt_read(seen, 3u), 3u);
    NODU_EXPECT_EQ_MEM(seen, "hel", 3u);
    NODU_ASSERT_EQ_UINT(nodu_rtt_read(seen, sizeof seen), 2u);
    NODU_EXPECT_EQ_MEM(seen, "lo", 2u);
    int wrapped = 0;
    for (unsigned round = 0u; round < 50u; round++)
    {
        unsigned len = round % (NODU_RTT_DOWN_SIZE - 1u) + 1u;
        uint32_t before = _SEGGER_RTT.down[0].read;
        pattern(data, len, round);
        NODU_ASSERT_EQ_UINT(host_send(data, len), len);
        NODU_ASSERT_EQ_UINT(nodu_rtt_read(seen, sizeof seen), len);
        NODU_ASSERT_EQ_MEM(seen, data, len);
        wrapped |= _SEGGER_RTT.down[0].read < before;
    }
    NODU_EXPECT(wrapped);
}

NODU_TEST(rtt_ignores_corrupted_offsets)
{
    char seen[8];
    reset();
    _SEGGER_RTT.up[0].read = NODU_RTT_UP_SIZE + 5u;
    NODU_EXPECT_EQ_UINT(nodu_rtt_write("abc", 3u), 0u);
    NODU_EXPECT_EQ_UINT(_SEGGER_RTT.up[0].write, 0u);
    _SEGGER_RTT.down[0].write = 999u;
    NODU_EXPECT_EQ_UINT(nodu_rtt_available(), 0u);
    NODU_EXPECT_EQ_UINT(nodu_rtt_read(seen, sizeof seen), 0u);
}

NODU_TEST(rtt_printf_uses_the_configured_formatter)
{
    char seen[64];
    reset();
    NODU_EXPECT_EQ_INT(nodu_rtt_printf("t=%d v=%.2f", 42, 3.14159), 11);
    NODU_ASSERT_EQ_UINT(host_take(seen, sizeof seen), 11u);
    seen[11] = '\0';
    NODU_EXPECT_EQ_STR(seen, "t=42 v=3.14");
}
`;

const PRINTF_TESTS = String.raw`// SPDX-License-Identifier: MIT
#include <float.h>
#include <limits.h>
#include <math.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "nodu_printf.h"
#include "nodu_test.h"

/* Same format and arguments through the host C library and nodu_vsnprintf: text and length must match. */
__attribute__((format(printf, 3, 4))) static void same_as_libc(const char *file, int line, const char *format, ...)
{
    char expected[1024];
    char actual[1024];
    va_list args;
    va_list copy;
    va_start(args, format);
    va_copy(copy, args);
    int expected_length = vsnprintf(expected, sizeof expected, format, args);
    int actual_length = nodu_vsnprintf(actual, sizeof actual, format, copy);
    va_end(copy);
    va_end(args);
    nodu_test_check_string(file, line, 0, format, actual, expected);
    if (actual_length != expected_length)
    {
        nodu_test_fail(file, line, 0, "%s 返回 %d，C 库返回 %d", format, actual_length, expected_length);
    }
}
#define SAME(...) same_as_libc(__FILE__, __LINE__, __VA_ARGS__)

NODU_TEST(printf_integer_limits)
{
    SAME("%d|%i|%u|%d", 0, -1, 0u, 7);
    SAME("%d %d", INT_MIN, INT_MAX);
    SAME("%u %x %X", UINT_MAX, UINT_MAX, UINT_MAX);
    SAME("%ld %ld %lu", LONG_MIN, LONG_MAX, ULONG_MAX);
    SAME("%lld %lld %llu %llx", LLONG_MIN, LLONG_MAX, ULLONG_MAX, ULLONG_MAX);
    SAME("%hhd %hhu %hd %hu", 300, 300, 70000, 70000);
    SAME("%zu %zd", (size_t)123456789u, (size_t)42u);
    SAME("%d %d %d", -2147483647, -10, -9);
}

NODU_TEST(printf_width_precision_flags)
{
    SAME("[%8d][%-8d][%08d][%+d][% d][%+d]", 42, 42, -42, 42, 42, -3);
    SAME("[%.3d][%8.3d][%-8.3d][%08.3d][%.0d][%5.0d][%.0x]", 7, 7, -7, 7, 0, 0, 0u);
    SAME("[%x][%X][%#x][%#X][%#x][%#10x][%#-10x][%#010x]", 255u, 255u, 255u, 255u, 0u, 48879u, 48879u, 48879u);
    SAME("[%*d][%-*d][%.*d][%*d]", 6, 1, 6, 2, 4, 3, -6, 5);
    SAME("[%0*d][%+05d][% 05d][%-*d]", 6, -12, 12, 12, 6, -12);
    SAME("[%.20d][%25.20lld]", 1, LLONG_MIN);
}

NODU_TEST(printf_characters_and_strings)
{
    SAME("[%c][%3c][%-3c]", 'a', 'b', 'c');
    SAME("[%s][%10s][%-10s][%.2s][%.0s][%s]", "hi", "hi", "hi", "hello", "hello", "");
    SAME("[%10.3s][%-10.3s]", "abcdef", "abcdef");
    SAME("100%% %s%%", "done");
    SAME("中文 %s ℃", "温度");
    const char *volatile missing = NULL;
    char text[32];
    nodu_snprintf(text, sizeof text, "%s", missing);
    NODU_EXPECT_EQ_STR(text, "(null)");
}

NODU_TEST(printf_pointers)
{
    int object = 0;
    SAME("%p", (void *)&object);
    SAME("[%20p][%-20p]", (void *)&object, (void *)&object);
    char text[32];
    nodu_snprintf(text, sizeof text, "%p", (void *)0);
    NODU_EXPECT_EQ_STR(text, "0x0");
}

static const double samples[] = {
    0.0, 1.0, -1.5, 0.5, 1.5, 2.5, 3.5, -2.5, 0.125, 0.375, 1.005, 2.675, 0.05, 0.15, 0.25, 0.35, 4.35,
    1e-7, 123.456, -987.654321, 2.0 / 3.0, 999999.9999995, 0.1, 0.3, 123456789.987654321,
    1e15, 1e16, 9007199254740993.0, 1e19, 18446744073709551616.0, 1e20, 1e22, 1e23, 1e100, 1e300,
    DBL_MAX, -DBL_MAX, DBL_MIN, 5e-324, 1e-300, 4294967295.5, 4294967296.5};

NODU_TEST(printf_float_rounding)
{
    static const int precisions[] = {0, 1, 2, 3, 6, 10, 17, 20, 40};
    for (size_t i = 0u; i < sizeof samples / sizeof samples[0]; i++)
    {
        for (size_t p = 0u; p < sizeof precisions / sizeof precisions[0]; p++)
        {
            SAME("%.*f", precisions[p], samples[i]);
        }
        SAME("%f", samples[i]);
    }
    SAME("%.0f %.0f %.0f %.0f %.0f", 0.5, 1.5, 2.5, -0.5, -1.5);
    SAME("%.1f %.1f %.2f %.2f %.3f", 0.25, 0.35, 1.005, 0.125, 1.0005);
}

NODU_TEST(printf_float_large_and_tiny)
{
    SAME("%f", 1e300);
    SAME("%f", DBL_MAX);
    SAME("%.10f", 5e-324);
    SAME("%.40f", 1e-30);
    SAME("%f %f", -0.0, 0.0);
    SAME("%.2f %.0f", -0.001, -0.4);
    SAME("%f", 18446744073709551615.0);
    SAME("%f", 1.8446744073709552e19 * 2.0);
}

NODU_TEST(printf_float_width_and_flags)
{
    for (size_t i = 0u; i < sizeof samples / sizeof samples[0]; i++)
    {
        SAME("[%12.3f][%-12.3f][%012.3f][%+.2f][% .2f][%#.0f][%F]", samples[i], samples[i], samples[i], samples[i], samples[i], samples[i], samples[i]);
        SAME("[%*.*f]", 30, 5, samples[i]);
    }
}

NODU_TEST(printf_float_infinity_and_nan)
{
    char text[64];
    SAME("[%f][%F][%f][%5f][%-6f][%+f][%010f]", INFINITY, INFINITY, -INFINITY, INFINITY, INFINITY, INFINITY, -INFINITY);
    nodu_snprintf(text, sizeof text, "[%f][%F][%5f][%-5f]", NAN, NAN, NAN, NAN);
    NODU_EXPECT_EQ_STR(text, "[nan][NAN][  nan][nan  ]");
}

NODU_TEST(printf_truncation_and_return_value)
{
    char text[8];
    memset(text, 'x', sizeof text);
    NODU_EXPECT_EQ_INT(nodu_snprintf(text, 5u, "%s", "abcdefg"), 7);
    NODU_EXPECT_EQ_STR(text, "abcd");
    NODU_EXPECT_EQ_INT(text[5], 'x');
    NODU_EXPECT_EQ_INT(nodu_snprintf(NULL, 0u, "%d", 12345), 5);
    NODU_EXPECT_EQ_INT(nodu_snprintf(text, 1u, "%d", 12345), 5);
    NODU_EXPECT_EQ_STR(text, "");
    NODU_EXPECT_EQ_INT(nodu_snprintf(text, sizeof text, "%s", "1234567"), 7);
    NODU_EXPECT_EQ_STR(text, "1234567");
    NODU_EXPECT_EQ_INT(nodu_snprintf(text, sizeof text, "%s", ""), 0);
    NODU_EXPECT_EQ_STR(text, "");
}

NODU_TEST(printf_keeps_unsupported_conversions)
{
    char text[32];
    const char *format = "a%qb%d|%";
    NODU_EXPECT_EQ_INT(nodu_snprintf(text, sizeof text, format, 1), 7);
    NODU_EXPECT_EQ_STR(text, "a%qb1|%");
}

static char captured[512];
static size_t captured_length;
static int captured_calls;

static void capture(const char *data, size_t len)
{
    if (captured_length + len < sizeof captured)
    {
        memcpy(captured + captured_length, data, len);
        captured_length += len;
        captured[captured_length] = '\0';
    }
    captured_calls++;
}

NODU_TEST(printf_replaceable_output)
{
    char expected[256];
    captured_length = 0u;
    captured_calls = 0;
    captured[0] = '\0';
    nodu_printf_set_output(capture);
    int length = nodu_printf("%s|%0100d|%.3f", "chunked", 7, 2.0005);
    snprintf(expected, sizeof expected, "%s|%0100d|%.3f", "chunked", 7, 2.0005);
    NODU_EXPECT_EQ_INT(length, (int)strlen(expected));
    NODU_EXPECT_EQ_STR(captured, expected);
    NODU_EXPECT(captured_calls >= 2);
    nodu_printf_set_output(NULL);
    NODU_EXPECT_EQ_INT(nodu_printf("%d", 123), 3);
    NODU_EXPECT_EQ_UINT(captured_length, strlen(expected));
}
`;

const DELIBERATE_TESTS = String.raw`// SPDX-License-Identifier: MIT
#include <stdlib.h>

#include "nodu_test.h"

NODU_TEST(zz_deliberate_failure)
{
    NODU_EXPECT_EQ_INT(1 + 1, 3);
    NODU_ASSERT_EQ_STR("line\none", "line two");
    NODU_FAIL("not reached");
}

NODU_TEST(zz_after_failure)
{
    NODU_EXPECT(1);
}

#ifdef NODU_TEST_CRASH
NODU_TEST(zz_heap_overflow)
{
    volatile char *bytes = (volatile char *)malloc(4u);
    bytes[4] = 1;
    free((void *)bytes);
}
#endif
`;

function parseRun(stdout) {
    const lines = stdout.split(/\r?\n/);
    const begin = lines.map(l => /^NODU_TEST_BEGIN (\d+) sanitizers=(\S+)$/.exec(l)).find(Boolean);
    const end = lines.map(l => /^NODU_TEST_END total=(\d+) passed=(\d+) failed=(\d+)$/.exec(l)).find(Boolean);
    const started = lines.map(l => /^NODU_TEST_START (\S+)$/.exec(l)).filter(Boolean).map(m => m[1]);
    const cases = lines.map(l => /^NODU_TEST (\S+) (ok|fail) (\d+\.\d{3})$/.exec(l)).filter(Boolean)
        .map(m => ({ name: m[1], ok: m[2] === 'ok', ms: Number(m[3]) }));
    const failures = lines.map(l => /^NODU_TEST_FAIL (\S+) (.+):(\d+): (.*)$/.exec(l)).filter(Boolean)
        .map(m => ({ name: m[1], file: m[2], line: Number(m[3]), message: m[4] }));
    return {
        total: begin ? Number(begin[1]) : null, sanitizers: begin?.[2] ?? null, started, cases, failures,
        end: end ? { total: Number(end[1]), passed: Number(end[2]), failed: Number(end[3]) } : null,
    };
}

function hostRun(root, buildName, extra = []) {
    const build = path.join(root, 'build', buildName);
    const generator = hasToolkit && fs.existsSync(tool('ninja', 'ninja')) ? ['-G', 'Ninja', `-DCMAKE_MAKE_PROGRAM=${tool('ninja', 'ninja')}`] : [];
    const env = { ...process.env };
    delete env.NODU_STM32_TOOLKIT;
    const configure = spawnSync(hostCmake, ['-S', path.join(root, 'tests'), '-B', build, ...generator, ...extra], { env, encoding: 'utf8' });
    assert.equal(configure.status, 0, configure.stdout + configure.stderr);
    const compile = spawnSync(hostCmake, ['--build', build], { env, encoding: 'utf8' });
    assert.equal(compile.status, 0, compile.stdout + compile.stderr);
    const warnings = (compile.stdout + compile.stderr).split(/\r?\n/).filter(l => /warning:/.test(l) && !/^ld: warning/.test(l));
    assert.deepEqual(warnings, [], compile.stdout + compile.stderr);
    const run = spawnSync(path.join(build, `nodu_tests${exe}`), [], { cwd: root, encoding: 'utf8' });
    return { configure: configure.stdout + configure.stderr, status: run.status, stdout: run.stdout, stderr: run.stderr, parsed: parseRun(run.stdout) };
}

test('host tests: RTT layout and ring buffers, printf-lite against libc, scaffold failure reporting',
    { skip: hostAvailable ? false : 'no host C compiler or CMake', timeout: 300000 }, async t => {
        const root = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-host-tests-'));
        try {
            fs.mkdirSync(path.join(root, 'App'));
            install(root, {
                'host-test': {},
                rtt: { upSize: 64, downSize: 16, printf: 'lite' },
                'printf-lite': { float: true, output: 'none' },
            });
            fs.writeFileSync(path.join(root, 'tests/test_rtt.c'), RTT_TESTS);
            fs.writeFileSync(path.join(root, 'tests/test_printf.c'), PRINTF_TESTS);
            const sources = path.join(root, 'tests/sources.cmake');
            const original = fs.readFileSync(sources, 'utf8');
            fs.writeFileSync(sources, original.replace('  # App/filter.c\n', '  App/nodu_rtt.c\n  App/nodu_printf.c\n'));

            await t.test('all component cases pass under the sanitizers the compiler supports', () => {
                const run = hostRun(root, 'host-test');
                assert.equal(run.status, 0, run.stdout + run.stderr);
                assert.match(run.configure, /NODU_TEST_SANITIZERS=\S+/);
                assert.match(run.parsed.sanitizers, /^(address,undefined|undefined|address|none)$/);
                if (process.platform === 'darwin') assert.equal(run.parsed.sanitizers, 'address,undefined');
                assert.equal(run.parsed.total, run.parsed.cases.length);
                assert(run.parsed.cases.length >= 20, `only ${run.parsed.cases.length} cases`);
                assert.deepEqual(run.parsed.cases.filter(c => !c.ok), []);
                assert.deepEqual(run.parsed.started, run.parsed.cases.map(c => c.name));
                for (const name of ['example_clamp', 'rtt_control_block_layout', 'rtt_up_ring_wraps', 'rtt_full_buffer_modes', 'printf_float_rounding']) {
                    assert(run.parsed.cases.some(c => c.name === name), name);
                }
                assert.deepEqual(run.parsed.end, { total: run.parsed.total, passed: run.parsed.total, failed: 0 });
            });

            await t.test('a deliberate failure is reported with its location and does not stop later cases', () => {
                fs.writeFileSync(path.join(root, 'tests/test_zz_deliberate.c'), DELIBERATE_TESTS);
                const run = hostRun(root, 'host-test');
                assert.equal(run.status, 1, run.stdout + run.stderr);
                const failed = run.parsed.cases.find(c => c.name === 'zz_deliberate_failure');
                assert.equal(failed.ok, false);
                assert.equal(run.parsed.cases.find(c => c.name === 'zz_after_failure').ok, true);
                const failures = run.parsed.failures.filter(f => f.name === 'zz_deliberate_failure');
                assert.equal(failures.length, 2, 'the fatal string assertion must stop the case before NODU_FAIL');
                assert.deepEqual(failures.map(f => [f.file, f.line]), [['tests/test_zz_deliberate.c', 8], ['tests/test_zz_deliberate.c', 9]]);
                assert.match(failures[0].message, /期望 3，实际 2/);
                assert.match(failures[1].message, /"line\\x0aone"|"line\\none"/);
                assert.equal(run.parsed.end.failed, 1);
                assert.equal(run.parsed.end.passed, run.parsed.total - 1);
                const filtered = spawnSync(path.join(root, 'build/host-test', `nodu_tests${exe}`), ['rtt_', 'example_text'], { cwd: root, encoding: 'utf8' });
                const selection = parseRun(filtered.stdout);
                assert.equal(filtered.status, 0);
                assert(selection.cases.length > 1 && selection.cases.every(c => c.name.startsWith('rtt_') || c.name === 'example_text'));
            });

            await t.test('sanitizers abort a memory error; turning them off is reported', { skip: process.platform === 'win32' }, () => {
                fs.writeFileSync(sources, fs.readFileSync(sources, 'utf8').replace('set(NODU_TEST_DEFINES\n', 'set(NODU_TEST_DEFINES\n  NODU_TEST_CRASH\n'));
                const crashed = hostRun(root, 'host-test');
                if (crashed.parsed.sanitizers.includes('address')) {
                    assert.notEqual(crashed.status, 0);
                    assert(crashed.parsed.started.includes('zz_heap_overflow'));
                    assert(!crashed.parsed.cases.some(c => c.name === 'zz_heap_overflow'), 'a crashed case has no result line');
                    assert.equal(crashed.parsed.end, null);
                    assert.match(crashed.stderr, /AddressSanitizer: heap-buffer-overflow/);
                }
                fs.writeFileSync(sources, fs.readFileSync(sources, 'utf8').replace('  NODU_TEST_CRASH\n', ''));
                const plain = hostRun(root, 'host-test-plain', ['-DNODU_TEST_SANITIZE=OFF']);
                assert.match(plain.configure, /NODU_TEST_NOTICE/);
                assert.equal(plain.parsed.sanitizers, 'none');
                assert.equal(plain.parsed.end.failed, 1);
            });
        } finally {
            fs.rmSync(root, { recursive: true, force: true });
        }
    });

// ---------------------------------------------------------------------------------------------
// Real Arm GCC builds through the staged nodu-embedded sidecar.

function startSidecar(root) {
    const home = path.join(root, 'home');
    fs.mkdirSync(home, { recursive: true });
    const env = { ...process.env, NODU_DACIR_HOME: path.join(home, 'dacir'), NODU_EMBEDDED_HOME: path.join(home, 'embedded') };
    delete env.NODU_STM32_TOOLKIT;
    const child = spawn(sidecar, ['--resources', resources, '--toolkit', toolkit, '--data-dir', path.join(root, 'data')], { env });
    const pending = new Map();
    let sequence = 0, stderr = '';
    readline.createInterface({ input: child.stdout }).on('line', line => {
        const message = JSON.parse(line);
        if (message.event) return;
        const waiting = pending.get(message.id);
        if (!waiting) return;
        clearTimeout(waiting.timer); pending.delete(message.id);
        if (message.error) waiting.reject(Object.assign(new Error(`${message.error} ${JSON.stringify(message.detail ?? '')}`), { code: message.code }));
        else waiting.resolve(message.result);
    });
    child.stderr.on('data', data => { stderr = (stderr + data).slice(-8000); });
    const call = (method, args = {}) => new Promise((resolve, reject) => {
        const id = ++sequence;
        const timer = setTimeout(() => { pending.delete(id); reject(new Error(`timeout: ${method}\n${stderr}`)); }, 240000);
        pending.set(id, { resolve, reject, timer });
        child.stdin.write(JSON.stringify({ id, method, args }) + '\n');
    });
    const stop = () => new Promise(resolve => { child.once('exit', resolve); child.stdin.end(); });
    return { call, stop };
}

const DEMO_MAIN = (clock) => `/* Component demo: every API from the installed components, real GCC with -Wall -Wextra. */
#include <stdio.h>
#include "main.h"
${clock ? '#include "board_clock.h"\n' : ''}#include "nodu_printf.h"
#include "nodu_rtt.h"

static volatile double g_value = 3.14159;

int main(void)
{
    char command[16];
    HAL_Init();
    SystemClock_Config();
    Board_DebugUartInit(BOARD_DEBUG_BAUD);
    nodu_rtt_init();
    printf("%s %lu Hz\\r\\n", BOARD_NAME, (unsigned long)HAL_RCC_GetSysClockFreq());
${clock ? '    printf("clock: %s (%d)\\r\\n", Board_ClockSourceName(), (int)Board_ClockSource());\n' : ''}    nodu_printf("tick=%lu v=%.3f\\r\\n", (unsigned long)HAL_GetTick(), g_value);
    nodu_rtt_printf("rtt %d\\r\\n", 1);
    while (1)
    {
        unsigned n = nodu_rtt_read(command, sizeof command);
        if (n > 0u)
        {
            (void)nodu_rtt_write(command, n);
        }
${clock ? '        if (Board_ClockChanged())\n        {\n            Board_DebugUartInit(BOARD_DEBUG_BAUD);\n        }\n' : ''}        HAL_Delay(100);
    }
}

void Error_Handler(void)
{
    __disable_irq();
    while (1)
    {
    }
}
`;

const SIZE_MAIN = (body, header) => `/* Size probe. */
#include <stdio.h>
#include "main.h"
${header}
static volatile int g_count = 7;
static volatile double g_value = 3.25;

int main(void)
{
    HAL_Init();
    SystemClock_Config();
    while (1)
    {
        ${body}
        g_count++;
        HAL_Delay(1000);
    }
}

void Error_Handler(void)
{
    __disable_irq();
    while (1)
    {
    }
}
`;

function sizeOf(elf) {
    const out = spawnSync(tool('arm-gnu', 'arm-none-eabi-size'), [elf], { encoding: 'utf8' });
    assert.equal(out.status, 0, out.stderr);
    const [text, data, bss] = out.stdout.trim().split('\n')[1].trim().split(/\s+/).map(Number);
    return { flash: text + data, ram: data + bss };
}

function symbols(elf) {
    const out = spawnSync(tool('arm-gnu', 'arm-none-eabi-nm'), ['-S', elf], { encoding: 'utf8', maxBuffer: 1 << 26 });
    assert.equal(out.status, 0, out.stderr);
    const table = new Map();
    for (const line of out.stdout.split('\n')) {
        const parts = line.trim().split(/\s+/);
        if (parts.length === 4) table.set(parts[3], { size: parseInt(parts[1], 16), type: parts[2] });
        else if (parts.length === 3) table.set(parts[2], { size: null, type: parts[1] });
    }
    return table;
}

test('components and board packs build with the real Arm toolchain and no warnings',
    { skip: hasToolkit && fs.existsSync(sidecar) ? false : 'needs NODU_STM32_TOOLKIT_DEV and the staged nodu-embedded', timeout: 900000 }, async t => {
        const root = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-components-'));
        const projects = path.join(root, 'projects');
        fs.mkdirSync(projects);
        const { call, stop } = startSidecar(root);
        const build = async (project, label, args = {}) => {
            const result = await call('build', { path: project, ...args });
            const warnings = (result.diagnostics ?? []).filter(d => d.severity !== 'note');
            assert.equal(result.ok, true, `${label}: ${result.output ?? ''}\n${JSON.stringify(result.diagnostics ?? result)}`);
            assert.equal(result.warnings, 0, `${label}: ${JSON.stringify(warnings)}`);
            assert.deepEqual(warnings, [], label);
            return result;
        };
        const create = async (name, board, template) => (await call('createProject', { parent: projects, name, board, template })).path;
        const preset = project => path.join(project, 'build', JSON.parse(fs.readFileSync(path.join(project, 'nodu.json'), 'utf8')).build.preset);
        try {
            const configs = [
                { rtt: { stdout: 'both', printf: 'lite', mode: 'skip' }, 'printf-lite': { float: true, output: 'rtt' } },
                { rtt: { stdout: 'off', printf: 'libc', mode: 'overwrite', upSize: 256, downSize: 32 }, 'printf-lite': { float: false, output: 'none' } },
                { rtt: { stdout: 'rtt', printf: 'libc', mode: 'trim' }, 'printf-lite': { float: true, output: 'board' } },
            ];
            for (const [name, board, family] of [['kit-f103', 'generic-f103c8', 'f1'], ['kit-f407', 'chip-f407zg', 'f4']]) {
                await t.test(`${name}: every component option set compiles cleanly`, async () => {
                    const project = await create(name, board, 'uart-hello');
                    const schema = JSON.parse(fs.readFileSync(path.join(project, 'nodu.json'), 'utf8')).schema;
                    const buildFiles = /set\(NODU_BUILD_FILES (\d+)\)/.exec(fs.readFileSync(path.join(project, 'cmake/nodu.cmake'), 'utf8'))?.[1] ?? '1';
                    t.diagnostic(`${name}: sidecar ${path.relative(desktop, sidecar)}, nodu.json schema ${schema}, build files ${buildFiles}`);
                    const applicable = manifest.components.filter(c => c.families.includes(family)).map(c => c.id);
                    const edits = install(project, Object.fromEntries(applicable.map(id => [id, configs[0][id] ?? {}])));
                    if (family === 'f1') {
                        assert.deepEqual(edits['clock-hse72'], [{ target: 'Core/Src/stm32f1xx_it.c', action: 'current' }]);
                        assert.match(fs.readFileSync(path.join(project, 'Core/Src/stm32f1xx_it.c'), 'utf8'), /HAL_RCC_NMI_IRQHandler\(\);/);
                    } else {
                        assert(!applicable.includes('clock-hse72'));
                    }
                    fs.writeFileSync(path.join(project, 'Core/Src/main.c'), DEMO_MAIN(family === 'f1'));
                    for (const [index, config] of configs.entries()) {
                        if (index > 0) install(project, config);
                        await build(project, `${name} config ${index}`);
                        const out = preset(project);
                        const table = symbols(path.join(out, 'firmware.elf'));
                        const map = fs.readFileSync(path.join(out, 'firmware.map'), 'utf8');
                        assert.equal(table.get('_SEGGER_RTT')?.size, 72, 'control block is 72 bytes on a 32-bit core');
                        assert.equal(table.get('_SEGGER_RTT')?.type.toUpperCase(), 'B');
                        const redirected = config.rtt.stdout !== 'off';
                        assert.equal(/libc_a-writer\.o/.test(map), !redirected, `${name} config ${index}: _write_r source`);
                        assert.equal(table.get('_write_r')?.type, 'T');
                        assert(!fs.readFileSync(path.join(out, 'firmware.bin')).includes('SEGGER RTT'), 'the identifier only exists in RAM after init');
                        assert(!table.has('_printf_float'), 'newlib %f stays out unless printfFloat is on');
                        if (family === 'f1') assert.equal(table.get('HAL_RCC_CSSCallback')?.type, 'T');
                    }
                    if (family === 'f1') {
                        // A project created before the template change still has the endless loop.
                        const [edit] = component('clock-hse72').edits;
                        const it = path.join(project, 'Core/Src/stm32f1xx_it.c');
                        const current = fs.readFileSync(it, 'utf8');
                        assert(current.includes(edit.replace));
                        fs.writeFileSync(it, current.replace(edit.replace, edit.find));
                        await build(project, `${name} legacy NMI_Handler`);
                        assert.equal(symbols(path.join(preset(project), 'firmware.elf')).has('HAL_RCC_CSSCallback'), false, 'legacy loop never reaches the CSS callback');
                        assert.deepEqual(install(project, { 'clock-hse72': {} })['clock-hse72'], [{ target: 'Core/Src/stm32f1xx_it.c', action: 'edit' }]);
                        assert.equal(fs.readFileSync(it, 'utf8'), current);
                        await build(project, `${name} legacy project after the edit`);
                        assert.equal(symbols(path.join(preset(project), 'firmware.elf')).get('HAL_RCC_CSSCallback')?.type, 'T');
                    }
                    const commands = JSON.parse(fs.readFileSync(path.join(preset(project), 'compile_commands.json'), 'utf8'));
                    for (const file of ['App/nodu_rtt.c', 'App/nodu_printf.c']) assert(commands.some(c => c.file.replace(/\\/g, '/').endsWith(file)), file);
                    assert(!commands.some(c => c.file.replace(/\\/g, '/').includes('/tests/')), 'host tests stay out of the firmware');
                    // Exact 32-bit offsets as seen by the target compiler.
                    const check = path.join(root, `${name}-layout.c`);
                    fs.writeFileSync(check, `#include <stddef.h>\n#include "nodu_rtt.h"\n#define CHECK(n, c) typedef char n[(c) ? 1 : -1]\n`
                        + 'CHECK(a, offsetof(nodu_rtt_control_t, up) == 24);\nCHECK(b, offsetof(nodu_rtt_control_t, down) == 48);\n'
                        + 'CHECK(c, sizeof(nodu_rtt_buffer_t) == 24);\nCHECK(d, offsetof(nodu_rtt_buffer_t, size) == 8);\n'
                        + 'CHECK(e, offsetof(nodu_rtt_buffer_t, write) == 12);\nCHECK(f, offsetof(nodu_rtt_buffer_t, read) == 16);\n'
                        + 'CHECK(g, offsetof(nodu_rtt_buffer_t, flags) == 20);\nCHECK(h, sizeof(nodu_rtt_control_t) == 72);\n');
                    const cpu = family === 'f1' ? ['-mcpu=cortex-m3', '-mfloat-abi=soft'] : ['-mcpu=cortex-m4', '-mfpu=fpv4-sp-d16', '-mfloat-abi=hard'];
                    const layout = spawnSync(tool('arm-gnu', 'arm-none-eabi-gcc'), [...cpu, '-mthumb', '-std=c99', '-Wall', '-Wextra', '-fsyntax-only', `-I${path.join(project, 'App')}`, check], { encoding: 'utf8' });
                    assert.equal(layout.status, 0, layout.stderr);
                });
            }

            for (const board of NEW_BOARDS) {
                await t.test(`${board}: board pack builds with HSE 72 MHz and its verified LED`, async () => {
                    const listing = (await call('catalog')).boards.find(b => b.id === board);
                    assert(listing, `${board} missing from the catalog`);
                    assert.equal(listing.led?.pin, 'PC13');
                    assert.deepEqual(listing.templates.map(x => x.id).sort(), ['blink', 'empty', 'uart-hello']);
                    const facts = JSON.parse(fs.readFileSync(path.join(resources, 'boards', board, '1/board.json'), 'utf8'));
                    for (const template of ['uart-hello', 'blink']) {
                        const project = await create(`${board.split('-')[0]}-${template}`, board, template);
                        const header = fs.readFileSync(path.join(project, 'Board/board.h'), 'utf8');
                        assert.match(header, new RegExp(`#define BOARD_NAME "${facts.name.replace(/[()（）]/g, '.')}"`));
                        if (template === 'blink') {
                            assert.match(header, /#define LED0_GPIO_PORT GPIOC/);
                            assert.match(header, /#define LED0_PIN GPIO_PIN_13\n/);
                            assert.match(header, new RegExp(`#define LED0_OFF_LEVEL ${facts.leds[0].activeLow ? 'GPIO_PIN_SET' : 'GPIO_PIN_RESET'}`));
                            assert.match(header, new RegExp(`#define LED0_ON_LEVEL ${facts.leds[0].activeLow ? 'GPIO_PIN_RESET' : 'GPIO_PIN_SET'}`));
                        }
                        assert.match(fs.readFileSync(path.join(project, 'Core/Inc/stm32f1xx_hal_conf.h'), 'utf8'), /#define HSE_VALUE\s+8000000U/);
                        assert.equal(fs.readFileSync(path.join(project, 'Board/board_clock.c'), 'utf8'),
                            fs.readFileSync(path.join(componentsRoot, 'clock-hse72/1/Board/board_clock.c'), 'utf8'));
                        assert.deepEqual(component('clock-hse72').edits.map(e => applyEdit(project, e).action), ['current']);
                        await build(project, `${board} ${template}`);
                        const table = symbols(path.join(preset(project), 'firmware.elf'));
                        assert.equal(table.get('SystemClock_Config')?.type, 'T');
                        // NMI_Handler forwards to HAL_RCC_NMI_IRQHandler, which reaches the board's strong CSS callback.
                        assert.equal(table.get('HAL_RCC_CSSCallback')?.type, 'T');
                        assert.equal(table.get('NMI_Handler')?.type, 'T');
                        if (template === 'blink') {
                            assert.equal(table.get('HAL_GPIO_TogglePin')?.type, 'T');
                            const main = fs.readFileSync(path.join(project, 'Core/Src/main.c'), 'utf8');
                            assert.match(main, /HAL_GPIO_TogglePin\(LED0_GPIO_PORT, LED0_PIN\)/);
                        }
                    }
                });
            }

            await t.test('printf-lite against newlib printf: real flash sizes on F103', async () => {
                const project = await create('size-f103', 'chip-f103c8', 'empty');
                install(project, { 'printf-lite': { float: true, output: 'board' } });
                const variants = [
                    ['baseline', SIZE_MAIN('(void)Board_DebugWrite("x\\r\\n", 3);', ''), false, null],
                    ['newlib printf', SIZE_MAIN('printf("t=%d v=%f\\r\\n", g_count, g_value);', ''), false, null],
                    ['newlib printf + printfFloat', SIZE_MAIN('printf("t=%d v=%f\\r\\n", g_count, g_value);', ''), true, null],
                    ['nodu_printf', SIZE_MAIN('nodu_printf("t=%d v=%f\\r\\n", g_count, g_value);', '#include "nodu_printf.h"'), false, true],
                    ['nodu_printf without %f', SIZE_MAIN('nodu_printf("t=%d v=%f\\r\\n", g_count, g_value);', '#include "nodu_printf.h"'), false, false],
                ];
                const table = {};
                for (const presetName of ['debug', 'release']) {
                    for (const [label, source, printfFloat, liteFloat] of variants) {
                        fs.writeFileSync(path.join(project, 'Core/Src/main.c'), source);
                        if (liteFloat !== null) install(project, { 'printf-lite': { float: liteFloat, output: 'board' } });
                        await call('setProjectOptions', { path: project, options: { preset: presetName, printfFloat } });
                        await build(project, `${label} ${presetName}`);
                        (table[label] ??= {})[presetName] = sizeOf(path.join(project, 'build', presetName, 'firmware.elf'));
                    }
                }
                const rows = Object.entries(table).map(([label, s]) => `${label.padEnd(28)} debug ${String(s.debug.flash).padStart(6)} B  release ${String(s.release.flash).padStart(6)} B  (RAM ${s.release.ram} B)`);
                t.diagnostic(`flash bytes (text + data):\n${rows.join('\n')}`);
                for (const presetName of ['debug', 'release']) {
                    const size = label => table[label][presetName].flash;
                    const base = size('baseline');
                    assert(size('nodu_printf') < size('newlib printf + printfFloat'), presetName);
                    assert(size('nodu_printf') - base < (size('newlib printf + printfFloat') - base) / 2, `${presetName}: printf-lite must cost under half of newlib with %f`);
                    assert(size('nodu_printf without %f') < size('nodu_printf'), presetName);
                    assert(size('nodu_printf without %f') < size('newlib printf'), presetName);
                }
                await call('setProjectOptions', { path: project, options: { preset: 'debug', printfFloat: false } });
            });
        } finally {
            await stop();
            fs.rmSync(root, { recursive: true, force: true });
        }
    });
