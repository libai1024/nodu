// SPDX-License-Identifier: MIT
// Real chain for the field-feedback commands: bundled CLI → NoduEmbeddedServer
// → temporary shared service → real nodu-embedded sidecar, with the development
// toolkit. Covers size, symbols, build --size, upgrade preview/apply, and
// (when the sidecar has them) components with the host test runner and
// non-halting reads through the test-only OpenOCD stand-in. No device is used.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const crypto = require('node:crypto');
const { execFile, spawn, spawnSync } = require('node:child_process');
const { createInterface } = require('node:readline');
const { sidecarBinary, frozenBinary } = require('./cli-harness.cjs');
const { decodePng } = require('../lib/node/cli/png');

const extension = path.resolve(__dirname, '..');
const desktop = path.resolve(extension, '..');
const platformDir = process.platform === 'win32' ? `win32-${process.arch}` : process.platform;
const toolkit = process.env.NODU_STM32_TOOLKIT_DEV || process.env.NODU_STM32_TOOLKIT || path.join(desktop, '.tools/stm32', platformDir);
const binary = sidecarBinary();
const bundle = path.join(extension, 'resources/cli/nodu-cli.cjs');
const exe = process.platform === 'win32' ? '.exe' : '';
const doublesTarget = path.join(desktop, 'native/target/test-doubles');
const v1BuildFile = path.join(desktop, 'native/crates/nodu-embedded/fixtures/nodu.c11.cmake');
const missing = !fs.existsSync(path.join(toolkit, 'toolkit.json')) ? `no toolkit at ${toolkit}`
    : !fs.existsSync(binary) ? `no sidecar at ${binary}` : !fs.existsSync(bundle) ? 'run node scripts/build-cli.cjs first' : false;

function exec(file, args, env, cwd, input) {
    return new Promise(resolve => {
        const child = execFile(process.execPath, [file, ...args], { env, cwd, maxBuffer: 64 * 1024 * 1024, timeout: 300_000 }, (error, stdout, stderr) => {
            resolve({ code: error ? (typeof error.code === 'number' ? error.code : -1) : 0, stdout, stderr });
        });
        child.stdin.end(input ?? '');
    });
}

function ndjson(result) {
    const lines = result.stdout.split('\n').filter(Boolean).map(line => JSON.parse(line));
    assert.ok(lines.length, `no stdout; stderr:\n${result.stderr}`);
    lines.slice(0, -1).forEach(line => assert.deepEqual(Object.keys(line).sort(), ['data', 'event']));
    return lines;
}

/** Frozen extension root (resources may change under other work), private sidecar copy, temporary homes. */
async function chain(t, options = {}) {
    const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-cli-ext-')));
    t.after(() => { try { fs.rmSync(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }); } catch (e) { if (process.platform !== 'win32' || e.code !== 'EPERM') throw e; } });
    const ext = path.join(root, 'ext');
    for (const dir of ['stm32', 'embedded-core', 'fonts']) {
        if (fs.existsSync(path.join(extension, 'resources', dir))) fs.cpSync(path.join(extension, 'resources', dir), path.join(ext, 'resources', dir), { recursive: true });
    }
    fs.mkdirSync(path.join(ext, 'resources/cli'), { recursive: true });
    fs.mkdirSync(path.join(ext, 'resources/bin'), { recursive: true });
    fs.copyFileSync(bundle, path.join(ext, 'resources/cli/nodu-cli.cjs'));
    fs.copyFileSync(path.join(extension, 'package.json'), path.join(ext, 'package.json'));
    const env = { ...process.env, NODU_DACIR_HOME: path.join(root, 'shared'), NODU_EMBEDDED_HOME: path.join(root, 'embedded'),
        NODU_EMBEDDED_BIN: frozenBinary(root, options.binary ?? binary), NODU_STM32_TOOLKIT: options.toolkit?.(root) ?? toolkit, ...options.env };
    const entry = path.join(ext, 'resources/cli/nodu-cli.cjs');
    const create = path.join(root, 'create.cjs');
    fs.writeFileSync(create, `const { NoduEmbeddedServer } = require(${JSON.stringify(path.join(extension, 'lib/node/nodu-embedded-server'))});
(async () => {
  const server = new NoduEmbeddedServer();
  server.extensionDir = () => ${JSON.stringify(ext)};
  const created = await server.call('createProject', { parent: process.argv[2], name: process.argv[3], board: 'chip-f103c8@1', template: 'empty', method: 'stlink' });
  const capabilities = await server.call('ping', {});
  process.stdout.write(JSON.stringify({ created, capabilities: capabilities.ok ? capabilities.result.capabilities ?? [] : [] }));
  await server.onStop();
})();`);
    const made = await exec(create, [root, options.name ?? 'cli_ext'], env, root);
    const outcome = JSON.parse(made.stdout || '{}');
    assert.equal(outcome.created?.ok, true, `${made.stdout}\n${made.stderr}`);
    const project = outcome.created.result.path;
    const cli = (args, cwd = project, input) => exec(entry, args, env, cwd, input);
    return { root, ext, env, entry, project, cli, capabilities: outcome.capabilities };
}

