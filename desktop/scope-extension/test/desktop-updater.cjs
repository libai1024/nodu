// SPDX-License-Identifier: MIT
'use strict';

require('reflect-metadata');
const { test } = require('node:test');
const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const fsp = require('node:fs/promises');
const http = require('node:http');
const net = require('node:net');
const { createRequire } = require('node:module');
const os = require('node:os');
const path = require('node:path');
const { createInterface } = require('node:readline');
const vm = require('node:vm');

const {
    NoduElectronUpdater,
    COORDINATOR_BUSY_MESSAGE,
    READONLY_INSTALL_MESSAGE,
    coordinatorEndpointForHome,
} = require('../lib/electron-main/nodu-electron-updater');
const { supportsUpdaterSubcommandFlag } = require('../lib/node/cli/updater-runner');
const { classifyPayloadLayer } = require('../../scripts/build-update-release.cjs');

const HOST_PLATFORM = `${process.platform}-${process.arch}`;
const UPDATER_EXE = process.platform === 'win32' ? 'nodu-updater.exe' : 'nodu-updater';
const STAGED_UPDATER_BIN = path.resolve(__dirname, '..', 'resources', 'bin', HOST_PLATFORM, UPDATER_EXE);

function runUpdaterSync(args, extraEnv = {}) {
    const res = spawnSync(STAGED_UPDATER_BIN, args, {
        encoding: 'utf8',
        windowsHide: true,
        env: { ...process.env, ...extraEnv },
    });
    assert.equal(
        res.status,
        0,
        `nodu-updater ${args.join(' ')} failed (code=${res.status}):\nstdout: ${res.stdout}\nstderr: ${res.stderr}`,
    );
    const lines = String(res.stdout || '').trim().split(/\r?\n/).filter(Boolean);
    return JSON.parse(lines.at(-1));
}

async function createAppPayload(dir, { version, packageVersion = version, buttonLabel, sidecarTag, runtimeData = true }) {
    await fsp.mkdir(path.join(dir, 'lib', 'frontend'), { recursive: true });
    await fsp.mkdir(path.join(dir, 'lib', 'backend'), { recursive: true });
    await fsp.mkdir(path.join(dir, 'resources', 'bin', HOST_PLATFORM), { recursive: true });
    await fsp.mkdir(path.join(dir, 'resources', 'toolkits', 'stm32'), { recursive: true });

    await fsp.writeFile(
        path.join(dir, 'package.json'),
        JSON.stringify({ name: '@scope/electron-app', version: packageVersion }, null, 2) + '\n',
    );
    await fsp.writeFile(
        path.join(dir, 'build-info.json'),
        JSON.stringify({ version, channel: 'stable' }, null, 2) + '\n',
    );

    // Realistic repetitive JS bundle so binary delta encoding compresses UI label edits to < 2 KB.
    const prefix = Array.from({ length: 450 }, (_, idx) => `const moduleChunk_${idx} = "nodu-workbench-block-${idx}";`).join('\n');
    const suffix = Array.from({ length: 450 }, (_, idx) => `export const route_${idx} = () => moduleChunk_${idx};`).join('\n');
    await fsp.writeFile(
        path.join(dir, 'lib', 'frontend', 'bundle.js'),
        `${prefix}\nexport const PRIMARY_ACTION_LABEL = ${JSON.stringify(buttonLabel)};\n${suffix}\n`,
    );
    await fsp.writeFile(path.join(dir, 'lib', 'backend', 'main.js'), 'module.exports = { backendGen: 1 };\n');
    await fsp.writeFile(
        path.join(dir, 'resources', 'bin', HOST_PLATFORM, 'nodu-embedded'),
        `#!/bin/sh\necho "${sidecarTag}"\n`,
        { mode: 0o755 },
    );
    await fsp.writeFile(
        path.join(dir, 'resources', 'toolkits', 'stm32', 'gcc-blob.bin'),
        Buffer.alloc(32 * 1024, 0x5a),
    );

    if (runtimeData) {
        await fsp.mkdir(path.join(dir, 'Data', 'user-project'), { recursive: true });
        await fsp.writeFile(path.join(dir, 'Data', 'user-project', 'main.c'), 'int main(void) { return 42; }\n');
    }
}

async function startStaticFeedServer(feedDir) {
    const requests = [];
    const realFeedRoot = await fsp.realpath(feedDir);
    const server = http.createServer(async (req, res) => {
        const urlPath = decodeURIComponent((req.url || '/').split('?')[0]);
        requests.push(urlPath);
        const rel = urlPath.replace(/^\/+/, '');
        const candidate = path.resolve(realFeedRoot, rel);
        if (!candidate.startsWith(realFeedRoot + path.sep) && candidate !== realFeedRoot) {
            res.writeHead(403).end('forbidden');
            return;
        }
        try {
            const stat = await fsp.stat(candidate);
            if (!stat.isFile()) {
                res.writeHead(404).end('not found');
                return;
            }
            const bytes = await fsp.readFile(candidate);
            res.writeHead(200, { 'Content-Length': bytes.length });
            res.end(bytes);
        } catch {
            res.writeHead(404).end('not found');
        }
    });
    await new Promise((resolve, reject) => {
        server.once('error', reject);
        server.listen(0, '127.0.0.1', resolve);
    });
    const addr = server.address();
    return {
        url: `http://127.0.0.1:${addr.port}`,
        requests,
        close: () => new Promise(resolve => server.close(() => resolve())),
    };
}

test('unpackaged dev mode without appRoot stays quietly idle on automatic startup checks', async () => {
    let execCalls = 0;
    const updater = new NoduElectronUpdater({
        packaged: false,
        env: {},
        currentVersion: '2.0.0',
        execUpdater: async () => {
            execCalls++;
            throw new Error('should not execute updater in unpackaged dev mode');
        },
    });
    const initial = await updater.getSnapshot();
    assert.equal(initial.phase, 'idle');
    assert.equal(initial.currentVersion, '2.0.0');

    const afterAuto = await updater.checkAndStage({ manual: false });
    assert.equal(afterAuto.phase, 'idle');
    assert.equal(execCalls, 0);
});

