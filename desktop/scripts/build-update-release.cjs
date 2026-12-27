// SPDX-License-Identifier: MIT
'use strict';

// Offline incremental update release builder for Nodu (https://nodu.top/dl/nodu/).
// Resolves packaged app payload roots across macOS .app bundles, Windows portable
// directories (excluding sibling Data/), and raw app payload trees; enforces
// outside-repository signing key hygiene; invokes `nodu-updater build-release`
// without exposing private key material on process argv; and verifies emitted
// signed metadata and static distribution artifacts fail-closed.

const { spawnSync } = require('node:child_process');
const crypto = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');
const { parseArgs } = require('node:util');

const DEFAULT_DESKTOP_ROOT = path.resolve(__dirname, '..');
const DEFAULT_REPO_ROOT = path.resolve(DEFAULT_DESKTOP_ROOT, '..');

const SUPPORTED_PLATFORMS = Object.freeze([
    'darwin-arm64',
    'darwin-x64',
    'win32-x64',
]);

const RUST_TARGETS = Object.freeze({
    'darwin-arm64': 'aarch64-apple-darwin',
    'darwin-x64': 'x86_64-apple-darwin',
    'win32-x64': 'x86_64-pc-windows-msvc',
});

const SEMVER_RE = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-((?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*)(?:\.(?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*))*))?(?:\+([0-9a-zA-Z-]+(?:\.[0-9a-zA-Z-]+)*))?$/;

const PROTECTED_TOP_DIRS = new Set([
    'Data',
    'data',
    '.nodu-update',
]);

const MAX_SCAN_DEPTH = 64;
const ED25519_SEED_PKCS8_PREFIX = Buffer.from('302e020100300506032b657004220420', 'hex');

function createError(code, message) {
    const error = new Error(message);
    error.code = code;
    return error;
}

function assertValidSemver(value, label) {
    if (typeof value !== 'string' || !SEMVER_RE.test(value.trim())) {
        throw createError(
            'INVALID_VERSION',
            `Invalid ${label} "${value ?? ''}": expected strict SemVer (for example "2.0.1").`
        );
    }
    return value.trim();
}

function normalizeSemverCandidate(raw) {
    if (typeof raw !== 'string') {
        return null;
    }
    const trimmed = raw.trim().replace(/^v(?=\d)/i, '');
    return SEMVER_RE.test(trimmed) ? trimmed : null;
}

function assertSupportedPlatform(platform) {
    if (typeof platform !== 'string' || !SUPPORTED_PLATFORMS.includes(platform)) {
        throw createError(
            'INVALID_PLATFORM',
            `Unsupported --platform "${platform ?? ''}". Expected one of: ${SUPPORTED_PLATFORMS.join(', ')}.`
        );
    }
    return platform;
}

function normalizeForComparison(targetPath, hostPlatform = process.platform) {
    const resolved = path.resolve(targetPath);
    return hostPlatform === 'win32' ? resolved.toLowerCase() : resolved;
}

function isPathInside(childPath, parentPath, hostPlatform = process.platform) {
    const normChild = normalizeForComparison(childPath, hostPlatform);
    const normParent = normalizeForComparison(parentPath, hostPlatform);
    const rel = path.relative(normParent, normChild);
    return rel === '' || (!rel.startsWith('..') && !path.isAbsolute(rel));
}

function tryRealpath(targetPath) {
    try {
        return fs.realpathSync(targetPath);
    } catch {
        const parent = path.dirname(targetPath);
        if (parent && parent !== targetPath) {
            try {
                return path.join(fs.realpathSync(parent), path.basename(targetPath));
            } catch {
                return null;
            }
        }
        return null;
    }
}

function readJsonIfExists(filePath) {
    if (!fs.existsSync(filePath)) {
        return null;
    }
    try {
        const stat = fs.statSync(filePath);
        if (!stat.isFile()) {
            return null;
        }
        return JSON.parse(fs.readFileSync(filePath, 'utf8'));
    } catch (error) {
        throw createError(
            'INVALID_JSON',
            `Failed to parse JSON metadata at "${filePath}": ${error.message}`
        );
    }
}

function readPlistVersion(plistPath) {
    if (!fs.existsSync(plistPath)) {
        return null;
    }
    let xml;
    try {
        xml = fs.readFileSync(plistPath, 'utf8');
    } catch {
        return null;
    }
    for (const key of ['CFBundleShortVersionString', 'CFBundleVersion']) {
        const pattern = new RegExp(`<key>\\s*${key}\\s*</key>\\s*<string>\\s*([^<\\s]+)\\s*</string>`);
        const match = xml.match(pattern);
        if (match) {
            const ver = normalizeSemverCandidate(match[1]);
            if (ver) {
                return ver;
            }
        }
    }
    return null;
}

function readTextVersionIfExists(versionFilePath) {
    if (!fs.existsSync(versionFilePath)) {
        return null;
    }
    try {
        if (!fs.statSync(versionFilePath).isFile()) {
            return null;
        }
        const firstLine = fs.readFileSync(versionFilePath, 'utf8').split(/\r?\n/)[0] || '';
        return normalizeSemverCandidate(firstLine);
    } catch {
        return null;
    }
}