test('size, symbols and build --size read the real build of a new F103 project', { skip: missing, timeout: 300_000 }, async t => {
    const { project, cli } = await chain(t);
    const builtRun = await cli(["build", "--size", "--json"]);
    const built = ndjson(builtRun).at(-1).result;
    assert.ok(built, builtRun.stdout.slice(-2000) + builtRun.stderr.slice(-2000));
    assert.equal(built.ok, true, JSON.stringify(built.diagnostics ?? built));
    assert.ok(built.size, 'build --size attaches the size report');
    assert.ok(built.size.topSymbols.length > 0 && built.size.topSymbols.length <= 5);

    const sized = await cli(['size', '--top', '8', '--json']);
    assert.equal(sized.code, 0, sized.stderr);
    const report = ndjson(sized).at(-1).result;
    assert.equal(report.flash.used, built.capacity.FLASH.used, 'size report and build capacity agree');
    assert.equal(report.bundle, built.artifact.bundleSha256);
    assert.ok(report.sections.some(section => section.name === '.text'));
    assert.ok(report.topSymbols.length > 0 && report.topSymbols.length <= 8);
    assert.ok(report.topFiles.length > 0);
    const human = await cli(['size']);
    assert.equal(human.code, 0, human.stderr);
    assert.match(human.stdout, /^ {2}FLASH {2}\S+ KiB \/ 64 KiB/m);
    assert.match(human.stdout, /^段：$/m);
    assert.match(human.stdout, /^最大符号：$/m);
    assert.match(human.stdout, /^文件：$/m);

    const symbols = await cli(['symbols', 'uwTick', '--json']);
    if (symbols.code === 0) {
        const listed = ndjson(symbols).at(-1).result;
        assert.equal(listed.bundle, built.artifact.bundleSha256);
        const tick = listed.symbols.find(item => item.name === 'uwTick');
        assert.ok(tick, JSON.stringify(listed.symbols.slice(0, 5)));
        assert.ok(tick.address >= 0x20000000 && tick.address < 0x20005000, `uwTick lives in RAM: ${tick.address}`);
        const table = await cli(['symbols', 'uwTick']);
        assert.match(table.stdout, /^0x2000[0-9A-F]{4}\s+4\s+uwTick\s/m);
    } else {
        const error = ndjson(symbols).at(-1).error;
        assert.equal(error.code, 'badRequest', `listSymbols is either available or unknown to this sidecar: ${JSON.stringify(error)}`);
        t.diagnostic('this sidecar has no listSymbols yet; symbols checked only for the error contract');
    }
    assert.ok(fs.existsSync(path.join(project, 'nodu.json')));
});