test('real nodu-updater FrontendReload stages tiny delta and hot-reloads windows with 0 quits and 0 coordinator calls', async t => {
    assert.ok(fs.existsSync(STAGED_UPDATER_BIN), `missing staged binary at ${STAGED_UPDATER_BIN}`);
    const sandbox = await fsp.mkdtemp(path.join(os.tmpdir(), 'nodu-desktop-updater-fe-'));
    t.after(() => fsp.rm(sandbox, { recursive: true, force: true }));

    const keyDir = path.join(sandbox, 'keys');
    const secretFile = path.join(keyDir, 'release.key');
    const keypair = runUpdaterSync(['keygen', '--out-secret', secretFile, '--json']);

    const v200Template = path.join(sandbox, 'v200');
    const v201Template = path.join(sandbox, 'v201');
    const installedApp = path.join(sandbox, 'installed-app');
    const feedDir = path.join(sandbox, 'feed');

    // Leave package.json unchanged (`packageVersion: '2.0.0'`) so 2.0.0 -> 2.0.1 genuinely modifies only Frontend files.
    await createAppPayload(v200Template, { version: '2.0.0', packageVersion: '2.0.0', buttonLabel: '烧录代码', sidecarTag: 'sidecar-v1' });
    await createAppPayload(v201Template, { version: '2.0.1', packageVersion: '2.0.0', buttonLabel: '立即烧录并观测', sidecarTag: 'sidecar-v1' });
    await fsp.cp(v200Template, installedApp, { recursive: true });

    runUpdaterSync([
        'build-release',
        '--app-root', v201Template,
        '--version', '2.0.1',
        '--platform', HOST_PLATFORM,
        '--prev-app-root', v200Template,
        '--prev-version', '2.0.0',
        '--secret-key-file', secretFile,
        '--notes', '优化极简模式按钮文案',
        '--out-dir', feedDir,
        '--json',
    ]);

    const server = await startStaticFeedServer(feedDir);
    t.after(() => server.close());

    let reloads = 0;
    let quits = 0;
    let probeCalls = 0;
    let drainCalls = 0;

    const updater = new NoduElectronUpdater({
        appRoot: installedApp,
        currentVersion: '2.0.0',
        platform: HOST_PLATFORM,
        feedUrl: server.url,
        trustPublicKeyHex: keypair.publicKeyHex,
        updaterBin: STAGED_UPDATER_BIN,
        probeCoordinator: async () => { probeCalls++; return { running: false, ready: true, busy: false, blockers: [] }; },
        drainCoordinator: async () => { drainCalls++; return { drained: true, busy: false, blockers: [] }; },
        reloadWindows: () => { reloads++; },
        quitAndSpawn: () => { quits++; },
    });

    // Concurrent checkAndStage calls share one in-flight execution.
    const [snapA, snapB] = await Promise.all([
        updater.checkAndStage({ manual: false }),
        updater.checkAndStage({ manual: true }),
    ]);
    assert.deepEqual(snapA, snapB);
    assert.equal(snapA.phase, 'ready');
    assert.equal(snapA.targetVersion, '2.0.1');
    assert.equal(snapA.strategy, 'frontend_reload');
    assert.ok(snapA.downloadedBytes > 0 && snapA.downloadedBytes < 4096, `expected tiny KB delta, got ${snapA.downloadedBytes} bytes`);
    assert.ok(snapA.planPath && fs.existsSync(snapA.planPath));
    // Unchanged 32 KB toolkit blob must never be downloaded over HTTP (only .pak delta).
    assert.equal(server.requests.some(url => url.startsWith('/blobs/')), false);
    assert.equal(server.requests.some(url => url.includes('/patches/patch-2.0.0-to-2.0.1-')), true);

    const bundleBeforeStat = await fsp.stat(path.join(installedApp, 'lib', 'frontend', 'bundle.js'));
    const applied = await updater.applyStaged();
    assert.equal(applied.phase, 'up_to_date');
    assert.equal(applied.currentVersion, '2.0.1');
    assert.equal(reloads, 1);
    assert.equal(quits, 0);
    assert.equal(probeCalls, 0);
    assert.equal(drainCalls, 0);

    const updatedBundle = await fsp.readFile(path.join(installedApp, 'lib', 'frontend', 'bundle.js'), 'utf8');
    const bundleAfterStat = await fsp.stat(path.join(installedApp, 'lib', 'frontend', 'bundle.js'));
    assert.match(updatedBundle, /立即烧录并观测/);
    if (process.platform !== 'win32') {
        assert.notEqual(bundleAfterStat.ino, bundleBeforeStat.ino, 'FrontendReload must place a fresh inode');
    }
    assert.equal(
        await fsp.readFile(path.join(installedApp, 'Data', 'user-project', 'main.c'), 'utf8'),
        'int main(void) { return 42; }\n',
    );
});

