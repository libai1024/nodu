// SPDX-License-Identifier: MIT
// Non-halting observation end to end: Theia backend → shared service → nodu-embedded
// (test-doubles build) → OpenOCD stand-in serving the memory image of a real GCC build.
// Covers symbols, struct values, writes, the framebuffer, a watch session with RTT,
// suspension around a download, and refusal while a halting debug session is starting.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const zlib = require('node:zlib');
const crypto = require('node:crypto');
const { prepare, start } = require('./observe-harness.cjs');

const skip = prepare();

const MAIN = `/* Observation test firmware. */
#include "main.h"
#include "nodu_rtt.h"

typedef enum { MODE_IDLE = 0, MODE_RUN = 2 } demo_mode_t;

typedef struct
{
    int32_t raw;
    float scale;
    uint8_t flags : 3;
    demo_mode_t mode;
    char name[8];
} demo_t;

volatile demo_t g_demo = { -1234, 2.5f, 5u, MODE_RUN, "nodu" };
volatile uint32_t g_counter = 7u;
volatile const uint32_t g_limit = 5u;
uint8_t g_fb[1024] = { 0xffu, 0x81u, 0x81u, 0xffu };

int main(void)
{
    HAL_Init();
    SystemClock_Config();
    nodu_rtt_init();
    while (1)
    {
        char c;
        g_counter++;
        g_demo.raw += (int32_t)g_limit;
        g_fb[g_counter % sizeof g_fb] ^= 1u;
        if (nodu_rtt_read(&c, 1u) == 1u)
        {
            (void)nodu_rtt_write(&c, 1u);
        }
        HAL_Delay(10);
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

const allowed = /^(read_memory 0x[0-9a-f]+ (8|16|32|64) \d+|write_memory 0x[0-9a-f]+ (8|16|32) \{[0-9a-fx ]+\}|rtt (setup 0x[0-9a-f]+ \d+ "SEGGER RTT"|start|stop|channels|polling_interval \d+|server (start \d+ \d+|stop \d+))|shutdown)$/;

/** 1-bit PNG rows (filter byte + packed pixels) for checking pixels. */
function rows(png) {
    const data = Buffer.from(png, 'base64');
    let offset = 8; const idat = [];
    let width = 0;
    while (offset < data.length) {
        const length = data.readUInt32BE(offset), type = data.toString('latin1', offset + 4, offset + 8);
        if (type === 'IHDR') width = data.readUInt32BE(offset + 8);
        if (type === 'IDAT') idat.push(data.subarray(offset + 8, offset + 8 + length));
        offset += 12 + length;
    }
    const raw = zlib.inflateSync(Buffer.concat(idat)), stride = Math.ceil(width / 8), out = [];
    const paeth = (a, b, c) => { const p = a + b - c, pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c); return pa <= pb && pa <= pc ? a : pb <= pc ? b : c; };
    for (let y = 0; (y + 1) * (stride + 1) <= raw.length; y++) {
        const filter = raw[y * (stride + 1)], line = Buffer.from(raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1))), above = out[y - 1] ?? Buffer.alloc(stride);
        for (let x = 0; x < stride; x++) {
            const left = x ? line[x - 1] : 0, up = above[x], corner = x ? above[x - 1] : 0;
            line[x] = (line[x] + [0, left, up, (left + up) >> 1, paeth(left, up, corner)][filter]) & 0xff;
        }
        out.push(line);
    }
    // Index 0 stands for the filter byte so callers read pixel bytes from 1.
    return y => Buffer.concat([Buffer.alloc(1), out[y]]);
}

test('observation, RTT and download suspension through the shared service', { skip, timeout: 600_000 }, async t => {
    const h = await start(t);
    const project = (await h.createProject('observe_demo')).path;

    await h.call('addComponent', { path: project, id: 'rtt', options: { upSize: 256 }, apply: true });
    fs.writeFileSync(path.join(project, 'Core/Src/main.c'), MAIN);
    await h.call('setProjectOptions', { path: project, options: {
        watch: ['g_demo', 'uwTick'], framebuffers: [{ name: 'oled', symbol: 'g_fb', width: 128, height: 64, format: 'ssd1306' }] } });
    const built = await h.call('build', { path: project });
    assert.equal(built.ok, true, JSON.stringify(built.diagnostics));
    assert.equal(built.keil?.compatibility, 'passed', 'the build went through the Keil gate');
    const bundle = built.artifact.bundleSha256;
    fs.writeFileSync(path.join(h.fakeDir, 'elf'), path.join(project, '.nodu/artifacts', bundle, 'firmware.elf'));

    await t.test('listSymbols is offline and names every variable unambiguously', async () => {
        const before = h.openocdLog().length;
        const listed = await h.call('listSymbols', { path: project, query: 'g_' });
        assert.equal(listed.bundle, bundle);
        const demo = listed.symbols.find(s => s.name === 'g_demo');
        assert.equal(demo.expression, 'g_demo');
        assert.equal(typeof demo.address, 'number');
        assert.ok(demo.address >= 0x2000_0000 && demo.size >= 20, JSON.stringify(demo));
        assert.equal(h.openocdLog().length, before, 'no OpenOCD for symbols');
    });

    await t.test('readSymbols decodes structs, enums, bit-fields and text, verified against Flash', async () => {
        const read = await h.call('readSymbols', { path: project, expressions: ['g_demo', 'g_demo.name', 'g_counter', 'g_demo.mode', 'missing_symbol'] });
        assert.equal(read.bundle, bundle);
        assert.equal(read.verified, true);
        const [demo, name, counter, mode, missing] = read.values;
        assert.deepEqual({ ...demo.value, name: undefined }, { raw: -1234, scale: 2.5, flags: 5, mode: { enum: 'MODE_RUN', value: 2 }, name: undefined });
        assert.equal(name.text, 'nodu');
        assert.equal(counter.value, 7);
        assert.deepEqual(mode.value, { enum: 'MODE_RUN', value: 2 });
        assert.equal(missing.error.code, 'noSymbol');
    });

    await t.test('writeSymbol writes RAM scalars only, and readMemory refuses peripherals', async () => {
        const written = await h.call('writeSymbol', { path: project, expression: 'g_counter', value: 42 });
        assert.deepEqual([written.previous, written.written], [7, 42]);
        await assert.rejects(h.call('writeSymbol', { path: project, expression: 'g_limit', value: 1 }), { code: 'notInRam' });
        await assert.rejects(h.call('writeSymbol', { path: project, expression: 'g_demo', value: 1 }), { code: 'badValue' });
        const memory = await h.call('readMemory', { path: project, address: '0x08000000', length: 8 });
        assert.equal(memory.halted, false);
        assert.equal(Buffer.from(memory.data, 'base64').length, 8);
        await assert.rejects(h.call('readMemory', { path: project, address: 0x4001_3804, length: 4 }), { code: 'notInRam' });
    });

    await t.test('readFramebuffer renders the configured buffer', async () => {
        const frame = await h.call('readFramebuffer', { path: project, name: 'oled' });
        assert.deepEqual([frame.name, frame.width, frame.height, frame.format], ['oled', 128, 64, 'ssd1306']);
        assert.equal(frame.sha256, crypto.createHash('sha256').update(Buffer.from(frame.png, 'base64')).digest('hex'));
        const row = rows(frame.png);
        // Column 0 is 0xff (all 8 pixels of page 0), column 1 is 0x81 (top and bottom pixel).
        for (let y = 0; y < 8; y++) assert.equal(row(y)[1] & 0x80, 0x80, `pixel (0, ${y})`);
        assert.equal(row(0)[1] & 0x40, 0x40);
        assert.equal(row(3)[1] & 0x40, 0);
        await assert.rejects(h.call('readFramebuffer', { path: project, symbol: 'g_fb', width: 128, height: 64, format: 'bmp' }), { code: 'badFramebuffer' });
    });

    let session, rtt;
    await t.test('a watch session samples values and frames, and RTT carries both directions', async () => {
        const opened = await h.call('observeOpen', { path: project, intervalMs: 100, rtt: true });
        session = opened.session; rtt = opened.rtt.session;
        assert.equal(opened.state, 'running');
        assert.equal(opened.verified, true);
        assert.deepEqual(opened.expressions, ['g_demo', 'uwTick']);
        assert.deepEqual(opened.framebuffers, ['oled']);
        assert.equal(opened.rtt.port, 'rtt:0');
        const first = await h.waitFor('a sample', e => e.event === 'observe.data' && e.data.session === session);
        const later = await h.waitFor('a later sample', e => e.event === 'observe.data' && e.data.session === session && e.data.seq > first.data.seq + 1);
        assert.ok(later.data.values[1].value > first.data.values[1].value, 'uwTick advances while the core runs');
        assert.equal(later.data.values[0].value.raw, -1234);
        await h.waitFor('a frame', e => e.event === 'observe.frame' && e.data.session === session && e.data.name === 'oled' && e.data.png);
        const text = () => Buffer.concat(h.events.filter(e => e.event === 'monitor.data' && e.data.port === 'rtt:0' && e.data.session === rtt).map(e => Buffer.from(e.data.data, 'base64'))).toString('utf8');
        await h.waitFor('the RTT greeting', () => text().includes('RTT 你好'));
        const sent = await h.call('rttWrite', { text: '设定 1\n', encoding: 'utf-8' });
        assert.equal(sent.sent, Buffer.byteLength('设定 1\n'));
        await h.waitFor('the RTT echo', () => text().includes('echo:设定 1'));
        assert.equal((await h.call('rttStatus')).session, rtt);
        assert.equal((await h.call('observeStatus')).session, session);
    });

    await t.test('a download suspends the session and it resumes by itself', async () => {
        const starts = h.openocdLog().filter(l => l.startsWith('START')).length;
        const before = h.events.length;
        const flashed = await h.server.call('flash', { path: project });
        assert.equal(flashed.ok, false, 'the stand-in refuses one-shot programming');
        await h.waitFor('suspended', e => e.event === 'observe.state' && e.data.session === session && e.data.state === 'suspended');
        await h.waitFor('rtt suspended', e => e.event === 'monitor.state' && e.data.session === rtt && e.data.state === 'suspended');
        await h.waitFor('running again', e => e.event === 'observe.state' && e.data.session === session && e.data.state === 'running');
        const log = h.openocdLog().filter(l => l.startsWith('START')).slice(starts);
        const session_ = /tcl_port \d+/;
        const download = log.findIndex(l => !session_.test(l));
        assert.ok(download >= 0 && log.slice(download + 1).some(l => session_.test(l)), `the download ran its own OpenOCD, then observation started a new one: ${log.join('\n')}`);
        const order = h.events.slice(before).filter(e => (e.event === 'observe.state' && e.data.session === session) || e.event === 'flash.done').map(e => e.event === 'flash.done' ? 'download' : e.data.state);
        assert.deepEqual(order.slice(0, 3), ['suspended', 'download', 'running']);
        const count = h.events.filter(e => e.event === 'observe.data' && e.data.session === session).length;
        await h.waitFor('sampling after resume', () => h.events.filter(e => e.event === 'observe.data' && e.data.session === session).length > count + 1);
    });

    await t.test('debugging is refused while observing; observation is refused while a debug session starts', async () => {
        // A desktop editor must be registered for debugging (shared-service rule).
        const pulse = () => h.server.request('editorPulse', { path: project, dirty: [], generation: Date.now() });
        await pulse();
        await assert.rejects(h.server.request('debugAcquire', { path: project }), { code: 'observeBusy' });
        await h.call('observeClose', { session });
        await h.call('rttClose', {});
        await h.waitFor('closed', e => e.event === 'observe.state' && e.data.session === session && e.data.state === 'closed');
        await h.waitFor('OpenOCD shut down', () => h.openocdLog().at(-1) === 'EXIT', 5000);
        fs.writeFileSync(path.join(h.fakeDir, 'oneshot-delay-ms'), '2500');
        await pulse();
        const debug = h.server.request('debugAcquire', { path: project }).then(() => assert.fail('the stand-in has no debug server'), error => error);
        await new Promise(resolve => setTimeout(resolve, 800));
        await assert.rejects(h.call('readSymbols', { path: project, expressions: ['g_counter'] }), { code: 'debugBusy' });
        await assert.rejects(h.call('observeOpen', { path: project }), { code: 'debugBusy' });
        assert.notEqual((await debug).code, 'observeBusy');
        fs.rmSync(path.join(h.fakeDir, 'oneshot-delay-ms'));
    });

    await t.test('a board running other firmware is reported, and writes are refused', async () => {
        fs.writeFileSync(path.join(h.fakeDir, 'elf'), '');
        const read = await h.call('readSymbols', { path: project, expressions: ['g_counter'] });
        assert.equal(read.verified, false);
        assert.match(read.warning, /不一致/);
        assert.equal(read.values[0].address > 0, true, 'values are still returned');
        await assert.rejects(h.call('writeSymbol', { path: project, expression: 'g_counter', value: 1 }), { code: 'elfMismatch' });
        const skipped = await h.call('readSymbols', { path: project, expressions: ['g_counter'], verify: false });
        assert.equal(skipped.verified, null);
    });

    await t.test('the stand-in only ever received non-halting commands', () => {
        const log = h.openocdLog();
        const commands = log.filter(l => l.startsWith('CMD ')).map(l => l.slice(4));
        assert.ok(commands.length > 20);
        for (const command of commands) assert.match(command, allowed);
        for (const line of log.filter(l => l.startsWith('START') && /tcl_port \d+/.test(l))) {
            const args = line.slice(6).split('\u001f');
            const configs = args.filter((_, i) => args[i - 1] === '-c');
            for (const config of configs) assert.doesNotMatch(config, /\b(halt|reset_halt|program|flash|mww|reset run|resume)\b/, config);
            assert.ok(configs.includes('reset_config none') && configs.includes('bindto 127.0.0.1') && configs.includes('init'), line);
        }
    });
});
