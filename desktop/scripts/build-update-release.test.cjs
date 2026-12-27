// SPDX-License-Identifier: MIT
'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const zlib = require('node:zlib');

const {
    MAX_SCAN_DEPTH,
    buildUpdateRelease,
    classifyPayloadLayer,
    resolveAppPayloadRoot,
    resolveSigningKey,
    findUpdaterBinary,
    scanPayloadLayers,
} = require('./build-update-release.cjs');

const REPO_ROOT = path.resolve(__dirname, '..', '..');
const SCRIPT_PATH = path.join(__dirname, 'build-update-release.cjs');

function makeTempDir(t, prefix = 'nodu-rel-test-') {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
    t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
    return dir;
}

function writeFile(targetPath, content, mode) {
    fs.mkdirSync(path.dirname(targetPath), { recursive: true });
    fs.writeFileSync(targetPath, content);
    if (mode !== undefined && process.platform !== 'win32') {
        fs.chmodSync(targetPath, mode);
    }
}

function populatePayloadTree(payloadRoot, options = {}) {
    const version = options.version || '2.0.0';
    const packageVersion = options.packageVersion || version;
    const buttonLabel = options.buttonLabel || '编译并下载';
    const sidecarTag = options.sidecarTag || 'nodu-embedded-v1';

    writeFile(
        path.join(payloadRoot, 'package.json'),
        JSON.stringify({
            name: 'nodu-ide',
            productName: '见微 Nodu',
            version: packageVersion,
            license: 'MIT',
            main: 'main.cjs',
            ...(options.packageExtra || {}),
        }, null, 2) + '\n'
    );
    if (options.buildInfo !== false) {
        writeFile(
            path.join(payloadRoot, 'build-info.json'),
            JSON.stringify({
                version,
                profile: 'full',
                ...(options.buildInfoExtra || {}),
            }, null, 2) + '\n'
        );
    }
    writeFile(path.join(payloadRoot, 'main.cjs'), '"use strict";\nmodule.exports = {};\n');
    writeFile(path.join(payloadRoot, 'lib', 'frontend', 'index.html'), '<!doctype html><title>Nodu</title>\n');
    writeFile(
        path.join(payloadRoot, 'lib', 'frontend', 'bundle.js'),
        `window.__NODU_ACTION_LABEL__ = ${JSON.stringify(buttonLabel)};\n`
        + 'window.__NODU_BOOT__ = function () { return "steady-ui-bundle"; };\n'
    );
    writeFile(path.join(payloadRoot, 'lib', 'frontend', 'bundle.css'), '.nodu-btn { padding: 6px 12px; }\n');
    writeFile(path.join(payloadRoot, 'lib', 'backend', 'main.js'), 'exports.startBackend = () => true;\n');
    writeFile(
        path.join(payloadRoot, 'node_modules', '@scope', 'studio-extension', 'resources', 'bin', 'darwin-arm64', 'nodu-embedded'),
        `#!/bin/sh\necho "${sidecarTag}"\n`,
        0o755
    );
    writeFile(
        path.join(payloadRoot, 'node_modules', '@scope', 'studio-extension', 'resources', 'toolkits', 'stm32', 'manifest.json'),
        JSON.stringify({ sdk: 'STM32CubeF1', immutableBytes: 626000000 }) + '\n'
    );
}

function createMacAppFixture(baseDir, name, options = {}) {
    const appBundle = path.join(baseDir, name);
    const payloadRoot = path.join(appBundle, 'Contents', 'Resources', 'app');
    populatePayloadTree(payloadRoot, options);

    if (options.electronVersion !== null) {
        const electronVer = options.electronVersion || '42.8.1';
        writeFile(
            path.join(
                appBundle,
                'Contents',
                'Frameworks',
                'Electron Framework.framework',
                'Versions',
                'A',
                'Resources',
                'Info.plist'
            ),
            [
                '<?xml version="1.0" encoding="UTF-8"?>',
                '<plist version="1.0"><dict>',
                '  <key>CFBundleShortVersionString</key>',
                `  <string>${electronVer}</string>`,
                '</dict></plist>',
            ].join('\n') + '\n'
        );
    }
    return { appBundle, payloadRoot };
}

function createWindowsPortableFixture(baseDir, name, options = {}) {
    const installRoot = path.join(baseDir, name);
    const payloadRoot = path.join(installRoot, 'resources', 'app');
    populatePayloadTree(payloadRoot, options);
    writeFile(path.join(installRoot, 'version'), `${options.electronVersion || '42.8.1'}\n`);
    writeFile(
        path.join(installRoot, 'NoduPortable.json'),
        JSON.stringify({ schema: 1, profile: options.buildInfoExtra?.profile || 'full', dataDirectory: 'Data' }, null, 2) + '\n'
    );
    writeFile(path.join(installRoot, 'Data', 'projects', 'blink', 'main.c'), 'int main(void) { return 0; }\n');
    writeFile(path.join(installRoot, 'Data', 'settings.json'), '{"theme":"dark"}\n');
    return { installRoot, payloadRoot };
}

/**
 * Create a deterministic standalone `nodu-updater` shim executable in `tmpDir`
 * that records received CLI args & env hygiene and emits valid CAS/delta/manifest
 * artifacts (or simulates targeted failures via `NODU_TEST_SHIM_MODE`).
 */