test('OutOfProcessRestart enforces coordinator busy gate and spawns isolated temp updater when idle', async t => {
    const sandbox = await fsp.mkdtemp(path.join(os.tmpdir(), 'nodu-desktop-updater-oop-'));
    t.after(() => fsp.rm(sandbox, { recursive: true, force: true }));

    const secretFile = path.join(sandbox, 'keys', 'release.key');
    const keypair = runUpdaterSync(['keygen', '--out-secret', secretFile, '--json']);

    const v201Template = path.join(sandbox, 'v201');
    const v202Template = path.join(sandbox, 'v202');
    const bundleRoot = path.join(sandbox, 'Nodu.app');
    const installedApp = path.join(bundleRoot, 'Contents', 'Resources', 'app');
    const runnerTmp = path.join(sandbox, 'tmp-runners');
    const dacirHome = path.join(sandbox, 'dacir-home');
    const sentinelFile = path.join(dacirHome, 'update-maintenance.json');
    const coordLockFile = path.join(dacirHome, 'coordinator.lock');
    const feedDir = path.join(sandbox, 'feed');

    await createAppPayload(v201Template, { version: '2.0.1', buttonLabel: '烧录', sidecarTag: 'sidecar-v1' });
    await createAppPayload(v202Template, { version: '2.0.2', buttonLabel: '烧录', sidecarTag: 'sidecar-v2-upgraded' });
    await fsp.mkdir(path.dirname(installedApp), { recursive: true });
    await fsp.cp(v201Template, installedApp, { recursive: true });

    runUpdaterSync([
        'build-release',
        '--app-root', v202Template,
        '--version', '2.0.2',
        '--platform', HOST_PLATFORM,
        '--prev-app-root', v201Template,
        '--prev-version', '2.0.1',
        '--secret-key-file', secretFile,
        '--out-dir', feedDir,
        '--json',
    ]);

    const server = await startStaticFeedServer(feedDir);
    t.after(() => server.close());

    let coordinatorState = { running: true, ready: false, busy: true, blockers: ['debug_active'] };
    let drainOutcome = { drained: true, busy: false, blockers: [], lockPath: coordLockFile };
    let drainCalls = 0;
    let sentinelDuringDrain = null;
    const spawned = [];

    const updater = new NoduElectronUpdater({
        appRoot: installedApp,
        bundleRoot,
        currentVersion: '2.0.1',
        platform: HOST_PLATFORM,
        feedUrl: server.url,
        trustPublicKeyHex: keypair.publicKeyHex,
        dacirHome,
        updaterBin: STAGED_UPDATER_BIN,
        pid: 42424,
        execPath: '/Applications/FakeSandboxNodu.app/Contents/MacOS/Nodu',
        tmpDir: runnerTmp,
        detectSignatureMode: async detectedRoot => {
            assert.equal(detectedRoot, bundleRoot);
            return 'ad-hoc';
        },
        probeCoordinator: async () => coordinatorState,
        drainCoordinator: async () => {
            drainCalls++;
            if (fs.existsSync(sentinelFile)) {
                sentinelDuringDrain = JSON.parse(fs.readFileSync(sentinelFile, 'utf8'));
            } else {
                sentinelDuringDrain = null;
            }
            return drainOutcome;
        },
        quitAndSpawn: async (runnerBin, args) => {
            spawned.push({ runnerBin, args });
        },
    });

    const staged = await updater.checkAndStage();
    assert.equal(staged.phase, 'ready');
    assert.equal(staged.strategy, 'out_of_process_restart');
    assert.equal(staged.targetVersion, '2.0.2');

    // 1. Coordinator busy during probeCoordinator -> refuses to quit or spawn!
    const blockedByProbe = await updater.applyStaged();
    assert.equal(blockedByProbe.phase, 'ready');
    assert.equal(blockedByProbe.coordinatorBusy, true);
    assert.deepEqual(blockedByProbe.blockers, ['debug_active']);
    assert.equal(blockedByProbe.message, COORDINATOR_BUSY_MESSAGE);
    assert.equal(drainCalls, 0);
    assert.equal(spawned.length, 0);
    assert.equal(fs.existsSync(sentinelFile), false);

    // 2. Race condition: probe is idle, but shutdownIfIdle reports busy -> cleans up temp runner + sentinel and refuses to spawn!
    coordinatorState = { running: true, ready: true, busy: false, blockers: [] };
    drainOutcome = { drained: false, busy: true, blockers: ['device_write_active'] };
    const blockedByDrain = await updater.applyStaged();
    assert.equal(blockedByDrain.phase, 'ready');
    assert.equal(blockedByDrain.coordinatorBusy, true);
    assert.deepEqual(blockedByDrain.blockers, ['device_write_active']);
    assert.equal(drainCalls, 1);
    assert.ok(sentinelDuringDrain && sentinelDuringDrain.pid === 42424, 'sentinel must be written before shutdownIfIdle');
    assert.equal(fs.existsSync(sentinelFile), false, 'refused drain must immediately delete update-maintenance.json');
    assert.equal(spawned.length, 0);
    assert.deepEqual(await fsp.readdir(runnerTmp), [], 'aborted drain must remove temporary 0700 runner directory');

    // 3. Coordinator idle -> copies updater to private 0700 dir in tmpDir, writes sentinel, drains coordinator, and invokes quitAndSpawn!
    drainOutcome = { drained: true, busy: false, blockers: [], lockPath: coordLockFile };
    const applying = await updater.applyStaged();
    assert.equal(applying.phase, 'applying');
    assert.equal(applying.coordinatorBusy, false);
    assert.equal(drainCalls, 2);
    assert.equal(spawned.length, 1);
    assert.equal(fs.existsSync(sentinelFile), true, 'sentinel remains present until out-of-process swap finishes');

    const { runnerBin, args } = spawned[0];
    const runnerParentDir = path.dirname(runnerBin);
    assert.ok(runnerBin.startsWith(runnerTmp + path.sep), 'runner binary must execute outside appRoot');
    assert.match(path.basename(runnerParentDir), /^nodu-upd-/);
    assert.equal(path.basename(runnerBin), UPDATER_EXE);
    assert.ok(fs.existsSync(runnerBin));
    if (process.platform !== 'win32') {
        assert.equal((await fsp.stat(runnerParentDir)).mode & 0o777, 0o700, 'runner temp directory must be mode 0700');
        assert.equal((await fsp.stat(runnerBin)).mode & 0o777, 0o700, 'temp runner binary must be mode 0700');
    }
    const expectedArgs = [
        'apply',
        '--plan', staged.planPath,
        ...(supportsUpdaterSubcommandFlag(STAGED_UPDATER_BIN, 'apply', '--app-root') ? ['--app-root', installedApp] : []),
        '--wait-pid', '42424',
        '--wait-lock-file', coordLockFile,
        ...(supportsUpdaterSubcommandFlag(STAGED_UPDATER_BIN, 'apply', '--cleanup-sentinel') ? ['--cleanup-sentinel', sentinelFile] : []),
        '--bundle-root', bundleRoot,
        '--signature-mode', 'ad-hoc',
        '--relaunch-bin', '/Applications/FakeSandboxNodu.app/Contents/MacOS/Nodu',
        ...(supportsUpdaterSubcommandFlag(STAGED_UPDATER_BIN, 'apply', '--trust-public-key-hex')
            ? ['--trust-public-key-hex', keypair.publicKeyHex]
            : []),
    ];
    assert.deepEqual(args, expectedArgs);

    // Execute the copied temp runner directly (preserving signature since fake bundle has no Mach-O main binary)
    // to confirm the staged out-of-process plan commits cleanly and protects Data/.
    const directApplyArgs = [
        'apply',
        '--plan', staged.planPath,
        ...(supportsUpdaterSubcommandFlag(STAGED_UPDATER_BIN, 'apply', '--app-root') ? ['--app-root', installedApp] : []),
        ...(supportsUpdaterSubcommandFlag(STAGED_UPDATER_BIN, 'apply', '--cleanup-sentinel') ? ['--cleanup-sentinel', sentinelFile] : []),
        ...(supportsUpdaterSubcommandFlag(STAGED_UPDATER_BIN, 'apply', '--trust-public-key-hex')
            ? ['--trust-public-key-hex', keypair.publicKeyHex]
            : []),
        '--signature-mode', 'preserve',
        '--json',
    ];
    const runOut = spawnSync(runnerBin, directApplyArgs, {
        encoding: 'utf8',
        env: { ...process.env, NODU_UPDATER_ALLOW_TEST_KEY: '1' },
    });
    assert.equal(runOut.status, 0, runOut.stderr);
    assert.match(
        await fsp.readFile(path.join(installedApp, 'resources', 'bin', HOST_PLATFORM, 'nodu-embedded'), 'utf8'),
        /sidecar-v2-upgraded/,
    );
    assert.equal(
        await fsp.readFile(path.join(installedApp, 'Data', 'user-project', 'main.c'), 'utf8'),
        'int main(void) { return 42; }\n',
    );
});