test('upgrade previews an old project without writing, then applies and keeps the user-edited file', { skip: missing || (!fs.existsSync(v1BuildFile) && 'no v1 build-file fixture'), timeout: 300_000 }, async t => {
    const { project, cli } = await chain(t, { name: 'cli_upgrade' });
    const buildFile = path.join(project, 'cmake/nodu.cmake');
    fs.copyFileSync(v1BuildFile, buildFile);
    const presets = path.join(project, 'CMakePresets.json');
    const edited = fs.readFileSync(presets, 'utf8').replace(/\n$/, '') + '\n';
    fs.writeFileSync(presets, edited.replace('{', '{\n  "//": "user edit",'));
    const userPresets = fs.readFileSync(presets, 'utf8');

    const status = ndjson(await cli(['status', '--json'])).at(-1).result;
    assert.equal(status.buildFiles.version, 1, JSON.stringify(status.buildFiles));
    assert.equal(status.buildFiles.upgradable, true);
    assert.match((await cli(['status'])).stdout, /构建文件：版本 1，可升级到 2（nodu upgrade 预览）/);

    const previewRun = await cli(['upgrade', '--json']);
    assert.equal(previewRun.code, 0, previewRun.stderr);
    const preview = ndjson(previewRun).at(-1).result;
    assert.equal(preview.applied, false);
    assert.equal(preview.from, 1);
    assert.equal(preview.to, 2);
    const actions = Object.fromEntries(preview.files.map(file => [file.path, file]));
    assert.equal(actions['cmake/nodu.cmake'].action, 'replace', JSON.stringify(preview.files));
    assert.equal(actions['CMakePresets.json'].action, 'keepModified', JSON.stringify(preview.files));
    assert.ok(preview.notes.length > 0, 'the C99 note of this historical version is shown in the preview');
    assert.equal(fs.readFileSync(buildFile, 'utf8'), fs.readFileSync(v1BuildFile, 'utf8'), 'preview writes nothing');
    const human = await cli(['upgrade']);
    assert.match(human.stdout, /^升级构建文件预览：版本 1 → 2（未修改任何文件）$/m);
    assert.match(human.stdout, /^ {2}将替换\s+cmake\/nodu\.cmake$/m);
    assert.match(human.stdout, /^ {2}保留（已修改）\s+CMakePresets\.json；新版本将写到 \S+，请手动合并$/m);
    assert.match(human.stdout, /^说明：$/m);

    const applied = ndjson(await cli(['upgrade', '--apply', '--json'])).at(-1).result;
    assert.equal(applied.applied, true);
    assert.deepEqual(applied.notes, preview.notes, 'apply reports the same notes');
    assert.match(fs.readFileSync(buildFile, 'utf8'), /set\(NODU_BUILD_FILES 2\)/);
    assert.equal(fs.readFileSync(presets, 'utf8'), userPresets, 'the user-edited file is kept');
    const proposal = applied.files.find(file => file.path === 'CMakePresets.json').proposal;
    assert.ok(fs.existsSync(path.join(project, proposal)), proposal);
    const after = ndjson(await cli(['upgrade', '--json'])).at(-1).result;
    assert.equal(after.from, 2);
});