function createUpdaterShim(tmpDir, logFilePath) {
    const shimName = process.platform === 'win32' ? 'mock-nodu-updater.cjs' : 'mock-nodu-updater';
    const shimPath = path.join(tmpDir, shimName);
    const shimSource = `#!${process.execPath}
'use strict';
const crypto = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');
const zlib = require('node:zlib');

const argv = process.argv.slice(2);
const keyHex = process.env.NODU_UPDATE_SIGNING_KEY_HEX || '';
const mode = process.env.NODU_TEST_SHIM_MODE || 'ok';
const logPath = ${JSON.stringify(logFilePath)};
const ED25519_SEED_PKCS8_PREFIX = Buffer.from('302e020100300506032b657004220420', 'hex');
const ED25519_RAW_SPKI_PREFIX = Buffer.from('302a300506032b6570032100', 'hex');

function sha256(buf) {
    return crypto.createHash('sha256').update(buf).digest('hex');
}

function loadEd25519PrivateKey(hex) {
    const raw = Buffer.from(hex || '00'.repeat(32), 'hex');
    const pkcs8 = raw.length === 32 ? Buffer.concat([ED25519_SEED_PKCS8_PREFIX, raw]) : raw;
    return crypto.createPrivateKey({ key: pkcs8, format: 'der', type: 'pkcs8' });
}

function getPublicKeyHexFromPrivate(privKey) {
    const spki = crypto.createPublicKey(privKey).export({ format: 'der', type: 'spki' });
    return spki.subarray(spki.length - 32).toString('hex');
}

function signDetached(payloadBuf, privKey) {
    if (mode === 'corrupt-sig') {
        return 'ff'.repeat(64) + '\\n';
    }
    return crypto.sign(null, payloadBuf, privKey).toString('hex') + '\\n';
}

function walkFiles(rootDir) {
    const out = [];
    const visit = dir => {
        for (const entry of fs.readdirSync(dir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
            if (entry.name === '.DS_Store' || entry.name.startsWith('._') || entry.name === '.nodu-update') continue;
            if (entry.isSymbolicLink()) continue;
            const full = path.join(dir, entry.name);
            if (fs.lstatSync(full).isSymbolicLink()) continue;
            const rel = path.relative(rootDir, full).split(path.sep).join('/');
            if (rel.split('/')[0].toLowerCase() === 'data') continue;
            if (entry.isDirectory()) visit(full);
            else if (entry.isFile()) out.push({ rel, full, bytes: fs.readFileSync(full) });
        }
    };
    visit(rootDir);
    return out;
}

const flagValue = flag => {
    const idx = argv.indexOf(flag);
    return idx >= 0 && idx + 1 < argv.length ? argv[idx + 1] : null;
};

if (argv[0] === 'verify-sig') {
    const inputPath = flagValue('--input');
    const sigPath = flagValue('--sig');
    const trustHex = (flagValue('--trust-public-key-hex') || '').trim().toLowerCase();
    let existingLog = {};
    if (fs.existsSync(logPath)) {
        try { existingLog = JSON.parse(fs.readFileSync(logPath, 'utf8')); } catch { existingLog = {}; }
    }
    const verifyCalls = Array.isArray(existingLog.verifySigCalls) ? existingLog.verifySigCalls : [];
    verifyCalls.push({
        argv,
        hasSigningKeyEnv: Boolean(process.env.NODU_UPDATE_SIGNING_KEY_HEX),
    });
    existingLog.verifySigCalls = verifyCalls;
    fs.writeFileSync(logPath, JSON.stringify(existingLog, null, 2));

    const payloadBytes = fs.readFileSync(inputPath);
    const sigHex = fs.readFileSync(sigPath, 'utf8').trim();
    const pubDer = Buffer.concat([ED25519_RAW_SPKI_PREFIX, Buffer.from(trustHex, 'hex')]);
    const pubKey = crypto.createPublicKey({ key: pubDer, format: 'der', type: 'spki' });
    const sigBytes = Buffer.from(sigHex, 'hex');
    const verified = sigBytes.length === 64 && crypto.verify(null, payloadBytes, pubKey, sigBytes);
    if (!verified) {
        process.stdout.write(JSON.stringify({
            ok: false,
            code: 'signature_invalid',
            error: 'Ed25519 signature verification failed for ' + inputPath,
        }) + '\\n');
        process.exit(1);
    }
    process.stdout.write(JSON.stringify({
        ok: true,
        input: inputPath,
        sig: sigPath,
        publicKeyHex: trustHex,
    }) + '\\n');
    process.exit(0);
}

fs.writeFileSync(logPath, JSON.stringify({
    argv,
    hasSigningKeyEnv: keyHex.length >= 64,
    hasSigningKeyFileEnv: Boolean(process.env.NODU_UPDATE_SIGNING_KEY_FILE),
    keyLeakedInArgv: Boolean(keyHex && argv.some(arg => arg.includes(keyHex))),
    verifySigCalls: [],
}, null, 2));

if (mode === 'fail-json') {
    process.stderr.write('signing failed for key ' + keyHex + '\\n');
    process.stdout.write(JSON.stringify({ ok: false, error: { code: 'SignatureFailed', message: 'simulated failure' } }) + '\\n');
    process.exit(1);
}

if (mode === 'nonzero-no-json') {
    process.stderr.write('unexpected fatal error with key ' + keyHex + '\\n');
    process.exit(2);
}

const privKey = loadEd25519PrivateKey(keyHex);
const publicKeyHex = getPublicKeyHexFromPrivate(privKey);

const appRoot = flagValue('--app-root');
const version = flagValue('--version');
const platform = flagValue('--platform');
const outDir = flagValue('--out-dir');
const prevAppRoot = flagValue('--prev-app-root');
const prevVersion = flagValue('--prev-version');
const notes = flagValue('--notes') || '';
const channel = flagValue('--channel') || 'stable';
const minRuntimeVersion = flagValue('--min-runtime-version') || null;

const entries = walkFiles(appRoot);
const manifestFiles = [];
for (const item of entries) {
    const digest = sha256(item.bytes);
    const blobRel = path.join('blobs', digest.slice(0, 2), digest + '.zst');
    const blobPath = path.join(outDir, blobRel);
    fs.mkdirSync(path.dirname(blobPath), { recursive: true });
    fs.writeFileSync(blobPath, zlib.deflateSync(item.bytes));
    manifestFiles.push({
        path: item.rel,
        size: item.bytes.length,
        sha256: digest,
        exec: (fs.statSync(item.full).mode & 0o111) ? 'Executable' : 'Regular',
    });
}

const patches = {};
if (prevAppRoot && prevVersion) {
    const prevMap = new Map(walkFiles(prevAppRoot).map(f => [f.rel, f.bytes]));
    const changed = entries.filter(item => {
        const old = prevMap.get(item.rel);
        return !old || !old.equals(item.bytes);
    });
    const deltaPayload = zlib.deflateSync(Buffer.from(JSON.stringify({
        magic: 'NDP1',
        from: prevVersion,
        to: version,
        changedPaths: changed.map(c => c.rel),
    })));
    const patchRel = 'patches/patch-' + prevVersion + '-to-' + version + '-' + platform + '.pak';
    const patchFull = path.join(outDir, patchRel);
    fs.mkdirSync(path.dirname(patchFull), { recursive: true });
    if (mode !== 'omit-patch') {
        fs.writeFileSync(patchFull, Buffer.concat([Buffer.from('NDP1'), deltaPayload]));
    }
    patches[prevVersion] = {
        url: patchRel,
        size: mode === 'omit-patch' ? 0 : (4 + deltaPayload.length),
        sha256: sha256(Buffer.concat([Buffer.from('NDP1'), deltaPayload])),
    };
}

const manifestObj = {
    schema: 1,
    version,
    platform: mode === 'wrong-platform' ? 'win32-x64' : platform,
    channel,
    minRuntimeVersion,
    publishedAt: '2026-12-07T00:00:00Z',
    files: manifestFiles,
    patches,
};
const manifestRel = 'manifests/manifest-' + version + '-' + platform + '.json';
const manifestFull = path.join(outDir, manifestRel);
fs.mkdirSync(path.dirname(manifestFull), { recursive: true });
const manifestBuf = Buffer.from(JSON.stringify(manifestObj, null, 2) + '\\n');
fs.writeFileSync(manifestFull, manifestBuf);
if (mode !== 'omit-manifest-sig') {
    fs.writeFileSync(manifestFull + '.sig', mode === 'empty-sig' ? '' : signDetached(manifestBuf, privKey));
}

const latestObj = {
    schema: 1,
    version,
    platform,
    channel,
    manifestUrl: manifestRel,
    manifestSha256: mode === 'tamper-manifest-sha' ? '0'.repeat(64) : sha256(manifestBuf),
    manifestSize: mode === 'tamper-manifest-size' ? manifestBuf.length + 17 : manifestBuf.length,
    notes,
    publishedAt: '2026-12-07T00:00:00Z',
};
const latestFull = path.join(outDir, 'latest-' + platform + '.json');
const latestBuf = Buffer.from(JSON.stringify(latestObj, null, 2) + '\\n');
fs.writeFileSync(latestFull, latestBuf);
if (mode !== 'omit-latest-sig') {
    fs.writeFileSync(latestFull + '.sig', signDetached(latestBuf, privKey));
}

process.stdout.write(JSON.stringify({
    ok: true,
    publicKeyHex,
    result: {
        version,
        platform,
        fileCount: manifestFiles.length,
        patchCount: Object.keys(patches).length,
        publicKeyHex,
    },
}) + '\\n');
`;
    writeFile(shimPath, shimSource, 0o755);
    return shimPath;
}