test('read-only appRoot transitions cleanly to readonly_install without throwing or half-staging', async t => {
    const sandbox = await fsp.mkdtemp(path.join(os.tmpdir(), 'nodu-desktop-updater-ro-'));
    const readonlyApp = path.join(sandbox, 'readonly-app');
    await createAppPayload(readonlyApp, { version: '2.0.0', buttonLabel: '烧录', sidecarTag: 'sidecar-v1' });
    await fsp.chmod(readonlyApp, 0o555);
    t.after(async () => {
        await fsp.chmod(readonlyApp, 0o755).catch(() => undefined);
        await fsp.rm(sandbox, { recursive: true, force: true });
    });

    let updaterSpawned = 0;
    const updater = new NoduElectronUpdater({
        appRoot: readonlyApp,
        currentVersion: '2.0.0',
        platform: HOST_PLATFORM,
        feedUrl: 'http://127.0.0.1:9/unused',
        execUpdater: async () => {
            updaterSpawned++;
            throw new Error('must not stage into read-only directory');
        },
    });

    const snap = await updater.checkAndStage({ manual: true });
    assert.equal(snap.phase, 'readonly_install');
    assert.equal(snap.message, READONLY_INSTALL_MESSAGE);
    assert.equal(updaterSpawned, 0);
    assert.equal(fs.existsSync(path.join(readonlyApp, '.nodu-update')), false);
});

test('requires_full_installer when remote minRuntimeVersion exceeds current Electron runtime', async t => {
    const sandbox = await fsp.mkdtemp(path.join(os.tmpdir(), 'nodu-desktop-updater-rt-'));
    t.after(() => fsp.rm(sandbox, { recursive: true, force: true }));

    const secretFile = path.join(sandbox, 'keys', 'release.key');
    const keypair = runUpdaterSync(['keygen', '--out-secret', secretFile, '--json']);
    const v200 = path.join(sandbox, 'v200');
    const v300 = path.join(sandbox, 'v300');
    const feedDir = path.join(sandbox, 'feed');

    await createAppPayload(v200, { version: '2.0.0', buttonLabel: '烧录', sidecarTag: 'sidecar-v1' });
    await createAppPayload(v300, { version: '3.0.0', buttonLabel: '烧录 v3', sidecarTag: 'sidecar-v3' });

    runUpdaterSync([
        'build-release',
        '--app-root', v300,
        '--version', '3.0.0',
        '--platform', HOST_PLATFORM,
        '--min-runtime-version', '45.0.0',
        '--secret-key-file', secretFile,
        '--out-dir', feedDir,
        '--json',
    ]);

    const server = await startStaticFeedServer(feedDir);
    t.after(() => server.close());

    const updater = new NoduElectronUpdater({
        appRoot: v200,
        currentVersion: '2.0.0',
        runtimeVersion: '42.8.1',
        platform: HOST_PLATFORM,
        feedUrl: server.url,
        trustPublicKeyHex: keypair.publicKeyHex,
        updaterBin: STAGED_UPDATER_BIN,
    });

    const snap = await updater.checkAndStage();
    assert.equal(snap.phase, 'full_installer_required');
    assert.equal(snap.targetVersion, '3.0.0');
    assert.equal(snap.strategy, 'requires_full_installer');
    assert.equal(fs.existsSync(path.join(v200, '.nodu-update')), false);
});

