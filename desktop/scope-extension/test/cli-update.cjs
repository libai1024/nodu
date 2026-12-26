// SPDX-License-Identifier: MIT
// End-to-end tests for `nodu update` (check, stage, apply, tampered signature,
// downgrade rejection, coordinator busy gate) and the MCP self-update exclusion
// security contract.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const fs = require('node:fs');
const http = require('node:http');
const net = require('node:net');
const os = require('node:os');
const path = require('node:path');
const { execFileSync, spawn } = require('node:child_process');
const { createInterface } = require('node:readline');
const { run } = require('./cli-harness.cjs');
const {
    compareSemver,
    coordinatorEndpointForHome,
    resolveUpdaterBin,
    resolveUpdatePlatform,
    supportsUpdaterSubcommandFlag,
} = require('../lib/node/cli/updater-runner');
const { classifyPayloadLayer } = require('../../scripts/build-update-release.cjs');
const { TOOLS } = require('../lib/node/cli/mcp/tools');

const bundledCli = path.join(__dirname, '../resources/cli/nodu-cli.cjs');

function assertNdjson(result) {
    assert.ok(result.json && result.json.length >= 1, `stdout must be NDJSON:\n${result.stdout}`);
    result.json.forEach((line, index) => {
        const keys = Object.keys(line);
        if (index === result.json.length - 1) {
            assert.ok(keys.length === 1 && (keys[0] === 'result' || keys[0] === 'error'), JSON.stringify(line));
        } else {
            assert.deepEqual(keys.sort(), ['data', 'event'], JSON.stringify(line));
        }
    });
}

function sha256File(filePath) {
    return crypto.createHash('sha256').update(fs.readFileSync(filePath)).digest('hex');
}

function makeTempSandbox(t) {
    const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-cli-update-')));
    t.after(() => fs.rmSync(root, { recursive: true, force: true }));
    const dacirHome = path.join(root, 'isolated-dacir');
    const embeddedHome = path.join(root, 'isolated-embedded');
    fs.mkdirSync(dacirHome, { recursive: true });
    fs.mkdirSync(embeddedHome, { recursive: true });
    return {
        root,
        dacirHome,
        embeddedHome,
        env: {
            PATH: process.env.PATH,
            NODU_DACIR_HOME: dacirHome,
            NODU_EMBEDDED_HOME: embeddedHome,
        },
    };
}

function writeAppTree(appDir, { version, packageVersion = version, buttonLabel, mainBody = '// main entry v2.0.0\n', packageExtra = {} }) {
    fs.mkdirSync(path.join(appDir, 'lib', 'frontend'), { recursive: true });
    const toolkitBinDir = path.join(
        appDir,
        'node_modules',
        '@scope',
        'studio-extension',
        'resources',
        'toolkits',
        'stm32',
        'darwin-arm64',
        'bin',
    );
    const chipDir = path.join(
        appDir,
        'node_modules',
        '@scope',
        'studio-extension',
        'resources',
        'stm32',
        'chips',
    );
    fs.mkdirSync(toolkitBinDir, { recursive: true });
    fs.mkdirSync(chipDir, { recursive: true });

    fs.writeFileSync(
        path.join(appDir, 'build-info.json'),
        JSON.stringify({ version, profile: 'full' }, null, 2) + '\n',
    );
    fs.writeFileSync(
        path.join(appDir, 'package.json'),
        JSON.stringify(
            {
                name: 'nodu-ide',
                productName: '见微 Nodu',
                version: packageVersion,
                license: 'MIT',
                main: 'main.cjs',
                ...packageExtra,
            },
            null,
            2,
        ) + '\n',
    );
    fs.writeFileSync(path.join(appDir, 'main.cjs'), mainBody);
    fs.writeFileSync(
        path.join(appDir, 'lib', 'frontend', 'index.html'),
        '<!doctype html><html><body><script src="bundle.js"></script></body></html>\n',
    );

    // Deterministic ~260 KB frontend bundle so a single button-label edit produces a tiny delta patch (< 10 KB).
    const prefixChunks = [];
    const suffixChunks = [];
    for (let i = 0; i < 1600; i++) {
        prefixChunks.push(`export const symbol_pre_${i} = "nodu_workbench_module_${i}_constants";`);
        suffixChunks.push(`export const symbol_post_${i} = "nodu_renderer_view_${i}_registry";`);
    }
    const bundleContent = [
        ...prefixChunks,
        `export const PRIMARY_TOOLBAR_BUTTON = ${JSON.stringify(buttonLabel)};`,
        ...suffixChunks,
        '',
    ].join('\n');
    fs.writeFileSync(path.join(appDir, 'lib', 'frontend', 'bundle.js'), bundleContent);

    // Unchanged heavy toolkit binary (384 KB) that must incur 0 /blobs/ requests during delta stage.
    const compilerPath = path.join(toolkitBinDir, 'arm-none-eabi-gcc');
    const deterministicToolkitBytes = Buffer.alloc(384 * 1024);
    for (let i = 0; i < deterministicToolkitBytes.length; i++) {
        deterministicToolkitBytes[i] = (i * 31 + 17) & 0xff;
    }
    fs.writeFileSync(compilerPath, deterministicToolkitBytes, { mode: 0o755 });
    fs.writeFileSync(
        path.join(chipDir, 'STM32F103C8Tx.json'),
        JSON.stringify({ id: 'STM32F103C8Tx', name: 'STM32F103C8T6', flashKiB: 64 }) + '\n',
    );
}