function detectPayloadMetadata(payloadRoot, containerRoot, layout) {
    const buildInfo = readJsonIfExists(path.join(payloadRoot, 'build-info.json'));
    const pkgJson = readJsonIfExists(path.join(payloadRoot, 'package.json'));

    const version = normalizeSemverCandidate(buildInfo?.version)
        || normalizeSemverCandidate(pkgJson?.version)
        || null;

    let runtimeVersion = null;
    if (layout === 'macos-app') {
        const frameworkBase = path.join(
            containerRoot,
            'Contents',
            'Frameworks',
            'Electron Framework.framework'
        );
        const plistCandidates = [
            path.join(frameworkBase, 'Resources', 'Info.plist'),
            path.join(frameworkBase, 'Versions', 'Current', 'Resources', 'Info.plist'),
            path.join(frameworkBase, 'Versions', 'A', 'Resources', 'Info.plist'),
        ];
        for (const plist of plistCandidates) {
            runtimeVersion = readPlistVersion(plist);
            if (runtimeVersion) {
                break;
            }
        }
        if (!runtimeVersion) {
            runtimeVersion = readTextVersionIfExists(path.join(containerRoot, 'Contents', 'Resources', 'version'))
                || readTextVersionIfExists(path.join(frameworkBase, 'Resources', 'version'));
        }
    } else if (layout === 'windows-portable') {
        runtimeVersion = readTextVersionIfExists(path.join(containerRoot, 'version'));
    }

    if (!runtimeVersion) {
        runtimeVersion = normalizeSemverCandidate(buildInfo?.runtimeVersion)
            || normalizeSemverCandidate(buildInfo?.electron)
            || normalizeSemverCandidate(buildInfo?.electronVersion)
            || normalizeSemverCandidate(pkgJson?.runtimeVersion)
            || normalizeSemverCandidate(pkgJson?.electronVersion)
            || normalizeSemverCandidate(pkgJson?.devDependencies?.electron)
            || null;
    }

    return { version, runtimeVersion, profile: buildInfo?.profile };
}

function assertValidPayloadStructure(payloadRoot, originalInput) {
    const pkgPath = path.join(payloadRoot, 'package.json');
    const frontendDir = path.join(payloadRoot, 'lib', 'frontend');

    let pkgOk = false;
    let frontendOk = false;
    try {
        pkgOk = fs.statSync(pkgPath).isFile();
    } catch {
        pkgOk = false;
    }
    try {
        frontendOk = fs.statSync(frontendDir).isDirectory();
    } catch {
        frontendOk = false;
    }

    if (!pkgOk || !frontendOk) {
        const missing = [];
        if (!pkgOk) {
            missing.push('package.json');
        }
        if (!frontendOk) {
            missing.push('lib/frontend/');
        }
        throw createError(
            'INVALID_PAYLOAD_ROOT',
            `Invalid Nodu application input "${originalInput}" (resolved payload "${payloadRoot}"): missing ${missing.join(' and ')}. `
            + 'Pass a packaged macOS Nodu.app bundle, a Windows portable Nodu directory, or a built app payload directory.'
        );
    }
}

/**
 * Resolve an input path (macOS `.app` bundle, Windows portable root, or direct
 * `app` payload root) to its canonical managed payload directory.
 */
function resolveAppPayloadRoot(inputPath, platform) {
    if (typeof inputPath !== 'string' || !inputPath.trim()) {
        throw createError(
            'INVALID_INPUT_PATH',
            'Missing --input <dir>: specify a macOS .app bundle, Windows portable root, or app payload root.'
        );
    }
    if (platform !== undefined && platform !== null) {
        assertSupportedPlatform(platform);
    }

    const absInput = path.resolve(inputPath);
    let stat;
    try {
        stat = fs.statSync(absInput);
    } catch {
        throw createError(
            'INPUT_NOT_FOUND',
            `Input directory does not exist: "${absInput}".`
        );
    }
    if (!stat.isDirectory()) {
        throw createError(
            'INPUT_NOT_DIRECTORY',
            `Input path is not a directory: "${absInput}".`
        );
    }

    const macPayload = path.join(absInput, 'Contents', 'Resources', 'app');
    const winPayload = path.join(absInput, 'resources', 'app');

    let payloadRoot;
    let layout;
    const protectedSiblings = [];

    if (fs.existsSync(macPayload) && fs.statSync(macPayload).isDirectory()) {
        if (platform && !platform.startsWith('darwin-')) {
            throw createError(
                'PLATFORM_LAYOUT_MISMATCH',
                `macOS .app bundle "${absInput}" cannot be packaged for platform "${platform}".`
            );
        }
        payloadRoot = macPayload;
        layout = 'macos-app';
    } else if (fs.existsSync(winPayload) && fs.statSync(winPayload).isDirectory()) {
        if (platform && !platform.startsWith('win32-')) {
            throw createError(
                'PLATFORM_LAYOUT_MISMATCH',
                `Windows portable root "${absInput}" cannot be packaged for platform "${platform}".`
            );
        }
        payloadRoot = winPayload;
        layout = 'windows-portable';
        for (const entry of fs.readdirSync(absInput)) {
            if (PROTECTED_TOP_DIRS.has(entry)) {
                protectedSiblings.push(entry);
            }
        }
    } else {
        payloadRoot = absInput;
        layout = 'app-payload';
    }

    assertValidPayloadStructure(payloadRoot, absInput);
    const { version, runtimeVersion, profile } = detectPayloadMetadata(payloadRoot, absInput, layout);

    return {
        inputPath: absInput,
        containerRoot: absInput,
        payloadRoot,
        layout,
        version,
        runtimeVersion,
        profile,
        protectedSiblings,
    };
}

function classifyPayloadLayer(relPosixPath) {
    if (
        relPosixPath === 'lib/frontend'
        || relPosixPath.startsWith('lib/frontend/')
        || relPosixPath === 'build-info.json'
        || relPosixPath === 'LICENSE'
        || relPosixPath === 'THIRD-PARTY-NOTICES.md'
    ) {
        return 'Frontend';
    }
    if (
        /(^|\/)resources\/(toolkits|wasi|arduino|tutor|stm32|daxin|models|imaging|fonts|boards|nodu-resources|project-examples|licenses)(\/|$)/.test(relPosixPath)
        || relPosixPath.startsWith('plugins/')
    ) {
        return 'Toolkit';
    }
    if (
        /(^|\/)resources\/bin(\/|$)/.test(relPosixPath)
        || relPosixPath.startsWith('lib/backend/native/')
        || relPosixPath.startsWith('lib/prebuilds/')
        || relPosixPath === 'lib/backend/macos-trash'
        || /\.(node|exe|dll|dylib)$/i.test(relPosixPath)
    ) {
        return 'NativeSidecar';
    }
    return 'Backend';
}