test('fail-closed coordinator socket probing/draining, spawn failure recovery before app.quit, feedUrl isolation, and packaged trust-key guard', async t => {
    const sandbox = await fsp.mkdtemp(path.join(os.tmpdir(), 'nodu-desktop-updater-sec-'));
    t.after(() => fsp.rm(sandbox, { recursive: true, force: true }));

    // 1. package.json is classified as Backend; when native nodu-updater has R1's fix, checkAndStage reports out_of_process_restart
    assert.equal(classifyPayloadLayer('package.json'), 'Backend');
    if (
        supportsUpdaterSubcommandFlag(STAGED_UPDATER_BIN, 'apply', '--cleanup-sentinel')
        || supportsUpdaterSubcommandFlag(STAGED_UPDATER_BIN, 'apply', '--app-root')
        || supportsUpdaterSubcommandFlag(STAGED_UPDATER_BIN, 'keygen', '--print-secret')
    ) {
        const pkgSecret = path.join(sandbox, 'pkg-keys', 'release.key');
        const pkgKeys = runUpdaterSync(['keygen', '--out-secret', pkgSecret, '--json']);
        const pkgBase = path.join(sandbox, 'pkg-v200');
        const pkgNext = path.join(sandbox, 'pkg-v201');
        const pkgFeed = path.join(sandbox, 'pkg-feed');
        await createAppPayload(pkgBase, { version: '2.0.0', packageVersion: '2.0.0', buttonLabel: '同文案', sidecarTag: 's1' });
        await createAppPayload(pkgNext, { version: '2.0.1', packageVersion: '2.0.1', buttonLabel: '同文案', sidecarTag: 's1' });
        runUpdaterSync([
            'build-release',
            '--app-root', pkgNext,
            '--version', '2.0.1',
            '--platform', HOST_PLATFORM,
            '--prev-app-root', pkgBase,
            '--prev-version', '2.0.0',
            '--secret-key-file', pkgSecret,
            '--out-dir', pkgFeed,
            '--json',
        ]);
        const pkgSrv = await startStaticFeedServer(pkgFeed);
        t.after(() => pkgSrv.close());
        const pkgUpdater = new NoduElectronUpdater({
            appRoot: pkgBase,
            currentVersion: '2.0.0',
            platform: HOST_PLATFORM,
            feedUrl: pkgSrv.url,
            trustPublicKeyHex: pkgKeys.publicKeyHex,
            updaterBin: STAGED_UPDATER_BIN,
        });
        const pkgSnap = await pkgUpdater.checkAndStage();
        assert.equal(pkgSnap.phase, 'ready');
        assert.equal(pkgSnap.strategy, 'out_of_process_restart');
    }

    // 2. Renderer-supplied `feedUrl` cannot hijack main-process feedUrl, and packaged production ignores env trust key unless opted in
    const appDir = path.join(sandbox, 'guard-app');
    await createAppPayload(appDir, { version: '2.0.0', buttonLabel: '烧录', sidecarTag: 's1' });
    const fakeKey = 'ab'.repeat(32);
    const recordedCalls = [];
    const guardedPackagedUpdater = new NoduElectronUpdater({
        appRoot: appDir,
        packaged: true,
        currentVersion: '2.0.0',
        platform: HOST_PLATFORM,
        feedUrl: 'https://nodu.top/dl/nodu',
        updaterBin: STAGED_UPDATER_BIN,
        env: { NODU_UPDATE_TRUST_PUBLIC_KEY_HEX: fakeKey },
        execUpdater: async (_bin, args) => {
            recordedCalls.push(args);
            return { exitCode: 0, stdout: JSON.stringify({ ok: true, updateAvailable: false, latestVersion: '2.0.0' }), stderr: '' };
        },
    });
    await guardedPackagedUpdater.checkAndStage({ manual: true, feedUrl: 'http://127.0.0.1:9999/hijack' });
    assert.equal(recordedCalls.length, 1);
    const feedFlagIdx = recordedCalls[0].indexOf('--feed-url');
    assert.equal(recordedCalls[0][feedFlagIdx + 1], 'https://nodu.top/dl/nodu', 'renderer feedUrl must never override main feedUrl');
    assert.equal(
        recordedCalls[0].includes('--trust-public-key-hex'),
        false,
        'packaged production must ignore NODU_UPDATE_TRUST_PUBLIC_KEY_HEX without explicit opt-in',
    );

    const optedInCalls = [];
    const optedInUpdater = new NoduElectronUpdater({
        appRoot: appDir,
        packaged: true,
        allowCustomTrustKey: true,
        currentVersion: '2.0.0',
        platform: HOST_PLATFORM,
        feedUrl: 'https://nodu.top/dl/nodu',
        updaterBin: STAGED_UPDATER_BIN,
        env: { NODU_UPDATE_TRUST_PUBLIC_KEY_HEX: fakeKey },
        execUpdater: async (_bin, args) => {
            optedInCalls.push(args);
            return { exitCode: 0, stdout: JSON.stringify({ ok: true, updateAvailable: false, latestVersion: '2.0.0' }), stderr: '' };
        },
    });
    await optedInUpdater.checkAndStage({ manual: true });
    assert.equal(optedInCalls[0].includes(fakeKey), true);

    // 3. Fail-closed real Unix socket coordinator probing & spawn-error rollback before app.quit()
    if (process.platform !== 'win32') {
        const dacirHome = path.join(sandbox, 'live-dacir');
        await fsp.mkdir(dacirHome, { recursive: true });
        const endpoint = coordinatorEndpointForHome(dacirHome);
        const sentinelPath = path.join(dacirHome, 'update-maintenance.json');
        const runnerTmp = path.join(sandbox, 'spawn-tmp');
        const planPath = path.join(appDir, '.nodu-update', 'staging', 'tx-2.0.2', 'stage-plan.json');
        await fsp.mkdir(path.dirname(planPath), { recursive: true });
        await fsp.writeFile(planPath, '{}\n');

        let serverMode = 'versionMismatch';
        const coordServer = net.createServer(socket => {
            createInterface({ input: socket }).on('line', line => {
                if (!line.trim()) return;
                if (serverMode === 'malformed') {
                    socket.write('not-valid-json\n');
                    return;
                }
                if (serverMode === 'disconnect') {
                    socket.destroy();
                    return;
                }
                const req = JSON.parse(line);
                if (req.method === 'hello') {
                    if (serverMode === 'versionMismatch' || serverMode === 'serviceShuttingDown' || serverMode === 'serviceUpdating') {
                        socket.write(JSON.stringify({ id: req.id, code: serverMode, error: serverMode }) + '\n');
                        return;
                    }
                    socket.write(JSON.stringify({ id: req.id, result: { protocol: 2 } }) + '\n');
                } else if (req.method === 'updateReadiness') {
                    socket.write(JSON.stringify({ id: req.id, result: { ready: true, busy: false, blockers: [] } }) + '\n');
                } else if (req.method === 'shutdownIfIdle') {
                    socket.write(JSON.stringify({ id: req.id, result: { accepted: true, draining: true } }) + '\n');
                }
            });
        });
        await new Promise((resolve, reject) => {
            coordServer.once('error', reject);
            coordServer.listen(endpoint, resolve);
        });
        t.after(() => new Promise(resolve => coordServer.close(() => {
            try { fs.unlinkSync(endpoint); } catch { /* ignore */ }
            resolve();
        })));

        // Broken binary that has invalid shebang so `spawn` emits an asynchronous `'error'` (`ENOENT`)!
        const brokenBin = path.join(sandbox, 'broken-updater');
        await fsp.writeFile(brokenBin, '#!/nonexistent/interpreter/for/nodu-test\n', { mode: 0o755 });

        let quitCalls = 0;
        const liveUpdater = new NoduElectronUpdater({
            appRoot: appDir,
            currentVersion: '2.0.0',
            platform: HOST_PLATFORM,
            dacirHome,
            tmpDir: runnerTmp,
            updaterBin: brokenBin,
            execUpdater: async (_bin, args) => {
                if (args[0] === 'check') {
                    return {
                        exitCode: 0,
                        stdout: JSON.stringify({
                            ok: true,
                            updateAvailable: true,
                            currentVersion: '2.0.0',
                            latestVersion: '2.0.2',
                            strategy: 'out_of_process_restart',
                            estimatedDownloadBytes: 1024,
                        }),
                        stderr: '',
                    };
                }
                return {
                    exitCode: 0,
                    stdout: JSON.stringify({
                        ok: true,
                        sourceVersion: '2.0.0',
                        targetVersion: '2.0.2',
                        strategy: 'out_of_process_restart',
                        downloadedBytes: 1024,
                        planPath,
                    }),
                    stderr: '',
                };
            },
            quitApp: () => { quitCalls++; },
        });

        const readySnap = await liveUpdater.checkAndStage();
        assert.equal(readySnap.phase, 'ready');

        for (const [mode, expectedBlocker] of [
            ['versionMismatch', 'versionMismatch'],
            ['serviceShuttingDown', 'serviceShuttingDown'],
            ['serviceUpdating', 'serviceUpdating'],
            ['malformed', 'malformed_ipc_frame'],
            ['disconnect', 'coordinator_disconnected'],
        ]) {
            serverMode = mode;
            const blocked = await liveUpdater.applyStaged();
            assert.equal(blocked.phase, 'ready', `mode=${mode} must keep phase=ready and block apply`);
            assert.equal(blocked.coordinatorBusy, true);
            assert.deepEqual(blocked.blockers, [expectedBlocker]);
            assert.equal(quitCalls, 0);
        }

        // Now coordinator drains cleanly, but spawning `brokenBin` emits `'error'`:
        // Electron MUST NOT call `app.quit()`, MUST clean up `runnerDir` AND `update-maintenance.json`, and transition to `error`!
        serverMode = 'ok';
        const failedSpawnSnap = await liveUpdater.applyStaged();
        assert.equal(failedSpawnSnap.phase, 'error');
        assert.equal(quitCalls, 0, 'must NOT call app.quit() when runner spawn fails');
        assert.equal(fs.existsSync(sentinelPath), false, 'failed spawn must delete update-maintenance.json');
        assert.deepEqual(await fsp.readdir(runnerTmp), [], 'failed spawn must clean up 0700 runner directory');
    }
});

