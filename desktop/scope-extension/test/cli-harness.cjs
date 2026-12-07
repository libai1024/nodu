// SPDX-License-Identifier: MIT
// Shared helpers for the cli-*.cjs tests: an in-process runner with captured
// streams and a scriptable fake backend. Contains no tests itself.
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { PassThrough } = require('node:stream');
const { runCli } = require('../lib/node/cli/main');

function sink() {
    const chunks = [];
    return { write(text) { chunks.push(String(text)); return true; }, get text() { return chunks.join(''); } };
}

/** Records calls; `handlers[method](args, { signal, backend })` returns a result or throws `{ code, message }`. */
class FakeBackend {
    constructor(handlers = {}) {
        this.handlers = handlers;
        this.calls = [];
        this.clients = new Set();
        this.log = [];
        this.disposed = false;
    }
    async call(method, args, signal) {
        this.calls.push({ method, args, signal });
        this.log.push(`call:${method}`);
        const handler = this.handlers[method];
        if (!handler) return { ok: false, error: { code: 'badRequest', message: `fake: no handler for ${method}` } };
        try {
            const result = await handler(args, { signal, backend: this });
            this.log.push(`done:${method}`);
            return { ok: true, result };
        } catch (error) {
            this.log.push(`fail:${method}`);
            return { ok: false, error: { code: error.code || 'service', message: error.message, detail: error.detail } };
        }
    }
    addClient(client) { this.clients.add(client); return () => this.clients.delete(client); }
    emit(event, data) { for (const client of [...this.clients]) client.onEvent(event, data); }
    async dispose() { this.disposed = true; this.log.push('dispose'); }
    describe() { return this.info; }
    count(method) { return this.calls.filter(call => call.method === method).length; }
    last(method) { return this.calls.filter(call => call.method === method).at(-1); }
}

function failure(code, message, detail) { return Object.assign(new Error(message), { code, detail }); }

function tempProject(t, manifest = {}) {
    const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-cli-test-')));
    t.after(() => fs.rmSync(root, { recursive: true, force: true }));
    const project = path.join(root, 'demo');
    fs.mkdirSync(path.join(project, 'Core'), { recursive: true });
    fs.writeFileSync(path.join(project, 'nodu.json'), JSON.stringify({ schema: 1, kind: 'stm32-hal', name: 'demo', target: { mcu: 'STM32F103C8Tx', board: 'chip-f103c8@1' }, ...manifest }));
    return { root, project };
}

function projectStatus(project, overrides = {}) {
    return {
        path: project, name: 'demo', trusted: true, preset: 'debug', flashMethod: 'stlink', buildStale: false,
        manifest: { target: { mcu: 'STM32F103C8Tx', board: 'chip-f103c8@1' } },
        chip: { id: 'STM32F103C8Tx', name: 'STM32F103C8T6' }, board: { id: 'chip-f103c8', name: 'STM32F103C8T6' },
        currentBuild: { bundle: 'a'.repeat(64), binaryBytes: 2048, capacity: { FLASH: { used: 2048, size: 65536, percent: 3.1 } } },
        toolkit: { ok: true, version: 'test' }, ...overrides,
    };
}

function buildResult(overrides = {}) {
    return {
        ok: true, buildId: 'b-test', stale: false, diagnostics: [], errors: 0, warnings: 0, ms: 1234,
        capacity: { FLASH: { used: 12288, size: 65536, percent: 18.75 }, RAM: { used: 2048, size: 20480, percent: 10 } },
        artifact: { bundleSha256: 'b'.repeat(64), binaryBytes: 12288, erase: { label: '0x08000000–0x08002FFF' } }, ...overrides,
    };
}

function flashResult(overrides = {}) {
    return {
        ok: true, runId: 'r-test', method: 'stlink', backup: null, erase: { label: '页 0–11（12 KiB）' }, bytes: 12288,
        readbackSha256: 'c'.repeat(64), running: true, needsBootRestore: false, ms: 3456,
        identity: { method: 'stlink', deviceId: 0x410, deviceIdHex: '0x410', flashKiB: 64, uid: '0123456789ABCDEF01234567', readProtected: false, deviceName: 'STM32F10x 中容量', probe: 'TESTPROBE' },
        ...overrides,
    };
}

/**
 * Runs the CLI in-process. `options.onStart(harness)` runs before the command;
 * `harness.interrupt()` simulates Ctrl-C.
 */