test('resolveAppPayloadRoot resolves macOS .app, Windows portable root (excluding Data), and direct app payload root', t => {
    const tmp = makeTempDir(t);

    // 1. macOS .app bundle
    const mac = createMacAppFixture(tmp, 'Nodu.app', {
        version: '2.0.0',
        electronVersion: '42.8.1',
    });
    const resolvedMac = resolveAppPayloadRoot(mac.appBundle, 'darwin-arm64');
    assert.equal(resolvedMac.layout, 'macos-app');
    assert.equal(resolvedMac.payloadRoot, mac.payloadRoot);
    assert.equal(resolvedMac.version, '2.0.0');
    assert.equal(resolvedMac.runtimeVersion, '42.8.1');

    // 2. Windows portable root with sibling Data/
    const win = createWindowsPortableFixture(tmp, 'Nodu-win32-x64', {
        version: '2.0.0',
        electronVersion: '42.8.1',
    });
    const resolvedWin = resolveAppPayloadRoot(win.installRoot, 'win32-x64');
    assert.equal(resolvedWin.layout, 'windows-portable');
    assert.equal(resolvedWin.payloadRoot, win.payloadRoot);
    assert.equal(resolvedWin.version, '2.0.0');
    assert.equal(resolvedWin.runtimeVersion, '42.8.1');
    assert.deepEqual(resolvedWin.protectedSiblings, ['Data']);

    const winScan = scanPayloadLayers(resolvedWin.payloadRoot);
    for (const relPath of winScan.files.keys()) {
        assert.equal(
            relPath.startsWith('Data/') || relPath.includes('/Data/'),
            false,
            `Windows user Data directory leaked into payload scan: ${relPath}`
        );
    }

    // 3. Direct app payload root
    const rawPayload = path.join(tmp, 'raw-app');
    populatePayloadTree(rawPayload, {
        version: '2.0.3',
        buildInfoExtra: { electron: '42.8.1' },
    });
    const resolvedRaw = resolveAppPayloadRoot(rawPayload, 'darwin-x64');
    assert.equal(resolvedRaw.layout, 'app-payload');
    assert.equal(resolvedRaw.payloadRoot, rawPayload);
    assert.equal(resolvedRaw.version, '2.0.3');
    assert.equal(resolvedRaw.runtimeVersion, '42.8.1');

    // 4. Rejects missing, file, incomplete, or mismatched platform inputs
    assert.throws(
        () => resolveAppPayloadRoot(path.join(tmp, 'does-not-exist'), 'darwin-arm64'),
        err => err.code === 'INPUT_NOT_FOUND'
    );

    const plainFile = path.join(tmp, 'not-a-dir.txt');
    writeFile(plainFile, 'hello');
    assert.throws(
        () => resolveAppPayloadRoot(plainFile, 'darwin-arm64'),
        err => err.code === 'INPUT_NOT_DIRECTORY'
    );

    const emptyDir = path.join(tmp, 'empty-dir');
    fs.mkdirSync(emptyDir);
    assert.throws(
        () => resolveAppPayloadRoot(emptyDir, 'darwin-arm64'),
        err => err.code === 'INVALID_PAYLOAD_ROOT' && /package\.json/.test(err.message)
    );

    assert.throws(
        () => resolveAppPayloadRoot(mac.appBundle, 'win32-x64'),
        err => err.code === 'PLATFORM_LAYOUT_MISMATCH'
    );
    assert.throws(
        () => resolveAppPayloadRoot(win.installRoot, 'darwin-arm64'),
        err => err.code === 'PLATFORM_LAYOUT_MISMATCH'
    );
});