// ---------- Non-intrusive UI Component Tests ----------

function walkTree(root) {
    const result = [];
    const visit = node => {
        if (Array.isArray(node)) {
            node.forEach(visit);
        } else if (node && typeof node === 'object') {
            result.push(node);
            visit(node.props?.children);
        }
    };
    visit(root);
    return result;
}

function nodeText(node) {
    return (node?.props?.children ?? [])
        .flat(Infinity)
        .map(child => (typeof child === 'object' ? nodeText(child) : child ?? ''))
        .join('');
}

function mountMinimalPreferences(overrides = {}) {
    const slots = [];
    const effects = [];
    let cursor = 0;
    let tree;
    const doc = {
        body: {},
        documentElement: { clientWidth: 1024, clientHeight: 768 },
        activeElement: null,
        addEventListener() {},
        removeEventListener() {},
    };
    doc.defaultView = { addEventListener() {}, removeEventListener() {} };
    const same = (a, b) => a && b && a.length === b.length && a.every((item, idx) => Object.is(item, b[idx]));
    const effect = (fn, deps) => {
        const idx = cursor++;
        if (!slots[idx] || !same(slots[idx].deps, deps)) {
            const prev = slots[idx];
            slots[idx] = { deps, cleanup: prev?.cleanup };
            effects.push(() => { prev?.cleanup?.(); slots[idx].cleanup = fn(); });
        }
    };
    const React = {
        Fragment: 'fragment',
        createElement(type, props, ...children) {
            const element = { type, props: { ...props, children } };
            const dom = props?.ref?.current || {};
            Object.assign(dom, {
                node: element,
                ownerDocument: doc,
                scrollHeight: 290,
                focus() { doc.activeElement = this; },
                getBoundingClientRect: () => ({ right: 980, top: 32, bottom: 60 }),
                contains(target) { return walkTree(this.node).some(n => n.dom === target); },
                querySelector() { return walkTree(this.node).find(n => n.type === 'button')?.dom; },
                querySelectorAll() { return walkTree(this.node).filter(n => n.type === 'button' && !n.props.disabled).map(n => n.dom); },
            });
            element.dom = dom;
            if (props?.ref) { props.ref.current = dom; }
            return element;
        },
        useId() { cursor++; return 'prefs'; },
        useRef(initial) { const idx = cursor++; return slots[idx] ??= { current: initial }; },
        useState(initial) {
            const idx = cursor++;
            if (!(idx in slots)) { slots[idx] = initial; }
            return [slots[idx], next => { slots[idx] = typeof next === 'function' ? next(slots[idx]) : next; }];
        },
        useEffect: effect,
        useLayoutEffect: effect,
    };
    const exports = {};
    vm.runInNewContext(fs.readFileSync(path.join(__dirname, '../lib/browser/nodu-minimal-preferences.js'), 'utf8'), {
        exports,
        require: name => name === '@theia/core/shared/react' ? React : name === 'react-dom' ? { createPortal: el => el } : {},
        Error, Promise, String, Number, Math, Array,
        ResizeObserver: class { observe() {} disconnect() {} },
    });
    const props = {
        theme: 'dark', mode: 'simple', fontSize: 14, autoSave: true, wordWrap: true, tabSize: 4, scopeKey: 'proj',
        onTheme() {}, onMode() {}, onFontSize() {}, onAutoSave() {}, onWordWrap() {}, onTabSize() {}, onAllSettings() {},
        ...overrides,
    };
    const render = () => {
        cursor = 0;
        tree = exports.NoduMinimalPreferences(props);
        for (const fn of effects.splice(0)) { fn(); }
        return tree;
    };
    render();
    return {
        props,
        render,
        nodes: () => walkTree(tree),
        dialog: () => walkTree(tree).find(n => n.props?.role === 'dialog'),
        button: label => walkTree(tree).find(n => n.type === 'button' && (n.props['aria-label'] || nodeText(n)) === label),
        openPopover() {
            this.button('设置').props.onClick();
            render();
            render();
        },
        async flush() {
            for (let i = 0; i < 4; i++) {
                await new Promise(resolve => setImmediate(resolve));
                render();
            }
        },
    };
}