function sha256File(filePath) {
    const hash = crypto.createHash('sha256');
    const fd = fs.openSync(filePath, 'r');
    const buf = Buffer.alloc(64 * 1024);
    try {
        let bytesRead = 0;
        while ((bytesRead = fs.readSync(fd, buf, 0, buf.length, null)) > 0) {
            hash.update(buf.subarray(0, bytesRead));
        }
    } finally {
        fs.closeSync(fd);
    }
    return hash.digest('hex');
}

function scanPayloadLayers(payloadRoot) {
    const files = new Map();
    const layers = {
        Frontend: { files: 0, bytes: 0 },
        Backend: { files: 0, bytes: 0 },
        NativeSidecar: { files: 0, bytes: 0 },
        Toolkit: { files: 0, bytes: 0 },
        Runtime: { files: 0, bytes: 0 },
    };
    let totalBytes = 0;

    const stack = [{ dir: payloadRoot, relPrefix: '', depth: 0 }];
    while (stack.length > 0) {
        const current = stack.pop();
        if (current.depth > MAX_SCAN_DEPTH) {
            throw createError(
                'MAX_DEPTH_EXCEEDED',
                `Directory nesting exceeds MAX_SCAN_DEPTH (${MAX_SCAN_DEPTH}) under "${payloadRoot}".`
            );
        }
        const entries = fs.readdirSync(current.dir, { withFileTypes: true })
            .sort((a, b) => a.name.localeCompare(b.name));
        const subdirs = [];
        for (const entry of entries) {
            if (entry.name === '.DS_Store' || entry.name.startsWith('._')) {
                continue;
            }
            if (
                current.depth === 0
                && (
                    PROTECTED_TOP_DIRS.has(entry.name)
                    || entry.name.toLowerCase() === 'data'
                    || entry.name.toLowerCase() === '.nodu-update'
                )
            ) {
                continue;
            }
            if (entry.isSymbolicLink()) {
                continue;
            }
            const fullPath = path.join(current.dir, entry.name);
            const lstat = fs.lstatSync(fullPath);
            if (lstat.isSymbolicLink()) {
                continue;
            }
            const relPosix = current.relPrefix ? `${current.relPrefix}/${entry.name}` : entry.name;
            if (lstat.isDirectory()) {
                if (current.depth + 1 > MAX_SCAN_DEPTH) {
                    throw createError(
                        'MAX_DEPTH_EXCEEDED',
                        `Directory nesting exceeds MAX_SCAN_DEPTH (${MAX_SCAN_DEPTH}) at "${relPosix}".`
                    );
                }
                subdirs.push({ dir: fullPath, relPrefix: relPosix, depth: current.depth + 1 });
            } else if (lstat.isFile()) {
                const layer = classifyPayloadLayer(relPosix);
                const sha256 = sha256File(fullPath);
                files.set(relPosix, { size: lstat.size, sha256, layer });
                layers[layer].files += 1;
                layers[layer].bytes += lstat.size;
                totalBytes += lstat.size;
            }
        }
        for (let i = subdirs.length - 1; i >= 0; i--) {
            stack.push(subdirs[i]);
        }
    }

    return {
        totalFiles: files.size,
        totalBytes,
        layers,
        files,
    };
}

function summarizePayloadDiff(prevScan, nextScan) {
    const changedLayers = new Set();
    let addedFiles = 0;
    let modifiedFiles = 0;
    let deletedFiles = 0;
    let unchangedFiles = 0;

    for (const [relPath, nextEntry] of nextScan.files.entries()) {
        const prevEntry = prevScan.files.get(relPath);
        if (!prevEntry) {
            addedFiles += 1;
            changedLayers.add(nextEntry.layer);
        } else if (prevEntry.sha256 !== nextEntry.sha256) {
            modifiedFiles += 1;
            changedLayers.add(nextEntry.layer);
            changedLayers.add(prevEntry.layer);
        } else {
            unchangedFiles += 1;
        }
    }
    for (const [relPath, prevEntry] of prevScan.files.entries()) {
        if (!nextScan.files.has(relPath)) {
            deletedFiles += 1;
            changedLayers.add(prevEntry.layer);
        }
    }

    const totalChangedFiles = addedFiles + modifiedFiles + deletedFiles;
    const frontendOnly = totalChangedFiles > 0
        && changedLayers.size === 1
        && changedLayers.has('Frontend');

    return {
        addedFiles,
        modifiedFiles,
        deletedFiles,
        unchangedFiles,
        totalChangedFiles,
        changedLayers: [...changedLayers].sort(),
        applyStrategy: frontendOnly ? 'FrontendReload' : 'OutOfProcessRestart',
    };
}

function parseKeyHexMaterial(rawText, sourceLabel) {
    let candidate = String(rawText || '').trim();
    if (!candidate) {
        throw createError(
            'INVALID_SIGNING_KEY',
            `Signing key from ${sourceLabel} is empty.`
        );
    }

    if (candidate.startsWith('{')) {
        let parsed;
        try {
            parsed = JSON.parse(candidate);
        } catch {
            throw createError(
                'INVALID_SIGNING_KEY',
                `Signing key JSON in ${sourceLabel} could not be parsed.`
            );
        }
        candidate = String(
            parsed.secretKeyHex || parsed.privateKeyHex || parsed.seedHex || ''
        ).trim();
    } else {
        candidate = candidate
            .split(/\r?\n/)
            .map(line => line.trim())
            .filter(line => line && !line.startsWith('#'))
            .join('');
    }

    if (candidate.startsWith('0x') || candidate.startsWith('0X')) {
        candidate = candidate.slice(2);
    }

    if (!/^[0-9a-fA-F]+$/.test(candidate) || candidate.length < 64 || candidate.length % 2 !== 0) {
        throw createError(
            'INVALID_SIGNING_KEY',
            `Signing key from ${sourceLabel} must be an even-length hexadecimal Ed25519 key (>= 64 hex chars).`
        );
    }
    return candidate.toLowerCase();
}