test('component add host-test and nodu test run the host tests with structured results', { skip: missing, timeout: 300_000 }, async t => {
    const { project, cli, capabilities } = await chain(t, { name: 'cli_host_test' });
    if (!capabilities.includes('components') || !capabilities.includes('test.host')) {
        t.skip(`sidecar lacks components/test.host (capabilities: ${capabilities.join(', ')})`);
        return;
    }
    const preview = ndjson(await cli(['component', 'add', 'host-test', '--json'])).at(-1).result;
    assert.equal(preview.applied, false);
    assert.ok(preview.files.some(file => file.path.startsWith('tests/')), JSON.stringify(preview.files));
    assert.ok(!fs.existsSync(path.join(project, 'tests')), 'preview writes nothing');
    const applied = await cli(['component', 'add', 'host-test', '--apply', '--json']);
    assert.equal(applied.code, 0, applied.stdout + applied.stderr);
    assert.ok(fs.existsSync(path.join(project, 'tests/CMakeLists.txt')));
    const listed = ndjson(await cli(['component', 'list', '--json'])).at(-1).result;
    assert.equal(listed.components.find(item => item.id === 'host-test').installed, true);
    const ran = await cli(['test', '--json']);
    const result = ndjson(ran).at(-1).result;
    if (result.unavailable?.code === 'noHostCompiler') { t.skip(`no host compiler: ${result.unavailable.message}`); return; }
    assert.equal(ran.code, 0, JSON.stringify(result));
    assert.equal(result.ok, true);
    assert.ok(result.total > 0 && result.passed === result.total);
    assert.ok(result.cases.every(item => typeof item.name === 'string' && item.ok === true));
    assert.ok(ndjson(ran).some(line => line.event === 'test.output'), 'test output is streamed as events');
    const human = await cli(['test']);
    assert.equal(human.code, 0, human.stderr);
    assert.match(human.stdout, /^✓ \S+/m);
    assert.match(human.stdout, /^主机测试：\d+ 个用例，\d+ 个通过，0 个失败/m);
    const filtered = ndjson(await cli(['test', '--filter', 'no_such_case_zz', '--json'])).at(-1).result;
    assert.equal(filtered.total, 0);
});

/**
 * The OpenOCD stand-in and a probe list exist only in sidecars built with the
 * `test-doubles` feature, in their own target directory (shared with the
 * observe-*.cjs tests); the shipped program has no switch for them.
 */
function prepareDoubles() {
    if (missing) return missing;
    if (process.platform === 'win32') return 'the stand-in toolkit uses POSIX symlinks';
    const cargo = [process.env.CARGO, path.join(os.homedir(), '.cargo/bin/cargo'), 'cargo'].find(c => c && (c === 'cargo' || fs.existsSync(c)));
    const built = spawnSync(cargo, ['build', '-p', 'nodu-embedded', '--features', 'test-doubles', '--bins'], { cwd: path.join(desktop, 'native'), env: { ...process.env, CARGO_TARGET_DIR: doublesTarget }, encoding: 'utf8', timeout: 900_000 });
    if (built.status !== 0) return `cargo build of the test-doubles sidecar failed: ${(built.stderr || built.error?.message || '').slice(-1500)}`;
    return false;
}

/** A toolkit tree linking the real one, with `openocd/bin/openocd` replaced by the stand-in and its digest in toolkit.json. */
function standInToolkit(root, stateDir) {
    const dir = path.join(root, 'toolkit');
    fs.mkdirSync(path.join(dir, 'openocd', 'bin'), { recursive: true });
    for (const name of fs.readdirSync(toolkit)) if (name !== 'openocd' && name !== 'toolkit.json') fs.symlinkSync(path.join(toolkit, name), path.join(dir, name));
    for (const name of fs.readdirSync(path.join(toolkit, 'openocd'))) if (name !== 'bin') fs.symlinkSync(path.join(toolkit, 'openocd', name), path.join(dir, 'openocd', name));
    const fake = path.join(dir, 'openocd', 'bin', 'openocd' + exe);
    fs.copyFileSync(path.join(doublesTarget, 'debug', 'nodu-fake-openocd' + exe), fake);
    fs.chmodSync(fake, 0o755);
    fs.writeFileSync(path.join(dir, 'openocd', 'bin', 'fake-openocd.json'), JSON.stringify({ dir: stateDir }));
    const manifest = JSON.parse(fs.readFileSync(path.join(toolkit, 'toolkit.json'), 'utf8'));
    Object.assign(manifest.files.find(file => file.path === `openocd/bin/openocd${exe}`), { size: fs.statSync(fake).size, sha256: crypto.createHash('sha256').update(fs.readFileSync(fake)).digest('hex') });
    fs.writeFileSync(path.join(dir, 'toolkit.json'), JSON.stringify(manifest, null, 2));
    return dir;
}