test('resolveSigningKey blocks repository-tree key files (including symlinks) and accepts outside-repo keys', t => {
    const tmp = makeTempDir(t);
    const validHex = crypto.randomBytes(32).toString('hex');

    // 1. Direct path inside actual git repository root (file does not even need to exist on disk)
    assert.throws(
        () => resolveSigningKey({
            secretKeyFile: path.join(REPO_ROOT, 'release-signing.key'),
            env: {},
        }),
        err => err.code === 'KEY_INSIDE_REPO'
    );
    assert.throws(
        () => resolveSigningKey({
            secretKeyFile: path.join(REPO_ROOT, 'desktop', 'scripts', 'nested.key'),
            env: {},
        }),
        err => err.code === 'KEY_INSIDE_REPO'
    );

    // 2. NODU_UPDATE_SIGNING_KEY_FILE pointing inside repository root
    assert.throws(
        () => resolveSigningKey({
            env: {
                NODU_UPDATE_SIGNING_KEY_FILE: path.join(REPO_ROOT, 'secret.key'),
            },
        }),
        err => err.code === 'KEY_INSIDE_REPO'
    );

    // 3. Symlink located outside repo pointing to a secret file inside a simulated repo root
    const fakeRepo = path.join(tmp, 'simulated-repo');
    const insideKey = path.join(fakeRepo, 'keys', 'private.key');
    writeFile(insideKey, validHex + '\n');
    const externalDir = path.join(tmp, 'outside-secrets');
    fs.mkdirSync(externalDir, { recursive: true });
    const symlinkKey = path.join(externalDir, 'linked.key');
    fs.symlinkSync(insideKey, symlinkKey);

    assert.throws(
        () => resolveSigningKey({
            secretKeyFile: symlinkKey,
            repoRoot: fakeRepo,
            env: {},
        }),
        err => err.code === 'KEY_INSIDE_REPO'
    );

    // 4. Sibling folder sharing prefix with repoRoot (e.g. `simulated-repo-keys`) is allowed when 0600
    const prefixSiblingDir = path.join(tmp, 'simulated-repo-keys');
    const outsideKeyFile = path.join(prefixSiblingDir, 'ed25519.key');
    writeFile(outsideKeyFile, `# offline release key\n${validHex.toUpperCase()}\n`, 0o600);
    const resolvedFromFile = resolveSigningKey({
        secretKeyFile: outsideKeyFile,
        repoRoot: fakeRepo,
        env: {},
    });
    assert.equal(resolvedFromFile.source, 'secret-key-file');
    assert.equal(resolvedFromFile.secretKeyHex, validHex);

    // 4b. Group/world-readable key files (0644) are rejected on Unix with INSECURE_KEY_PERMISSIONS
    if (process.platform !== 'win32') {
        const insecureKeyFile = path.join(prefixSiblingDir, 'world-readable.key');
        writeFile(insecureKeyFile, validHex + '\n', 0o644);
        assert.throws(
            () => resolveSigningKey({
                secretKeyFile: insecureKeyFile,
                repoRoot: fakeRepo,
                env: {},
            }),
            err => err.code === 'INSECURE_KEY_PERMISSIONS'
        );
        assert.throws(
            () => resolveSigningKey({
                repoRoot: fakeRepo,
                env: { NODU_UPDATE_SIGNING_KEY_FILE: insecureKeyFile },
            }),
            err => err.code === 'INSECURE_KEY_PERMISSIONS'
        );
    }

    // 5. Env hex resolution and validation
    const resolvedFromEnv = resolveSigningKey({
        repoRoot: fakeRepo,
        env: { NODU_UPDATE_SIGNING_KEY_HEX: validHex },
    });
    assert.equal(resolvedFromEnv.source, 'env-hex');
    assert.equal(resolvedFromEnv.secretKeyHex, validHex);

    assert.throws(
        () => resolveSigningKey({ repoRoot: fakeRepo, env: { NODU_UPDATE_SIGNING_KEY_HEX: 'not-hex' } }),
        err => err.code === 'INVALID_SIGNING_KEY'
    );
    assert.throws(
        () => resolveSigningKey({ repoRoot: fakeRepo, env: {} }),
        err => err.code === 'MISSING_SIGNING_KEY'
    );
});