function assertKeyFileOutsideRepo(keyFilePath, repoRoot, hostPlatform = process.platform) {
    const absRepo = path.resolve(repoRoot);
    const realRepo = tryRealpath(absRepo) || absRepo;
    const absKey = path.resolve(keyFilePath);

    if (isPathInside(absKey, absRepo, hostPlatform) || isPathInside(absKey, realRepo, hostPlatform)) {
        throw createError(
            'KEY_INSIDE_REPO',
            `Refusing signing secret key file "${absKey}" inside repository root "${absRepo}". `
            + 'Store signing private keys strictly outside the git repository tree.'
        );
    }

    const realKey = tryRealpath(absKey);
    if (realKey && (
        isPathInside(realKey, absRepo, hostPlatform)
        || isPathInside(realKey, realRepo, hostPlatform)
    )) {
        throw createError(
            'KEY_INSIDE_REPO',
            `Refusing signing secret key file "${absKey}" (resolves to "${realKey}") inside repository root "${absRepo}". `
            + 'Store signing private keys strictly outside the git repository tree.'
        );
    }

    return absKey;
}

function assertSecureKeyFilePermissions(absKey, hostPlatform = process.platform) {
    if (hostPlatform === 'win32' || process.platform === 'win32') {
        return;
    }
    const realKeyPath = tryRealpath(absKey) || absKey;
    const keyStat = fs.statSync(realKeyPath);
    if ((keyStat.mode & 0o077) !== 0) {
        throw createError(
            'INSECURE_KEY_PERMISSIONS',
            `Secret key file "${absKey}" must not be group/world accessible (chmod 600).`
        );
    }
}

function deriveEd25519PublicKeyHex(secretKeyHex) {
    try {
        const keyBytes = Buffer.from(secretKeyHex, 'hex');
        const pkcs8Der = keyBytes.length === 32
            ? Buffer.concat([ED25519_SEED_PKCS8_PREFIX, keyBytes])
            : keyBytes;
        const privKey = crypto.createPrivateKey({
            key: pkcs8Der,
            format: 'der',
            type: 'pkcs8',
        });
        const spkiDer = crypto.createPublicKey(privKey).export({
            format: 'der',
            type: 'spki',
        });
        if (Buffer.isBuffer(spkiDer) && spkiDer.length >= 32) {
            return spkiDer.subarray(spkiDer.length - 32).toString('hex').toLowerCase();
        }
    } catch {
        // Non-PKCS#8 test material without derivable Ed25519 SPKI; caller falls back to updaterPayload.publicKeyHex.
    }
    return null;
}

/**
 * Resolve and validate the offline Ed25519 signing secret key without allowing
 * any private key file located inside the git repository tree.
 */
function resolveSigningKey(options = {}) {
    const env = options.env || process.env;
    const repoRoot = options.repoRoot ? path.resolve(options.repoRoot) : DEFAULT_REPO_ROOT;
    const hostPlatform = options.hostPlatform || process.platform;

    const explicitKeyFile = options.secretKeyFile;
    const envKeyFile = env.NODU_UPDATE_SIGNING_KEY_FILE;
    const envKeyHex = env.NODU_UPDATE_SIGNING_KEY_HEX;

    if (explicitKeyFile !== undefined && explicitKeyFile !== null && String(explicitKeyFile).trim() !== '') {
        const absKey = assertKeyFileOutsideRepo(String(explicitKeyFile), repoRoot, hostPlatform);
        if (!fs.existsSync(absKey) || !fs.statSync(absKey).isFile()) {
            throw createError(
                'SIGNING_KEY_NOT_FOUND',
                `Signing secret key file does not exist: "${absKey}".`
            );
        }
        assertSecureKeyFilePermissions(absKey, hostPlatform);
        const secretKeyHex = parseKeyHexMaterial(
            fs.readFileSync(absKey, 'utf8'),
            '--secret-key-file'
        );
        return {
            source: 'secret-key-file',
            keyFilePath: absKey,
            secretKeyHex,
        };
    }

    if (envKeyFile !== undefined && envKeyFile !== null && String(envKeyFile).trim() !== '') {
        const absKey = assertKeyFileOutsideRepo(String(envKeyFile), repoRoot, hostPlatform);
        if (!fs.existsSync(absKey) || !fs.statSync(absKey).isFile()) {
            throw createError(
                'SIGNING_KEY_NOT_FOUND',
                `NODU_UPDATE_SIGNING_KEY_FILE does not exist: "${absKey}".`
            );
        }
        assertSecureKeyFilePermissions(absKey, hostPlatform);
        const secretKeyHex = parseKeyHexMaterial(
            fs.readFileSync(absKey, 'utf8'),
            'NODU_UPDATE_SIGNING_KEY_FILE'
        );
        return {
            source: 'env-file',
            keyFilePath: absKey,
            secretKeyHex,
        };
    }

    if (envKeyHex !== undefined && envKeyHex !== null && String(envKeyHex).trim() !== '') {
        const secretKeyHex = parseKeyHexMaterial(envKeyHex, 'NODU_UPDATE_SIGNING_KEY_HEX');
        return {
            source: 'env-hex',
            keyFilePath: null,
            secretKeyHex,
        };
    }

    throw createError(
        'MISSING_SIGNING_KEY',
        'Missing offline signing key: provide --secret-key-file <path-outside-repo>, '
        + 'NODU_UPDATE_SIGNING_KEY_FILE, or NODU_UPDATE_SIGNING_KEY_HEX.'
    );
}

/**
 * Locate the `nodu-updater` binary across explicit overrides, staged desktop
 * resources, and local Cargo release/debug target directories.
 */