const MAIN = `#include "main.h"
#include "nodu_rtt.h"

typedef enum { MODE_IDLE = 0, MODE_RUN = 2 } demo_mode_t;
typedef struct { int32_t raw; float scale; demo_mode_t mode; struct { uint16_t k; int8_t b; } cal; char name[8]; } demo_t;

volatile demo_t g_demo = { -1234, 2.5f, MODE_RUN, { 513, -7 }, "nodu" };
volatile uint32_t g_counter = 7u;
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
        g_demo.raw += g_demo.cal.b;
        g_fb[g_counter % sizeof g_fb] ^= 1u;
        if (nodu_rtt_read(&c, 1u) == 1u) (void)nodu_rtt_write(&c, 1u);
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

const NON_HALTING = /^(read_memory 0x[0-9a-f]+ (8|16|32|64) \d+|write_memory 0x[0-9a-f]+ (8|16|32) \{[0-9a-fx ]+\}|rtt (setup 0x[0-9a-f]+ \d+ "SEGGER RTT"|start|stop|channels|polling_interval \d+|server (start \d+ \d+|stop \d+))|shutdown)$/;

/** `nodu mcp` over stdio; resolves responses by id. */
function mcp(t, entry, env, cwd, args) {
    const child = spawn(process.execPath, [entry, 'mcp', ...args], { cwd, env, stdio: ['pipe', 'pipe', 'pipe'] });
    const waiting = new Map();
    let stderr = '', sequence = 0;
    createInterface({ input: child.stdout }).on('line', line => { const message = JSON.parse(line); waiting.get(message.id)?.(message); waiting.delete(message.id); });
    child.stderr.on('data', data => { stderr += data; });
    const exited = new Promise(resolve => child.once('exit', resolve));
    t.after(() => { if (child.exitCode === null) child.kill(); });
    const request = (method, params) => new Promise((resolve, reject) => {
        const id = ++sequence;
        const timer = setTimeout(() => reject(new Error(`timeout waiting for ${method}; stderr:\n${stderr}`)), 120_000);
        waiting.set(id, message => { clearTimeout(timer); resolve(message); });
        child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id, method, params }) + '\n');
    });
    return { request, close: () => { child.stdin.end(); return exited; } };
}

test('read, watch, write, mem, fb, monitor --rtt and the MCP observation tools reach the OpenOCD stand-in without halting', { timeout: 900_000 }, async t => {
    const skip = prepareDoubles();
    if (skip) { t.skip(skip); return; }
    let stateDir;
    const probe = `usb:9-${crypto.randomInt(1000, 99999)}`;
    const { root, ext, env, entry, project, cli, capabilities } = await chain(t, {
        name: 'cli_observe', binary: path.join(doublesTarget, 'debug', 'nodu-embedded' + exe),
        toolkit: dir => { stateDir = path.join(dir, 'fake-state'); fs.mkdirSync(stateDir); return standInToolkit(dir, stateDir); },
        env: { NODU_TEST_PROBES: JSON.stringify([{ id: probe, location: probe.slice(4), vid: 0x0483, pid: 0x3748, model: 'ST-LINK/V2', serial: 'FAKE0001', product: 'ST-LINK', driver: 'ok' }]) },
    });
    for (const capability of ['observe.memory', 'observe.session', 'observe.rtt', 'components']) assert.ok(capabilities.includes(capability), capability);
    const added = await cli(['component', 'add', 'rtt', '--apply', '--json']);
    assert.equal(added.code, 0, added.stdout + added.stderr);
    fs.writeFileSync(path.join(project, 'Core/Src/main.c'), MAIN);
    const built = ndjson(await cli(['build', '--json'])).at(-1).result;
    assert.equal(built.ok, true, JSON.stringify(built.diagnostics ?? built));
    fs.writeFileSync(path.join(stateDir, 'elf'), path.join(project, '.nodu/artifacts', built.artifact.bundleSha256, 'firmware.elf'));

    const readRun = await cli(['read', 'g_demo', 'g_counter', '--json']);
    assert.equal(readRun.code, 0, readRun.stdout + readRun.stderr);
    const read = ndjson(readRun).at(-1).result;
    assert.equal(read.verified, true, 'the stand-in Flash holds the current build');
    const demo = read.values.find(row => row.expression === 'g_demo').value;
    assert.equal(demo.raw, -1234);
    assert.deepEqual(demo.mode, { enum: 'MODE_RUN', value: 2 });
    assert.deepEqual(demo.cal, { k: 513, b: -7 });
    const human = await cli(['read', 'g_demo']);
    assert.equal(human.code, 0, human.stderr);
    assert.match(human.stdout, /^g_demo {4}\S/m);
    assert.match(human.stdout, /^ {2}raw\s+= -1234$/m);
    assert.match(human.stdout, /^ {2}scale\s+= 2\.5$/m);
    assert.match(human.stdout, /^ {2}mode\s+= MODE_RUN \(2\)$/m);
    assert.match(human.stdout, /^ {2}cal\n {4}k = 513\n {4}b = -7$/m);
    assert.doesNotMatch(human.stdout, /警告/);

    const symbols = ndjson(await cli(['symbols', 'g_counter', '--json'])).at(-1).result;
    const counter = symbols.symbols.find(item => item.name === 'g_counter');
    const memRun = await cli(['mem', `0x${counter.address.toString(16)}`, '4']);
    assert.equal(memRun.code, 0, memRun.stderr);
    assert.match(memRun.stdout, new RegExp(`^0x${counter.address.toString(16).toUpperCase().padStart(8, '0')}  07 00 00 00 `, 'm'));
    const written = ndjson(await cli(['write', 'g_counter', '42', '--json'])).at(-1).result;
    assert.deepEqual([written.previous, written.written], [7, 42], 'written is read back in the same session (each stand-in process starts from the ELF image)');
    assert.match((await cli(['write', 'g_demo.mode', 'MODE_IDLE'])).stdout, /^g_demo\.mode：MODE_RUN \(2\) → MODE_IDLE \(0\)/m);

    const watched = await cli(['watch', 'uwTick', '--interval', '100', '--count', '3', '--json']);
    assert.equal(watched.code, 0, watched.stdout + watched.stderr);
    const samples = ndjson(watched).filter(line => line.event === 'observe.data').map(line => line.data.values[0].value);
    assert.equal(samples.length, 3);
    assert.ok(samples[2] > samples[0], `uwTick advances while the core runs: ${samples}`);

    const fbRun = await cli(['fb', '--symbol', 'g_fb', '--width', '128', '--height', '64', '--format', 'ssd1306', '-o', 'build/frame.png', '--scale', '2', '--json']);
    assert.equal(fbRun.code, 0, fbRun.stdout + fbRun.stderr);
    assert.doesNotMatch(fbRun.stderr, /当作源码修改/, 'build/ is not a build input');
    const image = decodePng(fs.readFileSync(path.join(project, 'build/frame.png')));
    assert.deepEqual([image.width, image.height], [256, 128]);
    for (let y = 0; y < 16; y++) assert.equal(image.rgb[(y * 256) * 3], 255, `column 0 of page 0 is lit at y=${y}`);
    assert.equal(image.rgb[(3 * 2 * 256 + 2) * 3], 0, 'byte 0x81 leaves the middle of column 1 dark');
    const preview = await cli(['fb', '--symbol', 'g_fb', '--width', '128', '--height', '64', '--format', 'ssd1306']);
    assert.equal(preview.code, 0, preview.stdout + preview.stderr);
    assert.equal(preview.stdout.split('\n').filter(line => /^[\u2800-\u28ff]+$/.test(line)).length, 16, `braille preview of 64 rows:\n${preview.stdout}`);

    const monitored = await cli(['monitor', '--rtt', '--duration', '4000', '--json'], project, '设定 1\n');
    assert.equal(monitored.code, 0, monitored.stdout + monitored.stderr);
    const rttText = ndjson(monitored).filter(line => line.event === 'monitor.data').map(line => line.data.text).join('');
    assert.match(rttText, /echo:设定 1/);
    assert.ok(ndjson(monitored).filter(line => line.event === 'monitor.data').every(line => line.data.port === 'rtt:0'));

    const server = mcp(t, entry, env, root, ['--project', project]);
    await server.request('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'e2e', version: '1' } });
    const frame = (await server.request('tools/call', { name: 'nodu_framebuffer', arguments: { symbol: 'g_fb', width: 128, height: 64, format: 'ssd1306' } })).result;
    assert.equal(frame.isError, false, JSON.stringify(frame.content[0]));
    assert.equal(frame.content[1].type, 'image');
    assert.equal(decodePng(Buffer.from(frame.content[1].data, 'base64')).width, 512);
    const values = (await server.request('tools/call', { name: 'nodu_read_symbols', arguments: { expressions: ['g_demo.raw'] } })).result;
    assert.equal(values.isError, false, JSON.stringify(values.content[0]));
    assert.equal(values.structuredContent.untrusted, true);
    assert.equal(values.structuredContent.values[0].value, -1234);
    assert.equal(await server.close(), 0);

    const holderScript = path.join(root, 'holder.cjs');
    fs.writeFileSync(holderScript, `const { NoduEmbeddedServer } = require(${JSON.stringify(path.join(extension, 'lib/node/nodu-embedded-server'))});