test('findUpdaterBinary discovers staged, release, and debug binaries in deterministic priority order', t => {
    const tmp = makeTempDir(t);
    const fakeDesktop = path.join(tmp, 'desktop');

    const debugBin = path.join(fakeDesktop, 'native', 'target', 'debug', 'nodu-updater');
    const releaseBin = path.join(fakeDesktop, 'native', 'target', 'release', 'nodu-updater');
    const stagedBin = path.join(fakeDesktop, 'scope-extension', 'resources', 'bin', 'darwin-arm64', 'nodu-updater');
    const envBin = path.join(tmp, 'env-nodu-updater');
    const optBin = path.join(tmp, 'opt-nodu-updater');

    assert.throws(
        () => findUpdaterBinary({
            desktopRoot: fakeDesktop,
            hostPlatform: 'darwin',
            hostArch: 'arm64',
            env: {},
        }),
        err => err.code === 'UPDATER_BIN_NOT_FOUND'
    );

    writeFile(debugBin, 'debug', 0o755);
    assert.equal(
        findUpdaterBinary({ desktopRoot: fakeDesktop, hostPlatform: 'darwin', hostArch: 'arm64', env: {} }),
        debugBin
    );

    writeFile(releaseBin, 'release', 0o755);
    assert.equal(
        findUpdaterBinary({ desktopRoot: fakeDesktop, hostPlatform: 'darwin', hostArch: 'arm64', env: {} }),
        releaseBin
    );

    writeFile(stagedBin, 'staged', 0o755);
    assert.equal(
        findUpdaterBinary({ desktopRoot: fakeDesktop, hostPlatform: 'darwin', hostArch: 'arm64', env: {} }),
        stagedBin
    );

    writeFile(envBin, 'env', 0o755);
    assert.equal(
        findUpdaterBinary({
            desktopRoot: fakeDesktop,
            hostPlatform: 'darwin',
            hostArch: 'arm64',
            env: { NODU_UPDATER_BIN: envBin },
        }),
        envBin
    );

    writeFile(optBin, 'opt', 0o755);
    assert.equal(
        findUpdaterBinary({
            updaterBin: optBin,
            desktopRoot: fakeDesktop,
            hostPlatform: 'darwin',
            hostArch: 'arm64',
            env: { NODU_UPDATER_BIN: envBin },
        }),
        optBin
    );

    // Windows .exe naming discovery
    const winStaged = path.join(fakeDesktop, 'scope-extension', 'resources', 'bin', 'win32-x64', 'nodu-updater.exe');
    writeFile(winStaged, 'MZ', 0o755);
    assert.equal(
        findUpdaterBinary({ desktopRoot: fakeDesktop, hostPlatform: 'win32', hostArch: 'x64', env: {} }),
        winStaged
    );
});

test('base and full Windows updates coexist without sharing indexes, manifests or patches', t => {
    const tmp = makeTempDir(t);
    const updaterBin = createUpdaterShim(tmp, path.join(tmp, 'record.json'));
    const secretKeyFile = path.join(tmp, 'offline.key');
    writeFile(secretKeyFile, crypto.randomBytes(32).toString('hex') + '\n', 0o600);
    const outDir = path.join(tmp, 'site');
    const options = { outDir, platform: 'win32-x64', secretKeyFile, updaterBin, env: {} };
    const fixture = (version, profile) => createWindowsPortableFixture(tmp, version + '-' + profile, {
        version, buildInfoExtra: { profile },
    }).installRoot;
    const base = fixture('2.1.1', 'base');
    const full = fixture('2.1.1', 'full');
    const oldBase = fixture('2.1.0', 'base');
    const oldFull = fixture('2.1.0', 'full');
    for (const [input, prevInput] of [[base, oldFull], [full, oldBase]]) {
        assert.throws(() => buildUpdateRelease({ ...options, input, prevInput }), { code: 'UPDATE_PROFILE_MISMATCH' });
        assert.equal(fs.existsSync(outDir), false);
    }
    for (const [input, prevInput, platform] of [[full, oldFull, 'win32-x64'], [base, oldBase, 'win32-x64-base']]) {
        const result = buildUpdateRelease({ ...options, input, prevInput });
        assert.equal(result.platform, platform);
    }
    for (const platform of ['win32-x64', 'win32-x64-base']) {
        const read = rel => JSON.parse(fs.readFileSync(path.join(outDir, rel), 'utf8'));
        const latest = read(`latest-${platform}.json`);
        assert.equal(latest.platform, platform);
        assert.equal(latest.manifestUrl, `manifests/manifest-2.1.1-${platform}.json`);
        const manifest = read(latest.manifestUrl);
        assert.equal(manifest.platform, platform);
        const patch = manifest.patches['2.1.0'].url;
        assert.equal(patch, `patches/patch-2.1.0-to-2.1.1-${platform}.pak`);
        assert.ok(fs.statSync(path.join(outDir, patch)).size > 0);
    }
    assert.throws(() => buildUpdateRelease({
        ...options, input: base, outDir: path.join(tmp, 'mislabeled'), env: { NODU_TEST_SHIM_MODE: 'wrong-platform' },
    }), { code: 'UPDATE_TARGET_MISMATCH' });
});

