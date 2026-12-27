// SPDX-License-Identifier: MIT
'use strict';

const fs = require('node:fs');
const path = require('node:path');
const crypto = require('node:crypto');

const CORE_VERSION = '3.3.12';
const CLI_VERSION = '1.5.1';
const INDEX_URL = 'https://espressif.github.io/arduino-esp32/package_esp32_index.json';
const CORRESPONDING_SOURCES_URL = 'https://github.com/libai1024/nodu/releases';
const PROFILE_ID = `esp32_esp32_${CORE_VERSION}_${crypto.createHash('sha256').update(`esp32:esp32@${CORE_VERSION} (${INDEX_URL})`).digest('hex').slice(0, 16)}`;
const NATIVE_CTAGS_OVERRIDE = '# Nodu: use the bundled native Apple Silicon Arduino ctags.\ntools.ctags.path={runtime.platform.path}/../../../tools/ctags/darwin-arm64\n';
const BUILTINS = { ctags: '5.8-arduino11', 'dfu-discovery': '0.1.2', 'mdns-discovery': '1.1.0', 'serial-discovery': '1.5.2', 'serial-monitor': '0.15.0' };
// Unopened ESP32 chip SDK libraries and unused debug/DFU tools omitted from Nodu's ESP32-C3 / ESP32-S3 distribution.
const UNOPENED_ESP32_TOOLS = new Set([
    'esp32:esp32-libs',
    'esp32:esp32s2-libs',
    'esp32:esp32c2-libs',
    'esp32:esp32c5-libs',
    'esp32:esp32c6-libs',
    'esp32:esp32h2-libs',
    'esp32:esp32p4-libs',
    'esp32:esp32p4_es-libs',
    'esp32:riscv32-esp-elf-gdb',
    'esp32:xtensa-esp-elf-gdb',
    'esp32:openocd-esp32',
    'arduino:dfu-util',
]);
const HOSTS = {
    // Match pinned CLI 1.5.1: aarch64-apple-darwin is NOT recognized by its
    // host matcher, so mklittlefs currently selects the official x64 archive.
    'darwin-arm64': ['arm64-apple-darwin', 'x86_64-apple-darwin', 'i386-apple-darwin11'],
    'darwin-x64': ['x86_64-apple-darwin', 'i386-apple-darwin11'],
    'win32-x64': ['x86_64-mingw32', 'i686-mingw32'],
    'linux-x64': ['x86_64-pc-linux-gnu', 'x86_64-linux-gnu'],
    'linux-arm64': ['aarch64-linux-gnu', 'arm64-linux-gnueabihf'],
};
function sha256File(file) {
    const hash = crypto.createHash('sha256'), fd = fs.openSync(file, 'r'), buffer = Buffer.alloc(1024 * 1024);
    try { let n; while ((n = fs.readSync(fd, buffer, 0, buffer.length, null))) { hash.update(buffer.subarray(0, n)); } }
    finally { fs.closeSync(fd); }
    return hash.digest('hex');
}
function sha256Bytes(bytes) {
    return crypto.createHash('sha256').update(bytes).digest('hex');
}
function relativePath(value) {
    return typeof value === 'string' && !!value && !value.includes('\\') && !value.includes(':') && !value.includes('\0')
        && !path.posix.isAbsolute(value) && !value.split('/').some(part => !part || part === '.' || part === '..');
}
function verifyFile(root, record) {
    if (!relativePath(record.path) || !/^[a-f0-9]{64}$/.test(record.sha256) || !Number.isSafeInteger(record.size) || record.size < 0) {
        throw new Error('Arduino 离线资源清单无效');
    }
    const file = path.join(root, record.path), realRoot = fs.realpathSync(root);
    for (let next = file; next !== root && next.length >= root.length; next = path.dirname(next)) {
        if (fs.lstatSync(next).isSymbolicLink()) { throw new Error(`Arduino 资源不能为符号链接：${record.path}`); }
    }
    const stat = fs.statSync(file);
    if (!fs.realpathSync(file).startsWith(realRoot + path.sep) || !stat.isFile() || stat.size !== record.size || sha256File(file) !== record.sha256) {
        throw new Error(`Arduino 离线资源损坏：${record.path}`);
    }
    return file;
}
function planPackages(indices, host) {
    const preference = HOSTS[host]; if (!preference) { throw new Error(`不支持 Arduino 发布目标 ${host}`); }
    const packages = [...indices.esp32.packages, ...indices.arduino.packages];
    const esp = indices.esp32.packages.find(pkg => pkg.name === 'esp32');
    const platform = esp?.platforms.find(item => item.architecture === 'esp32' && item.version === CORE_VERSION);
    if (!platform) { throw new Error(`索引缺少 ESP32 Core ${CORE_VERSION}`); }
    const records = [{ id: `esp32:esp32@${CORE_VERSION}`, ...platform }];
    const activeDependencies = platform.toolsDependencies.filter(dep => !UNOPENED_ESP32_TOOLS.has(`${dep.packager}:${dep.name}`));
    for (const dependency of [...activeDependencies, ...Object.entries(BUILTINS).map(([name, version]) => ({ packager: 'builtin', name, version }))]) {
        const tool = packages.filter(pkg => pkg.name === dependency.packager).flatMap(pkg => pkg.tools || [])
            .find(item => item.name === dependency.name && item.version === dependency.version);
        const asset = preference.map(candidate => tool?.systems.find(system => system.host === candidate)).find(Boolean);
        if (!asset) { throw new Error(`索引缺少 ${dependency.packager}:${dependency.name}@${dependency.version} 的 ${host} 归档`); }
        records.push({ id: `${dependency.packager}:${dependency.name}@${dependency.version}`, ...asset });
    }
    return { platform, packager: esp, records };
}
function verifyPlan(plan, host, slimmedPackages = {}) {
    const locked = require('./arduino-release.lock.json').hosts[host];
    if (!locked) { throw new Error('Arduino 官方资源锁与依赖闭包不一致'); }
    const scope = require('./arduino-compiler-scope.json');
    if (!slimmedPackages || typeof slimmedPackages !== 'object' || Array.isArray(slimmedPackages)) {
        throw new Error('Arduino 裁剪记录无效');
    }
    const ids = Object.keys(slimmedPackages);
    if (ids.length && (ids.length !== Object.keys(scope).length
        || ids.some(id => !Object.hasOwn(scope, id) || !plan.records.some(item => item.id === id)))) {
        throw new Error('Arduino 裁剪范围与当前主机不匹配');
    }
    const activeLockedCount = Object.keys(locked).filter(id => !UNOPENED_ESP32_TOOLS.has(id.split('@')[0])).length;
    if (activeLockedCount !== plan.records.length || new Set(plan.records.map(item => item.id)).size !== plan.records.length) {
        throw new Error('Arduino 官方资源锁与依赖闭包不一致');
    }
    for (const asset of plan.records) {
        const record = locked[asset.id];
        if (!record || UNOPENED_ESP32_TOOLS.has(asset.id.split('@')[0]) || record.file !== asset.archiveFileName || record.url !== asset.url) {
            throw new Error(`Arduino 官方资源锁不匹配：${asset.id}`);
        }
        const assetSha = asset.checksum.replace(/^SHA-256:/, '').toLowerCase();
        const assetSize = Number(asset.size);
        const exactMatch = record.size === assetSize && record.sha256 === assetSha;
        if (Object.hasOwn(slimmedPackages, asset.id)) {
            const slim = slimmedPackages[asset.id], approved = scope[asset.id][host];
            // The existing Windows distribution also updates its Espressif index.
            // On Apple Silicon the original index stays intact.
            if (!approved || slim?.upstreamSha256 !== record.sha256 || slim.upstreamSize !== record.size
                || slim.slimmedSha256 !== approved.sha256 || slim.slimmedSize !== approved.size
                || JSON.stringify(slim.prunedPrefixes) !== JSON.stringify(scope[asset.id].prunedPrefixes)
                || (host === 'win32-x64' ? assetSha !== approved.sha256 || assetSize !== approved.size : !exactMatch)) {
                throw new Error(`Arduino 裁剪归档与已核对内容不符：${asset.id}`);
            }
        } else if (!exactMatch) {
            throw new Error(`Arduino 官方资源锁不匹配：${asset.id}`);
        }
    }
}