test('NoduMinimalPreferences surfaces silent update states inside the gear popover with zero modal interruption', async () => {
    let checked = 0;
    let applied = 0;

    // 1. Idle state: zero dialog over editor, no ready dot on closed gear, manual check inside popover.
    const idle = mountMinimalPreferences({
        updateSnapshot: { phase: 'idle', currentVersion: '2.0.0' },
        onCheckUpdate: () => { checked++; },
        onApplyUpdate: () => { applied++; },
    });
    assert.equal(idle.dialog(), undefined, 'closed preferences must never pop a modal over the editor');
    assert.equal(idle.nodes().find(n => n.props?.className === 'nodu-minimal-preferences-dot'), undefined);
    idle.openPopover();
    assert.ok(idle.nodes().some(n => nodeText(n) === '版本 2.0.0'));
    idle.button('检查更新').props.onClick();
    await idle.flush();
    assert.equal(checked, 1);

    // 2. Ready (frontend_reload): subtle 6px indicator dot on gear (still 1 button outside popover, 0 modal popup!).
    const hotReady = mountMinimalPreferences({
        updateSnapshot: {
            phase: 'ready',
            currentVersion: '2.0.0',
            targetVersion: '2.0.1',
            strategy: 'frontend_reload',
            downloadedBytes: 2355,
        },
        onCheckUpdate: () => { checked++; },
        onApplyUpdate: () => { applied++; },
    });
    assert.equal(hotReady.dialog(), undefined, 'staged background update must NOT auto-open any popup');
    assert.equal(hotReady.nodes().filter(n => n.type === 'button').length, 1, 'gear remains a single trigger button');
    assert.ok(hotReady.nodes().find(n => n.props?.className === 'nodu-minimal-preferences-dot'));
    hotReady.openPopover();
    const reloadBtn = hotReady.button('刷新界面更新 v2.0.1 (2.3 KB)');
    assert.ok(reloadBtn);
    reloadBtn.props.onClick();
    await hotReady.flush();
    assert.equal(applied, 1);

    // 3. Ready (out_of_process_restart + coordinatorBusy): shows non-modal status hint inside popover.
    const busyRestart = mountMinimalPreferences({
        updateSnapshot: {
            phase: 'ready',
            currentVersion: '2.0.1',
            targetVersion: '2.0.2',
            strategy: 'out_of_process_restart',
            downloadedBytes: 15360,
            coordinatorBusy: true,
            blockers: ['debug_active'],
            message: COORDINATOR_BUSY_MESSAGE,
        },
        onApplyUpdate: () => { applied++; },
    });
    busyRestart.openPopover();
    assert.ok(busyRestart.button('重启更新 v2.0.2 (15.0 KB)'));
    const busyStatus = busyRestart.nodes().find(n => n.props?.role === 'status');
    assert.ok(busyStatus && nodeText(busyStatus).includes('请等待硬件操作结束后再重启更新'));

    // 4. Read-only install: explains read-only status cleanly without offering an apply button.
    const readonly = mountMinimalPreferences({
        updateSnapshot: {
            phase: 'readonly_install',
            currentVersion: '2.0.0',
            message: READONLY_INSTALL_MESSAGE,
        },
        onCheckUpdate: () => { checked++; },
    });
    readonly.openPopover();
    assert.ok(readonly.nodes().some(n => nodeText(n) === '版本 2.0.0 · 只读'));
    const roStatus = readonly.nodes().find(n => n.props?.role === 'status');
    assert.ok(roStatus && nodeText(roStatus).includes('当前安装目录为只读'));
});

function mountLauncherComponent(relFile, exportName, props) {
    const slots = [];
    const effects = [];
    let cursor = 0;
    let tree;
    const same = (a, b) => a && b && a.length === b.length && a.every((v, i) => Object.is(v, b[i]));
    const React = {
        Fragment: 'fragment',
        createElement: (type, p, ...children) => ({ type, props: { ...p, children } }),
        useState(initial) {
            const i = cursor++;
            if (!(i in slots)) { slots[i] = typeof initial === 'function' ? initial() : initial; }
            return [slots[i], v => { slots[i] = typeof v === 'function' ? v(slots[i]) : v; }];
        },
        useRef(v) { const i = cursor++; return slots[i] ??= { current: v }; },
        useCallback(fn, deps) {
            const i = cursor++;
            if (!slots[i] || !same(slots[i].deps, deps)) { slots[i] = { fn, deps }; }
            return slots[i].fn;
        },
        useEffect(fn, deps) {
            const i = cursor++;
            if (!slots[i] || !same(slots[i].deps, deps)) {
                const prev = slots[i];
                slots[i] = { deps, cleanup: prev?.cleanup };
                effects.push(() => { prev?.cleanup?.(); slots[i].cleanup = fn(); });
            }
        },
    };
    const fullPath = path.join(__dirname, '../lib', relFile);
    const load = targetFile => {
        const actualRequire = createRequire(targetFile);
        const exports = {};
        vm.runInNewContext(fs.readFileSync(targetFile, 'utf8'), {
            exports,
            require: id => id === '@theia/core/shared/react' ? React
                : id.endsWith('.css') ? {}
                : id.includes('nodu-launcher-pages') ? load(path.join(path.dirname(targetFile), 'nodu-launcher-pages.js'))
                : id.includes('nodu-project-icon') ? { ProjectIcon: 'project-icon' }
                : id.includes('scope-brand') ? { NoduBrand: 'brand' }
                : id.includes('nodu-new-project') ? { NewProjectForm: 'new-project-form' }
                : id.includes('scope-theme') ? { SCOPE_THEME_ID: 'scope-dark', SCOPE_LIGHT_THEME_ID: 'scope-light' }
                : actualRequire(id),
            window: { addEventListener() {}, removeEventListener() {} },
            document: { activeElement: null },
            navigator: { userAgent: 'Mac' },
            requestAnimationFrame: fn => fn(),
            Error, Promise, String,
        });
        return exports;
    };
    const mod = load(fullPath);
    const render = () => {
        cursor = 0;
        tree = mod[exportName](props);
        for (const fn of effects.splice(0)) { fn(); }
        return tree;
    };
    render();
    return {
        render,
        nodes: () => walkTree(tree),
        button: label => walkTree(tree).find(n => n.type === 'button' && (n.props['aria-label'] ?? nodeText(n)) === label),
        async flush() {
            for (let i = 0; i < 4; i++) {
                await new Promise(resolve => setImmediate(resolve));
                render();
            }
        },
    };
}