function execUpdater(updaterBin, args, env = process.env) {
    const stdout = execFileSync(updaterBin, [...args, '--json'], {
        encoding: 'utf8',
        env: { ...process.env, ...env },
    });
    return JSON.parse(stdout.trim().split(/\r?\n/).pop());
}

async function startFeedServer(t, feedDir) {
    const requests = [];
    const server = http.createServer((req, res) => {
        const reqUrl = (req.url || '/').split('?')[0];
        requests.push(reqUrl);
        const rel = reqUrl.replace(/^\/+/, '');
        const resolved = path.resolve(feedDir, rel);
        const rootPrefix = feedDir.endsWith(path.sep) ? feedDir : feedDir + path.sep;
        if ((resolved !== feedDir && !resolved.startsWith(rootPrefix)) || !fs.existsSync(resolved) || !fs.statSync(resolved).isFile()) {
            res.writeHead(404, { 'Content-Type': 'text/plain; charset=utf-8' });
            res.end('not found');
            return;
        }
        const data = fs.readFileSync(resolved);
        res.writeHead(200, {
            'Content-Length': data.length,
            'Content-Type': resolved.endsWith('.json') ? 'application/json' : 'application/octet-stream',
        });
        res.end(data);
    });
    await new Promise((resolve, reject) => {
        server.once('error', reject);
        server.listen(0, '127.0.0.1', resolve);
    });
    t.after(() => new Promise(resolve => server.close(() => resolve())));
    const address = server.address();
    return {
        url: `http://127.0.0.1:${address.port}`,
        requests,
    };
}

function runBundledCli(argv, env) {
    return new Promise((resolve, reject) => {
        const child = spawn(process.execPath, [bundledCli, ...argv], {
            env: { ...process.env, ...env, ELECTRON_RUN_AS_NODE: '1' },
            stdio: ['ignore', 'pipe', 'pipe'],
        });
        let stdout = '';
        let stderr = '';
        child.stdout.setEncoding('utf8');
        child.stderr.setEncoding('utf8');
        child.stdout.on('data', chunk => { stdout += chunk; });
        child.stderr.on('data', chunk => { stderr += chunk; });
        child.on('error', reject);
        child.on('close', code => {
            const lines = stdout.split('\n').filter(Boolean);
            let json;
            try { json = lines.map(line => JSON.parse(line)); } catch { json = undefined; }
            resolve({ code, stdout, stderr, lines, json, last: json?.at(-1) });
        });
    });
}

