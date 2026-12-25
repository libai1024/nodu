// SPDX-License-Identifier: MIT
// Shared helpers for observe-*.cjs and components-*.cjs (no tests here): the real Theia
// backend class, a temporary shared service and the sidecar built with the `test-doubles`
// feature. Hardware is replaced without any switch in the shipped program:
// - OpenOCD: a temporary toolkit whose `openocd/bin/openocd` is `nodu-fake-openocd`
//   (its `toolkit.json` lists the fake's digest), passed as the toolkit root;
// - the ST-LINK list: NODU_TEST_PROBES, read only by sidecars built with `test-doubles`.
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const crypto = require('node:crypto');
const { spawnSync } = require('node:child_process');

const extension = path.resolve(__dirname, '..');
const desktop = path.resolve(extension, '..');
const native = path.join(desktop, 'native');
const platformDir = process.platform === 'win32' ? `win32-${process.arch}` : process.platform;
const toolkit = process.env.NODU_STM32_TOOLKIT_DEV || path.join(desktop, '.tools/stm32', platformDir);
const exe = process.platform === 'win32' ? '.exe' : '';
const targetDir = path.join(native, 'target', 'test-doubles');
const bins = path.join(targetDir, 'debug');

/** Build (or reuse) the test-doubles sidecar; returns a skip reason or false. */
function prepare() {
    if (!fs.existsSync(path.join(toolkit, 'toolkit.json'))) return `no toolkit at ${toolkit}`;
    const cargo = [process.env.CARGO, path.join(os.homedir(), '.cargo/bin/cargo' + exe), 'cargo'].find(c => c && (c === 'cargo' || fs.existsSync(c)));
    const built = spawnSync(cargo, ['build', '-p', 'nodu-embedded', '--features', 'test-doubles', '--bins'], { cwd: native, env: { ...process.env, CARGO_TARGET_DIR: targetDir }, encoding: 'utf8', timeout: 900_000 });
    if (built.status !== 0) return `cargo build of the test-doubles sidecar failed: ${(built.stderr || built.error?.message || '').slice(-2000)}`;
    return false;
}

const sha256 = file => crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');

/** A toolkit tree that links the real one, with the fake OpenOCD in place. */
function fakeToolkit(root, fakeDir) {
    const dir = path.join(root, 'toolkit');
    fs.mkdirSync(path.join(dir, 'openocd', 'bin'), { recursive: true });
    for (const name of fs.readdirSync(toolkit)) {
        if (name === 'openocd' || name === 'toolkit.json') continue;
        fs.symlinkSync(path.join(toolkit, name), path.join(dir, name));
    }
    for (const name of fs.readdirSync(path.join(toolkit, 'openocd'))) {
        if (name !== 'bin') fs.symlinkSync(path.join(toolkit, 'openocd', name), path.join(dir, 'openocd', name));
    }
    const fake = path.join(dir, 'openocd', 'bin', 'openocd' + exe);
    fs.copyFileSync(path.join(bins, 'nodu-fake-openocd' + exe), fake);
    fs.chmodSync(fake, 0o755);
    fs.writeFileSync(path.join(dir, 'openocd', 'bin', 'fake-openocd.json'), JSON.stringify({ dir: fakeDir }));
    const manifest = JSON.parse(fs.readFileSync(path.join(toolkit, 'toolkit.json'), 'utf8'));
    const entry = manifest.files.find(f => f.path === `openocd/bin/openocd${exe}`);
    Object.assign(entry, { size: fs.statSync(fake).size, sha256: sha256(fake) });
    fs.writeFileSync(path.join(dir, 'toolkit.json'), JSON.stringify(manifest, null, 2));
    return dir;
}

