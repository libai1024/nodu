// SPDX-License-Identifier: MIT
// Observation commands (contracts §4: read, watch, write, mem, symbols, fb,
// monitor --rtt) against an injected fake backend: NDJSON contract, exit
// codes, arguments sent to the backend and the people-facing rendering.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { PassThrough } = require('node:stream');
const { FakeBackend, failure, tempProject, projectStatus, run, monoPng } = require('./cli-harness.cjs');
const { decodePng, encodePng, previewLines, scaleImage } = require('../lib/node/cli/png');
const { valueLines, hexDump } = require('../lib/node/cli/render');

function assertNdjson(result) {
    assert.ok(result.json, `stdout must be NDJSON:\n${result.stdout}`);
    result.json.forEach((line, index) => {
        const keys = Object.keys(line);
        if (index === result.json.length - 1) assert.ok(keys.length === 1 && (keys[0] === 'result' || keys[0] === 'error'), JSON.stringify(line));
        else assert.deepEqual(keys.sort(), ['data', 'event'], JSON.stringify(line));
    });
}

const SCALE = {
    expression: 'g_scale', address: 0x20000010, size: 24, type: 'struct scale_t',
    value: { raw: 123456, offset: -12, state: { enum: 'SCALE_READY', value: 2 }, ready: true, cal: { k: 0.5, b: 3 }, samples: [1, 2, 3, 4], history: Array.from({ length: 20 }, (_, i) => i * 100), p: '0x20000100' },
};
const CS = { expression: 'g_cs', address: 0x20000004, size: 1, type: 'uint8_t', value: 3 };
const NAME = { expression: 'g_name', address: 0x20000040, size: 8, type: 'char[8]', value: [72, 88, 55, 49, 49, 0, 0, 0], text: 'HX711' };

function observeBackend(project, handlers = {}, status = {}) {
    return new FakeBackend({ openProject: async () => projectStatus(project, status), cancel: async () => ({ cancelled: true }), ...handlers });
}

test('read --json sends the expressions and returns the decoded values; structures print as indented field lists', async t => {
    const { project } = tempProject(t);
    const backend = observeBackend(project, { readSymbols: async () => ({ bundle: 'a'.repeat(64), verified: true, values: [CS, SCALE, NAME] }) });
    const json = await run(['read', 'g_cs', 'g_scale', 'g_name', '--json', '--probe', 'P1'], { cwd: project, backend });
    assert.equal(json.code, 0, json.stderr);
    assertNdjson(json);
    assert.deepEqual(backend.last('readSymbols').args, { path: project, expressions: ['g_cs', 'g_scale', 'g_name'], probe: 'P1' });
    assert.equal(json.last.result.values[1].value.state.enum, 'SCALE_READY');
    const human = await run(['read', 'g_cs', 'g_scale', 'g_name'], { cwd: project, backend });
    assert.equal(human.code, 0);
    const out = human.stdout;
    assert.match(out, /^g_cs\s+= 3\s+uint8_t  @0x20000004  1 B$/m);
    assert.match(out, /^g_scale    struct scale_t  @0x20000010  24 B$/m);
    assert.match(out, /^ {2}raw\s+= 123456$/m);
    assert.match(out, /^ {2}offset\s+= -12$/m);
    assert.match(out, /^ {2}state\s+= SCALE_READY \(2\)$/m);
    assert.match(out, /^ {2}ready\s+= true$/m);
    assert.match(out, /^ {2}cal$/m);
    assert.match(out, /^ {4}k = 0\.5$/m);
    assert.match(out, /^ {2}samples\s+= \[1, 2, 3, 4\]$/m);
    assert.match(out, /^ {2}history$/m);
    assert.match(out, /^ {4}\[ 0\] 0, 100, 200, 300, 400, 500, 600, 700$/m);
    assert.match(out, /^ {4}\[16\] 1600, 1700, 1800, 1900$/m);
    assert.match(out, /^ {2}p\s+= 0x20000100$/m);
    assert.match(out, /^g_name\s+= "HX711"/m);
    assert.doesNotMatch(out, /警告/);
});