test('Launcher sidebar pill and SettingsPage handle idle, frontend_reload, coordinatorBusy, and readonly_install cleanly', async () => {
    let checks = 0;
    let applies = 0;
    const baseLauncherProps = extra => ({
        projects: { recent: async () => [{ name: 'demo', path: '/demo' }], examples: async () => [], projectsDir: async () => '/tmp' },
        themes: { getCurrentTheme: () => ({ type: 'dark' }), onDidColorThemeChange: () => ({ dispose() {} }), setCurrentTheme() {} },
        preferences: { ready: Promise.resolve(), get: () => false, set: async () => {}, onPreferencesChanged: () => ({ dispose() {} }) },
        application: { getApplicationInfo: async () => ({ version: '2.0.0' }) },
        open: async () => {},
        browse: async () => {},
        model: {},
        dialogs: {},
        onCheckUpdate: async () => { checks++; },
        onApplyUpdate: async () => { applies++; },
        ...extra,
    });

    // 1. Launcher idle: version badge intact, no update pill; switching to Settings passes update props cleanly.
    const idleLauncher = mountLauncherComponent('electron-browser/nodu-launcher-view.js', 'Launcher', baseLauncherProps({
        updateSnapshot: { phase: 'idle', currentVersion: '2.0.0' },
    }));
    await idleLauncher.flush();
    assert.equal(nodeText(idleLauncher.nodes().find(n => n.props?.className === 'nodu-launcher-version')), '2.0.0');
    assert.equal(idleLauncher.nodes().find(n => n.props?.className === 'nodu-launcher-update-pill'), undefined);
    idleLauncher.button('设置').props.onClick();
    idleLauncher.render();
    const idleSettingsEl = idleLauncher.nodes().find(n => typeof n.type === 'function' && n.type.name === 'SettingsPage');
    assert.ok(idleSettingsEl);
    assert.equal(idleSettingsEl.props.updateSnapshot.phase, 'idle');

    // 2. Launcher ready (frontend_reload): sidebar pill applies hot-reload directly without leaving Recent Projects.
    const reloadLauncher = mountLauncherComponent('electron-browser/nodu-launcher-view.js', 'Launcher', baseLauncherProps({
        updateSnapshot: {
            phase: 'ready',
            currentVersion: '2.0.0',
            targetVersion: '2.0.1',
            strategy: 'frontend_reload',
            downloadedBytes: 2458,
        },
    }));
    await reloadLauncher.flush();
    const reloadPill = reloadLauncher.nodes().find(n => n.props?.className === 'nodu-launcher-update-pill');
    assert.ok(reloadPill && nodeText(reloadPill).includes('v2.0.1 就绪'));
    reloadPill.props.onClick({ currentTarget: {} });
    await reloadLauncher.flush();
    assert.equal(applies, 1);

    // 3. Launcher ready (out_of_process_restart + coordinatorBusy): sidebar pill navigates to SettingsPage.
    const restartLauncher = mountLauncherComponent('electron-browser/nodu-launcher-view.js', 'Launcher', baseLauncherProps({
        updateSnapshot: {
            phase: 'ready',
            currentVersion: '2.0.1',
            targetVersion: '2.0.2',
            strategy: 'out_of_process_restart',
            downloadedBytes: 18432,
            coordinatorBusy: true,
            message: COORDINATOR_BUSY_MESSAGE,
        },
    }));
    await restartLauncher.flush();
    const restartPill = restartLauncher.nodes().find(n => n.props?.className === 'nodu-launcher-update-pill');
    assert.ok(restartPill);
    restartPill.props.onClick({ currentTarget: {} });
    restartLauncher.render();
    assert.ok(restartLauncher.nodes().find(n => typeof n.type === 'function' && n.type.name === 'SettingsPage'));

    // 4. SettingsPage direct states: idle -> check, frontend_reload -> apply, coordinatorBusy -> warning + apply, readonly_install -> message only.
    const idleSettings = mountLauncherComponent('electron-browser/nodu-launcher-pages.js', 'SettingsPage', {
        themes: baseLauncherProps().themes,
        preferences: baseLauncherProps().preferences,
        onError() {},
        updateSnapshot: { phase: 'idle', currentVersion: '2.0.0' },
        onCheckUpdate: async () => { checks++; },
        onApplyUpdate: async () => { applies++; },
    });
    await idleSettings.flush();
    idleSettings.button('检查更新').props.onClick();
    await idleSettings.flush();
    assert.equal(checks, 1);

    const hotReloadSettings = mountLauncherComponent('electron-browser/nodu-launcher-pages.js', 'SettingsPage', {
        themes: baseLauncherProps().themes,
        preferences: baseLauncherProps().preferences,
        onError() {},
        updateSnapshot: {
            phase: 'ready',
            currentVersion: '2.0.0',
            targetVersion: '2.0.1',
            strategy: 'frontend_reload',
            downloadedBytes: 2458,
        },
        onCheckUpdate: async () => { checks++; },
        onApplyUpdate: async () => { applies++; },
    });
    await hotReloadSettings.flush();
    assert.ok(hotReloadSettings.nodes().some(n => nodeText(n).includes('2.4 KB')));
    hotReloadSettings.button('刷新界面生效').props.onClick();
    await hotReloadSettings.flush();
    assert.equal(applies, 2);

    const busyRestartSettings = mountLauncherComponent('electron-browser/nodu-launcher-pages.js', 'SettingsPage', {
        themes: baseLauncherProps().themes,
        preferences: baseLauncherProps().preferences,
        onError() {},
        updateSnapshot: {
            phase: 'ready',
            currentVersion: '2.0.1',
            targetVersion: '2.0.2',
            strategy: 'out_of_process_restart',
            downloadedBytes: 18432,
            coordinatorBusy: true,
            message: COORDINATOR_BUSY_MESSAGE,
        },
        onApplyUpdate: async () => { applies++; },
    });
    await busyRestartSettings.flush();
    assert.ok(busyRestartSettings.nodes().some(n => nodeText(n).includes('请等待硬件操作结束后再重启更新')));
    busyRestartSettings.button('重启并更新').props.onClick();
    await busyRestartSettings.flush();
    assert.equal(applies, 3);

    const readonlySettings = mountLauncherComponent('electron-browser/nodu-launcher-pages.js', 'SettingsPage', {
        themes: baseLauncherProps().themes,
        preferences: baseLauncherProps().preferences,
        onError() {},
        updateSnapshot: {
            phase: 'readonly_install',
            currentVersion: '2.0.0',
            message: READONLY_INSTALL_MESSAGE,
        },
        onCheckUpdate: async () => { checks++; },
    });
    await readonlySettings.flush();
    assert.ok(readonlySettings.nodes().some(n => nodeText(n).includes('当前安装目录为只读')));
    assert.equal(readonlySettings.button('重启并更新'), undefined);
    assert.equal(readonlySettings.button('刷新界面生效'), undefined);
    assert.ok(readonlySettings.button('检查更新'));
});