test('nodu update check, stage, and apply perform <10 KB UI delta update with 0 blob requests for unchanged toolkit files', async t => {
    const sandbox = makeTempSandbox(t);
    const updaterBin = resolveUpdaterBin({ env: sandbox.env });
    const platform = resolveUpdatePlatform(sandbox.env);

    const keyDir = path.join(sandbox.root, 'keys');
    const pubKeyPath = path.join(keyDir, 'release.pub');
    const secKeyPath = path.join(keyDir, 'release.key');
    const keyInfo = execUpdater(updaterBin, ['keygen', '--out-public', pubKeyPath, '--out-secret', secKeyPath]);
    assert.equal(keyInfo.ok, true);
    const publicKeyHex = keyInfo.publicKeyHex;

    const v200Dir = path.join(sandbox.root, 'release-2.0.0');
    const v201Dir = path.join(sandbox.root, 'release-2.0.1');
    const feedDir = path.join(sandbox.root, 'feed');
    // Only Frontend files (`build-info.json` + `lib/frontend/bundle.js`) change for 2.0.0 -> 2.0.1;
    // `package.json` remains unchanged because `package.json` is classified as Backend.
    writeAppTree(v200Dir, { version: '2.0.0', packageVersion: '2.0.0', buttonLabel: 'Upload Code' });
    writeAppTree(v201Dir, { version: '2.0.1', packageVersion: '2.0.0', buttonLabel: 'Flash Firmware!' });

    execUpdater(updaterBin, [
        'build-release',
        '--app-root', v200Dir,
        '--version', '2.0.0',
        '--platform', platform,
        '--out-dir', feedDir,
        '--secret-key-file', secKeyPath,
    ]);
    execUpdater(updaterBin, [
        'build-release',
        '--app-root', v201Dir,
        '--version', '2.0.1',
        '--platform', platform,
        '--prev-app-root', v200Dir,
        '--prev-version', '2.0.0',
        '--notes', '优化工具栏烧写按钮文案',
        '--out-dir', feedDir,
        '--secret-key-file', secKeyPath,
    ]);

    const feed = await startFeedServer(t, feedDir);

    // Prepare installed 2.0.0 sandbox appRoot including a protected portable Data/ directory.
    const installedApp = path.join(sandbox.root, 'installed-app');
    fs.cpSync(v200Dir, installedApp, { recursive: true });
    fs.mkdirSync(path.join(installedApp, 'Data'), { recursive: true });
    const userSettingsPath = path.join(installedApp, 'Data', 'user-settings.json');
    fs.writeFileSync(userSettingsPath, JSON.stringify({ theme: 'dark', keepUserData: true }) + '\n');

    const bundlePath = path.join(installedApp, 'lib', 'frontend', 'bundle.js');
    const compilerPath = path.join(
        installedApp,
        'node_modules',
        '@scope',
        'studio-extension',
        'resources',
        'toolkits',
        'stm32',
        'darwin-arm64',
        'bin',
        'arm-none-eabi-gcc',
    );
    const initialBundleInode = fs.statSync(bundlePath).ino;
    const initialCompilerSha = sha256File(compilerPath);

    // 1. Human mode `nodu update` (default action = check)
    const humanCheck = await run(
        ['update', '--app-root', installedApp, '--feed-url', feed.url, '--trust-key', publicKeyHex],
        { env: sandbox.env, cwd: sandbox.root },
    );
    assert.equal(humanCheck.code, 0, humanCheck.stderr);
    assert.equal(humanCheck.created, 0, 'nodu update must not start embedded device backend');
    assert.match(humanCheck.stdout, /发现可用增量更新：2\.0\.0 -> 2\.0\.1/);
    assert.match(humanCheck.stdout, /免重启界面刷新/);
    assert.match(humanCheck.stdout, /优化工具栏烧写按钮文案/);

    // 2. Machine NDJSON `nodu update check --json`
    const jsonCheck = await run(
        ['update', 'check', '--app-root', installedApp, '--feed-url', feed.url, '--trust-key', publicKeyHex, '--json'],
        { env: sandbox.env, cwd: sandbox.root },
    );
    assert.equal(jsonCheck.code, 0, jsonCheck.stderr);
    assertNdjson(jsonCheck);
    const checkRes = jsonCheck.last.result;
    assert.equal(checkRes.ok, true);
    assert.equal(checkRes.updateAvailable, true);
    assert.equal(checkRes.currentVersion, '2.0.0');
    assert.equal(checkRes.latestVersion, '2.0.1');
    assert.equal(checkRes.targetVersion, '2.0.1');
    assert.equal(checkRes.strategy, 'frontend_reload');
    assert.equal(checkRes.transferMode, 'patch_archive');
    assert.ok(
        checkRes.estimatedDownloadBytes > 0 && checkRes.estimatedDownloadBytes < 10240,
        `expected <10 KB delta estimate, got ${checkRes.estimatedDownloadBytes}`,
    );

    // 3. `nodu update stage --json` — must download only metadata + .pak with ZERO /blobs/ requests!
    feed.requests.length = 0;
    const jsonStage = await run(
        ['update', 'stage', '--app-root', installedApp, '--feed-url', feed.url, '--trust-key', publicKeyHex, '--json'],
        { env: sandbox.env, cwd: sandbox.root },
    );
    assert.equal(jsonStage.code, 0, jsonStage.stderr);
    assertNdjson(jsonStage);
    const stageRes = jsonStage.last.result;
    assert.equal(stageRes.ok, true);
    assert.equal(stageRes.currentVersion, '2.0.0');
    assert.equal(stageRes.sourceVersion, '2.0.0');
    assert.equal(stageRes.targetVersion, '2.0.1');
    assert.equal(stageRes.strategy, 'frontend_reload');
    assert.ok(stageRes.downloadedBytes > 0 && stageRes.downloadedBytes < 10240, `downloadedBytes=${stageRes.downloadedBytes}`);
    assert.equal(stageRes.pakRequests, 1);
    assert.equal(stageRes.blobRequests, 0);
    assert.ok(stageRes.unchangedFiles >= 3);
    assert.ok(fs.existsSync(stageRes.planPath));

    const blobRequests = feed.requests.filter(url => url.includes('/blobs/'));
    assert.deepEqual(blobRequests, [], `unchanged toolkit and delta files must make 0 /blobs/ requests, saw: ${feed.requests.join(', ')}`);
    assert.ok(feed.requests.some(url => url.includes('/patches/patch-2.0.0-to-2.0.1-')));
    assert.match(fs.readFileSync(bundlePath, 'utf8'), /"Upload Code"/, 'staging must not mutate live files before apply');

    // 4. `nodu update apply --json` via the standalone bundled CLI (`resources/cli/nodu-cli.cjs`)
    const jsonApply = await runBundledCli(
        ['update', 'apply', '--app-root', installedApp, '--trust-key', publicKeyHex, '--json'],
        sandbox.env,
    );
    assert.equal(jsonApply.code, 0, jsonApply.stderr);
    assertNdjson(jsonApply);
    const applyRes = jsonApply.last.result;
    assert.equal(applyRes.ok, true);
    assert.equal(applyRes.previousVersion, '2.0.0');
    assert.equal(applyRes.appliedVersion, '2.0.1');
    assert.equal(applyRes.targetVersion, '2.0.1');
    assert.equal(applyRes.strategy, 'frontend_reload');
    assert.ok(fs.existsSync(applyRes.receiptPath));

    // Verify atomic fresh-inode swap on disk, untouched toolkit & protected Data/
    const updatedBundle = fs.readFileSync(bundlePath, 'utf8');
    assert.match(updatedBundle, /"Flash Firmware!"/);
    assert.doesNotMatch(updatedBundle, /"Upload Code"/);
    assert.notEqual(fs.statSync(bundlePath).ino, initialBundleInode, 'bundle.js must be replaced via a fresh inode');
    assert.equal(sha256File(compilerPath), initialCompilerSha);
    assert.deepEqual(JSON.parse(fs.readFileSync(userSettingsPath, 'utf8')), { theme: 'dark', keepUserData: true });

    // 5. Post-apply `nodu update check` confirms up-to-date 2.0.1
    const afterCheck = await run(
        ['update', 'check', '--app-root', installedApp, '--feed-url', feed.url, '--trust-key', publicKeyHex, '--json'],
        { env: sandbox.env, cwd: sandbox.root },
    );
    assert.equal(afterCheck.code, 0);
    assert.equal(afterCheck.last.result.ok, true);
    assert.equal(afterCheck.last.result.updateAvailable, false);
    assert.equal(afterCheck.last.result.currentVersion, '2.0.1');
    assert.equal(afterCheck.last.result.estimatedDownloadBytes, 0);

    const afterHuman = await run(
        ['update', '--app-root', installedApp, '--feed-url', feed.url, '--trust-key', publicKeyHex],
        { env: sandbox.env, cwd: sandbox.root },
    );
    assert.equal(afterHuman.code, 0);
    assert.match(afterHuman.stdout, /当前已是最新版本 2\.0\.1。/);
});