test('read flags a firmware mismatch loudly, marks failed expressions with exit 1 and defaults to debug.watch', async t => {
    const { project } = tempProject(t);
    const mismatch = observeBackend(project, { readSymbols: async args => ({ bundle: 'a'.repeat(64), verified: false, values: args.expressions.map(expression => expression === 'g_missing'
        ? { expression, address: null, size: null, type: null, value: null, error: { code: 'noSymbol', message: '没有变量 g_missing。' } }
        : { ...CS, expression }) }) }, { manifest: { target: {}, debug: { watch: ['g_cs', 'g_missing'] } } });
    const human = await run(['read', '--no-verify'], { cwd: project, backend: mismatch });
    assert.equal(human.code, 1, 'a failed expression fails the command');
    assert.deepEqual(mismatch.last('readSymbols').args, { path: project, expressions: ['g_cs', 'g_missing'], verify: false });
    assert.match(human.stdout.split('\n')[0], /^警告：板内固件与当前构建不一致/);
    assert.match(human.stdout, /^g_missing  错误：没有变量 g_missing。（noSymbol）$/m);
    const json = await run(['read', 'g_cs', '--json'], { cwd: project, backend: mismatch });
    assertNdjson(json);
    assert.equal(json.code, 0);
    assert.equal(json.last.result.verified, false);
    assert.match(json.stderr, /板内固件与当前构建不一致/, 'machine mode keeps the warning on stderr');
    const none = observeBackend(project, {});
    const missing = await run(['read', '--json'], { cwd: project, backend: none });
    assert.equal(missing.code, 2);
    assert.equal(missing.last.error.code, 'usage');
    assert.equal(none.count('readSymbols'), 0);
    const tooMany = await run(['read', '--json', ...Array.from({ length: 33 }, (_, i) => `v${i}`)], { cwd: project, backend: none });
    assert.equal(tooMany.code, 2);
    const busy = observeBackend(project, { readSymbols: async () => { throw failure('debugBusy', '停核调试会话正在使用下载器。'); } });
    const refused = await run(['read', 'g_cs', '--json'], { cwd: project, backend: busy });
    assert.equal(refused.code, 1);
    assert.equal(refused.last.error.code, 'debugBusy');
    const syntax = observeBackend(project, { readSymbols: async () => { throw failure('badExpression', '表达式无法解析。'); } });
    assert.equal((await run(['read', 'g_cs[', '--json'], { cwd: project, backend: syntax })).code, 2, 'a malformed expression is a usage error');
});

test('watch --json writes one observe.data event per sample of its own session and closes the session', async t => {
    const { project } = tempProject(t);
    const sample = (seq, session = 'o1') => ({ session, seq, t: seq * 200, values: [{ ...CS, value: seq }] });
    const backend = observeBackend(project, {
        observeOpen: async (args, { backend: fake }) => {
            fake.emit('observe.data', sample(1));
            fake.emit('observe.data', sample(99, 'other'));
            setTimeout(() => {
                fake.emit('observe.state', { session: 'o1', state: 'suspended', reason: '正在烧写' });
                fake.emit('observe.state', { session: 'o1', state: 'running' });
                fake.emit('observe.data', sample(2));
                fake.emit('monitor.data', { port: 'rtt:0', data: 'AA==' });
                fake.emit('observe.data', sample(3));
                fake.emit('observe.data', sample(4));
            }, 10);
            return { session: 'o1', state: 'running', path: project, bundle: 'a'.repeat(64), probe: 'P', expressions: args.expressions, framebuffers: [], intervalMs: args.intervalMs, frameIntervalMs: 1000, verified: true, rtt: null };
        },
        observeClose: async args => ({ session: args.session, state: 'closed' }),
    });
    const result = await run(['watch', 'g_cs', '--interval', '200', '--count', '3', '--json'], { cwd: project, backend });
    assert.equal(result.code, 0, result.stderr);
    assertNdjson(result);
    const open = backend.last('observeOpen').args;
    assert.deepEqual(open, { path: project, expressions: ['g_cs'], framebuffers: [], intervalMs: 200 });
    const data = result.json.filter(line => line.event === 'observe.data');
    assert.deepEqual(data.map(line => line.data.seq), [1, 2, 3], 'early sample kept, other session dropped, stops after --count');
    assert.deepEqual(result.json.filter(line => line.event === 'observe.state').map(line => line.data.state), ['suspended', 'running']);
    assert.ok(!result.json.some(line => line.event === 'monitor.data'));
    assert.deepEqual(backend.last('observeClose').args, { session: 'o1' });
    assert.equal(result.last.result.samples, 3);
    assert.equal(result.last.result.last[0].value, 3);
});