test('buildUpdateRelease builds initial and incremental UI/native releases without leaking private keys to argv', t => {
    const tmp = makeTempDir(t);
    const logPath = path.join(tmp, 'updater-invocation.json');
    const shimBin = createUpdaterShim(tmp, logPath);
    const secretKeyHex = crypto.randomBytes(32).toString('hex');
    const keyFile = path.join(tmp, 'offline-signing.key');
    writeFile(keyFile, secretKeyHex + '\n', 0o600);

    // A. Initial Windows portable release (verifying Data/ exclusion + Caddy layout)
    const winV200 = createWindowsPortableFixture(tmp, 'Nodu-2.0.0-win', {
        version: '2.0.0',
        electronVersion: '42.8.1',
    });
    const outWin = path.join(tmp, 'site-win');
    const initialRes = buildUpdateRelease({
        input: winV200.installRoot,
        platform: 'win32-x64',
        outDir: outWin,
        secretKeyFile: keyFile,
        notes: 'Initial 2.0.0 Windows portable release',
        channel: 'stable',
        updaterBin: shimBin,
        env: {},
    });

    const initialLog = JSON.parse(fs.readFileSync(logPath, 'utf8'));
    assert.equal(initialLog.hasSigningKeyEnv, true);
    assert.equal(initialLog.hasSigningKeyFileEnv, false);
    assert.equal(initialLog.keyLeakedInArgv, false);
    assert.equal(JSON.stringify(initialRes).includes(secretKeyHex), false);
    assert.equal(initialLog.verifySigCalls.length, 2, 'must cryptographically verify both latest.json and manifest.json');
    assert.equal(initialLog.verifySigCalls.every(call => call.hasSigningKeyEnv === false), true);
    const secretBytesHash = crypto.createHash('sha256').update(Buffer.from(secretKeyHex, 'hex')).digest('hex').slice(0, 16);
    const expectedPubKeyFingerprint = crypto
        .createHash('sha256')
        .update(Buffer.from(initialRes.signing.publicKeyHex, 'hex'))
        .digest('hex')
        .slice(0, 16);
    assert.equal(initialRes.signing.publicKeyFingerprint, expectedPubKeyFingerprint);
    assert.notEqual(initialRes.signing.publicKeyFingerprint, secretBytesHash, 'must never return a hash of secret key bytes');
    assert.deepEqual(initialLog.argv, [
        'build-release',
        '--app-root', winV200.payloadRoot,
        '--version', '2.0.0',
        '--platform', 'win32-x64',
        '--out-dir', outWin,
        '--notes', 'Initial 2.0.0 Windows portable release',
        '--channel', 'stable',
        '--min-runtime-version', '42.8.1',
        '--json',
    ]);

    assert.equal(fs.existsSync(path.join(outWin, 'latest-win32-x64.json')), true);
    assert.equal(fs.existsSync(path.join(outWin, 'latest-win32-x64.json.sig')), true);
    assert.equal(fs.existsSync(path.join(outWin, 'manifests', 'manifest-2.0.0-win32-x64.json')), true);
    assert.equal(fs.existsSync(path.join(outWin, 'manifests', 'manifest-2.0.0-win32-x64.json.sig')), true);
    assert.equal(initialRes.artifacts.blobCount > 0, true);
    assert.equal(initialRes.artifacts.patchPak, null);

    const emittedWinManifest = JSON.parse(
        fs.readFileSync(path.join(outWin, 'manifests', 'manifest-2.0.0-win32-x64.json'), 'utf8')
    );
    assert.equal(
        emittedWinManifest.files.some(f => f.path.startsWith('Data/') || f.path.includes('/Data/')),
        false,
        'Windows portable Data/ directory must never appear in release manifest'
    );
    assert.equal(
        fs.existsSync(path.join(winV200.installRoot, 'Data', 'projects', 'blink', 'main.c')),
        true
    );

    // B. Incremental macOS .app release (2.0.0 -> 2.0.1 UI label + build-info.json only, package.json unchanged -> FrontendReload)
    assert.equal(classifyPayloadLayer('package.json'), 'Backend');
    assert.equal(classifyPayloadLayer('build-info.json'), 'Frontend');
    assert.equal(classifyPayloadLayer('LICENSE'), 'Frontend');
    assert.equal(classifyPayloadLayer('THIRD-PARTY-NOTICES.md'), 'Frontend');

    const macV200 = createMacAppFixture(tmp, 'Nodu-2.0.0.app', {
        version: '2.0.0',
        packageVersion: '2.0.0',
        buttonLabel: '编译并下载',
        electronVersion: '42.8.1',
    });
    const macV201 = createMacAppFixture(tmp, 'Nodu-2.0.1.app', {
        version: '2.0.1',
        packageVersion: '2.0.0',
        buttonLabel: '一键烧写并运行',
        electronVersion: '42.8.1',
    });
    const outMac = path.join(tmp, 'site-mac');

    // Run via CLI subprocess with --json to verify CLI parsing & JSON stdout contract end-to-end
    const cliRun = spawnSync(
        process.execPath,
        [
            SCRIPT_PATH,
            '--input', macV201.appBundle,
            '--version', '2.0.1',
            '--prev-input', macV200.appBundle,
            '--prev-version', '2.0.0',
            '--platform', 'darwin-arm64',
            '--out-dir', outMac,
            '--secret-key-file', keyFile,
            '--notes', 'UI button label refinement',
            '--channel', 'stable',
            '--updater-bin', shimBin,
            '--json',
        ],
        { encoding: 'utf8', env: { ...process.env, NODU_UPDATE_SIGNING_KEY_HEX: '' } }
    );
    assert.equal(cliRun.status, 0, cliRun.stderr);
    assert.equal(cliRun.stdout.includes(secretKeyHex), false);

    const cliPayload = JSON.parse(cliRun.stdout.trim());
    assert.equal(cliPayload.ok, true);
    const deltaRes = cliPayload.result;

    const deltaLog = JSON.parse(fs.readFileSync(logPath, 'utf8'));
    assert.equal(deltaLog.keyLeakedInArgv, false);
    assert.deepEqual(deltaLog.argv, [
        'build-release',
        '--app-root', macV201.payloadRoot,
        '--version', '2.0.1',
        '--platform', 'darwin-arm64',
        '--out-dir', outMac,
        '--prev-app-root', macV200.payloadRoot,
        '--prev-version', '2.0.0',
        '--notes', 'UI button label refinement',
        '--channel', 'stable',
        '--min-runtime-version', '42.8.1',
        '--json',
    ]);

    const expectedPatch = path.join(outMac, 'patches', 'patch-2.0.0-to-2.0.1-darwin-arm64.pak');
    assert.equal(deltaRes.artifacts.patchPak, expectedPatch);
    assert.equal(fs.existsSync(expectedPatch), true);
    assert.equal(deltaRes.artifacts.patchBytes > 0 && deltaRes.artifacts.patchBytes < 10 * 1024, true);
    assert.equal(deltaRes.diffSummary.modifiedFiles, 2); // build-info.json + lib/frontend/bundle.js (package.json unchanged)
    assert.equal(deltaRes.diffSummary.unchangedFiles >= 6, true);
    assert.equal(deltaRes.diffSummary.applyStrategy, 'FrontendReload');

    // Modifying package.json triggers OutOfProcessRestart because package.json is classified as Backend
    const macPkgChanged = createMacAppFixture(tmp, 'Nodu-pkg-changed.app', {
        version: '2.0.2',
        packageVersion: '2.0.2',
        buttonLabel: '一键烧写并运行',
        electronVersion: '42.8.1',
    });
    const pkgChangedRes = buildUpdateRelease({
        input: macPkgChanged.appBundle,
        version: '2.0.2',
        prevInput: macV201.appBundle,
        prevVersion: '2.0.1',
        platform: 'darwin-arm64',
        outDir: path.join(tmp, 'site-pkg-changed'),
        updaterBin: shimBin,
        env: { NODU_UPDATE_SIGNING_KEY_HEX: secretKeyHex },
    });
    assert.equal(pkgChangedRes.diffSummary.applyStrategy, 'OutOfProcessRestart');
    assert.equal(pkgChangedRes.diffSummary.changedLayers.includes('Backend'), true);

    // Pure lib/frontend/bundle.js-only change without metadata edits classifies as FrontendReload
    const macUiOnlyBase = createMacAppFixture(tmp, 'Nodu-ui-base.app', {
        version: '2.0.1',
        buttonLabel: '旧文案',
    });
    const macUiOnlyNext = createMacAppFixture(tmp, 'Nodu-ui-next.app', {
        version: '2.0.1',
        buttonLabel: '新文案',
    });
    const uiOnlyRes = buildUpdateRelease({
        input: macUiOnlyNext.appBundle,
        version: '2.0.2',
        prevInput: macUiOnlyBase.appBundle,
        prevVersion: '2.0.1',
        platform: 'darwin-arm64',
        outDir: path.join(tmp, 'site-ui-only'),
        updaterBin: shimBin,
        env: { NODU_UPDATE_SIGNING_KEY_HEX: secretKeyHex },
    });
    assert.equal(uiOnlyRes.diffSummary.applyStrategy, 'FrontendReload');
    assert.deepEqual(uiOnlyRes.diffSummary.changedLayers, ['Frontend']);

    // C. Native sidecar change classifies as OutOfProcessRestart
    const macNativeNext = createMacAppFixture(tmp, 'Nodu-native-next.app', {
        version: '2.0.1',
        buttonLabel: '新文案',
        sidecarTag: 'nodu-embedded-v2-new-protocol',
    });
    const nativeRes = buildUpdateRelease({
        input: macNativeNext.appBundle,
        version: '2.0.3',
        prevInput: macUiOnlyNext.appBundle,
        prevVersion: '2.0.2',
        platform: 'darwin-arm64',
        outDir: path.join(tmp, 'site-native'),
        updaterBin: shimBin,
        env: { NODU_UPDATE_SIGNING_KEY_HEX: secretKeyHex },
    });
    assert.equal(nativeRes.diffSummary.applyStrategy, 'OutOfProcessRestart');
    assert.deepEqual(nativeRes.diffSummary.changedLayers, ['NativeSidecar']);

    // D. Passing raw `--secret-key` on CLI argv is strictly rejected
    const badCli = spawnSync(
        process.execPath,
        [
            SCRIPT_PATH,
            '--input', macV201.appBundle,
            '--platform', 'darwin-arm64',
            '--out-dir', outMac,
            '--secret-key', secretKeyHex,
            '--json',
        ],
        { encoding: 'utf8' }
    );
    assert.equal(badCli.status, 1);
    assert.equal(JSON.parse(badCli.stdout.trim()).ok, false);
});

