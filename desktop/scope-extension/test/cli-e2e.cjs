// SPDX-License-Identifier: MIT
// Real chain: temporary shared service, real nodu-embedded sidecar and the
// development toolkit. `nodu build --json` builds a freshly created F103
// project through the same Keil gate as the desktop. No device is accessed.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { execFile } = require('node:child_process');

const extension = path.resolve(__dirname, '..');
const desktop = path.resolve(extension, '..');
const platformDir = process.platform === 'win32' ? `win32-${process.arch}` : process.platform;
const toolkit = process.env.NODU_STM32_TOOLKIT_DEV || process.env.NODU_STM32_TOOLKIT || path.join(desktop, '.tools/stm32', platformDir);
const { sidecarBinary, frozenBinary } = require('./cli-harness.cjs');
const binary = sidecarBinary();
const bundle = path.join(extension, 'resources/cli/nodu-cli.cjs');
const entry = fs.existsSync(bundle) ? bundle : path.join(extension, 'lib/node/cli/main.js');
const missing = !fs.existsSync(path.join(toolkit, 'toolkit.json')) ? `no toolkit at ${toolkit}` : !fs.existsSync(binary) ? `no sidecar at ${binary}` : false;

function run(file, args, env, cwd) {
    return new Promise(resolve => {
        execFile(process.execPath, [file, ...args], { env, cwd, maxBuffer: 64 * 1024 * 1024, timeout: 300_000 }, (error, stdout, stderr) => {
            resolve({ code: error ? (typeof error.code === 'number' ? error.code : -1) : 0, stdout, stderr });
        });
    });
}

function ndjson(result) {
    const lines = result.stdout.split('\n').filter(Boolean).map(line => JSON.parse(line));
    assert.ok(lines.length, `no stdout; stderr:\n${result.stderr}`);
    lines.slice(0, -1).forEach(line => assert.deepEqual(Object.keys(line).sort(), ['data', 'event']));
    return lines;
}

/**
 * Other work may edit resources/stm32 while this runs; the shared service
 * rejects a changed resource tree. The bundled CLI therefore runs from a
 * frozen copy of the extension root, which also exercises a relocated layout.
 */
function frozenExtension(root) {
    const ext = path.join(root, 'ext');
    fs.cpSync(path.join(extension, 'resources/stm32'), path.join(ext, 'resources/stm32'), { recursive: true });
    fs.cpSync(path.join(extension, 'resources/embedded-core'), path.join(ext, 'resources/embedded-core'), { recursive: true });
    fs.mkdirSync(path.join(ext, 'resources/bin'), { recursive: true });
    fs.mkdirSync(path.join(ext, 'resources/cli'), { recursive: true });
    fs.copyFileSync(bundle, path.join(ext, 'resources/cli/nodu-cli.cjs'));
    fs.copyFileSync(path.join(extension, 'package.json'), path.join(ext, 'package.json'));
    return { ext, entry: path.join(ext, 'resources/cli/nodu-cli.cjs') };
}

test('nodu build --json builds a new F103 project through the shared service and real sidecar', { skip: missing, timeout: 300_000 }, async t => {
    const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-cli-e2e-')));
    t.after(() => { try { fs.rmSync(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }); } catch (e) { if (process.platform !== 'win32' || e.code !== 'EPERM') throw e; } });
    const frozen = fs.existsSync(bundle) ? frozenExtension(root) : { ext: extension, entry };
    const env = { ...process.env, NODU_DACIR_HOME: path.join(root, 'shared'), NODU_EMBEDDED_HOME: path.join(root, 'embedded'), NODU_EMBEDDED_BIN: frozenBinary(root, binary), NODU_STM32_TOOLKIT: toolkit };
    const create = path.join(root, 'create.cjs');
    fs.writeFileSync(create, `const { NoduEmbeddedServer } = require(${JSON.stringify(path.join(extension, 'lib/node/nodu-embedded-server'))});
(async () => {
  const server = new NoduEmbeddedServer();
  server.extensionDir = () => ${JSON.stringify(frozen.ext)};
  const created = await server.call('createProject', { parent: process.argv[2], name: 'cli_e2e', board: 'chip-f103c8@1', template: 'empty', method: 'stlink' });
  process.stdout.write(JSON.stringify(created));
  await server.onStop();
})();`);
    const created = await run(create, [root], env, root);
    const outcome = JSON.parse(created.stdout || '{}');
    assert.equal(outcome.ok, true, `${created.stdout}\n${created.stderr}`);
    const project = outcome.result.path;

    const built = await run(frozen.entry, ['build', '--json'], env, path.join(project, 'Core'));
    const lines = ndjson(built);
    const last = lines.at(-1);
    assert.ok(last.result, JSON.stringify(last));
    assert.equal(last.result.ok, true, JSON.stringify(last.result.diagnostics ?? last));
    assert.equal(built.code, 0);
    assert.ok(last.result.capacity?.FLASH?.used > 0);
    assert.ok(lines.some(line => line.event === 'build.started' && line.data.path === project));
    assert.ok(lines.some(line => line.event === 'keil.validation'), 'the Keil gate ran');

    const status = await run(frozen.entry, ['status', '--json', '--project', project], env, root);
    const state = ndjson(status).at(-1).result;
    assert.equal(status.code, 0, status.stdout);
    assert.equal(state.trusted, true, JSON.stringify(state));
    assert.equal(state.buildStale, false);
    assert.equal(state.currentBuild.bundle, last.result.artifact.bundleSha256);

    const human = await run(frozen.entry, ['build', '--project', project], env, root);
    assert.equal(human.code, 0, human.stderr);
    assert.match(human.stdout, /编译成功：0 个错误/);
    assert.match(human.stdout, /FLASH\s+\S+ KiB \/ 64 KiB/);
});