/** Frozen extension root: other work may edit resources/stm32 while the service runs. */
function frozenExtension(root) {
    const ext = path.join(root, 'ext');
    for (const name of ['stm32', 'embedded-core', 'fonts']) fs.cpSync(path.join(extension, 'resources', name), path.join(ext, 'resources', name), { recursive: true });
    fs.mkdirSync(path.join(ext, 'resources/bin'), { recursive: true });
    fs.copyFileSync(path.join(extension, 'package.json'), path.join(ext, 'package.json'));
    return ext;
}

/**
 * Start a backend on a temporary shared service. `env` keys are set for the duration
 * (they reach the transport, the service and the sidecar). Returns helpers.
 */
async function start(t, options = {}) {
    const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-observe-')));
    const fakeDir = path.join(root, 'fake');
    fs.mkdirSync(fakeDir);
    const ext = frozenExtension(root);
    const probe = `usb:9-${crypto.randomInt(1000, 99999)}`;
    const env = {
        NODU_DACIR_HOME: path.join(root, 'shared'), NODU_EMBEDDED_HOME: path.join(root, 'embedded'),
        NODU_EMBEDDED_BIN: path.join(bins, 'nodu-embedded' + exe), NODU_STM32_TOOLKIT: fakeToolkit(root, fakeDir),
        NODU_TEST_PROBES: JSON.stringify([{ id: probe, location: probe.slice(4), vid: 0x0483, pid: 0x3748, model: 'ST-LINK/V2', serial: 'FAKE0001', product: 'ST-LINK', driver: 'ok' }]),
    };
    const previous = Object.fromEntries(Object.keys(env).map(key => [key, process.env[key]]));
    Object.assign(process.env, env);
    const { NoduEmbeddedServer } = require('../lib/node/nodu-embedded-server');
    const server = new NoduEmbeddedServer();
    server.extensionDir = () => ext;
    const events = [];
    server.addClient({ onEvent: (event, data) => { events.push({ event, data }); } });
    t.after(async () => {
        await server.onStop();
        for (const [key, value] of Object.entries(previous)) { if (value === undefined) delete process.env[key]; else process.env[key] = value; }
        if (!options.keep) fs.rmSync(root, { recursive: true, force: true });
    });
    const call = async (method, args = {}) => {
        const outcome = await server.call(method, args);
        if (!outcome.ok) throw Object.assign(new Error(`${method}: ${outcome.error.message}`), outcome.error);
        return outcome.result;
    };
    const waitFor = async (what, test, timeout = 20_000) => {
        const deadline = Date.now() + timeout;
        for (;;) {
            const found = events.find(test);
            if (found) return found;
            if (Date.now() > deadline) throw new Error(`timed out waiting for ${what}; last events: ${JSON.stringify(events.slice(-8)).slice(0, 4000)}`);
            await new Promise(resolve => setTimeout(resolve, 20));
        }
    };
    /** Lines the fake OpenOCD wrote: `START <args>` per process, `CMD <command>` per Tcl command. */
    const openocdLog = () => (fs.existsSync(path.join(fakeDir, 'openocd.log')) ? fs.readFileSync(path.join(fakeDir, 'openocd.log'), 'utf8') : '').split('\n').filter(Boolean);
    /** Another desktop client (a second window) on the same shared service. */
    const peer = t2 => {
        const other = new NoduEmbeddedServer();
        other.extensionDir = () => ext;
        const seen = [];
        other.addClient({ onEvent: (event, data) => { seen.push({ event, data }); } });
        t2.after(() => other.onStop());
        return { server: other, events: seen, call: async (method, args = {}) => {
            const outcome = await other.call(method, args);
            if (!outcome.ok) throw Object.assign(new Error(`${method}: ${outcome.error.message}`), outcome.error);
            return outcome.result;
        } };
    };
    const createProject = async (name, template = 'empty', board = 'chip-f103c8@1') => call('createProject', { parent: root, name, board, template, method: 'stlink' });
    return { root, ext, fakeDir, probe, server, events, call, waitFor, openocdLog, createProject, peer };
}

module.exports = { prepare, start, toolkit, extension, desktop };