test('tampered signature, downgrade feed, missing --app-root in dev tree, and coordinatorBusy fail closed without modifying appRoot', async t => {
    const sandbox = makeTempSandbox(t);
    const updaterBin = resolveUpdaterBin({ env: sandbox.env });
    const platform = resolveUpdatePlatform(sandbox.env);

    // Source dev workspace without --app-root exits 3 (`environment`)
    const devMissingRoot = await run(['update', 'check', '--json'], { env: sandbox.env, cwd: sandbox.root });
    assert.equal(devMissingRoot.code, 3);
    assertNdjson(devMissingRoot);
    assert.equal(devMissingRoot.last.error.code, 'environment');

    // Invalid action or invalid --plan usage exits 2 (`usage`)
    const badAction = await run(['update', 'rollback', '--json'], { env: sandbox.env, cwd: sandbox.root });
    assert.equal(badAction.code, 2);
    assert.equal(badAction.last.error.code, 'usage');

    const badPlanFlag = await run(['update', 'check', '--plan', 'x.json', '--json'], { env: sandbox.env, cwd: sandbox.root });
    assert.equal(badPlanFlag.code, 2);
    assert.equal(badPlanFlag.last.error.code, 'usage');

    // Build keys, a valid 2.0.1 feed (which we will tamper), and a signed 1.9.0 downgrade feed
    const keyDir = path.join(sandbox.root, 'keys');
    const pubKeyPath = path.join(keyDir, 'release.pub');
    const secKeyPath = path.join(keyDir, 'release.key');
    const { publicKeyHex } = execUpdater(updaterBin, ['keygen', '--out-public', pubKeyPath, '--out-secret', secKeyPath]);

    const v190Dir = path.join(sandbox.root, 'release-1.9.0');
    const v200Dir = path.join(sandbox.root, 'release-2.0.0');
    const v201Dir = path.join(sandbox.root, 'release-2.0.1');
    const v202BackendDir = path.join(sandbox.root, 'release-2.0.2');
    writeAppTree(v190Dir, { version: '1.9.0', buttonLabel: 'Legacy Upload' });
    writeAppTree(v200Dir, { version: '2.0.0', buttonLabel: 'Upload Code' });
    writeAppTree(v201Dir, { version: '2.0.1', buttonLabel: 'Flash Firmware!' });
    writeAppTree(v202BackendDir, {
        version: '2.0.2',
        buttonLabel: 'Flash Firmware!',
        mainBody: '// updated main process entry v2.0.2\n',
    });

    const tamperedFeedDir = path.join(sandbox.root, 'feed-tampered');
    execUpdater(updaterBin, [
        'build-release',
        '--app-root', v201Dir,
        '--version', '2.0.1',
        '--platform', platform,
        '--out-dir', tamperedFeedDir,
        '--secret-key-file', secKeyPath,
    ]);
    // Tamper with latest-<platform>.json after signing so Ed25519 verification must reject it before trusting JSON
    const latestFile = path.join(tamperedFeedDir, `latest-${platform}.json`);
    const rawLatest = fs.readFileSync(latestFile, 'utf8');
    fs.writeFileSync(latestFile, rawLatest.replace('"stable"', '"tampered"'));

    const downgradeFeedDir = path.join(sandbox.root, 'feed-downgrade');
    execUpdater(updaterBin, [
        'build-release',
        '--app-root', v190Dir,
        '--version', '1.9.0',
        '--platform', platform,
        '--out-dir', downgradeFeedDir,
        '--secret-key-file', secKeyPath,
    ]);

    const tamperedServer = await startFeedServer(t, tamperedFeedDir);
    const downgradeServer = await startFeedServer(t, downgradeFeedDir);

    const installedApp = path.join(sandbox.root, 'installed-2.0.0');
    fs.cpSync(v200Dir, installedApp, { recursive: true });
    const bundlePath = path.join(installedApp, 'lib', 'frontend', 'bundle.js');
    const mainPath = path.join(installedApp, 'main.cjs');
    const beforeBundleSha = sha256File(bundlePath);
    const beforeMainSha = sha256File(mainPath);

    // 1. Tampered signature rejected on both check and stage
    for (const subcmd of ['check', 'stage']) {
        const res = await run(
            ['update', subcmd, '--app-root', installedApp, '--feed-url', tamperedServer.url, '--trust-key', publicKeyHex, '--json'],
            { env: sandbox.env, cwd: sandbox.root },
        );
        assert.notEqual(res.code, 0);
        assert.equal(res.code, 1);
        assertNdjson(res);
        assert.equal(res.last.error.code, 'signature_invalid');
        assert.equal(sha256File(bundlePath), beforeBundleSha);
        assert.equal(fs.existsSync(path.join(installedApp, '.nodu-update')), false);
    }

    // 2. Downgrade feed rejected on stage with structured JSON error and untouched appRoot
    const downgradeStage = await run(
        ['update', 'stage', '--app-root', installedApp, '--feed-url', downgradeServer.url, '--trust-key', publicKeyHex, '--json'],
        { env: sandbox.env, cwd: sandbox.root },
    );
    assert.notEqual(downgradeStage.code, 0);
    assert.equal(downgradeStage.code, 1);
    assertNdjson(downgradeStage);
    assert.equal(downgradeStage.last.error.code, 'downgrade_rejected');
    assert.equal(sha256File(bundlePath), beforeBundleSha);
    assert.equal(fs.existsSync(path.join(installedApp, '.nodu-update', 'staging')), false);

    // 3. Coordinator busy blocks out_of_process_restart apply before touching any files, then succeeds once idle
    const backendFeedDir = path.join(sandbox.root, 'feed-backend');
    execUpdater(updaterBin, [
        'build-release',
        '--app-root', v202BackendDir,
        '--version', '2.0.2',
        '--platform', platform,
        '--prev-app-root', v200Dir,
        '--prev-version', '2.0.0',
        '--out-dir', backendFeedDir,
        '--secret-key-file', secKeyPath,
    ]);
    const backendServer = await startFeedServer(t, backendFeedDir);

    const stagedBackend = await run(
        ['update', 'stage', '--app-root', installedApp, '--feed-url', backendServer.url, '--trust-key', publicKeyHex, '--json'],
        { env: sandbox.env, cwd: sandbox.root },
    );
    assert.equal(stagedBackend.code, 0, stagedBackend.stderr);
    assert.equal(stagedBackend.last.result.strategy, 'out_of_process_restart');

    if (process.platform !== 'win32') {
        const endpoint = coordinatorEndpointForHome(sandbox.dacirHome);
        const sentinelFile = path.join(sandbox.dacirHome, 'update-maintenance.json');
        let coordinatorBusy = true;
        let coordinatorMode = 'normal';
        let shutdownCalls = 0;
        let sentinelObservedDuringDrain = false;
        const coordServer = net.createServer(socket => {
            createInterface({ input: socket }).on('line', line => {
                if (!line.trim()) return;
                if (coordinatorMode === 'malformed') {
                    socket.write('<<<not-valid-json-frame>>>\n');
                    return;
                }
                const req = JSON.parse(line);
                if (req.method === 'hello') {
                    if (coordinatorMode === 'versionMismatch') {
                        socket.write(JSON.stringify({ id: req.id, code: 'versionMismatch', error: '旧版协调服务协议不兼容' }) + '\n');
                        return;
                    }
                    if (coordinatorMode === 'serviceShuttingDown') {
                        socket.write(JSON.stringify({ id: req.id, code: 'serviceShuttingDown', error: '协调服务正在关闭' }) + '\n');
                        return;
                    }
                    if (coordinatorMode === 'serviceUpdating') {
                        socket.write(JSON.stringify({ id: req.id, code: 'serviceUpdating', error: '协调服务正在维护更新' }) + '\n');
                        return;
                    }
                    socket.write(JSON.stringify({ id: req.id, result: { protocol: 2, coreVersion: '2.0.0' } }) + '\n');
                } else if (req.method === 'updateReadiness') {
                    socket.write(
                        JSON.stringify({
                            id: req.id,
                            result: coordinatorBusy
                                ? { ready: false, busy: true, blockers: ['debug_active'], activeDebug: true }
                                : { ready: true, busy: false, blockers: [], activeDebug: false },
                        }) + '\n',
                    );
                } else if (req.method === 'shutdownIfIdle') {
                    shutdownCalls++;
                    sentinelObservedDuringDrain = fs.existsSync(sentinelFile);
                    if (coordinatorBusy || coordinatorMode === 'drainRefused') {
                        socket.write(
                            JSON.stringify({
                                id: req.id,
                                code: 'coordinatorBusy',
                                error: '协调服务正忙（在线调试正在进行）。',
                            }) + '\n',
                        );
                    } else {
                        socket.write(JSON.stringify({ id: req.id, result: { accepted: true, draining: true } }) + '\n');
                    }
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

        const busyApply = await run(
            ['update', 'apply', '--app-root', installedApp, '--plan', stagedBackend.last.result.planPath, '--trust-key', publicKeyHex, '--json'],
            { env: sandbox.env, cwd: sandbox.root },
        );
        assert.equal(busyApply.code, 1);
        assertNdjson(busyApply);
        assert.equal(busyApply.last.error.code, 'coordinatorBusy');
        assert.equal(sha256File(mainPath), beforeMainSha, 'main.cjs must remain untouched when coordinator is busy');

        // Fail-closed coordinator errors: versionMismatch, serviceShuttingDown, serviceUpdating, malformed frame, and drain refusal
        coordinatorBusy = false;
        for (const [mode, expectedCode] of [
            ['versionMismatch', 'versionMismatch'],
            ['serviceShuttingDown', 'serviceShuttingDown'],
            ['serviceUpdating', 'serviceUpdating'],
            ['malformed', 'malformed_ipc_frame'],
            ['drainRefused', 'coordinatorBusy'],
        ]) {
            coordinatorMode = mode;
            const blockedApply = await run(
                ['update', 'apply', '--app-root', installedApp, '--plan', stagedBackend.last.result.planPath, '--trust-key', publicKeyHex, '--json'],
                { env: sandbox.env, cwd: sandbox.root },
            );
            assert.notEqual(blockedApply.code, 0, `mode=${mode} must fail closed`);
            assertNdjson(blockedApply);
            assert.equal(blockedApply.last.error.code, expectedCode);
            assert.equal(sha256File(mainPath), beforeMainSha, `main.cjs must remain untouched on ${mode}`);
            assert.equal(fs.existsSync(sentinelFile), false, `refused/failed ${mode} must clean up update-maintenance.json`);
        }

        coordinatorMode = 'normal';
        sentinelObservedDuringDrain = false;
        const prevShutdownCalls = shutdownCalls;
        const idleApply = await run(
            ['update', 'apply', '--app-root', installedApp, '--plan', stagedBackend.last.result.planPath, '--trust-key', publicKeyHex, '--json'],
            { env: sandbox.env, cwd: sandbox.root },
        );
        assert.equal(idleApply.code, 0, idleApply.stderr);
        assert.equal(shutdownCalls, prevShutdownCalls + 1);
        assert.equal(sentinelObservedDuringDrain, true, 'update-maintenance.json must exist before shutdownIfIdle runs');
        assert.equal(fs.existsSync(sentinelFile), false, 'update-maintenance.json must be cleaned up after CLI apply finishes');
        assert.equal(idleApply.last.result.appliedVersion, '2.0.2');
        assert.match(fs.readFileSync(mainPath, 'utf8'), /v2\.0\.2/);
    }
});

test('plan containment, SemVer 2.0.0 ordering, stale/downgrade plan rejection, and package.json Backend classification', async t => {
    // 1. SemVer 2.0.0 numeric + dot-identifier ordering
    assert.ok(compareSemver('2.0.1-alpha.2', '2.0.1-alpha.10') < 0);
    assert.ok(compareSemver('2.0.1-1', '2.0.1-alpha') < 0);
    assert.ok(compareSemver('2.0.1-alpha', '2.0.1-alpha.1') < 0);
    assert.ok(compareSemver('2.0.1-rc.1', '2.0.1') < 0);
    assert.equal(compareSemver('2.0.1+build.1', '2.0.1+build.2'), 0);

    // 2. package.json is classified as Backend (never Frontend hot-reload)
    assert.equal(classifyPayloadLayer('package.json'), 'Backend');

    const sandbox = makeTempSandbox(t);
    const updaterBin = resolveUpdaterBin({ env: sandbox.env });
    const platform = resolveUpdatePlatform(sandbox.env);
    const keyDir = path.join(sandbox.root, 'keys');
    const pubKeyPath = path.join(keyDir, 'release.pub');
    const secKeyPath = path.join(keyDir, 'release.key');
    const { publicKeyHex } = execUpdater(updaterBin, ['keygen', '--out-public', pubKeyPath, '--out-secret', secKeyPath]);

    const v200Dir = path.join(sandbox.root, 'pkg-2.0.0');
    const v201PkgOnlyDir = path.join(sandbox.root, 'pkg-2.0.1');
    writeAppTree(v200Dir, { version: '2.0.0', packageVersion: '2.0.0', buttonLabel: 'Same Button' });
    writeAppTree(v201PkgOnlyDir, { version: '2.0.1', packageVersion: '2.0.1', buttonLabel: 'Same Button' });

    const pkgFeedDir = path.join(sandbox.root, 'feed-pkg');
    execUpdater(updaterBin, [
        'build-release',
        '--app-root', v201PkgOnlyDir,
        '--version', '2.0.1',
        '--platform', platform,
        '--prev-app-root', v200Dir,
        '--prev-version', '2.0.0',
        '--out-dir', pkgFeedDir,
        '--secret-key-file', secKeyPath,
    ]);
    const pkgServer = await startFeedServer(t, pkgFeedDir);

    const installedApp = path.join(sandbox.root, 'installed-pkg-app');
    fs.cpSync(v200Dir, installedApp, { recursive: true });

    // Once native nodu-updater is rebuilt with R1's Backend classification for package.json,
    // verify native `nodu update check` also reports `out_of_process_restart`.
    if (
        supportsUpdaterSubcommandFlag(updaterBin, 'apply', '--cleanup-sentinel')
        || supportsUpdaterSubcommandFlag(updaterBin, 'apply', '--app-root')
        || supportsUpdaterSubcommandFlag(updaterBin, 'keygen', '--print-secret')
    ) {
        const pkgCheck = await run(
            ['update', 'check', '--app-root', installedApp, '--feed-url', pkgServer.url, '--trust-key', publicKeyHex, '--json'],
            { env: sandbox.env, cwd: sandbox.root },
        );
        assert.equal(pkgCheck.code, 0, pkgCheck.stderr);
        assert.equal(pkgCheck.last.result.strategy, 'out_of_process_restart');
    }

    const staged = await run(
        ['update', 'stage', '--app-root', installedApp, '--feed-url', pkgServer.url, '--trust-key', publicKeyHex, '--json'],
        { env: sandbox.env, cwd: sandbox.root },
    );
    assert.equal(staged.code, 0, staged.stderr);
    const planPath = staged.last.result.planPath;
    const originalPlan = JSON.parse(fs.readFileSync(planPath, 'utf8'));

    // 3. Reject `--plan` located outside `<installedApp>/.nodu-update/staging/`
    const outsidePlan = path.join(sandbox.root, 'outside-stage-plan.json');
    fs.writeFileSync(outsidePlan, JSON.stringify(originalPlan, null, 2));
    const outsideAttempt = await run(
        ['update', 'apply', '--app-root', installedApp, '--plan', outsidePlan, '--trust-key', publicKeyHex, '--json'],
        { env: sandbox.env, cwd: sandbox.root },
    );
    assert.equal(outsideAttempt.code, 1);
    assert.equal(outsideAttempt.last.error.code, 'path_escape');

    // 4. Reject tampered `plan.appRoot` pointing to a different directory
    const otherApp = path.join(sandbox.root, 'victim-app');
    fs.cpSync(v200Dir, otherApp, { recursive: true });
    fs.writeFileSync(planPath, JSON.stringify({ ...originalPlan, appRoot: otherApp }, null, 2));
    const mismatchedRootAttempt = await run(
        ['update', 'apply', '--app-root', installedApp, '--plan', planPath, '--trust-key', publicKeyHex, '--json'],
        { env: sandbox.env, cwd: sandbox.root },
    );
    assert.equal(mismatchedRootAttempt.code, 1);
    assert.equal(mismatchedRootAttempt.last.error.code, 'path_escape');

    // 5. Reject stale/downgrade plan when installed version is already >= targetVersion or != sourceVersion
    fs.writeFileSync(planPath, JSON.stringify(originalPlan, null, 2));
    fs.writeFileSync(
        path.join(installedApp, 'build-info.json'),
        JSON.stringify({ version: '2.0.2', profile: 'full' }, null, 2) + '\n',
    );
    const staleAttempt = await run(
        ['update', 'apply', '--app-root', installedApp, '--plan', planPath, '--trust-key', publicKeyHex, '--json'],
        { env: sandbox.env, cwd: sandbox.root },
    );
    assert.equal(staleAttempt.code, 1);
    assert.equal(staleAttempt.last.error.code, 'downgrade_rejected');
});

test('MCP self-update exclusion contract: zero self-update tools exist or can be called in default or --allow-device-write modes', async t => {
    const FORBIDDEN_TOOL_NAMES = [
        'nodu_update',
        'update',
        'nodu_self_update',
        'nodu_update_check',
        'nodu_update_stage',
        'nodu_update_apply',
        'nodu_upgrade',
    ];

    // Static registry inspection on `TOOLS`
    for (const tool of TOOLS) {
        assert.equal(
            /(^|_)(update|self_update|upgrade)($|_)/i.test(tool.name),
            false,
            `MCP TOOLS registry must never include application self-update tool ${tool.name}`,
        );
    }

    const sandbox = makeTempSandbox(t);
    const startMcpSubprocess = args => {
        const child = spawn(process.execPath, [bundledCli, 'mcp', ...args], {
            cwd: sandbox.root,
            env: { ...process.env, ...sandbox.env, ELECTRON_RUN_AS_NODE: '1' },
            stdio: ['pipe', 'pipe', 'pipe'],
        });
        let seq = 0;
        let stderr = '';
        const waiting = new Map();
        createInterface({ input: child.stdout }).on('line', line => {
            if (!line.trim()) return;
            const msg = JSON.parse(line);
            if (msg.id !== undefined && waiting.has(msg.id)) {
                waiting.get(msg.id)(msg);
                waiting.delete(msg.id);
            }
        });
        child.stderr.on('data', chunk => { stderr += chunk; });
        const exited = new Promise(resolve => child.once('exit', code => resolve(code)));
        t.after(() => { if (child.exitCode === null) child.kill(); });

        const request = (method, params) => {
            const id = ++seq;
            child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id, method, ...(params !== undefined ? { params } : {}) }) + '\n');
            return new Promise((resolve, reject) => {
                const timer = setTimeout(() => reject(new Error(`MCP timeout on ${method}; stderr:\n${stderr}`)), 30_000);
                waiting.set(id, msg => {
                    clearTimeout(timer);
                    resolve(msg);
                });
            });
        };
        const notify = (method, params) => {
            child.stdin.write(JSON.stringify({ jsonrpc: '2.0', method, ...(params ? { params } : {}) }) + '\n');
        };
        const close = async () => {
            child.stdin.end();
            return exited;
        };
        return { request, notify, close };
    };

    for (const modeArgs of [[], ['--allow-device-write'], ['--allow-device-write', '--confirm-compatible']]) {
        const mcp = startMcpSubprocess(modeArgs);
        const init = await mcp.request('initialize', {
            protocolVersion: '2025-06-18',
            capabilities: {},
            clientInfo: { name: 'cli-update-security-test', version: '1.0.0' },
        });
        assert.ok(init.result, `initialize failed for mode ${modeArgs.join(' ')}`);
        mcp.notify('notifications/initialized');

        const listed = await mcp.request('tools/list', {});
        const names = listed.result.tools.map(tool => tool.name);

        // With --allow-device-write, device write tools like nodu_flash ARE exposed, while self-update tools MUST NOT be.
        if (modeArgs.includes('--allow-device-write')) {
            assert.ok(names.includes('nodu_flash'), 'device write mode must expose nodu_flash');
        } else {
            assert.equal(names.includes('nodu_flash'), false, 'read-only mode must hide nodu_flash');
        }

        for (const name of names) {
            assert.equal(
                /update|upgrade|trust_key/i.test(name),
                false,
                `MCP tools/list (${modeArgs.join(' ') || 'default'}) exposed forbidden tool: ${name}`,
            );
        }
        for (const forbidden of FORBIDDEN_TOOL_NAMES) {
            assert.equal(names.includes(forbidden), false, `${forbidden} must not appear in tools/list`);
            const callAttempt = await mcp.request('tools/call', { name: forbidden, arguments: {} });
            assert.ok(callAttempt.error, `tools/call for ${forbidden} must return a JSON-RPC error`);
            assert.equal(callAttempt.error.code, -32602, `expected -32602 for unknown tool ${forbidden}`);
        }

        assert.equal(await mcp.close(), 0);
    }
});

test('Mac CLI isolates signed app updates, finds plans and retains Electron entitlements', {
    skip: process.platform !== 'darwin',
}, async t => {
    const { root, env } = makeTempSandbox(t);
    const bin = resolveUpdaterBin();
    env.NODU_UPDATER_BIN = bin;
    const key = path.join(root, 'release.key');
    const { publicKeyHex } = execUpdater(bin, [
        'keygen', '--out-public', path.join(root, 'release.pub'), '--out-secret', key,
    ]);
    const previous = path.join(root, 'previous');
    const target = path.join(root, 'target');
    writeAppTree(previous, { version: '2.0.0', buttonLabel: 'Upload' });
    writeAppTree(target, { version: '2.0.1', packageVersion: '2.0.0', buttonLabel: 'Flash' });
    const feedDir = path.join(root, 'feed');
    execUpdater(bin, [
        'build-release', '--app-root', target, '--version', '2.0.1', '--platform', resolveUpdatePlatform(env),
        '--prev-app-root', previous, '--prev-version', '2.0.0', '--out-dir', feedDir, '--secret-key-file', key,
    ]);
    const feed = await startFeedServer(t, feedDir);
    const runCli = args => run(['update', ...args, '--trust-key', publicKeyHex, '--json'], { env, cwd: root });
    const main = path.join(root, 'Nodu');
    execFileSync('/usr/bin/cc', ['-x', 'c', '-', '-o', main], { input: 'int main(void) { return 0; }\n' });
    const codesign = (...args) => execFileSync('/usr/bin/codesign', args, {
        encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'],
    });
    const getRights = bundle => codesign('-d', '--entitlements', '-', '--xml', bundle);
    for (const explicit of [false, true]) {
        const name = explicit ? '演示 Nodu.app' : 'Nodu.app';
        const bundle = path.join(root, name);
        const contents = path.join(bundle, 'Contents');
        const app = path.join(contents, 'Resources', 'app');
        fs.cpSync(previous, app, { recursive: true });
        fs.mkdirSync(path.join(contents, 'MacOS'));
        fs.copyFileSync(main, path.join(contents, 'MacOS', 'Nodu'));
        fs.writeFileSync(path.join(contents, 'Info.plist'), [
            '<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>',
            '<key>CFBundleExecutable</key><string>Nodu</string>',
            '<key>CFBundleIdentifier</key><string>org.scope.studio</string>',
            '<key>CFBundlePackageType</key><string>APPL</string></dict></plist>',
        ].join(''));
        codesign('--force', '--sign', '-', '--entitlements', path.resolve(__dirname, '../../scripts/package-entitlements.plist'), bundle);
        const verify = () => codesign('--verify', '--deep', '--strict', bundle);
        verify();
        const rights = getRights(bundle);
        assert.match(rights, /allow-jit/);
        assert.match(rights, /allow-unsigned-executable-memory/);
        const state = path.join(root, '.nodu-update', name + '.state');
        const stage = await runCli(['stage', '--app-root', app, '--feed-url', feed.url]);
        assert.equal(stage.code, 0, stage.stderr + stage.stdout);
        const plan = stage.last.result.planPath;
        assert.equal(plan, path.join(state, 'staging', 'tx-2.0.1', 'stage-plan.json'));
        assert.equal(fs.existsSync(path.join(app, '.nodu-update')), false);
        verify();
        const otherState = path.join(root, '.nodu-update', name + '.other.state');
        fs.renameSync(state, otherState);
        fs.symlinkSync(otherState, state);
        try {
            const redirected = await runCli(['apply', '--app-root', app, ...(explicit ? ['--plan', plan] : [])]);
            assert.equal(redirected.last.error.code, 'path_escape');
        } finally {
            fs.unlinkSync(state);
            fs.renameSync(otherState, state);
        }
        const applyArgs = ['apply', '--plan', plan, '--app-root', app, '--trust-public-key-hex', publicKeyHex];
        for (const flags of [['--signature-mode', 'preserve'], ['--bundle-root', root, '--signature-mode', 'ad-hoc']]) {
            assert.throws(() => execFileSync(bin, [...applyArgs, ...flags, '--json'], { stdio: 'pipe' }));
            verify();
            assert.equal(fs.existsSync(plan), true);
        }
        const unexpected = path.join(contents, 'Resources', 'unsealed.txt');
        fs.writeFileSync(unexpected, 'not part of this installation');
        assert.throws(() => execFileSync(bin, [...applyArgs, '--json'], { stdio: 'pipe' }));
        fs.unlinkSync(unexpected);
        verify();
        assert.equal(fs.existsSync(plan), true);
        const applied = await runCli(['apply', '--app-root', app, ...(explicit ? ['--plan', plan] : [])]);
        assert.equal(applied.code, 0, applied.stderr + applied.stdout);
        assert.equal(applied.last.result.receiptPath, path.join(state, 'last-result.json'));
        assert.equal(applied.last.result.appliedVersion, '2.0.1');
        assert.equal(fs.existsSync(plan), false);
        assert.equal(fs.existsSync(path.join(app, '.nodu-update')), false);
        assert.equal(getRights(bundle), rights);
        verify();
    }
});
