// SPDX-License-Identifier: MIT
'use strict';
const fs = require('node:fs');
const path = require('node:path');
const crypto = require('node:crypto');
const { checkArmLibraries, unusedWindowsLibrary } = require('./stm32-arm-multilib.cjs');

const CORRESPONDING_SOURCES_URL = 'https://github.com/libai1024/nodu/releases';
const hash = file => crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
const hashBytes = bytes => crypto.createHash('sha256').update(bytes).digest('hex');
const validRelPath = value => typeof value === 'string' && !!value && !path.isAbsolute(value)
    && !value.includes(':') && !value.includes('\0') && !value.split(/[\\/]/).some(p => p === '..' || p === '.' || p === '');

function validateToolkit(root) {
    const manifest = JSON.parse(fs.readFileSync(path.join(root, 'toolkit.json'), 'utf8'));
    if (manifest.profile !== 'release') throw new Error('STM32 发布需要 profile=release 的工具包；不能分发 Xcode/Homebrew 开发工具包。');
    if (!Array.isArray(manifest.files) || !manifest.files.length) throw new Error('STM32 工具包没有文件清单');
    const realRoot = fs.realpathSync(root);
    for (const file of manifest.files) {
        if (!validRelPath(file.path)) throw new Error('STM32 清单路径无效');
        const target = path.resolve(root, file.path);
        const real = fs.realpathSync(target);
        if (!real.startsWith(realRoot + path.sep)) throw new Error(`STM32 文件越界：${file.path}`);
        const stat = fs.statSync(target);
        if (!stat.isFile() || stat.size !== file.size || hash(target) !== file.sha256) throw new Error(`STM32 工具包文件损坏：${file.path}`);
    }
    if (!manifest.files.some(f => f.path.startsWith('licenses/'))) throw new Error('STM32 工具包缺少许可文件');
    if (!Array.isArray(manifest.sourceArchives) || !manifest.sourceArchives.length) throw new Error('STM32 工具包缺少对应源码归档记录');
    if (manifest.sourceDelivery === 'external-offer') {
        if (!manifest.files.some(f => f.path === 'licenses/CORRESPONDING-SOURCES.json')) {
            throw new Error('STM32 外部源码交付缺少 licenses/CORRESPONDING-SOURCES.json');
        }
        for (const source of manifest.sourceArchives) {
            if (!validRelPath(source.path) || !/^[a-f0-9]{64}$/.test(source.sha256) || !Number.isSafeInteger(source.size) || source.size <= 0) {
                throw new Error('STM32 外部源码归档记录无效');
            }
            if (manifest.files.some(f => f.path === source.path)) {
                throw new Error(`STM32 外部源码交付不应内嵌源码压缩包：${source.path}`);
            }
        }
    } else {
        for (const source of manifest.sourceArchives) {
            if (!manifest.files.some(f => f.path === source.path && f.sha256 === source.sha256)) {
                throw new Error('STM32 源码归档不在校验清单内');
            }
        }
    }
    checkArmLibraries(manifest);
    return manifest;
}

function toolkitSource(desktop, platform, arch) {
    const base = process.env.NODU_STM32_RELEASE_TOOLKITS;
    return base ? path.join(base, `${platform}-${arch}`) : path.join(desktop, 'scope-extension/resources/toolkits/stm32', platform === 'win32' ? `win32-${arch}` : platform);
}