(async () => {
  const server = new NoduEmbeddedServer();
  server.extensionDir = () => ${JSON.stringify(ext)};
  const opened = await server.call('observeOpen', { path: process.argv[2], expressions: ['uwTick'], framebuffers: [], intervalMs: 200 });
  process.stdout.write(JSON.stringify(opened) + '\\n');
  process.stdin.on('data', () => undefined);
  process.stdin.on('end', async () => { if (opened.ok) await server.call('observeClose', { session: opened.result.session }); await server.onStop(); process.exit(0); });
})();`);
    const holder = spawn(process.execPath, [holderScript, project], { env, cwd: root, stdio: ['pipe', 'pipe', 'inherit'] });
    t.after(() => { if (holder.exitCode === null) holder.kill(); });
    const held = JSON.parse(await new Promise(resolve => createInterface({ input: holder.stdout }).once('line', resolve)));
    assert.equal(held.ok, true, JSON.stringify(held));
    const polled = await cli(['watch', 'g_counter', '--interval', '100', '--count', '2', '--json']);
    assert.equal(polled.code, 0, polled.stdout + polled.stderr);
    const polledLines = ndjson(polled);
    assert.equal(polledLines.at(-1).result.polling, true, 'another client owns the session, so the CLI polls instead of changing it');
    assert.deepEqual(polledLines.filter(line => line.event === 'observe.data').map(line => line.data.values[0].value), [7, 7]);
    holder.stdin.end();
    assert.equal(await new Promise(resolve => holder.once('exit', resolve)), 0);

    const log = fs.readFileSync(path.join(stateDir, 'openocd.log'), 'utf8').split('\n').filter(Boolean);
    const commands = log.filter(line => line.startsWith('CMD ')).map(line => line.slice(4));
    assert.ok(commands.some(command => command.startsWith('read_memory')), log.slice(-10).join('\n'));
    const rejected = commands.filter(command => !NON_HALTING.test(command));
    assert.deepEqual(rejected, [], 'only non-halting memory access, RTT and shutdown reach OpenOCD');
});