function installProfile(plan, slimmedPackages = {}) {
    const pkg = { ...plan.packager, platforms: [plan.platform] };
    if (Object.keys(slimmedPackages).length) {
        pkg.tools = pkg.tools.map(tool => {
            const id = `${pkg.name}:${tool.name}@${tool.version}`;
            const slim = slimmedPackages[id];
            if (!slim) return tool;
            const archive = plan.records.find(item => item.id === id).archiveFileName;
            return { ...tool, systems: tool.systems.map(system => system.archiveFileName !== archive ? system
                : { ...system, size: String(slim.slimmedSize), checksum: 'SHA-256:' + slim.slimmedSha256 }) };
        });
    }
    return { packages: [pkg], IsTrusted: false, version: 2 };
}

const OFFER_PATH = 'sources/CORRESPONDING-SOURCES.json';

function reviewedLock(host) {
    if (host === 'darwin-arm64') return require('./arduino-release-sources.lock.json');
    if (host === 'win32-x64') return require('./arduino-release-sources.win32-x64.lock.json');
}

function verifyReviewedSources(host, required, coverage, sourcePool) {
    const lock = reviewedLock(host);
    // Other host targets retain their existing per-component validation.
    if (!lock) return;
    if (lock.schemaVersion !== 1 || !lock.hosts.includes(host)) throw new Error('对应源码锁与发行主机不匹配');
    const claims = new Map(coverage.map(item => [item.component, item]));
    if (claims.size !== coverage.length) throw new Error('对应源码组件声明重复');
    const approved = new Map(lock.coverage.map(item => [item.component, item]));
    for (const id of required) {
        const entry = approved.get(id), claim = claims.get(id);
        const selected = new Set(claim.files);
        if (entry?.complete !== true || !Array.isArray(claim.hosts) || claim.hosts.length !== 1 || claim.hosts[0] !== host
            || selected.size !== claim.files.length || selected.size !== entry.files.length
            || !entry.files.every(name => selected.has('sources/' + name))) {
            throw new Error(`对应源码组件与审核记录不符：${id}`);
        }
    }
    for (const pin of lock.files) {
        const item = sourcePool.get('sources/' + pin.path);
        if (!item || item.kind !== pin.kind || item.size !== pin.size || item.sha256 !== pin.sha256 || item.url !== pin.url) {
            throw new Error(`对应源码或许可与审核记录不符：${pin.path}`);
        }
    }
    // Same canonical UTF-8 byte order and lines as the Python source collector.
    // Notice files extracted from archives have no separate coverage entries.
    const notices = [];
    for (const file of sourcePool.values()) {
        if (file.kind !== 'license' || !file.path.startsWith('sources/') || file.path === OFFER_PATH) continue;
        notices.push({ name: Buffer.from(file.path.slice('sources/'.length)), file });
    }
    const digest = crypto.createHash('sha256');
    for (const { name, file } of notices.sort((a, b) => Buffer.compare(a.name, b.name))) {
        digest.update(file.sha256 + ' ' + file.size + ' ').update(name).update('\n');
    }
    if (notices.length !== lock.licenseInventory?.count || digest.digest('hex') !== lock.licenseInventory.sha256) {
        throw new Error('对应源码许可文件清单与审核记录不符');
    }
}