test('watch prints one line per sample without a terminal, ends on Ctrl-C with exit 0, and fails when the session closes', async t => {
    const { project } = tempProject(t);
    let harness;
    const opened = (args, extra = {}) => ({ session: 's9', state: 'running', path: project, bundle: 'b', probe: 'P', expressions: args.expressions, framebuffers: [], intervalMs: 500, frameIntervalMs: 1000, verified: false, rtt: null, ...extra });
    const backend = observeBackend(project, {
        observeOpen: async (args, { backend: fake }) => {
            setTimeout(() => { fake.emit('observe.data', { session: 's9', seq: 1, t: 500, values: [CS, SCALE] }); setTimeout(() => harness.interrupt(), 10); }, 5);
            return opened(args, { shared: true });
        },
        observeClose: async () => ({ session: 's9', state: 'running', shared: true }),
    });
    const result = await run(['watch', 'g_cs', 'g_scale'], { cwd: project, backend, onStart: value => { harness = value; } });
    assert.equal(result.code, 0, result.stderr);
    assert.match(result.stdout, /^t=0\.50s {2}g_cs=3 {2}g_scale=\{raw: 123456, offset: -12, state: SCALE_READY \(2\), ready: true, cal: \{k: 0\.5, b: 3\}/m);
    assert.match(result.stdout, /^警告：板内固件与当前构建不一致/m);
    assert.match(result.stderr, /共享观测会话/);
    assert.match(result.stderr, /共 1 次采样/);
    assert.equal(backend.count('observeClose'), 1);
    const closing = observeBackend(project, {
        observeOpen: async (args, { backend: fake }) => { setTimeout(() => fake.emit('observe.state', { session: 's9', state: 'closed', reason: '下载器已断开', code: 'disconnected' }), 5); return opened(args); },
        observeClose: async () => ({ session: 's9', state: 'closed' }),
    });
    const closed = await run(['watch', 'g_cs', '--json'], { cwd: project, backend: closing });
    assert.equal(closed.code, 1);
    assert.equal(closed.last.error.code, 'disconnected');
    assert.match(closed.last.error.message, /下载器已断开/);
});

test('write passes the value text through (negative numbers need no --) and prints the read-back value', async t => {
    const { project } = tempProject(t);
    const backend = observeBackend(project, { writeSymbol: async args => ({ expression: args.expression, address: 0x20000014, previous: 0, written: Number(args.value) }) });
    const result = await run(['write', 'g_scale.offset', '-12', '--json'], { cwd: project, backend });
    assert.equal(result.code, 0, result.stderr);
    assertNdjson(result);
    assert.deepEqual(backend.last('writeSymbol').args, { path: project, expression: 'g_scale.offset', value: '-12' });
    const human = await run(['write', 'g_state', 'SCALE_IDLE', '--probe', 'P2'], { cwd: project, backend: observeBackend(project, {
        writeSymbol: async args => ({ expression: args.expression, address: 0x20000018, previous: { enum: 'SCALE_READY', value: 2 }, written: { enum: 'SCALE_IDLE', value: 0 } }),
    }) });
    assert.equal(human.code, 0, human.stderr);
    assert.match(human.stdout, /^g_state：SCALE_READY \(2\) → SCALE_IDLE \(0\)（0x20000018，已读回）$/m);
    const missing = await run(['write', 'g_x', '--json'], { cwd: project, backend });
    assert.equal(missing.code, 2);
    const refused = await run(['write', 'g_x', '1', '--json'], { cwd: project, backend: observeBackend(project, { writeSymbol: async () => { throw failure('untrusted', '工程未信任。'); } }) });
    assert.equal(refused.code, 3);
    const outside = await run(['write', 'g_p->x', '1', '--json'], { cwd: project, backend: observeBackend(project, { writeSymbol: async () => { throw failure('notInRam', '目标不在 RAM 内。'); } }) });
    assert.equal(outside.code, 1);
});

test('mem validates its arguments before starting the backend and prints a hex dump', async t => {
    const { project } = tempProject(t);
    const bytes = Buffer.from(Array.from({ length: 20 }, (_, i) => i === 16 ? 0x41 : i));
    const backend = observeBackend(project, { readMemory: async args => ({ address: args.address, data: bytes.toString('base64'), halted: false }) });
    const human = await run(['mem', '0x2000_0000', '0x14'], { cwd: project, backend });
    assert.equal(human.code, 0, human.stderr);
    assert.deepEqual(backend.last('readMemory').args, { path: project, address: 0x20000000, length: 20 });
    assert.equal(human.stdout.split('\n')[0], '0x20000000  00 01 02 03 04 05 06 07  08 09 0a 0b 0c 0d 0e 0f  |................|');
    assert.equal(human.stdout.split('\n')[1], `0x20000010  ${'41 11 12 13'.padEnd(23)}  ${''.padEnd(23)}  |A...|`);
    const json = await run(['mem', '536870912', '20', '--json'], { cwd: project, backend });
    assertNdjson(json);
    assert.equal(json.last.result.data, bytes.toString('base64'));
    for (const argv of [['mem', 'g_buf', '4'], ['mem', '0x20000000', '0'], ['mem', '0x20000000', '4097'], ['mem', '0xFFFFFFFF', '2'], ['mem', '0x20000000']]) {
        const bad = await run([...argv, '--json'], { cwd: project });
        assert.equal(bad.code, 2, argv.join(' '));
        assert.equal(bad.created, 0, 'no backend for a usage error');
    }
    const outside = await run(['mem', '0x40013800', '4', '--json'], { cwd: project, backend: observeBackend(project, { readMemory: async () => { throw failure('notInRam', '外设寄存器默认不可读。'); } }) });
    assert.equal(outside.code, 1);
    assert.equal(outside.last.error.code, 'notInRam');
});

test('symbols lists usable expressions offline', async t => {
    const { project } = tempProject(t);
    const backend = observeBackend(project, { listSymbols: async () => ({ bundle: 'c'.repeat(64), symbols: [
        { name: 'g_scale', expression: 'g_scale', address: 0x20000010, size: 24, type: 'struct scale_t', file: 'App/scale.c', section: '.bss' },
        { name: 's_state', expression: 'main.c::s_state', address: 0x20000030, size: 1, type: 'uint8_t', file: 'Core/Src/main.c', section: '.data' },
    ] }) });
    const human = await run(['symbols', 'scale', '--limit', '2'], { cwd: project, backend });
    assert.equal(human.code, 0, human.stderr);
    assert.deepEqual(backend.last('listSymbols').args, { path: project, query: 'scale', limit: 2 });
    const lines = human.stdout.split('\n');
    assert.match(lines[0], /^地址\s+字节\s+表达式\s+类型\s+文件\s+段$/);
    assert.match(lines[1], /^0x20000010\s+24\s+g_scale\s+struct scale_t\s+App\/scale\.c\s+\.bss$/);
    assert.match(lines[2], /main\.c::s_state/);
    assert.match(human.stdout, /共 2 个（产物 cccccccccccc）；可能还有更多/);
    const json = await run(['symbols', '--json'], { cwd: project, backend });
    assertNdjson(json);
    assert.equal(json.last.result.symbols.length, 2);
    assert.deepEqual(backend.last('listSymbols').args, { path: project });
    const noBuild = await run(['symbols', '--json'], { cwd: project, backend: observeBackend(project, { listSymbols: async () => { throw failure('noBuild', '还没有成功编译的程序。'); } }) });
    assert.equal(noBuild.code, 1);
});

const glyph = (x, y) => (x === y) || (x === 15 - y) || y === 0;

test('fb previews the frame as character art, saves a scaled PNG with -o and returns base64 with --json', async t => {
    const { project, root } = tempProject(t);
    const png = monoPng(16, 8, glyph);
    const frame = { name: 'oled', width: 16, height: 8, format: 'ssd1306', address: 0x20000100, png: png.toString('base64'), sha256: 'd'.repeat(64) };
    const configured = { manifest: { target: {}, debug: { framebuffers: [{ name: 'oled', symbol: 'g_fb', width: 16, height: 8, format: 'ssd1306' }] } } };
    const backend = observeBackend(project, { readFramebuffer: async () => frame }, configured);
    const preview = await run(['fb'], { cwd: project, backend });
    assert.equal(preview.code, 0, preview.stderr);
    assert.deepEqual(backend.last('readFramebuffer').args, { path: project, name: 'oled' }, 'the only configured framebuffer is the default');
    const art = preview.stdout.split('\n');
    assert.equal(art.length, 4);
    assert.ok([...art[0]].every(char => char.codePointAt(0) >= 0x2800 && char.codePointAt(0) <= 0x28ff), art[0]);
    assert.equal([...art[0]].length, 8, 'braille packs two columns per character');
    assert.match(art[2], /oled {2}16×8 {2}ssd1306 {2}@0x20000100 {2}sha256 dddddddddddd/);
    const blocks = await run(['fb', 'oled', '--style', 'blocks'], { cwd: project, backend });
    assert.equal(blocks.stdout.split('\n')[0], `▀█${'▀'.repeat(12)}█▀`, 'top row lit, diagonals start in the second row');
    const saved = await run(['fb', 'oled', '-o', 'shot.png', '--scale', '3', '--json', '--project', project], { cwd: root, backend });
    assert.equal(saved.code, 0, saved.stderr);
    assertNdjson(saved);
    const file = path.join(root, 'shot.png');
    assert.equal(saved.last.result.file, file);
    assert.doesNotMatch(saved.stderr, /当作源码修改/);
    const inside = await run(['fb', 'oled', '-o', 'shot.png'], { cwd: project, backend });
    assert.equal(inside.code, 0);
    assert.match(inside.stderr, /图片保存在工程目录中，会被当作源码修改/, 'a file inside the project makes the build stale');
    const underBuild = await run(['fb', 'oled', '-o', 'build/shots/a.png'], { cwd: project, backend });
    assert.equal(underBuild.code, 0, underBuild.stderr);
    assert.ok(fs.existsSync(path.join(project, 'build/shots/a.png')), 'missing directories are created');
    assert.doesNotMatch(underBuild.stderr, /当作源码修改/);
    const image = decodePng(fs.readFileSync(file));
    assert.deepEqual([image.width, image.height], [48, 24]);
    assert.equal(image.rgb[0], 255);
    assert.equal(image.rgb[(3 * 48 + 6) * 3], 0, 'pixel (2,1) is dark');
    const json = await run(['fb', 'oled', '--json'], { cwd: project, backend });
    assertNdjson(json);
    assert.equal(json.last.result.png, frame.png);
    assert.equal(json.stdout.includes('⠀'), false, 'no preview in JSON mode');
    const inline = await run(['fb', '--symbol', 'OLED_GRAM', '--width', '128', '--height', '64', '--format', 'ssd1306-col', '--json'], { cwd: project, backend });
    assert.equal(inline.code, 0, inline.stderr);
    assert.deepEqual(backend.last('readFramebuffer').args, { path: project, symbol: 'OLED_GRAM', width: 128, height: 64, format: 'ssd1306-col' });
    const incomplete = await run(['fb', '--symbol', 'g_fb', '--width', '128', '--json'], { cwd: project, backend });
    assert.equal(incomplete.code, 2);
    const two = observeBackend(project, {}, { manifest: { target: {}, debug: { framebuffers: [{ name: 'a' }, { name: 'b' }] } } });
    const ambiguous = await run(['fb', '--json'], { cwd: project, backend: two });
    assert.equal(ambiguous.code, 2);
    assert.match(ambiguous.last.error.message, /a、b/);
    assert.equal((await run(['fb', '--format', 'rgb888', '--json'], { cwd: project })).code, 2);
});

test('the PNG helpers decode every row filter, round-trip RGB and render colour and braille previews', () => {
    const image = decodePng(monoPng(10, 7, (x, y) => (x + y) % 3 === 0));
    for (let y = 0; y < 7; y++) for (let x = 0; x < 10; x++) assert.equal(image.rgb[(y * 10 + x) * 3], (x + y) % 3 === 0 ? 255 : 0, `${x},${y}`);
    const rgb = { width: 2, height: 2, rgb: Uint8Array.from([255, 0, 0, 0, 255, 0, 0, 0, 255, 10, 20, 30]) };
    const back = decodePng(encodePng(rgb));
    assert.deepEqual(Array.from(back.rgb), Array.from(rgb.rgb));
    const big = scaleImage(rgb, 2);
    assert.deepEqual([big.width, big.height], [4, 4]);
    assert.deepEqual(Array.from(big.rgb.subarray(0, 6)), [255, 0, 0, 255, 0, 0]);
    const color = previewLines(rgb, 'color', 80);
    assert.equal(color.length, 1);
    assert.match(color[0], /\x1b\[38;2;255;0;0m\x1b\[48;2;0;0;255m▀/);
    const wide = previewLines(decodePng(monoPng(256, 8, () => true)), 'braille', 64);
    assert.equal([...wide[0]].length, 64, 'downscaled to the column budget');
    assert.throws(() => decodePng(Buffer.from('not a png')), error => error.code === 'badImage');
    assert.deepEqual(valueLines([{ expression: 'x', address: 1, size: 4, type: 'int', value: { enum: null, value: 7 } }], { meta: false }), ['x = 7（未定义的枚举值）']);
    assert.equal(hexDump(0x08000000, Buffer.from([0x7f, 0x20])).at(0), '0x08000000  7f 20                                             |. |');
});

test('monitor --rtt opens the RTT channel, ignores serial and foreign RTT events, and sends stdin lines to the same session', async t => {
    const { project } = tempProject(t);
    const stdin = new PassThrough();
    const backend = observeBackend(project, {
        rttOpen: async (args, { backend: fake }) => {
            setTimeout(() => {
                fake.emit('monitor.data', { port: 'rtt:1', session: 'r1', data: Buffer.from('温度 23.5\n').toString('base64') });
                fake.emit('monitor.data', { port: '/dev/cu.usbserial', data: Buffer.from('serial noise').toString('base64') });
                fake.emit('monitor.data', { port: 'rtt:1', session: 'r2', data: Buffer.from('other session').toString('base64') });
                fake.emit('monitor.state', { port: 'rtt:1', session: 'r1', state: 'suspended' });
                stdin.write('set 1\n');
            }, 5);
            return { open: true, state: 'open', port: `rtt:${args.channel}`, channel: args.channel, session: 'r1' };
        },
        rttWrite: async args => ({ session: args.session, sent: Buffer.byteLength(args.text) }),
        rttClose: async () => ({ open: false, state: 'closed', port: 'rtt:1', channel: 1, session: null }),
    });
    const result = await run(['monitor', '--rtt', '--channel', '1', '--json', '--duration', '120'], { cwd: project, backend, stdin });
    assert.equal(result.code, 0, result.stderr);
    assertNdjson(result);
    assert.deepEqual(backend.last('rttOpen').args, { path: project, channel: 1 });
    assert.equal(backend.count('openMonitor'), 0);
    const text = result.json.filter(line => line.event === 'monitor.data').map(line => line.data.text).join('');
    assert.equal(text, '温度 23.5\n');
    assert.ok(result.json.every(line => line.event !== 'monitor.data' || line.data.port === 'rtt:1'));
    assert.deepEqual(backend.last('rttWrite').args, { session: 'r1', text: 'set 1\n', encoding: 'utf-8' });
    assert.deepEqual(backend.last('rttClose').args, { session: 'r1' });
    assert.equal(backend.count('closeMonitor'), 0);
    assert.deepEqual(result.last.result, { port: 'rtt:1', channel: 1, encoding: 'utf-8', received: Buffer.byteLength('温度 23.5\n'), sent: 6 });
    for (const argv of [['monitor', '--rtt', '--port', '/dev/x'], ['monitor', '--rtt', '--baud', '9600'], ['monitor', '--channel', '1'], ['monitor', '--rtt', '--channel', '16']]) {
        const bad = await run([...argv, '--json'], { cwd: project });
        assert.equal(bad.code, 2, argv.join(' '));
    }
    const missing = await run(['monitor', '--rtt', '--json'], { cwd: project, backend: observeBackend(project, { rttOpen: async () => { throw failure('rttNotFound', 'RAM 中没有 RTT 控制块。'); } }) });
    assert.equal(missing.code, 1);
    assert.match(missing.last.error.message, /nodu component add rtt --apply/);

    const rttSample = 'RTT\t1\r\n\x1b]0;evil\x07\u009b31m好\n';
    const rttTtyBackend = () => {
        const b = observeBackend(project, {
            rttOpen: async args => {
                setTimeout(() => b.emit('monitor.data', { port: `rtt:${args.channel}`, session: 'r1', data: Buffer.from(rttSample, 'utf8').toString('base64') }), 5);
                return { open: true, state: 'open', port: `rtt:${args.channel}`, channel: args.channel, session: 'r1' };
            },
            rttClose: async () => ({ open: false, state: 'closed', port: 'rtt:0', channel: 0, session: null }),
        });
        return b;
    };
    const rttFiltered = await run(['monitor', '--rtt', '--duration', '60'], { cwd: project, backend: rttTtyBackend(), tty: { stdout: true } });
    assert.equal(rttFiltered.code, 0, rttFiltered.stderr);
    assert.equal(rttFiltered.stdout, 'RTT\t1\r\n]0;evil31m好\n');
    const rttRaw = await run(['monitor', '--rtt', '--raw', '--duration', '60'], { cwd: project, backend: rttTtyBackend(), tty: { stdout: true } });
    assert.equal(rttRaw.code, 0, rttRaw.stderr);
    assert.equal(rttRaw.stdout, rttSample);
});

test('the serial monitor ignores RTT traffic on the same backend', async t => {
    const { project } = tempProject(t);
    const backend = observeBackend(project, {
        openMonitor: async args => {
            setTimeout(() => {
                backend.emit('monitor.data', { port: 'rtt:0', session: 'r1', data: Buffer.from('rtt').toString('base64') });
                backend.emit('monitor.state', { port: 'rtt:0', session: 'r1', state: 'closed' });
                backend.emit('monitor.data', { port: args.port, data: Buffer.from('uart').toString('base64') });
            }, 5);
            return { open: true, state: 'open', port: args.port, baud: args.baud, canWrite: true };
        },
        closeMonitor: async () => ({ closed: true }),
    }, { manifest: { target: {}, flash: { port: '/dev/cu.fake' } } });
    const result = await run(['monitor', '--json', '--duration', '80'], { cwd: project, backend });
    assert.equal(result.code, 0, result.stderr);
    assert.equal(result.json.filter(line => line.event === 'monitor.data').map(line => line.data.text).join(''), 'uart');
});

test('on a terminal, watch redraws its block in place and fb defaults to a colour preview for RGB screens', async t => {
    const { project } = tempProject(t);
    const backend = observeBackend(project, {
        observeOpen: async (args, { backend: fake }) => {
            setTimeout(() => { for (const seq of [1, 2]) fake.emit('observe.data', { session: 'w', seq, t: seq * 100, values: [{ ...CS, value: seq }, SCALE] }); }, 5);
            return { session: 'w', state: 'running', path: project, bundle: 'b', probe: 'P', expressions: args.expressions, framebuffers: [], intervalMs: 100, frameIntervalMs: 1000, verified: true, rtt: null };
        },
        observeClose: async () => ({ session: 'w', state: 'closed' }),
        readFramebuffer: async () => ({ name: 'lcd', width: 2, height: 2, format: 'rgb565', address: 0x20000000, png: require('../lib/node/cli/png').encodePng({ width: 2, height: 2, rgb: Uint8Array.from([255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255]) }).toString('base64'), sha256: '0'.repeat(64) }),
    });
    const watched = await run(['watch', 'g_cs', 'g_scale', '--count', '2'], { cwd: project, backend, tty: { stdout: true } });
    assert.equal(watched.code, 0, watched.stderr);
    const blockLines = 1 + valueLines([CS, SCALE], { meta: false }).length;
    assert.ok(watched.stdout.includes(`\x1b[${blockLines}F\x1b[J`), 'the second sample moves up over the first block');
    assert.match(watched.stdout, /第 2 次/);
    assert.match(watched.stdout, /^ {2}raw\s+= 123456$/m);
    const colour = await run(['fb', 'lcd', '--symbol', 'g_lcd', '--width', '2', '--height', '2', '--format', 'rgb565'], { cwd: project, backend, tty: { stdout: true } });
    assert.equal(colour.code, 0, colour.stderr);
    assert.match(colour.stdout, /\x1b\[38;2;255;0;0m\x1b\[48;2;0;0;255m▀/);
    const plain = await run(['fb', 'lcd', '--symbol', 'g_lcd', '--width', '2', '--height', '2', '--format', 'rgb565'], { cwd: project, backend, tty: { stdout: true }, env: { NO_COLOR: '1' } });
    assert.doesNotMatch(plain.stdout, /\x1b\[/, 'NO_COLOR falls back to braille');
});

test('watch polls readSymbols when another window owns the observation session, and rides out a busy probe', async t => {
    const { project } = tempProject(t);
    let reads = 0;
    const backend = observeBackend(project, {
        observeOpen: async () => { throw failure('observeBusy', '另一窗口正在实时观测这个开发板。'); },
        readSymbols: async args => {
            reads++;
            if (reads === 2) throw failure('deviceBusy', '下载器正在烧写。');
            return { bundle: 'a'.repeat(64), verified: reads === 1 ? true : null, values: [{ ...CS, expression: args.expressions[0], value: reads }] };
        },
        observeClose: async () => ({ state: 'closed' }),
    });
    const result = await run(['watch', 'g_cs', '--interval', '100', '--count', '3', '--json'], { cwd: project, backend });
    assert.equal(result.code, 0, result.stderr);
    assertNdjson(result);
    assert.deepEqual(result.json.filter(line => line.event === 'observe.data').map(line => line.data.values[0].value), [1, 3, 4]);
    assert.deepEqual(result.json.filter(line => line.event === 'observe.state').map(line => line.data.state), ['suspended', 'running']);
    assert.equal(result.last.result.polling, true);
    assert.equal(result.last.result.verified, true);
    assert.equal(backend.count('observeClose'), 0, "the other window's session is left alone");
    assert.deepEqual(backend.calls.filter(call => call.method === 'readSymbols').map(call => call.args.verify), [undefined, false, false, false]);
    const human = await run(['watch', 'g_cs', '--interval', '100', '--count', '1'], { cwd: project, backend: observeBackend(project, {
        observeOpen: async () => { throw failure('observeBusy', 'busy'); },
        readSymbols: async () => ({ bundle: 'b', verified: true, values: [CS] }),
    }) });
    assert.equal(human.code, 0, human.stderr);
    assert.match(human.stderr, /另一窗口正在观测这块开发板：改为每 100 ms 读取一次/);
    const fatal = await run(['watch', 'g_cs', '--interval', '100', '--json'], { cwd: project, backend: observeBackend(project, {
        observeOpen: async () => { throw failure('observeBusy', 'busy'); },
        readSymbols: (() => { let n = 0; return async () => { if (++n > 1) throw failure('staleBuild', '编译之后源码有修改。'); return { bundle: 'b', verified: true, values: [CS] }; }; })(),
    }) });
    assert.equal(fatal.code, 1);
    assert.equal(fatal.last.error.code, 'staleBuild');
});
