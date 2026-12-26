// SPDX-License-Identifier: MIT
'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const http = require('node:http');
const os = require('node:os');
const path = require('node:path');
const crypto = require('node:crypto');
const util = require('node:util');
const { execFile, execFileSync } = require('node:child_process');

const execFileAsync = util.promisify(execFile);

const { buildUpdateRelease, findUpdaterBinary } = require('./build-update-release.cjs');

const sha256File = filePath =>
    crypto.createHash('sha256').update(fs.readFileSync(filePath)).digest('hex');

function hostPlatformTuple() {
    const plat = process.platform === 'win32' ? 'win32' : process.platform;
    return `${plat}-${process.arch}`;
}

function makeRealisticBundleJs(buttonLabel) {
    // Deterministic 4 MiB realistic JS bundle fixture so rolling-hash delta
    // exercises real multi-megabyte offset shifts when buttonLabel length changes.
    const chunks = [];
    for (let i = 0; i < 4096; i++) {
        chunks.push(
            `function mod_${i}(state){return state+${i}*31+"stm32f103c8t6_hal_gpio_toggle_${i}";}\n`
        );
        if (i === 2048) {
            chunks.push(`const CREATE_PROJECT_BTN = ${JSON.stringify(buttonLabel)};\n`);
        }
    }
    return Buffer.from(chunks.join(''), 'utf8');
}

function writePortableFixture(portableRoot, { version, buttonLabel, sidecarTag, runtimeVersion = '42.8.0' }) {
    const appRoot = path.join(portableRoot, 'resources', 'app');
    fs.mkdirSync(path.join(appRoot, 'lib', 'frontend'), { recursive: true });
    fs.mkdirSync(path.join(appRoot, 'lib', 'backend'), { recursive: true });
    fs.mkdirSync(
        path.join(appRoot, 'node_modules', '@scope', 'studio-extension', 'resources', 'toolkits'),
        { recursive: true }
    );
    fs.mkdirSync(
        path.join(appRoot, 'node_modules', '@scope', 'studio-extension', 'resources', 'bin'),
        { recursive: true }
    );

    fs.writeFileSync(path.join(portableRoot, 'version'), `${runtimeVersion}\n`, 'utf8');
    fs.writeFileSync(
        path.join(appRoot, 'package.json'),
        JSON.stringify({ name: 'nodu-ide', productName: 'Nodu', version: '2.0.0' }, null, 2) + '\n',
        'utf8'
    );
    fs.writeFileSync(
        path.join(appRoot, 'build-info.json'),
        JSON.stringify({ version, runtimeVersion, channel: 'stable' }, null, 2) + '\n',
        'utf8'
    );
    fs.writeFileSync(path.join(appRoot, 'LICENSE'), 'MIT License\n', 'utf8');
    fs.writeFileSync(
        path.join(appRoot, 'lib', 'frontend', 'bundle.js'),
        makeRealisticBundleJs(buttonLabel)
    );
    fs.writeFileSync(
        path.join(appRoot, 'lib', 'frontend', 'bundle.css'),
        '.nodu-btn{background:#2F5BFF;color:#FFFFFF;}\n',
        'utf8'
    );
    fs.writeFileSync(
        path.join(appRoot, 'lib', 'backend', 'main.js'),
        'module.exports = { boot: () => "nodu-backend-v2" };\n',
        'utf8'
    );

    // 1 MiB invariant offline toolkit artifact (must incur 0 blob downloads across updates)
    const toolkitBin = Buffer.alloc(1024 * 1024, 0x5a);
    fs.writeFileSync(
        path.join(
            appRoot,
            'node_modules',
            '@scope',
            'studio-extension',
            'resources',
            'toolkits',
            'arm-none-eabi-gcc'
        ),
        toolkitBin
    );

    const sidecarPath = path.join(
        appRoot,
        'node_modules',
        '@scope',
        'studio-extension',
        'resources',
        'bin',
        'nodu-sidecar-mock'
    );
    fs.writeFileSync(sidecarPath, `#!/bin/sh\necho "${sidecarTag}"\n`, { mode: 0o755 });

    // Windows-style sibling/in-root Data directories that MUST remain 100% untouched
    const siblingDataFile = path.join(portableRoot, 'Data', 'projects', 'blink', 'main.c');
    fs.mkdirSync(path.dirname(siblingDataFile), { recursive: true });
    fs.writeFileSync(siblingDataFile, 'int main(void) { return 0; }\n', 'utf8');

    const innerDataFile = path.join(appRoot, 'Data', 'calibration', 'hx711.json');
    fs.mkdirSync(path.dirname(innerDataFile), { recursive: true });
    fs.writeFileSync(innerDataFile, '{"tare":124.6,"locked":true}\n', 'utf8');

    return { appRoot, siblingDataFile, innerDataFile, sidecarPath };
}