function findUpdaterBinary(options = {}) {
    const env = options.env || process.env;
    const desktopRoot = options.desktopRoot
        ? path.resolve(options.desktopRoot)
        : DEFAULT_DESKTOP_ROOT;
    const hostPlatform = options.hostPlatform || process.platform;
    const hostArch = options.hostArch || process.arch;
    const binName = hostPlatform === 'win32' ? 'nodu-updater.exe' : 'nodu-updater';

    if (options.updaterBin !== undefined && options.updaterBin !== null && String(options.updaterBin).trim() !== '') {
        const resolved = path.resolve(String(options.updaterBin));
        if (!fs.existsSync(resolved) || !fs.statSync(resolved).isFile()) {
            throw createError(
                'UPDATER_BIN_NOT_FOUND',
                `Explicit updater binary not found: "${resolved}".`
            );
        }
        return resolved;
    }

    if (env.NODU_UPDATER_BIN !== undefined && env.NODU_UPDATER_BIN !== null && String(env.NODU_UPDATER_BIN).trim() !== '') {
        const resolved = path.resolve(String(env.NODU_UPDATER_BIN));
        if (!fs.existsSync(resolved) || !fs.statSync(resolved).isFile()) {
            throw createError(
                'UPDATER_BIN_NOT_FOUND',
                `NODU_UPDATER_BIN binary not found: "${resolved}".`
            );
        }
        return resolved;
    }

    const hostKey = `${hostPlatform}-${hostArch}`;
    const hostTriple = RUST_TARGETS[hostKey];
    const candidates = [
        path.join(desktopRoot, 'scope-extension', 'resources', 'bin', hostKey, binName),
        path.join(desktopRoot, 'native', 'target', 'release', binName),
        ...(hostTriple ? [path.join(desktopRoot, 'native', 'target', hostTriple, 'release', binName)] : []),
        ...(hostPlatform === 'darwin' ? [path.join(desktopRoot, 'native', 'target', 'universal', binName)] : []),
        path.join(desktopRoot, 'native', 'target', 'debug', binName),
        ...(hostTriple ? [path.join(desktopRoot, 'native', 'target', hostTriple, 'debug', binName)] : []),
    ];

    for (const candidate of candidates) {
        if (fs.existsSync(candidate) && fs.statSync(candidate).isFile()) {
            return candidate;
        }
    }

    throw createError(
        'UPDATER_BIN_NOT_FOUND',
        `Could not locate ${binName}. Checked:\n  ${candidates.join('\n  ')}\n`
        + 'Build it first with `cd desktop && npm run build:native` or '
        + '`cargo build --manifest-path desktop/native/Cargo.toml --release -p nodu-updater`.'
    );
}

function redactSecret(text, secretHex) {
    if (!text || !secretHex) {
        return String(text || '');
    }
    const escaped = secretHex.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    return String(text).replace(new RegExp(escaped, 'gi'), '[REDACTED_SIGNING_KEY]');
}

function parseJsonStdout(stdout, secretHex) {
    const lines = String(stdout || '')
        .split(/\r?\n/)
        .map(line => line.trim())
        .filter(Boolean);
    if (!lines.length) {
        throw createError(
            'UPDATER_EMPTY_OUTPUT',
            'nodu-updater exited without emitting a --json result line.'
        );
    }
    const lastLine = lines[lines.length - 1];
    try {
        return JSON.parse(lastLine);
    } catch (error) {
        throw createError(
            'UPDATER_INVALID_JSON',
            `Failed to parse nodu-updater --json output (${error.message}): ${redactSecret(lastLine, secretHex)}`
        );
    }
}

function assertNonEmptyFile(filePath, label) {
    let stat;
    try {
        stat = fs.statSync(filePath);
    } catch {
        throw createError(
            'MISSING_RELEASE_ARTIFACT',
            `Required release artifact missing (${label}): "${filePath}".`
        );
    }
    if (!stat.isFile() || stat.size <= 0) {
        throw createError(
            'EMPTY_RELEASE_ARTIFACT',
            `Required release artifact is empty or not a regular file (${label}): "${filePath}".`
        );
    }
    return stat.size;
}

function countFilesRecursive(dirPath) {
    if (!fs.existsSync(dirPath) || !fs.statSync(dirPath).isDirectory()) {
        return 0;
    }
    let count = 0;
    const stack = [{ dir: dirPath, depth: 0 }];
    while (stack.length > 0) {
        const current = stack.pop();
        if (current.depth > MAX_SCAN_DEPTH) {
            throw createError(
                'MAX_DEPTH_EXCEEDED',
                `Artifact directory nesting exceeds MAX_SCAN_DEPTH (${MAX_SCAN_DEPTH}) under "${dirPath}".`
            );
        }
        for (const entry of fs.readdirSync(current.dir, { withFileTypes: true })) {
            if (entry.isSymbolicLink()) {
                continue;
            }
            const full = path.join(current.dir, entry.name);
            if (entry.isDirectory()) {
                stack.push({ dir: full, depth: current.depth + 1 });
            } else if (entry.isFile()) {
                count += 1;
            }
        }
    }
    return count;
}

function verifyDetachedSignatureWithUpdater({
    updaterBin,
    useNodeLauncher,
    inputPath,
    sigPath,
    publicKeyHex,
    env,
    secretHexToRedact,
    label,
}) {
    const verifyArgs = [
        'verify-sig',
        '--input', inputPath,
        '--sig', sigPath,
        '--trust-public-key-hex', publicKeyHex,
        '--json',
    ];
    const verifyEnv = { ...(env || process.env) };
    delete verifyEnv.NODU_UPDATE_SIGNING_KEY_HEX;
    delete verifyEnv.NODU_UPDATE_SIGNING_KEY_FILE;
    if (!verifyEnv.NODU_UPDATER_ALLOW_TEST_KEY) {
        verifyEnv.NODU_UPDATER_ALLOW_TEST_KEY = '1';
    }

    const proc = spawnSync(
        useNodeLauncher ? process.execPath : updaterBin,
        useNodeLauncher ? [updaterBin, ...verifyArgs] : verifyArgs,
        {
            encoding: 'utf8',
            env: verifyEnv,
            maxBuffer: 16 * 1024 * 1024,
        }
    );
    if (proc.error) {
        throw createError(
            'SIGNATURE_VERIFICATION_FAILED',
            `Failed to execute nodu-updater verify-sig for ${label}: ${redactSecret(proc.error.message, secretHexToRedact)}`
        );
    }
    let payload = null;
    if ((proc.stdout || '').trim()) {
        try {
            payload = parseJsonStdout(proc.stdout, secretHexToRedact);
        } catch {
            payload = null;
        }
    }
    if (proc.status !== 0 || !payload || payload.ok !== true) {
        const detail = payload && typeof payload === 'object'
            ? String(payload.error?.message || payload.error || proc.stderr || `exit ${proc.status}`)
            : String((proc.stderr || '').trim() || `exit ${proc.status}`);
        throw createError(
            'SIGNATURE_VERIFICATION_FAILED',
            `Post-build Ed25519 verification failed for ${label}: ${redactSecret(detail, secretHexToRedact)}`
        );
    }
}