function copyToolkit(source, resources, platform, arch, { omitSources = true } = {}) {
    const manifest = validateToolkit(source);
    if (manifest.platform && manifest.platform !== platform) throw new Error('STM32 工具包平台不匹配');
    if (platform === 'win32' && manifest.hostArch && manifest.hostArch !== arch) throw new Error('STM32 工具包架构不匹配');
    const dest = path.join(resources, 'toolkits/stm32', platform === 'win32' ? `win32-${arch}` : platform);
    if (!omitSources) {
        fs.cpSync(source, dest, { recursive: true, dereference: true });
        return dest;
    }
    const sourceSet = new Set(manifest.sourceArchives.map(s => s.path.replaceAll('\\', '/')));
    const enrichedSources = manifest.sourceArchives.map(s => {
        const norm = s.path.replaceAll('\\', '/');
        const matching = manifest.files.find(f => f.path.replaceAll('\\', '/') === norm);
        return {
            path: norm,
            size: Number.isSafeInteger(s.size) && s.size > 0 ? s.size : matching.size,
            sha256: s.sha256,
        };
    });
    const keptFiles = [];
    const scopeArm = manifest.platform === 'win32' && manifest.hostArch === 'x64';
    if (scopeArm && fs.existsSync(dest) && fs.readdirSync(dest).length) {
        throw new Error('STM32 工具包输出目录必须为空，避免混入旧版库');
    }
    fs.mkdirSync(dest, { recursive: true });
    for (const file of manifest.files) {
        const norm = file.path.replaceAll('\\', '/');
        if (sourceSet.has(norm) || norm === 'licenses/CORRESPONDING-SOURCES.json') continue;
        if (scopeArm && unusedWindowsLibrary(norm)) continue;
        const outFile = path.join(dest, norm);
        fs.mkdirSync(path.dirname(outFile), { recursive: true });
        fs.copyFileSync(path.join(source, file.path), outFile);
        const srcMode = fs.statSync(path.join(source, file.path)).mode;
        if (process.platform !== 'win32') fs.chmodSync(outFile, srcMode & 0o777);
        keptFiles.push({ ...file, path: norm });
    }
    const offerDoc = JSON.stringify({
        schema: 1,
        component: manifest.id || 'nodu-stm32-toolkit',
        version: manifest.version || null,
        delivery: 'external-offer',
        correspondingSourcesUrl: CORRESPONDING_SOURCES_URL,
        notice: 'Corresponding upstream source archives for GPL/LGPL toolchain binaries are published alongside Nodu releases and retained with exact SHA-256 digests below.',
        sourceArchives: enrichedSources,
    }, null, 2) + '\n';
    const offerRel = 'licenses/CORRESPONDING-SOURCES.json';
    const offerPath = path.join(dest, offerRel);
    fs.mkdirSync(path.dirname(offerPath), { recursive: true });
    fs.writeFileSync(offerPath, offerDoc);
    const offerBytes = Buffer.from(offerDoc, 'utf8');
    keptFiles.push({ path: offerRel, size: offerBytes.length, sha256: hashBytes(offerBytes) });
    keptFiles.sort((a, b) => a.path.localeCompare(b.path));

    const outManifest = {
        ...manifest,
        // Only a verified distribution is stable across application sessions.
        // Existing repairs in the user profile still take precedence.
        ...(manifest.id === 'nodu-stm32-toolkit' && manifest.schema === 1 && manifest.platform && manifest.hostArch
            ? { builtinStorage: 'in-place' } : {}),
        sourceDelivery: 'external-offer',
        correspondingSourcesUrl: CORRESPONDING_SOURCES_URL,
        sourceArchives: enrichedSources,
        files: keptFiles,
        totalBytes: keptFiles.reduce((total, record) => total + record.size, 0),
    };
    fs.writeFileSync(path.join(dest, 'toolkit.json'), JSON.stringify(outManifest, null, 2) + '\n');
    validateToolkit(dest);
    return dest;
}

// codesign and lipo change Mach-O bytes. Regenerate the manifest AFTER them,
// before signing the containing .app, or first-run integrity checks always fail.
function refreshManifests(appPath) {
    const visit = dir => {
        for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
            const file = path.join(dir, entry.name);
            if (entry.isDirectory()) visit(file);
            else if (entry.name === 'toolkit.json' && dir.includes(`${path.sep}toolkits${path.sep}stm32${path.sep}`)) {
                const manifest = JSON.parse(fs.readFileSync(file, 'utf8'));
                for (const record of manifest.files) { const full = path.join(dir, record.path); record.size = fs.statSync(full).size; record.sha256 = hash(full); }
                manifest.totalBytes = manifest.files.reduce((total, record) => total + record.size, 0);
                fs.writeFileSync(file, JSON.stringify(manifest, null, 2) + '\n');
            }
        }
    };
    visit(appPath);
}

function prepareUniversal(armApp, x64App) {
    const relative = 'Contents/Resources/app/node_modules/@scope/studio-extension/resources/toolkits/stm32/darwin/toolkit.json';
    const armFile = path.join(armApp, relative), x64File = path.join(x64App, relative);
    const arm = JSON.parse(fs.readFileSync(armFile)), x64 = JSON.parse(fs.readFileSync(x64File));
    if (arm.id !== x64.id || arm.version !== x64.version || JSON.stringify(arm.files.map(f => f.path).sort()) !== JSON.stringify(x64.files.map(f => f.path).sort())) {
        throw new Error('universal STM32 工具包版本或文件列表不一致');
    }
    arm.hostArch = 'universal';
    const data = JSON.stringify(arm, null, 2) + '\n';
    fs.writeFileSync(armFile, data); fs.writeFileSync(x64File, data);
}

module.exports = { CORRESPONDING_SOURCES_URL, validateToolkit, toolkitSource, copyToolkit, refreshManifests, prepareUniversal };