test('the bundled CLI runs with plain node from resources/cli', { skip: fs.existsSync(bundle) ? false : 'run node scripts/build-cli.cjs first' }, async () => {
    const result = await run(bundle, ['version', '--json'], { ...process.env }, os.tmpdir());
    assert.equal(result.code, 0, result.stderr);
    const last = ndjson(result).at(-1);
    assert.equal(last.result.name, 'nodu');
    assert.equal(last.result.extension, extension);
    const help = await run(bundle, ['--help'], { ...process.env }, os.tmpdir());
    assert.match(help.stdout, /nodu mcp|mcp/);
});

test('the POSIX launcher resolves symlinks and runs the bundle with the enclosing app in Node mode', { skip: process.platform === 'win32' ? 'POSIX launcher' : !fs.existsSync(bundle) && 'run node scripts/build-cli.cjs first' }, async t => {
    const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-cli-launcher-')));
    t.after(() => fs.rmSync(root, { recursive: true, force: true }));
    const contents = path.join(root, 'Nodu.app/Contents');
    const cliDir = path.join(contents, 'Resources/app/node_modules/@scope/studio-extension/resources/cli');
    fs.mkdirSync(cliDir, { recursive: true });
    fs.mkdirSync(path.join(contents, 'MacOS'));
    fs.copyFileSync(path.join(extension, 'resources/cli/nodu'), path.join(cliDir, 'nodu'));
    fs.chmodSync(path.join(cliDir, 'nodu'), 0o755);
    fs.copyFileSync(bundle, path.join(cliDir, 'nodu-cli.cjs'));
    fs.writeFileSync(path.join(cliDir, '..', '..', 'package.json'), JSON.stringify({ name: '@scope/studio-extension', version: '9.8.7' }));
    fs.writeFileSync(path.join(contents, 'Resources/app/package.json'), JSON.stringify({ name: 'nodu-ide', productName: '见微 Nodu', version: '9.8.7' }));
    const marker = path.join(root, 'runtime.log');
    fs.writeFileSync(path.join(contents, 'MacOS/Nodu'), `#!/bin/sh\necho "$ELECTRON_RUN_AS_NODE $1" > '${marker}'\nexec '${process.execPath}' "$@"\n`, { mode: 0o755 });
    const bin = path.join(root, 'bin');
    fs.mkdirSync(bin);
    fs.symlinkSync(path.join(cliDir, 'nodu'), path.join(bin, 'nodu'));
    const env = { ...process.env };
    delete env.NODU_CLI_RUNTIME;
    const result = await new Promise(resolve => execFile(path.join(bin, 'nodu'), ['version', '--json'], { env, cwd: root }, (error, stdout, stderr) => resolve({ error, stdout, stderr })));
    assert.equal(result.error, null, result.stderr);
    const last = JSON.parse(result.stdout.trim().split('\n').at(-1));
    assert.equal(last.result.version, '9.8.7');
    assert.deepEqual(last.result.app, { name: '见微 Nodu', version: '9.8.7' });
    assert.equal(fs.readFileSync(marker, 'utf8').trim(), `1 ${path.join(cliDir, 'nodu-cli.cjs')}`);
});