// Keep the CLI argument a physical host tuple. The native builder independently
// validates the install markers and the resulting signed update target.
function updatePlatform(host, payload) {
    return payload.profile === 'base' ? `${host}-base` : host;
}

/**
 * Build a cryptographically signed static release repository output (`latest`,
 * `manifests/`, `patches/`, `blobs/`) ready for Caddy static hosting.
 */
function buildUpdateRelease(options = {}) {
    const host = assertSupportedPlatform(options.platform);
    if (typeof options.outDir !== 'string' || !options.outDir.trim()) {
        throw createError('INVALID_OUT_DIR', 'Missing --out-dir <dir>.');
    }

    const resolvedInput = resolveAppPayloadRoot(options.input, host);
    const platform = updatePlatform(host, resolvedInput);
    const rawVersion = options.version !== undefined && options.version !== null && String(options.version).trim() !== ''
        ? String(options.version)
        : resolvedInput.version;
    if (!rawVersion) {
        throw createError(
            'MISSING_VERSION',
            `Could not detect version from "${resolvedInput.payloadRoot}"; pass --version <semver>.`
        );
    }
    const version = assertValidSemver(rawVersion, '--version');

    const hasPrevInput = options.prevInput !== undefined && options.prevInput !== null && String(options.prevInput).trim() !== '';
    const hasPrevVersion = options.prevVersion !== undefined && options.prevVersion !== null && String(options.prevVersion).trim() !== '';
    if (hasPrevVersion && !hasPrevInput) {
        throw createError(
            'MISSING_PREV_INPUT',
            '--prev-version requires --prev-input <dir>.'
        );
    }

    let resolvedPrev = null;
    let prevVersion = null;
    if (hasPrevInput) {
        resolvedPrev = resolveAppPayloadRoot(options.prevInput, host);
        if (updatePlatform(host, resolvedPrev) !== platform) {
            throw createError('UPDATE_PROFILE_MISMATCH', 'The previous and target installations must use the same ESP32 packaging profile.');
        }
        const candidatePrevVersion = hasPrevVersion ? String(options.prevVersion) : resolvedPrev.version;
        if (!candidatePrevVersion) {
            throw createError(
                'MISSING_PREV_VERSION',
                `Could not detect previous version from "${resolvedPrev.payloadRoot}"; pass --prev-version <semver>.`
            );
        }
        prevVersion = assertValidSemver(candidatePrevVersion, '--prev-version');
        if (prevVersion === version) {
            throw createError(
                'IDENTICAL_VERSIONS',
                `--prev-version (${prevVersion}) must differ from target --version (${version}).`
            );
        }
    }

    let effectiveMinRuntimeVersion = null;
    if (options.minRuntimeVersion !== undefined && options.minRuntimeVersion !== null && String(options.minRuntimeVersion).trim() !== '') {
        effectiveMinRuntimeVersion = assertValidSemver(String(options.minRuntimeVersion), '--min-runtime-version');
    } else if (options.minRuntimeVersion === undefined && resolvedInput.runtimeVersion) {
        effectiveMinRuntimeVersion = resolvedInput.runtimeVersion;
    }

    const signingKey = resolveSigningKey({
        secretKeyFile: options.secretKeyFile,
        repoRoot: options.repoRoot,
        env: options.env,
        hostPlatform: options.hostPlatform,
    });

    const updaterBin = findUpdaterBinary({
        updaterBin: options.updaterBin,
        desktopRoot: options.desktopRoot,
        env: options.env,
        hostPlatform: options.hostPlatform,
        hostArch: options.hostArch,
    });

    const payloadScan = scanPayloadLayers(resolvedInput.payloadRoot);
    const prevScan = resolvedPrev ? scanPayloadLayers(resolvedPrev.payloadRoot) : null;
    const diffSummary = prevScan ? summarizePayloadDiff(prevScan, payloadScan) : null;

    const outDir = path.resolve(options.outDir);
    fs.mkdirSync(outDir, { recursive: true });

    const args = [
        'build-release',
        '--app-root', resolvedInput.payloadRoot,
        '--version', version,
        '--platform', platform,
        '--out-dir', outDir,
    ];
    if (resolvedPrev && prevVersion) {
        args.push('--prev-app-root', resolvedPrev.payloadRoot, '--prev-version', prevVersion);
    }
    if (options.notes !== undefined && options.notes !== null && String(options.notes) !== '') {
        args.push('--notes', String(options.notes));
    }
    if (options.channel !== undefined && options.channel !== null && String(options.channel).trim() !== '') {
        args.push('--channel', String(options.channel).trim());
    }
    if (effectiveMinRuntimeVersion) {
        args.push('--min-runtime-version', effectiveMinRuntimeVersion);
    }
    args.push('--json');

    const childEnv = {
        ...(options.env || process.env),
        NODU_UPDATE_SIGNING_KEY_HEX: signingKey.secretKeyHex,
    };
    delete childEnv.NODU_UPDATE_SIGNING_KEY_FILE;

    const useNodeLauncher = process.platform === 'win32' && /\.(?:c?js|mjs)$/i.test(updaterBin);
    const proc = spawnSync(
        useNodeLauncher ? process.execPath : updaterBin,
        useNodeLauncher ? [updaterBin, ...args] : args,
        {
            encoding: 'utf8',
            env: childEnv,
            maxBuffer: 64 * 1024 * 1024,
        }
    );

    if (proc.error) {
        throw createError(
            'UPDATER_EXEC_FAILED',
            `Failed to execute nodu-updater "${updaterBin}": ${redactSecret(proc.error.message, signingKey.secretKeyHex)}`
        );
    }

    let updaterPayload = null;
    if ((proc.stdout || '').trim()) {
        try {
            updaterPayload = parseJsonStdout(proc.stdout, signingKey.secretKeyHex);
        } catch (parseErr) {
            if (proc.status === 0) {
                throw parseErr;
            }
        }
    }

    if (updaterPayload && updaterPayload.ok === false) {
        const detail = typeof updaterPayload.error === 'object' && updaterPayload.error !== null
            ? (updaterPayload.error.message || JSON.stringify(updaterPayload.error))
            : String(updaterPayload.error || 'unknown error');
        throw createError(
            'UPDATER_REPORTED_FAILURE',
            `nodu-updater build-release returned ok=false: ${redactSecret(detail, signingKey.secretKeyHex)}`
        );
    }

    if (proc.status !== 0) {
        const stderr = redactSecret((proc.stderr || '').trim(), signingKey.secretKeyHex);
        throw createError(
            'UPDATER_NONZERO_EXIT',
            `nodu-updater build-release exited with status ${proc.status}${stderr ? `: ${stderr}` : '.'}`
        );
    }

    if (!updaterPayload || updaterPayload.ok !== true) {
        throw createError(
            'UPDATER_INVALID_RESULT',
            'nodu-updater build-release did not return `{ "ok": true, ... }`.'
        );
    }

    const latestPath = path.join(outDir, `latest-${platform}.json`);
    const latestSigPath = path.join(outDir, `latest-${platform}.json.sig`);
    const manifestPath = path.join(outDir, 'manifests', `manifest-${version}-${platform}.json`);
    const manifestSigPath = path.join(outDir, 'manifests', `manifest-${version}-${platform}.json.sig`);

    const latestBytes = assertNonEmptyFile(latestPath, `latest-${platform}.json`);
    const latestSigBytes = assertNonEmptyFile(latestSigPath, `latest-${platform}.json.sig`);
    const manifestBytes = assertNonEmptyFile(manifestPath, `manifest-${version}-${platform}.json`);
    const manifestSigBytes = assertNonEmptyFile(manifestSigPath, `manifest-${version}-${platform}.json.sig`);

    const latestJson = readJsonIfExists(latestPath);
    const manifestJson = readJsonIfExists(manifestPath);
    if (!latestJson || typeof latestJson !== 'object') {
        throw createError('INVALID_LATEST_JSON', `Emitted "${latestPath}" is not a JSON object.`);
    }
    if (!manifestJson || typeof manifestJson !== 'object') {
        throw createError('INVALID_MANIFEST_JSON', `Emitted "${manifestPath}" is not a JSON object.`);
    }
    if (latestJson.platform !== platform || manifestJson.platform !== platform
        || latestJson.version !== version || manifestJson.version !== version
        || latestJson.manifestUrl !== `manifests/manifest-${version}-${platform}.json`) {
        throw createError('UPDATE_TARGET_MISMATCH', `Unexpected update target for ${version} on ${platform}.`);
    }

    const actualManifestBytes = fs.readFileSync(manifestPath);
    const actualManifestSha256 = crypto.createHash('sha256').update(actualManifestBytes).digest('hex');
    const declaredManifestSha256 = typeof latestJson.manifestSha256 === 'string'
        ? latestJson.manifestSha256.trim().toLowerCase()
        : '';
    if (
        declaredManifestSha256 !== actualManifestSha256
        || latestJson.manifestSize !== actualManifestBytes.length
    ) {
        throw createError(
            'MANIFEST_METADATA_MISMATCH',
            `latest-${platform}.json manifest metadata (${latestJson.manifestSha256 ?? 'missing'} / ${latestJson.manifestSize ?? 'missing'} B) `
            + `does not match emitted manifest (${actualManifestSha256} / ${actualManifestBytes.length} B).`
        );
    }

    const rawUpdaterPublicKey = typeof updaterPayload.publicKeyHex === 'string'
        ? updaterPayload.publicKeyHex.trim().toLowerCase()
        : (typeof updaterPayload.result?.publicKeyHex === 'string'
            ? updaterPayload.result.publicKeyHex.trim().toLowerCase()
            : null);
    const publicKeyHex = (rawUpdaterPublicKey && /^[0-9a-f]{64}$/.test(rawUpdaterPublicKey))
        ? rawUpdaterPublicKey
        : deriveEd25519PublicKeyHex(signingKey.secretKeyHex);

    if (publicKeyHex) {
        verifyDetachedSignatureWithUpdater({
            updaterBin,
            useNodeLauncher,
            inputPath: latestPath,
            sigPath: latestSigPath,
            publicKeyHex,
            env: options.env,
            secretHexToRedact: signingKey.secretKeyHex,
            label: `latest-${platform}.json`,
        });
        verifyDetachedSignatureWithUpdater({
            updaterBin,
            useNodeLauncher,
            inputPath: manifestPath,
            sigPath: manifestSigPath,
            publicKeyHex,
            env: options.env,
            secretHexToRedact: signingKey.secretKeyHex,
            label: `manifest-${version}-${platform}.json`,
        });
    }

    let expectedPatchPath = null;
    let patchBytes = null;
    if (resolvedPrev && prevVersion) {
        const canonicalPatchRel = path.join('patches', `patch-${prevVersion}-to-${version}-${platform}.pak`);
        const declaredPatch = manifestJson.patches && typeof manifestJson.patches === 'object'
            ? manifestJson.patches[prevVersion]
            : null;
        const declaredRel = typeof declaredPatch === 'string'
            ? declaredPatch
            : (declaredPatch?.url || declaredPatch?.path || null);
        const resolvedPatchCandidate = declaredRel
            ? path.resolve(outDir, declaredRel)
            : path.join(outDir, canonicalPatchRel);

        if (!isPathInside(resolvedPatchCandidate, outDir)) {
            throw createError(
                'PATH_ESCAPE',
                `Manifest patch path "${declaredRel}" escapes output directory "${outDir}".`
            );
        }

        if (fs.existsSync(resolvedPatchCandidate) || (diffSummary && diffSummary.totalChangedFiles > 0)) {
            patchBytes = assertNonEmptyFile(resolvedPatchCandidate, `delta patch ${prevVersion} -> ${version}`);
            expectedPatchPath = resolvedPatchCandidate;
        }
    }

    const blobsDir = path.join(outDir, 'blobs');
    const blobCount = countFilesRecursive(blobsDir);
    const publicKeyFingerprint = publicKeyHex
        ? crypto
            .createHash('sha256')
            .update(Buffer.from(publicKeyHex, 'hex'))
            .digest('hex')
            .slice(0, 16)
        : null;

    return {
        version,
        prevVersion,
        platform,
        channel: options.channel ? String(options.channel).trim() : 'stable',
        minRuntimeVersion: effectiveMinRuntimeVersion,
        outDir,
        updaterBin,
        input: {
            inputPath: resolvedInput.inputPath,
            payloadRoot: resolvedInput.payloadRoot,
            layout: resolvedInput.layout,
            protectedSiblings: resolvedInput.protectedSiblings,
            runtimeVersion: resolvedInput.runtimeVersion,
        },
        prevInput: resolvedPrev
            ? {
                inputPath: resolvedPrev.inputPath,
                payloadRoot: resolvedPrev.payloadRoot,
                layout: resolvedPrev.layout,
                protectedSiblings: resolvedPrev.protectedSiblings,
                runtimeVersion: resolvedPrev.runtimeVersion,
            }
            : null,
        signing: {
            source: signingKey.source,
            publicKeyHex: publicKeyHex || null,
            publicKeyFingerprint,
            keyFingerprint: publicKeyFingerprint,
        },
        payloadSummary: {
            totalFiles: payloadScan.totalFiles,
            totalBytes: payloadScan.totalBytes,
            layers: payloadScan.layers,
        },
        diffSummary,
        artifacts: {
            latestJson: latestPath,
            latestSig: latestSigPath,
            latestBytes,
            latestSigBytes,
            manifestJson: manifestPath,
            manifestSig: manifestSigPath,
            manifestBytes,
            manifestSigBytes,
            patchPak: expectedPatchPath,
            patchBytes,
            blobsDir,
            blobCount,
        },
        updaterResult: updaterPayload.result ?? null,
    };
}