function verifyExternalOffer(root, manifest) {
    const offer = JSON.parse(fs.readFileSync(path.join(root, OFFER_PATH), 'utf8'));
    if (offer.schema !== 1 || offer.host !== manifest.host || offer.bundleId !== manifest.id
        || offer.delivery !== 'external-offer' || offer.correspondingSourcesUrl !== CORRESPONDING_SOURCES_URL
        || manifest.correspondingSourcesUrl !== CORRESPONDING_SOURCES_URL || !Array.isArray(offer.externalSources)
        || offer.externalSources.length !== manifest.externalSources.length) {
        throw new Error('Arduino 外部源码交付与应用清单不一致');
    }
    manifest.externalSources.forEach((record, index) => {
        if (['path', 'kind', 'sha256', 'size', 'url'].some(key => offer.externalSources[index]?.[key] !== record[key])) {
            throw new Error('Arduino 外部源码交付记录与应用清单不一致');
        }
    });
}

function validateBundle(root, expectedHost, { allowUnreleased = false } = {}) {
    root = path.resolve(root);
    if (fs.lstatSync(root).isSymbolicLink() || !fs.lstatSync(path.join(root, 'manifest.json')).isFile()) {
        throw new Error('Arduino 资源目录或清单不能为符号链接');
    }
    const manifest = JSON.parse(fs.readFileSync(path.join(root, 'manifest.json'), 'utf8'));
    if (manifest.schemaVersion !== 1 || manifest.host !== expectedHost || !HOSTS[manifest.host] || manifest.cliVersion !== CLI_VERSION
        || manifest.coreVersion !== CORE_VERSION || !Array.isArray(manifest.files) || !manifest.files.length || typeof manifest.id !== 'string') {
        throw new Error('Arduino 离线资源版本或主机不匹配');
    }
    const paths = new Set(), targets = new Set();
    for (const record of manifest.files) {
        const key = record.path?.toLowerCase(); if (paths.has(key)) { throw new Error(`Arduino 资源路径重复：${record.path}`); } paths.add(key);
        if (!['index', 'package', 'cli', 'profile', 'native', 'source', 'license'].includes(record.kind)) { throw new Error('Arduino 资源类型无效'); }
        if (['source', 'license'].includes(record.kind)) { if (record.target !== undefined) { throw new Error('源码与许可不得写入运行目录'); } }
        else {
            if (!relativePath(record.target) || targets.has(record.target.toLowerCase())) { throw new Error('Arduino 资源目标无效或重复'); }
            targets.add(record.target.toLowerCase());
            const valid = record.kind === 'index' ? /^data\/(?:package_index\.json(?:\.sig)?|package_esp32_index\.json|library_index\.json(?:\.sig)?)$/.test(record.target)
                : record.kind === 'package' ? /^downloads\/packages\/[^/]+$/.test(record.target)
                    : record.kind === 'cli' ? /^downloads\/arduino-cli_[^/]+\.(?:tar\.gz|zip)$/.test(record.target)
                        : record.kind === 'native' ? record.target === `tools/ctags/${manifest.host}/ctags` && manifest.host === 'darwin-arm64'
                            : record.target.startsWith(`data/internal/${PROFILE_ID}/`);
            if (!valid) { throw new Error(`Arduino 资源目标不在约定目录：${record.target}`); }
        }
        if (record.mode !== undefined && ![0o644, 0o755].includes(record.mode)) { throw new Error('Arduino 资源权限无效'); }
        verifyFile(root, record);
    }
    const byTarget = target => manifest.files.find(file => file.target === target);
    const readIndex = name => {
        const record = byTarget(`data/${name}`); if (!record) { throw new Error(`Arduino 离线资源缺少索引 ${name}`); }
        return JSON.parse(fs.readFileSync(path.join(root, record.path), 'utf8'));
    };
    const plan = planPackages({ esp32: readIndex('package_esp32_index.json'), arduino: readIndex('package_index.json') }, expectedHost);
    verifyPlan(plan, expectedHost, manifest.slimmedPackages);
    readIndex('library_index.json');
    for (const asset of plan.records) {
        const record = byTarget(`downloads/packages/${asset.archiveFileName}`);
        const slim = manifest.slimmedPackages?.[asset.id];
        if (!record || record.sha256 !== (slim?.slimmedSha256 ?? asset.checksum.replace(/^SHA-256:/, '').toLowerCase())
            || record.size !== (slim?.slimmedSize ?? Number(asset.size))) {
            throw new Error(`Arduino 离线资源缺少或不匹配 ${asset.id}`);
        }
    }
    for (const record of manifest.files.filter(f => f.kind === 'package')) {
        if (!plan.records.some(asset => `downloads/packages/${asset.archiveFileName}` === record.target)) {
            throw new Error(`Arduino 离线资源包含未启用芯片冗余归档：${record.target}`);
        }
    }
    const cliManifest = JSON.parse(fs.readFileSync(path.join(__dirname, '../scope-extension/resources/arduino/cli-manifest.json'), 'utf8'));
    const cliAsset = cliManifest.assets[expectedHost], cli = byTarget(`downloads/${cliAsset.file}`);
    if (!cli || cli.kind !== 'cli' || cli.sha256 !== cliAsset.sha256) { throw new Error('Arduino 离线资源缺少固定版本 CLI'); }
    for (const file of ['boards.txt', 'platform.txt', 'installed.json']) {
        if (!byTarget(`data/internal/${PROFILE_ID}/${file}`)) { throw new Error(`Arduino 离线资源缺少 profile Core ${file}`); }
    }
    if (manifest.slimmedPackages) {
        const installed = readIndex(`internal/${PROFILE_ID}/installed.json`);
        if (JSON.stringify(installed) !== JSON.stringify(installProfile(plan, manifest.slimmedPackages))) {
            throw new Error('Arduino 裁剪编译器与 installed.json 不匹配');
        }
    }
    const externalOffer = manifest.sourceDelivery === 'external-offer';
    const sourcePool = new Map(manifest.files.filter(r => ['source', 'license'].includes(r.kind)).map(r => [r.path, r]));
    if (externalOffer) {
        if (manifest.files.some(record => record.kind === 'source')) {
            throw new Error('Arduino 外部源码交付不应内嵌源码压缩包');
        }
        if (sourcePool.get(OFFER_PATH)?.kind !== 'license') {
            throw new Error('Arduino 外部源码交付缺少 sources/CORRESPONDING-SOURCES.json');
        }
        if (!Array.isArray(manifest.externalSources) || !manifest.externalSources.length) {
            throw new Error('Arduino 外部源码交付缺少 externalSources 记录');
        }
        for (const ext of manifest.externalSources) {
            if (ext.kind !== 'source' || !relativePath(ext.path) || !/^[a-f0-9]{64}$/.test(ext.sha256) || !Number.isSafeInteger(ext.size) || ext.size <= 0) {
                throw new Error('Arduino 外部源码记录无效');
            }
            if (paths.has(ext.path.toLowerCase())) throw new Error(`Arduino 外部源码路径重复：${ext.path}`);
            paths.add(ext.path.toLowerCase());
            sourcePool.set(ext.path, ext);
        }
        verifyExternalOffer(root, manifest);
    }
    const required = [`arduino-cli@${CLI_VERSION}`, ...plan.records.map(record => record.id)];
    if (!allowUnreleased) {
        const components = new Map(manifest.components?.map(c => [c.id, c.archive]));
        if (components.size !== required.length || manifest.components.length !== required.length
            || manifest.files.filter(r => r.kind === 'cli').length !== 1 || components.get(required[0]) !== cli.path
            || plan.records.some(asset => components.get(asset.id) !== byTarget('downloads/packages/' + asset.archiveFileName).path)) {
            throw new Error('Arduino 运行组件和锁定归档不一致');
        }
    }
    const missingSources = required.filter(component => !manifest.sourceCoverage?.some(item => item.component === component && item.complete === true
        && (item.hosts === undefined || (Array.isArray(item.hosts) && item.hosts.includes(expectedHost)))
        && Array.isArray(item.files) && item.files.length
        && item.files.every(file => sourcePool.has(file))
        && item.files.some(file => sourcePool.get(file)?.kind === 'source')));
    if (!allowUnreleased && (manifest.releaseReady !== true || missingSources.length)) {
        throw new Error(`Arduino 离线包缺少对应源码交付：${missingSources.join(', ') || '未完成发布材料审查'}`);
    }
    if (!allowUnreleased) verifyReviewedSources(expectedHost, required, manifest.sourceCoverage, sourcePool);
    if (!allowUnreleased && expectedHost === 'darwin-arm64') {
        const native = byTarget('tools/ctags/darwin-arm64/ctags');
        if (!native || native.kind !== 'native' || native.mode !== 0o755 || native.version !== '5.8-arduino11'
            || !manifest.sourceCoverage?.some(coverage => coverage.component === 'builtin:ctags@5.8-arduino11'
                && coverage.files.some(file => sourcePool.get(file)?.kind === 'source' && sourcePool.get(file).sha256 === native.sourceSha256))) {
            throw new Error('Arduino arm64 发行包缺少对应源码可追溯的原生 ctags');
        }
        const header = Buffer.alloc(12), fd = fs.openSync(path.join(root, native.path), 'r');
        try { fs.readSync(fd, header, 0, 12, 0); } finally { fs.closeSync(fd); }
        if (header.readUInt32LE(0) !== 0xfeedfacf || header.readUInt32LE(4) !== 0x0100000c) { throw new Error('Arduino ctags 不是原生 arm64 Mach-O'); }
        const build = sourcePool.get('native/CTAGS-BUILD.json'), recipe = sourcePool.get('native/build-arduino-native-ctags.cjs');
        if (build?.kind !== 'source' || recipe?.kind !== 'source' || sourcePool.get('native/CTAGS-COPYING')?.kind !== 'license'
            || recipe.sha256 !== sha256File(path.join(__dirname, 'build-arduino-native-ctags.cjs'))) {
            throw new Error('Arduino 原生 ctags 缺少构建记录、重建脚本或许可');
        }
        if (!externalOffer) {
            const provenance = JSON.parse(fs.readFileSync(path.join(root, build.path), 'utf8'));
            if (provenance.host !== expectedHost || provenance.version !== native.version
                || provenance.source?.sha256 !== native.sourceSha256 || provenance.binary?.sha256 !== native.buildBinarySha256
                || native.buildBinarySha256 !== native.sha256) {
                throw new Error('Arduino 原生 ctags 构建记录不匹配');
            }
        }
        const override = byTarget(`data/internal/${PROFILE_ID}/platform.local.txt`);
        if (!override || fs.readFileSync(path.join(root, override.path), 'utf8') !== NATIVE_CTAGS_OVERRIDE) { throw new Error('Arduino 原生 ctags 缺少可迁移的平台配置'); }
    }
    return manifest;
}
function bundleSource(desktop, host) {
    return path.join(process.env.NODU_ARDUINO_RELEASE_BUNDLES || path.join(desktop, '.tools/arduino-release'), host);
}
function copyBundle(source, resources, host, hosts = [host], options = {}) {
    const manifest = validateBundle(source, host, options), root = path.join(resources, 'arduino/offline'), destination = path.join(root, host);
    const omitSources = options.omitSources !== false && !options.allowUnreleased;
    fs.mkdirSync(destination, { recursive: true });
    if (!omitSources) {
        for (const record of manifest.files) {
            const file = path.join(destination, record.path); fs.mkdirSync(path.dirname(file), { recursive: true });
            fs.copyFileSync(path.join(source, record.path), file, fs.constants.COPYFILE_FICLONE); if (record.mode) { fs.chmodSync(file, record.mode); }
        }
        fs.copyFileSync(path.join(source, 'manifest.json'), path.join(destination, 'manifest.json'));
        fs.writeFileSync(path.join(root, 'required.json'), JSON.stringify({ schemaVersion: 1, hosts: [...hosts].sort() }, null, 2) + '\n');
        return manifest;
    }
    const externalSources = (manifest.sourceDelivery === 'external-offer' ? manifest.externalSources : manifest.files.filter(r => r.kind === 'source'))
        .map(r => ({ path: r.path, kind: 'source', size: r.size, sha256: r.sha256, ...(r.url ? { url: r.url } : {}) }));
    const keptFiles = [];
    for (const record of manifest.files) {
        if (record.kind === 'source' || record.path === 'sources/CORRESPONDING-SOURCES.json') { continue; }
        const file = path.join(destination, record.path); fs.mkdirSync(path.dirname(file), { recursive: true });
        fs.copyFileSync(path.join(source, record.path), file, fs.constants.COPYFILE_FICLONE); if (record.mode) { fs.chmodSync(file, record.mode); }
        keptFiles.push({ ...record });
    }
    const offerRel = OFFER_PATH;
    const offerDoc = JSON.stringify({
        schema: 1,
        bundleId: manifest.id,
        host,
        delivery: 'external-offer',
        correspondingSourcesUrl: CORRESPONDING_SOURCES_URL,
        notice: 'Corresponding upstream source archives for GPL/LGPL Arduino CLI and ESP32 toolchain binaries are published alongside Nodu releases and recorded with exact SHA-256 digests below.',
        externalSources,
    }, null, 2) + '\n';
    const offerFile = path.join(destination, offerRel);
    fs.mkdirSync(path.dirname(offerFile), { recursive: true });
    fs.writeFileSync(offerFile, offerDoc);
    const offerBytes = Buffer.from(offerDoc, 'utf8');
    keptFiles.push({ path: offerRel, kind: 'license', size: offerBytes.length, sha256: sha256Bytes(offerBytes) });
    keptFiles.sort((a, b) => a.path.localeCompare(b.path));

    const outManifest = {
        ...manifest,
        sourceDelivery: 'external-offer',
        correspondingSourcesUrl: CORRESPONDING_SOURCES_URL,
        externalSources,
        files: keptFiles,
        totalBytes: keptFiles.reduce((sum, r) => sum + r.size, 0),
    };
    fs.writeFileSync(path.join(destination, 'manifest.json'), JSON.stringify(outManifest, null, 2) + '\n');
    fs.writeFileSync(path.join(root, 'required.json'), JSON.stringify({ schemaVersion: 1, hosts: [...hosts].sort() }, null, 2) + '\n');
    validateBundle(destination, host, options);
    return outManifest;
}
function refreshManifests(appPath) {
    function visit(directory) {
        for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
            const file = path.join(directory, entry.name);
            if (entry.isDirectory()) { visit(file); }
            else if (entry.name === 'manifest.json' && path.basename(path.dirname(directory)) === 'offline' && HOSTS[path.basename(directory)]) {
                const manifest = JSON.parse(fs.readFileSync(file, 'utf8'));
                if (manifest.schemaVersion !== 1 || !Array.isArray(manifest.files)) { throw new Error('Arduino 签名后资源清单无效'); }
                for (const record of manifest.files.filter(item => item.kind === 'native')) {
                    if (!relativePath(record.path)) { throw new Error('Arduino 原生工具路径无效'); }
                    const full = path.join(directory, record.path);
                    record.buildBinarySha256 ||= record.sha256;
                    record.sha256 = sha256File(full); record.size = fs.statSync(full).size;
                }
                manifest.totalBytes = manifest.files.reduce((total, record) => total + record.size, 0);
                fs.writeFileSync(file, JSON.stringify(manifest, null, 2) + '\n');
            }
        }
    }
    visit(appPath);
}
module.exports = { CORE_VERSION, CLI_VERSION, INDEX_URL, CORRESPONDING_SOURCES_URL, PROFILE_ID, NATIVE_CTAGS_OVERRIDE, BUILTINS, UNOPENED_ESP32_TOOLS, HOSTS, sha256File, relativePath, verifyFile, planPackages, verifyPlan, installProfile, validateBundle, bundleSource, copyBundle, refreshManifests };