test('buildUpdateRelease fails closed when updater omits .sig/patch artifacts or reports ok: false', t => {
    const tmp = makeTempDir(t);
    const logPath = path.join(tmp, 'fail-log.json');
    const shimBin = createUpdaterShim(tmp, logPath);
    const secretKeyHex = crypto.randomBytes(32).toString('hex');

    const appV1 = createMacAppFixture(tmp, 'FailCheck-1.app', { version: '2.0.0', buttonLabel: 'A' });
    const appV2 = createMacAppFixture(tmp, 'FailCheck-2.app', { version: '2.0.1', buttonLabel: 'B' });

    // 1. Missing latest-<platform>.json.sig
    assert.throws(
        () => buildUpdateRelease({
            input: appV1.appBundle,
            platform: 'darwin-arm64',
            outDir: path.join(tmp, 'out-no-latest-sig'),
            updaterBin: shimBin,
            env: {
                NODU_UPDATE_SIGNING_KEY_HEX: secretKeyHex,
                NODU_TEST_SHIM_MODE: 'omit-latest-sig',
            },
        }),
        err => err.code === 'MISSING_RELEASE_ARTIFACT' && /latest-darwin-arm64\.json\.sig/.test(err.message)
    );

    // 2. Missing manifest-<version>-<platform>.json.sig
    assert.throws(
        () => buildUpdateRelease({
            input: appV1.appBundle,
            platform: 'darwin-arm64',
            outDir: path.join(tmp, 'out-no-manifest-sig'),
            updaterBin: shimBin,
            env: {
                NODU_UPDATE_SIGNING_KEY_HEX: secretKeyHex,
                NODU_TEST_SHIM_MODE: 'omit-manifest-sig',
            },
        }),
        err => err.code === 'MISSING_RELEASE_ARTIFACT' && /manifest-2\.0\.0-darwin-arm64\.json\.sig/.test(err.message)
    );

    // 3. Empty 0-byte .sig file
    assert.throws(
        () => buildUpdateRelease({
            input: appV1.appBundle,
            platform: 'darwin-arm64',
            outDir: path.join(tmp, 'out-empty-sig'),
            updaterBin: shimBin,
            env: {
                NODU_UPDATE_SIGNING_KEY_HEX: secretKeyHex,
                NODU_TEST_SHIM_MODE: 'empty-sig',
            },
        }),
        err => err.code === 'EMPTY_RELEASE_ARTIFACT'
    );

    // 4. Missing expected delta .pak when incremental inputs have changes
    assert.throws(
        () => buildUpdateRelease({
            input: appV2.appBundle,
            version: '2.0.1',
            prevInput: appV1.appBundle,
            prevVersion: '2.0.0',
            platform: 'darwin-arm64',
            outDir: path.join(tmp, 'out-no-patch'),
            updaterBin: shimBin,
            env: {
                NODU_UPDATE_SIGNING_KEY_HEX: secretKeyHex,
                NODU_TEST_SHIM_MODE: 'omit-patch',
            },
        }),
        err => err.code === 'MISSING_RELEASE_ARTIFACT' && /patch-2\.0\.0-to-2\.0\.1-darwin-arm64\.pak/.test(err.message)
    );

    // 5. Updater returns `{ ok: false }` — fails closed and redacts secret key from error text
    assert.throws(
        () => buildUpdateRelease({
            input: appV1.appBundle,
            platform: 'darwin-arm64',
            outDir: path.join(tmp, 'out-fail-json'),
            updaterBin: shimBin,
            env: {
                NODU_UPDATE_SIGNING_KEY_HEX: secretKeyHex,
                NODU_TEST_SHIM_MODE: 'fail-json',
            },
        }),
        err => err.code === 'UPDATER_REPORTED_FAILURE' && !err.message.includes(secretKeyHex)
    );

    // 6. Updater exits non-zero without JSON — fails closed and redacts secret key from stderr
    assert.throws(
        () => buildUpdateRelease({
            input: appV1.appBundle,
            platform: 'darwin-arm64',
            outDir: path.join(tmp, 'out-nonzero'),
            updaterBin: shimBin,
            env: {
                NODU_UPDATE_SIGNING_KEY_HEX: secretKeyHex,
                NODU_TEST_SHIM_MODE: 'nonzero-no-json',
            },
        }),
        err => err.code === 'UPDATER_NONZERO_EXIT'
            && !err.message.includes(secretKeyHex)
            && err.message.includes('[REDACTED_SIGNING_KEY]')
    );

    // 7. latest.json manifestSha256 or manifestSize mismatch fails closed with MANIFEST_METADATA_MISMATCH
    assert.throws(
        () => buildUpdateRelease({
            input: appV1.appBundle,
            platform: 'darwin-arm64',
            outDir: path.join(tmp, 'out-tamper-sha'),
            updaterBin: shimBin,
            env: {
                NODU_UPDATE_SIGNING_KEY_HEX: secretKeyHex,
                NODU_TEST_SHIM_MODE: 'tamper-manifest-sha',
            },
        }),
        err => err.code === 'MANIFEST_METADATA_MISMATCH'
    );
    assert.throws(
        () => buildUpdateRelease({
            input: appV1.appBundle,
            platform: 'darwin-arm64',
            outDir: path.join(tmp, 'out-tamper-size'),
            updaterBin: shimBin,
            env: {
                NODU_UPDATE_SIGNING_KEY_HEX: secretKeyHex,
                NODU_TEST_SHIM_MODE: 'tamper-manifest-size',
            },
        }),
        err => err.code === 'MANIFEST_METADATA_MISMATCH'
    );

    // 8. Corrupted Ed25519 signature fails post-build verify-sig with SIGNATURE_VERIFICATION_FAILED
    assert.throws(
        () => buildUpdateRelease({
            input: appV1.appBundle,
            platform: 'darwin-arm64',
            outDir: path.join(tmp, 'out-corrupt-sig'),
            updaterBin: shimBin,
            env: {
                NODU_UPDATE_SIGNING_KEY_HEX: secretKeyHex,
                NODU_TEST_SHIM_MODE: 'corrupt-sig',
            },
        }),
        err => err.code === 'SIGNATURE_VERIFICATION_FAILED'
    );
});