function usageText() {
    return [
        'Usage: node scripts/build-update-release.cjs \\',
        '  --input <dir> --platform <darwin-arm64|darwin-x64|win32-x64> --out-dir <dir> \\',
        '  [--version <semver>] [--prev-input <dir> --prev-version <semver>] \\',
        '  [--secret-key-file <outside-repo-path>] [--notes <text>] [--channel <stable>] \\',
        '  [--min-runtime-version <ver>] [--updater-bin <path>] [--json]',
    ].join('\n');
}

function parseCliArgs(argv = process.argv.slice(2)) {
    const { values } = parseArgs({
        args: argv,
        options: {
            input: { type: 'string' },
            platform: { type: 'string' },
            'out-dir': { type: 'string' },
            version: { type: 'string' },
            'prev-input': { type: 'string' },
            'prev-version': { type: 'string' },
            'secret-key-file': { type: 'string' },
            notes: { type: 'string' },
            channel: { type: 'string' },
            'min-runtime-version': { type: 'string' },
            'updater-bin': { type: 'string' },
            json: { type: 'boolean' },
            help: { type: 'boolean', short: 'h' },
        },
        strict: true,
        allowPositionals: false,
    });
    return values;
}

function runCli(argv = process.argv.slice(2)) {
    let values = {};
    try {
        values = parseCliArgs(argv);
    } catch (error) {
        const wantJson = argv.includes('--json');
        if (wantJson) {
            process.stdout.write(JSON.stringify({
                ok: false,
                error: { code: 'INVALID_ARGS', message: error.message },
            }) + '\n');
        } else {
            process.stderr.write(`build-update-release: ${error.message}\n${usageText()}\n`);
        }
        return 1;
    }

    if (values.help) {
        process.stdout.write(`${usageText()}\n`);
        return 0;
    }

    try {
        const result = buildUpdateRelease({
            input: values.input,
            platform: values.platform,
            outDir: values['out-dir'],
            version: values.version,
            prevInput: values['prev-input'],
            prevVersion: values['prev-version'],
            secretKeyFile: values['secret-key-file'],
            notes: values.notes,
            channel: values.channel,
            minRuntimeVersion: values['min-runtime-version'],
            updaterBin: values['updater-bin'],
        });

        if (values.json) {
            process.stdout.write(JSON.stringify({ ok: true, result }) + '\n');
        } else {
            process.stdout.write(
                `build-update-release: built ${result.version} (${result.platform}) -> ${result.outDir}\n`
                + `  payloadRoot: ${result.input.payloadRoot} (${result.payloadSummary.totalFiles} files)\n`
                + `  manifest:    ${path.relative(result.outDir, result.artifacts.manifestJson)} (+ .sig)\n`
                + (result.artifacts.patchPak
                    ? `  deltaPatch:  ${path.relative(result.outDir, result.artifacts.patchPak)} (${result.artifacts.patchBytes} B, ${result.diffSummary?.applyStrategy || 'delta'})\n`
                    : '')
                + `  latest:      ${path.relative(result.outDir, result.artifacts.latestJson)} (+ .sig)\n`
            );
        }
        return 0;
    } catch (error) {
        if (values.json) {
            process.stdout.write(JSON.stringify({
                ok: false,
                error: {
                    code: error.code || 'BUILD_RELEASE_FAILED',
                    message: error.message,
                },
            }) + '\n');
        } else {
            process.stderr.write(`build-update-release: ${error.message}\n`);
        }
        return 1;
    }
}

if (require.main === module) {
    process.exitCode = runCli();
}

module.exports = {
    SUPPORTED_PLATFORMS,
    SEMVER_RE,
    MAX_SCAN_DEPTH,
    buildUpdateRelease,
    resolveAppPayloadRoot,
    resolveSigningKey,
    findUpdaterBinary,
    classifyPayloadLayer,
    scanPayloadLayers,
    summarizePayloadDiff,
    parseCliArgs,
    runCli,
};