function startStaticFeedServer(feedDir) {
    const requests = [];
    const server = http.createServer((req, res) => {
        const reqPath = (req.url || '/').split('?')[0];
        requests.push(reqPath);
        const rel = reqPath.replace(/^\/+/, '');
        const full = path.resolve(feedDir, rel);
        if (!full.startsWith(path.resolve(feedDir) + path.sep) || !fs.existsSync(full) || !fs.statSync(full).isFile()) {
            res.writeHead(404);
            res.end('Not Found');
            return;
        }
        const isMutableLatest = /^latest-.*\.json(?:\.sig)?$/.test(path.basename(full));
        res.writeHead(200, {
            'Cache-Control': isMutableLatest ? 'no-cache' : 'public, max-age=31536000, immutable',
        });
        fs.createReadStream(full).pipe(res);
    });
    return new Promise(resolve => {
        server.listen(0, '127.0.0.1', () => {
            const { port } = server.address();
            resolve({
                url: `http://127.0.0.1:${port}`,
                requests,
                close: () => new Promise(done => server.close(() => done())),
            });
        });
    });
}

test('E2E sandbox rehearsal: (a) 2.0.0->2.0.1 UI button text <10KB FrontendReload & (b) 2.0.1->2.0.2 OutOfProcessRestart + Data protection + 100% fault rollback', async t => {
    const sandbox = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-e2e-sandbox-'));
    t.after(() => fs.rmSync(sandbox, { recursive: true, force: true }));

    const updaterBin = findUpdaterBinary({ desktopRoot: path.resolve(__dirname, '..') });
    const platform = hostPlatformTuple();

    // 1. Generate offline Ed25519 signing keypair outside repository with 0600 permissions
    const pubKeyPath = path.join(sandbox, 'keys', 'release.pub');
    const secKeyPath = path.join(sandbox, 'keys', 'release.key');
    const keygenOut = JSON.parse(
        execFileSync(
            updaterBin,
            ['keygen', '--out-public', pubKeyPath, '--out-secret', secKeyPath, '--json'],
            { encoding: 'utf8' }
        ).trim()
    );
    assert.equal(keygenOut.ok, true);
    assert.equal(keygenOut.secretPkcs8Hex, undefined, 'keygen --out-secret must redact secret key from stdout');
    const trustPublicKeyHex = fs.readFileSync(pubKeyPath, 'utf8').trim();
    assert.match(trustPublicKeyHex, /^[0-9a-f]{64}$/);

    // 2. Prepare v2.0.0 (installed live sandbox), v2.0.1 (UI button label edit only), and v2.0.2 (native sidecar + package.json update)
    const liveInstall = writePortableFixture(path.join(sandbox, 'live-install'), {
        version: '2.0.0',
        buttonLabel: '创建项目',
        sidecarTag: 'sidecar-2.0.0',
    });
    const rel200 = writePortableFixture(path.join(sandbox, 'build-2.0.0'), {
        version: '2.0.0',
        buttonLabel: '创建项目',
        sidecarTag: 'sidecar-2.0.0',
    });
    const rel201 = writePortableFixture(path.join(sandbox, 'build-2.0.1'), {
        version: '2.0.1',
        buttonLabel: '立即创建 STM32 工程',
        sidecarTag: 'sidecar-2.0.0',
    });
    const rel202 = writePortableFixture(path.join(sandbox, 'build-2.0.2'), {
        version: '2.0.2',
        buttonLabel: '立即创建 STM32 工程',
        sidecarTag: 'sidecar-2.0.2-native-upgrade',
    });
    fs.writeFileSync(
        path.join(rel202.appRoot, 'package.json'),
        JSON.stringify({ name: 'nodu-ide', productName: 'Nodu', version: '2.0.2' }, null, 2) + '\n',
        'utf8'
    );

    const feedDir = path.join(sandbox, 'feed-dl-nodu');

    // Verify Windows portable outer container (`D:\Nodu` with `resources/app` + sibling `Data/`)
    // packages cleanly for `win32-x64` and excludes both sibling and in-root `Data/**`.
    const winFeedDir = path.join(sandbox, 'feed-win32-check');
    const pubWin = buildUpdateRelease({
        input: path.join(sandbox, 'build-2.0.0'),
        platform: 'win32-x64',
        version: '2.0.0',
        outDir: winFeedDir,
        secretKeyFile: secKeyPath,
        updaterBin,
    });
    assert.equal(pubWin.version, '2.0.0');
    const baseCopy = path.join(sandbox, 'base-2.0.0');
    fs.cpSync(path.join(sandbox, 'build-2.0.0'), baseCopy, { recursive: true });
    const baseInfo = path.join(baseCopy, 'resources', 'app', 'build-info.json');
    fs.writeFileSync(baseInfo, JSON.stringify({ ...JSON.parse(fs.readFileSync(baseInfo, 'utf8')), profile: 'base' }));
    const pubBase = buildUpdateRelease({
        input: baseCopy,
        platform: 'win32-x64',
        outDir: winFeedDir,
        secretKeyFile: secKeyPath,
        updaterBin,
    });
    assert.equal(pubBase.platform, 'win32-x64-base');
    for (const platform of ['win32-x64', 'win32-x64-base']) {
        const index = JSON.parse(fs.readFileSync(path.join(winFeedDir, `latest-${platform}.json`), 'utf8'));
        assert.equal(index.platform, platform);
        assert.equal(index.manifestUrl, `manifests/manifest-2.0.0-${platform}.json`);
    }
    const winManifest = JSON.parse(
        fs.readFileSync(path.join(winFeedDir, 'manifests', 'manifest-2.0.0-win32-x64.json'), 'utf8')
    );
    assert.equal(
        Object.keys(winManifest.files).some(k => k.toLowerCase().startsWith('data/')),
        false,
        'Windows portable release manifest must never include Data/**'
    );

    // Publish 2.0.0 baseline & 2.0.0 -> 2.0.1 UI button-label incremental release for host platform
    const pub200 = buildUpdateRelease({
        input: rel200.appRoot,
        platform,
        version: '2.0.0',
        outDir: feedDir,
        secretKeyFile: secKeyPath,
        updaterBin,
    });
    assert.equal(pub200.version, '2.0.0');

    const pub201 = buildUpdateRelease({
        input: rel201.appRoot,
        prevInput: rel200.appRoot,
        platform,
        version: '2.0.1',
        prevVersion: '2.0.0',
        outDir: feedDir,
        secretKeyFile: secKeyPath,
        notes: 'UI 按钮文案优化',
        updaterBin,
    });
    const pak201Path = path.join(feedDir, 'patches', `patch-2.0.0-to-2.0.1-${platform}.pak`);
    const pak201Size = fs.statSync(pak201Path).size;
    assert.ok(
        pak201Size < 10 * 1024,
        `Expected 4 MiB bundle UI button edit patch < 10 KB, got ${pak201Size} bytes`
    );
    assert.ok(pub201, '2.0.1 release metadata returned');

    const feedServer = await startStaticFeedServer(feedDir);
    t.after(() => feedServer.close());

    // ==================== SCENARIO (a): 2.0.0 -> 2.0.1 UI Button Text FrontendReload ====================
    const { NoduElectronUpdater } = require('../scope-extension/lib/electron-main/nodu-electron-updater');
    let reloadCount = 0;
    let quitCount = 0;
    const bundleBeforeInode = fs.statSync(path.join(liveInstall.appRoot, 'lib', 'frontend', 'bundle.js')).ino;

    const electronUpdater = new NoduElectronUpdater({
        isPackaged: true,
        appRoot: liveInstall.appRoot,
        currentVersion: '2.0.0',
        runtimeVersion: '42.8.0',
        platform,
        feedUrl: feedServer.url,
        trustPublicKeyHex,
        allowCustomTrustKey: true,
        updaterBin,
        reloadWindows: () => {
            reloadCount += 1;
        },
        quitApp: () => {
            quitCount += 1;
        },
    });

    const stagedSnap = await electronUpdater.checkAndStage({ manual: true });
    assert.equal(stagedSnap.phase, 'ready');
    assert.equal(stagedSnap.targetVersion, '2.0.1');
    assert.equal(stagedSnap.strategy, 'frontend_reload');
    assert.ok(
        stagedSnap.downloadedBytes > 0 && stagedSnap.downloadedBytes < 10 * 1024,
        `Expected <10 KB downloaded, got ${stagedSnap.downloadedBytes}`
    );
    assert.equal(
        feedServer.requests.filter(u => u.includes('/blobs/')).length,
        0,
        'Unchanged 1 MiB toolkit and sidecar must incur 0 /blobs/ HTTP downloads'
    );

    const applied201 = await electronUpdater.applyStaged();
    assert.equal(applied201.phase, 'up_to_date');
    assert.equal(applied201.currentVersion, '2.0.1');
    assert.equal(reloadCount, 1, 'FrontendReload must trigger renderer reloadIgnoringCache');
    assert.equal(quitCount, 0, 'FrontendReload must NOT quit Electron');

    const liveBundlePath = path.join(liveInstall.appRoot, 'lib', 'frontend', 'bundle.js');
    assert.ok(fs.readFileSync(liveBundlePath, 'utf8').includes('立即创建 STM32 工程'));
    if (process.platform !== 'win32') {
        assert.notEqual(
            fs.statSync(liveBundlePath).ino,
            bundleBeforeInode,
            'Atomic rename must place a fresh inode'
        );
    }

    // ==================== SCENARIO (b): 2.0.1 -> 2.0.2 Native Sidecar + Fault Rollback + OutOfProcess Apply ====================
    buildUpdateRelease({
        input: rel202.appRoot,
        prevInput: rel201.appRoot,
        platform,
        version: '2.0.2',
        prevVersion: '2.0.1',
        outDir: feedDir,
        secretKeyFile: secKeyPath,
        notes: '原生侧车升级',
        updaterBin,
    });

    const cliBundle = path.resolve(__dirname, '../scope-extension/resources/cli/nodu-cli.cjs');
    const dacirHome = path.join(sandbox, 'dacir-home');
    fs.mkdirSync(dacirHome, { recursive: true });
    const cliEnv = {
        ...process.env,
        NODU_DACIR_HOME: dacirHome,
        NODU_EMBEDDED_HOME: dacirHome,
        NODU_UPDATER_BIN: updaterBin,
        NODU_UPDATE_PLATFORM: platform,
        NODU_UPDATER_ALLOW_TEST_KEY: '1',
    };

    // Stage 2.0.1 -> 2.0.2 via `nodu update stage --json` (async so in-process feedServer event loop stays live)
    const { stdout: stageCliRaw } = await execFileAsync(
        process.execPath,
        [
            cliBundle,
            'update',
            'stage',
            '--app-root',
            liveInstall.appRoot,
            '--feed-url',
            feedServer.url,
            '--trust-key',
            trustPublicKeyHex,
            '--json',
        ],
        { encoding: 'utf8', env: cliEnv }
    );
    const stageCliLines = stageCliRaw.trim().split('\n').map(l => JSON.parse(l));
    const stageRes = stageCliLines.at(-1).result;
    assert.equal(stageRes.ok, true);
    assert.equal(stageRes.targetVersion, '2.0.2');
    assert.equal(stageRes.strategy, 'out_of_process_restart');

    // Snapshot every 2.0.1 file digest before injecting mid-swap failure
    const preFaultDigests = {
        bundle: sha256File(liveBundlePath),
        sidecar: sha256File(liveInstall.sidecarPath),
        pkg: sha256File(path.join(liveInstall.appRoot, 'package.json')),
        buildInfo: sha256File(path.join(liveInstall.appRoot, 'build-info.json')),
        siblingData: sha256File(liveInstall.siblingDataFile),
        innerData: sha256File(liveInstall.innerDataFile),
    };

    const relaunchMarker = path.join(sandbox, 'rollback-relaunched.txt');
    const fakeRelaunchScript = path.join(sandbox, 'fake-relaunch.sh');
    if (process.platform !== 'win32') {
        fs.writeFileSync(
            fakeRelaunchScript,
            `#!/bin/sh\necho "relaunched-after-rollback" > "${relaunchMarker}"\n`,
            { mode: 0o755 }
        );
    }

    // Inject deterministic mid-swap failure after 1 file mutation -> must 100% roll back to 2.0.1!
    // Invoke `/bin/sh <script>` so concurrent `node --test` worker forks never trigger Unix ETXTBSY
    // on the freshly written script fd.
    let faultFailedAsExpected = false;
    try {
        await execFileAsync(
            updaterBin,
            [
                'apply',
                '--plan',
                stageRes.planPath,
                '--app-root',
                liveInstall.appRoot,
                '--trust-public-key-hex',
                trustPublicKeyHex,
                '--inject-fail-after',
                '1',
                ...(process.platform !== 'win32'
                    ? ['--relaunch-bin', '/bin/sh', '--relaunch-arg', fakeRelaunchScript]
                    : []),
                '--json',
            ],
            { encoding: 'utf8', env: cliEnv }
        );
    } catch (err) {
        faultFailedAsExpected = true;
        const parsedErr = JSON.parse(String(err.stdout || '').trim());
        assert.equal(parsedErr.ok, false);
        assert.equal(parsedErr.code, 'swap_rolled_back');
    }
    assert.equal(faultFailedAsExpected, true, 'Injected mid-swap fault must fail closed and roll back');

    // Verify 100% byte-for-byte restoration of 2.0.1 + receipt + Data preservation + rollback relaunch!
    assert.equal(sha256File(liveBundlePath), preFaultDigests.bundle);
    assert.equal(sha256File(liveInstall.sidecarPath), preFaultDigests.sidecar);
    assert.equal(sha256File(path.join(liveInstall.appRoot, 'package.json')), preFaultDigests.pkg);
    assert.equal(sha256File(path.join(liveInstall.appRoot, 'build-info.json')), preFaultDigests.buildInfo);
    assert.equal(sha256File(liveInstall.siblingDataFile), preFaultDigests.siblingData);
    assert.equal(sha256File(liveInstall.innerDataFile), preFaultDigests.innerData);

    const rollbackReceipt = JSON.parse(
        fs.readFileSync(path.join(liveInstall.appRoot, '.nodu-update', 'last-result.json'), 'utf8')
    );
    assert.equal(rollbackReceipt.ok, false);
    assert.equal(rollbackReceipt.rolledBack, true);
    assert.equal(rollbackReceipt.relaunchWarning, undefined);

    if (process.platform !== 'win32') {
        for (let i = 0; i < 125 && !fs.existsSync(relaunchMarker); i++) {
            await new Promise(r => setTimeout(r, 40));
        }
        assert.equal(
            fs.existsSync(relaunchMarker),
            true,
            'Restored application must be relaunched after mid-swap rollback'
        );
    }

    // Re-stage and perform real clean `nodu update apply --json` (isolated 0700 out-of-process runner) to 2.0.2
    await execFileAsync(
        process.execPath,
        [
            cliBundle,
            'update',
            'stage',
            '--app-root',
            liveInstall.appRoot,
            '--feed-url',
            feedServer.url,
            '--trust-key',
            trustPublicKeyHex,
            '--json',
        ],
        { encoding: 'utf8', env: cliEnv }
    );

    const { stdout: applyCliRaw } = await execFileAsync(
        process.execPath,
        [
            cliBundle,
            'update',
            'apply',
            '--app-root',
            liveInstall.appRoot,
            '--trust-key',
            trustPublicKeyHex,
            '--json',
        ],
        { encoding: 'utf8', env: cliEnv }
    );
    const applyRes = applyCliRaw
        .trim()
        .split('\n')
        .map(l => JSON.parse(l))
        .at(-1).result;
    assert.equal(applyRes.ok, true);
    assert.equal(applyRes.appliedVersion, '2.0.2');
    assert.equal(applyRes.strategy, 'out_of_process_restart');

    assert.ok(fs.readFileSync(liveInstall.sidecarPath, 'utf8').includes('sidecar-2.0.2-native-upgrade'));
    assert.equal(
        JSON.parse(fs.readFileSync(path.join(liveInstall.appRoot, 'package.json'), 'utf8')).version,
        '2.0.2'
    );
    // Windows-style Data directories (both sibling and in-root) MUST remain 100% intact
    assert.equal(sha256File(liveInstall.siblingDataFile), preFaultDigests.siblingData);
    assert.equal(sha256File(liveInstall.innerDataFile), preFaultDigests.innerData);
});