async function run(argv, options = {}) {
    const stdout = sink(), stderr = sink();
    const backend = options.backend ?? new FakeBackend();
    const handlers = new Set();
    let created = 0, forced;
    const stdin = options.stdin ?? new PassThrough();
    const harness = {
        backend, stdin,
        interrupt() { for (const handler of [...handlers]) handler(); },
    };
    const io = {
        argv, stdout, stderr, stdin, env: options.env ?? {}, cwd: options.cwd ?? os.tmpdir(),
        tty: { stdin: false, stdout: false, stderr: false, ...options.tty },
        interrupts(handler) { handlers.add(handler); return () => handlers.delete(handler); },
        forceExit(code) { forced = code; },
        backendFactory: () => { created++; return backend; },
        prompt: options.prompt,
    };
    options.onStart?.(harness);
    const pending = runCli(io);
    if (!options.stdin && !options.keepStdin) stdin.end();
    const code = await pending;
    const lines = stdout.text.split('\n').filter(Boolean);
    let parsed;
    try { parsed = lines.map(line => JSON.parse(line)); } catch { parsed = undefined; }
    return { code, stdout: stdout.text, stderr: stderr.text, lines, json: parsed, last: parsed?.at(-1), backend, created, forced };
}

/**
 * 1-bit grayscale PNG as nodu-probe writes it, with a different row filter
 * per row (none, sub, up, average, paeth) to exercise the decoder.
 */
function monoPng(width, height, lit) {
    const zlib = require('node:zlib');
    const stride = Math.ceil(width / 8);
    const rows = [];
    for (let y = 0; y < height; y++) {
        const row = Buffer.alloc(stride);
        for (let x = 0; x < width; x++) if (lit(x, y)) row[x >> 3] |= 0x80 >> (x & 7);
        rows.push(row);
    }
    const paeth = (a, b, c) => { const p = a + b - c, pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c); return pa <= pb && pa <= pc ? a : pb <= pc ? b : c; };
    const raw = [];
    rows.forEach((row, y) => {
        const filter = y % 5, above = y ? rows[y - 1] : Buffer.alloc(stride), out = Buffer.alloc(stride);
        for (let x = 0; x < stride; x++) {
            const left = x ? row[x - 1] : 0, up = above[x], corner = x ? above[x - 1] : 0;
            const predictor = [0, left, up, (left + up) >> 1, paeth(left, up, corner)][filter];
            out[x] = (row[x] - predictor) & 0xff;
        }
        raw.push(Buffer.from([filter]), out);
    });
    const chunk = (type, body) => {
        const head = Buffer.alloc(8); head.writeUInt32BE(body.length); head.write(type, 4, 'latin1');
        const crc = Buffer.alloc(4); crc.writeUInt32BE(zlib.crc32(Buffer.concat([head.subarray(4), body])));
        return Buffer.concat([head, body, crc]);
    };
    const header = Buffer.alloc(13); header.writeUInt32BE(width, 0); header.writeUInt32BE(height, 4); header[8] = 1; header[9] = 0;
    return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), chunk('IHDR', header), chunk('IDAT', zlib.deflateSync(Buffer.concat(raw))), chunk('IEND', Buffer.alloc(0))]);
}

/**
 * Sidecar for real-chain tests: `NODU_EMBEDDED_BIN`, else the newer of the
 * development build (`native/target/debug`) and the staged binary. The staged
 * one lags behind the source between `npm run build:native` runs.
 */
function sidecarBinary() {
    if (process.env.NODU_EMBEDDED_BIN) return process.env.NODU_EMBEDDED_BIN;
    const exe = process.platform === 'win32' ? 'nodu-embedded.exe' : 'nodu-embedded';
    const candidates = [path.join(__dirname, '../../native/target/debug', exe), path.join(__dirname, '../resources/bin', `${process.platform}-${process.arch}`, exe)];
    const present = candidates.filter(file => fs.existsSync(file));
    present.sort((a, b) => fs.statSync(b).mtimeMs - fs.statSync(a).mtimeMs);
    return present[0] ?? candidates[1];
}

/** A private copy, so a concurrent `cargo build` cannot swap the binary mid-test. */
function frozenBinary(root, binary = sidecarBinary()) {
    const copy = path.join(root, 'sidecar', path.basename(binary));
    fs.mkdirSync(path.dirname(copy), { recursive: true });
    fs.copyFileSync(binary, copy);
    fs.chmodSync(copy, 0o755);
    return copy;
}

module.exports = { FakeBackend, failure, tempProject, projectStatus, buildResult, flashResult, run, sink, monoPng, sidecarBinary, frozenBinary };