test('scanPayloadLayers skips cyclic/dangling symlinks 1:1 with Rust and enforces MAX_SCAN_DEPTH', t => {
    const tmp = makeTempDir(t);
    const payload = path.join(tmp, 'symlink-app');
    populatePayloadTree(payload, { version: '2.0.0' });

    if (process.platform !== 'win32') {
        // Cyclic directory symlink + file symlink + dangling symlink must all be skipped cleanly
        fs.symlinkSync(payload, path.join(payload, 'lib', 'frontend', 'cycle-link'));
        fs.symlinkSync(path.join(payload, 'main.cjs'), path.join(payload, 'lib', 'frontend', 'file-link.js'));
        fs.symlinkSync(path.join(tmp, 'nonexistent-target'), path.join(payload, 'dangling-link'));

        const scan = scanPayloadLayers(payload);
        assert.equal(scan.files.has('lib/frontend/file-link.js'), false);
        assert.equal(scan.files.has('dangling-link'), false);
        assert.equal([...scan.files.keys()].some(k => k.includes('cycle-link')), false);
    }

    // Exceeding MAX_SCAN_DEPTH throws MAX_DEPTH_EXCEEDED without stack overflow
    let deepDir = payload;
    for (let i = 0; i <= MAX_SCAN_DEPTH + 1; i++) {
        deepDir = path.join(deepDir, `d${i}`);
    }
    writeFile(path.join(deepDir, 'leaf.txt'), 'too deep\n');
    assert.throws(
        () => scanPayloadLayers(payload),
        err => err.code === 'MAX_DEPTH_EXCEEDED'
    );
});
