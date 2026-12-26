// SPDX-License-Identifier: MIT
'use strict';

// Narrow packaging regression tests: the canonical JS comparator, the
// packaged bootstrap argv contract, and the npm-cli path resolver.

const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const Module = require('node:module');

const {
    canonicalJs, normalizeNativeModuleKeys, resolveNpmCli, prepareUniversalLicenses, ignorePackagedPath, assertZipHeader, writeWindowsPortableFiles,
    stageRuntimeInputs,
} = require('./package-electron.cjs');

test('refresh native tools once before checking any architecture and stop on failure', () => {
    const order = [];
    const arches = ['arm64', 'x64'];
    stageRuntimeInputs(arches, (node, args, options) => {
        assert.equal(node, process.execPath);
        assert.deepEqual(args, [path.join(__dirname, 'build-native.cjs')]);
        assert.equal(options.cwd, path.dirname(__dirname));
        order.push('build');
    }, arch => order.push(arch));
    assert.deepEqual(order, ['build', ...arches]);
    const failure = new Error('no usable target');
    assert.throws(() => stageRuntimeInputs(['x64'], () => { throw failure; }, () => assert.fail('used stale tools')), failure);
    const entry = fs.readFileSync(path.join(__dirname, 'package-electron.cjs'), 'utf8').split('async function main() {')[1];
    assert.match(entry, /if \(values\.stamp\)[\s\S]+?return;[\s\S]+?if \(values\.prepare\)[\s\S]+?return;\s*}\s*stageRuntimeInputs\(thinArchs\)/);
});

test('full Windows portable package includes both driver inventories and portable Data settings', () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-full-portable-'));
    const previous = { stm: process.env.NODU_WINDOWS_DRIVERS, esp: process.env.NODU_ESP32_WINDOWS_DRIVERS };
    try {
        const st = path.join(root, 'st'), ch = path.join(root, 'ch'), out = path.join(root, 'out');
        for (const directory of [st, ch, out]) fs.mkdirSync(directory);
        fs.writeFileSync(path.join(st, 'stlink_dbg_winusb.inf'), 'ST fixture');
        fs.writeFileSync(path.join(st, 'driver.cat'), 'CAT fixture');
        fs.writeFileSync(path.join(ch, 'ch343ser.inf'), 'CH fixture');
        fs.writeFileSync(path.join(ch, 'driver.cat'), 'CAT fixture');
        process.env.NODU_WINDOWS_DRIVERS = st;
        delete process.env.NODU_ESP32_WINDOWS_DRIVERS;
        assert.throws(() => writeWindowsPortableFiles(out, 'full'), /NODU_ESP32_WINDOWS_DRIVERS/);
        process.env.NODU_ESP32_WINDOWS_DRIVERS = ch;
        writeWindowsPortableFiles(out, 'full');
        assert.deepEqual(JSON.parse(fs.readFileSync(path.join(out, 'NoduPortable.json'))), { schema: 1, profile: 'full', dataDirectory: 'Data' });
        const manifest = JSON.parse(fs.readFileSync(path.join(out, 'drivers/manifest.json')));
        assert.deepEqual(manifest.packages.map(p => p.directory), ['ST-LINK', 'CH343']);
        for (const p of manifest.packages) for (const f of p.files) {
            const copied = fs.readFileSync(path.join(out, 'drivers', p.directory, f.path));
            assert.equal(copied.length, f.size);
            assert.equal(require('node:crypto').createHash('sha256').update(copied).digest('hex'), f.sha256);
        }
    } finally {
        for (const [key, value] of [['NODU_WINDOWS_DRIVERS', previous.stm], ['NODU_ESP32_WINDOWS_DRIVERS', previous.esp]]) {
            if (value === undefined) delete process.env[key]; else process.env[key] = value;
        }
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test('portable archive rejects TAR content mislabeled as ZIP', () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-zip-header-'));
    const file = path.join(dir, 'portable.zip');
    try {
        fs.writeFileSync(file, Buffer.alloc(512));
        assert.throws(() => assertZipHeader(file), /not a ZIP/);
        fs.writeFileSync(file, Buffer.from([0x50, 0x4b, 0x03, 0x04, 0, 0]));
        assert.doesNotThrow(() => assertZipHeader(file));
    } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test('packager retains STM32 and WASI runtime objects while excluding build debris', () => {
    for (const name of [
        '/node_modules/@scope/studio-extension/resources/toolkits/stm32/darwin/arm-gnu/lib/crtbegin.o',
        '/node_modules/@scope/studio-extension/resources/wasi/darwin-arm64/lib/crt1.o',
        '\\node_modules\\@scope\\studio-extension\\resources\\toolkits\\stm32\\win32-x64\\arm-gnu\\crt0.obj',
    ]) assert.equal(ignorePackagedPath(name), false, name);
    for (const name of ['/build/main.o', '/.git/config', '/node_modules/.bin/compiler', '/package-lock.json']) {
        assert.equal(ignorePackagedPath(name), true, name);
    }
});

test('universal merge retains both exact architecture license inventories in both apps', () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-license-merge-'));
    try {
        for (const arch of ['arm64', 'x64']) {
            fs.mkdirSync(path.join(root, arch, 'licenses', 'npm'), { recursive: true });
            fs.writeFileSync(path.join(root, arch, 'licenses', 'INDEX.json'), JSON.stringify({ arch }));
            fs.writeFileSync(path.join(root, arch, 'licenses', 'npm', 'NOTICE'), arch + ' original notice');
        }
        prepareUniversalLicenses(path.join(root, 'arm64'), path.join(root, 'x64'));
        for (const app of ['arm64', 'x64']) {
            for (const arch of ['arm64', 'x64']) {
                const base = path.join(root, app, 'licenses', arch);
                assert.deepEqual(JSON.parse(fs.readFileSync(path.join(base, 'INDEX.json'))), { arch });
                assert.equal(fs.readFileSync(path.join(base, 'npm', 'NOTICE'), 'utf8'), arch + ' original notice');
            }
        }
    } finally { fs.rmSync(root, { recursive: true, force: true }); }
});

function tmpJs(text) {
    const file = path.join(
        fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-pkg-js-')), 'bundle.js');
    fs.writeFileSync(file, text);
    return file;
}

test('canonical JS accepts comment and whitespace-only differences', () => {
    const a = tmpJs('function f(){ return 1; /* note */ }\n');
    const b = tmpJs('function f(){\n    return   1;\n}\n');
    assert.equal(canonicalJs(a), canonicalJs(b));
});

test('canonical JS rejects literal and keyword differences', () => {
    for (const [a, b] of [
        ['const v = true;', 'const v = null;'],
        ['const c = "red";', 'const c = "tan";'],
    ]) {
        assert.notEqual(canonicalJs(tmpJs(`${a}\n`)),
            canonicalJs(tmpJs(`${b}\n`)), `${a} vs ${b}`);
    }
});

test('canonical JS rejects an ASI semantic split', () => {
    // return\n1; returns undefined; return 1; returns 1.
    assert.notEqual(
        canonicalJs(tmpJs('function f(){return\n1;}\n')),
        canonicalJs(tmpJs('function f(){return 1;}\n')));
});

test('canonical JS preserves loop slots and literal whitespace', () => {
    for (const [a, b] of [
        ['for (ready;;) tick();', 'for (;ready;) tick();'],
        ['const s = `a\\nb`;', 'const s = `a b`;'],
    ]) {
        assert.notEqual(canonicalJs(tmpJs(a)), canonicalJs(tmpJs(b)));
    }
});

test('native module normalization touches generated metadata keys only', () => {
    const work = path.resolve(__dirname, '..', '.tools', 'package', 'work-arm64', 'desktop');
    const label = `node-file:${work}/node_modules/@parcel/watcher-darwin-arm64/watcher.node`;
    const runtime = `${work}/runtime-path`;
    const source = `var require_watcher = __commonJS({
        ${JSON.stringify(label)}(exports2, module2) {
            const path = ${JSON.stringify(runtime)};
            module2.exports = require("./native/watcher.node");
        }
    });
    const unrelated = ${JSON.stringify(label)};
    const packageName = "@parcel/watcher-darwin-arm64";
    function userCode() {
        var require_nested = __commonJS({
            ${JSON.stringify(label)}() { return 1; }
        });
    }`;
    const normalized = normalizeNativeModuleKeys(source, 'arm64');
    assert.ok(normalized.includes('"node-file:PACKAGE_DESKTOP/node_modules/@parcel/watcher-darwin-arch/watcher.node"(exports2, module2)'));
    assert.ok(normalized.includes(`const path = ${JSON.stringify(runtime)}`));
    assert.ok(normalized.includes(`const unrelated = ${JSON.stringify(label)}`));
    assert.ok(normalized.includes('const packageName = "@parcel/watcher-darwin-arm64"'));
    assert.ok(normalized.includes(`${JSON.stringify(label)}() { return 1; }`));
});

test('generated native labels normalize identically for both architectures', () => {
    const source = arch => {
        const work = path.resolve(__dirname, '..', '.tools', 'package', `work-${arch}`, 'desktop');
        return `var require_watcher = __commonJS({
            ${JSON.stringify(`node-file:${work}/node_modules/@parcel/watcher-darwin-${arch}/watcher.node`)}(exports2, module2) {
                module2.exports = require("./native/watcher.node");
            }
        });
        var init_watcher = __esm({
            "../node_modules/@parcel/watcher-darwin-${arch}/watcher.node"() {
                watcher_default = "./native/watcher.node";
            }
        });`;
    };
    assert.equal(normalizeNativeModuleKeys(source('arm64'), 'arm64'),
        normalizeNativeModuleKeys(source('x64'), 'x64'));
});

// The packaged entry is the app root main.cjs; its ./scripts/launch.cjs
// and ./lib/backend/electron-main.js resolves are stubbed by module
// interception so the real launcher flag parser runs for real.
function requirePackagedEntry({ argv, packaged, documents, profile }) {
    const entry = path.join(__dirname, 'packaged-entry.cjs');
    delete require.cache[require.resolve(entry)];
    const launchPath = path.join(__dirname, 'launch.cjs');
    const captured = {};
    const fakeApp = {
        isPackaged: packaged,
        getPath: () => documents,
        setPath(name, value) { captured.userData = value; },
    };
    const originalArgv = process.argv;
    const originalLoad = Module._load;
    Module._load = function load(request, parent, isMain) {
        if (request === 'electron') { return { app: fakeApp }; }
        if (request === './scripts/launch.cjs') {
            return originalLoad.call(this, launchPath, parent, isMain);
        }
        if (request === './scripts/portable-profile.cjs') {
            return originalLoad.call(this, path.join(__dirname, 'portable-profile.cjs'), parent, isMain);
        }
        if (request === './lib/backend/electron-main.js') {
            captured.argv = process.argv.slice();
            captured.updateResources = process.env.NODU_UPDATE_RESOURCES;
            return {};
        }
        return originalLoad.call(this, request, parent, isMain);
    };
    const environmentKeys = ['NODU_PROFILE_DIR', 'THEIA_CONFIG_DIR',
        'NODU_UPDATE_RESOURCES', 'NODU_STARTUP_TERMINALS',
        'NODU_READ_TIMEOUT_MS', 'NODU_READ_STALL_TIMEOUT_MS', 'ELECTRON_RUN_AS_NODE'];
    const originalEnvironment = new Map(environmentKeys.map(key => [key, process.env[key]]));
    if (profile === undefined) { delete process.env.NODU_PROFILE_DIR; }
    else { process.env.NODU_PROFILE_DIR = profile; }
    process.argv = argv;
    try {
        require(entry);
    } finally {
        Module._load = originalLoad;
        process.argv = originalArgv;
        for (const [key, value] of originalEnvironment) {
            if (value === undefined) { delete process.env[key]; }
            else { process.env[key] = value; }
        }
    }
    return captured;
}

test('packaged bootstrap keeps one binary prefix and sets the profile', () => {
    const workspace = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-ws-'));
    const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-prof-'));
    const captured = requirePackagedEntry({
        argv: ['/Applications/Nodu.app/Contents/MacOS/Nodu',
            workspace, '-update_resources'],
        packaged: true,
        documents: '/tmp/docs',
        profile,
    });
    assert.equal(captured.argv[0], '/Applications/Nodu.app/Contents/MacOS/Nodu');
    assert.equal(captured.argv[1], workspace);
    assert.equal(captured.argv.length, 6,
        'bin + workspace + 4 managed args only — executable must not '
        + 'appear as an extra argument');
    assert.ok(captured.argv.includes('--hostname=127.0.0.1'));
    assert.ok(captured.argv.includes('--port=0'));
    assert.ok(captured.argv.some(arg => arg.startsWith('--electronUserData=')));
    assert.ok(captured.argv.some(arg => arg.startsWith('--plugins=local-dir:')));
    assert.equal(captured.updateResources, '1');
    assert.equal(captured.userData, path.join(profile, 'electron'));
});

test('packaged app without a project opens the launcher without creating a Documents workspace', () => {
    const documents = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-documents-'));
    const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-prof-'));
    const captured = requirePackagedEntry({
        argv: ['/Applications/Nodu.app/Contents/MacOS/Nodu'],
        packaged: true, documents, profile,
    });
    assert.equal(captured.argv.length, 5);
    assert.ok(captured.argv.slice(1).every(value => value.startsWith('--')));
    assert.equal(fs.existsSync(path.join(documents, 'Nodu')), false);
});

test('dev (unpackaged) bootstrap keeps two binary prefix entries', () => {
    const workspace = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-ws-'));
    const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-prof-'));
    const captured = requirePackagedEntry({
        argv: ['/usr/bin/node', '/app/main.cjs', workspace],
        packaged: false,
        documents: '/tmp/docs',
        profile,
    });
    assert.equal(captured.argv[0], '/usr/bin/node');
    assert.ok(captured.argv[1].endsWith('packaged-entry.cjs'));
    assert.equal(captured.argv[2], workspace);
});

test('npm-cli resolves under the POSIX and Windows Node layouts', () => {
    const posix = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-node-posix-'));
    fs.mkdirSync(path.join(posix, 'bin'), { recursive: true });
    const posixCli = path.join(posix, 'lib', 'node_modules', 'npm',
        'bin', 'npm-cli.js');
    fs.mkdirSync(path.dirname(posixCli), { recursive: true });
    fs.writeFileSync(posixCli, '// npm\n');
    assert.equal(resolveNpmCli(path.join(posix, 'bin', 'node')), posixCli);

    const windows = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-node-win-'));
    const winCli = path.join(windows, 'node_modules', 'npm',
        'bin', 'npm-cli.js');
    fs.mkdirSync(path.dirname(winCli), { recursive: true });
    fs.writeFileSync(winCli, '// npm\n');
    assert.equal(resolveNpmCli(path.join(windows, 'node.exe')), winCli);
});

test('marked Windows portable app keeps writable paths beside its executable', () => {
    const { configurePortableProfile } = require('./portable-profile.cjs');
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-portable-'));
    try {
        fs.writeFileSync(path.join(root, 'NoduPortable.json'), JSON.stringify({ schema: 1, dataDirectory: 'Data' }));
        const env = {}, paths = {};
        const data = configurePortableProfile({ executable: path.join(root, 'Nodu.exe'), platform: 'win32', env,
            app: { isPackaged: true, setPath(key, value) { paths[key] = value; } } });
        assert.equal(data, path.join(root, 'Data'));
        for (const value of Object.values(env)) {
            assert.ok(value.startsWith(data + path.sep));
            assert.ok(fs.statSync(value).isDirectory());
        }
        assert.equal(env.NODU_PROJECTS_DIR, path.join(data, 'Projects'));
        assert.equal(env.NODU_DACIR_HOME, path.join(data, 'shared-embedded'));
        assert.equal(paths.appData, env.APPDATA);
        assert.equal(paths.temp, env.TEMP);
    } finally { fs.rmSync(root, { recursive: true, force: true }); }
});

test('portable base preserves only a paired absolute external Arduino home and CLI', t => {
    const { configurePortableProfile } = require('./portable-profile.cjs');
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-portable-tools-'));
    t.after(() => fs.rmSync(root, { recursive: true, force: true }));
    const home = path.join(root, '独立 工作目录'), cli = path.join(root, 'tools', 'arduino-cli.exe');
    for (const [profile, tool, directory, preserve] of [
        ['base', cli, home, true], ['base', undefined, home, false], ['base', cli, undefined, false],
        ['base', cli, '../outside', false], ['base', 'arduino-cli.exe', home, false],
        ['full', cli, home, false], ['stm32', cli, home, false]
    ]) {
        const install = fs.mkdtempSync(path.join(root, 'app-'));
        fs.writeFileSync(path.join(install, 'NoduPortable.json'), JSON.stringify({ schema: 1, dataDirectory: 'Data', profile }));
        const env = { NODU_ARDUINO_HOME: directory, NODU_ARDUINO_CLI: tool };
        const data = configurePortableProfile({ executable: path.join(install, 'Nodu.exe'), platform: 'win32', env,
            app: { isPackaged: true, setPath() {} } });
        assert.equal(env.NODU_ARDUINO_CLI, tool);
        assert.equal(env.NODU_ARDUINO_HOME, preserve ? home : path.join(data, 'arduino'));
        assert.equal(fs.existsSync(path.join(data, 'arduino')), !preserve);
        assert.equal(fs.existsSync(home), false, 'startup must not initialize an external directory');
        for (const [key, value] of Object.entries(env)) {
            if (!key.startsWith('NODU_ARDUINO_')) assert.ok(value.startsWith(data + path.sep) && fs.statSync(value).isDirectory());
        }
    }
});

test('portable profile respects explicit isolation and rejects an escaping data directory', () => {
    const { configurePortableProfile } = require('./portable-profile.cjs');
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-portable-'));
    try {
        fs.writeFileSync(path.join(root, 'NoduPortable.json'), JSON.stringify({ schema: 1, dataDirectory: '../escape' }));
        const options = { executable: path.join(root, 'Nodu.exe'), platform: 'win32', app: { isPackaged: true }, env: {} };
        assert.throws(() => configurePortableProfile(options), /Invalid Nodu portable/);
        const env = { NODU_PROFILE_DIR: path.join(root, 'isolated') };
        assert.equal(configurePortableProfile({ ...options, env }), undefined);
        assert.equal(fs.existsSync(path.join(root, 'Data')), false);
    } finally { fs.rmSync(root, { recursive: true, force: true }); }
});

test('macOS STM32 edition has a distinct identity without relaxing full release naming', () => {
    const p = require('./package-electron.cjs');
    assert.doesNotThrow(() => p.validateProfileHost('stm32', 'darwin'));
    assert.doesNotThrow(() => p.validateProfileHost('stm32', 'win32'));
    assert.throws(() => p.validateProfileHost('stm32', 'linux'));
    assert.throws(() => p.validateProfileHost('esp32-validation', 'darwin'));
    assert.equal(p.macArtifactStem('0.2.3', 'arm64', 'stm32'), 'Nodu-0.2.3-stm32-mac-arm64');
    assert.equal(p.macArtifactStem('0.2.3', 'arm64', 'full'), 'Nodu-0.2.3-mac-arm64');
});

test('packaged app requires the nodu command launchers and the bundled CLI', () => {
    const p = require('./package-electron.cjs');
    assert.deepEqual(p.CLI_INPUTS, [
        'scope-extension/resources/cli/nodu',
        'scope-extension/resources/cli/nodu.cmd',
        'scope-extension/resources/cli/nodu-cli.cjs',
    ]);
    const source = fs.readFileSync(path.join(__dirname, 'package-electron.cjs'), 'utf8');
    const requireInputs = source.slice(source.indexOf('function requireInputs('), source.indexOf('\nfunction ', source.indexOf('function requireInputs(') + 1));
    assert.match(requireInputs, /required\.push\(\.\.\.CLI_INPUTS\)/);
    const desktop = path.resolve(__dirname, '..');
    for (const launcher of p.CLI_INPUTS.slice(0, 2)) assert.ok(fs.existsSync(path.join(desktop, launcher)), launcher);
    if (process.platform !== 'win32') {
        assert.ok(fs.statSync(path.join(desktop, p.CLI_INPUTS[0])).mode & 0o111, 'POSIX launcher must be executable');
    }
    assert.match(fs.readFileSync(path.join(desktop, '.gitignore'), 'utf8'), /^scope-extension\/resources\/cli\/nodu-cli\.cjs$/m);
    const scripts = JSON.parse(fs.readFileSync(path.join(desktop, 'package.json'), 'utf8')).scripts;
    assert.equal(scripts['build:cli'], 'node scripts/build-cli.cjs');
    for (const name of ['build:electron', 'build:browser']) assert.match(scripts[name], /npm run compile && npm run build:cli && /, name);
});

test('packaged app builds nodu-cli.cjs inside workDesktop and copies it from workDesktop rather than host resources', async () => {
    const p = require('./package-electron.cjs');
    const cli = require('./build-cli.cjs');
    assert.equal(p.included('scope-extension/resources/cli/nodu-cli.cjs'), false, 'generated host bundle must not be copied as a source input');
    assert.equal(p.included('scope-extension/resources/cli/nodu'), true);
    assert.equal(p.included('scope-extension/resources/cli/nodu.cmd'), true);
    assert.equal(p.included('scripts/build-cli.cjs'), true);
    const source = fs.readFileSync(path.join(__dirname, 'package-electron.cjs'), 'utf8');
    const buildWorkspace = source.slice(source.indexOf('async function buildWorkspace('), source.indexOf('\n// ----', source.indexOf('async function buildWorkspace(') + 1));
    assert.match(buildWorkspace, /compile[\s\S]*build-cli\.cjs/);
    const buildAppInput = source.slice(source.indexOf('function buildAppInput('), source.indexOf('\n// ----', source.indexOf('function buildAppInput(') + 1));
    assert.match(buildAppInput, /copyCliResources\(workDesktop,\s*resDest\)/);

    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-isolated-cli-'));
    try {
        const workDesktop = path.join(root, 'work', 'desktop');
        const resDest = path.join(root, 'app', 'node_modules', '@scope', 'studio-extension', 'resources');
        fs.mkdirSync(path.join(workDesktop, 'scope-extension', 'lib', 'node', 'cli'), { recursive: true });
        fs.mkdirSync(path.join(workDesktop, 'scope-extension', 'resources', 'cli'), { recursive: true });
        fs.writeFileSync(path.join(workDesktop, 'scope-extension', 'resources', 'cli', 'nodu'), '#!/bin/sh\n');
        fs.writeFileSync(path.join(workDesktop, 'scope-extension', 'resources', 'cli', 'nodu.cmd'), '@echo off\r\n');
        fs.writeFileSync(path.join(workDesktop, 'scope-extension', 'lib', 'node', 'cli', 'bin.js'),
            'if (process.argv.includes("version")) console.log(JSON.stringify({ result: { name: "nodu", version: "0.2.4-isolated" } }));\n');
        assert.throws(() => p.copyCliResources(workDesktop, resDest), /missing isolated CLI build output/);
        const built = await cli.build({ desktop: workDesktop, throwOnError: true });
        assert.equal(built.version, '0.2.4-isolated');
        p.copyCliResources(workDesktop, resDest);
        const bundled = fs.readFileSync(path.join(resDest, 'cli', 'nodu-cli.cjs'), 'utf8');
        assert.match(bundled, /0\.2\.4-isolated/);
        if (process.platform !== 'win32') {
            assert.ok(fs.statSync(path.join(resDest, 'cli', 'nodu')).mode & 0o111);
        }
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test('all desktop profiles (including stm32) require and bundle both vscode-clangd and nodu-arduino-language plugins', () => {
    const p = require('./package-electron.cjs');
    assert.deepEqual(p.BUNDLED_PLUGIN_DIRS, ['vscode-clangd', 'nodu-arduino-language']);
    assert.ok(p.REQUIRED_PLUGIN_INPUTS.includes('plugins/vscode-clangd/package.json'));
    assert.ok(p.REQUIRED_PLUGIN_INPUTS.includes('plugins/nodu-arduino-language/package.json'));
    assert.ok(p.REQUIRED_PLUGIN_INPUTS.includes('plugins/nodu-arduino-language/extension.cjs'));
    assert.ok(p.REQUIRED_PLUGIN_INPUTS.includes('plugins/nodu-arduino-language/grammar/manifest.json'));
    assert.ok(p.REQUIRED_PLUGIN_INPUTS.includes('plugins/nodu-arduino-language/grammar/syntaxes/cpp.tmLanguage.json'));

    const source = fs.readFileSync(path.join(__dirname, 'package-electron.cjs'), 'utf8');
    const requireInputs = source.slice(
        source.indexOf('function requireInputs('),
        source.indexOf('\nfunction ', source.indexOf('function requireInputs(') + 1)
    );
    const beforeIncludeArduinoInputs = requireInputs.slice(0, requireInputs.indexOf('if (includeArduino) {\n'));
    assert.match(
        beforeIncludeArduinoInputs,
        /required\.push\(\.\.\.REQUIRED_PLUGIN_INPUTS\)/,
        'REQUIRED_PLUGIN_INPUTS must be enforced outside if (includeArduino) so --profile stm32 never omits nodu-arduino-language'
    );

    const buildAppInput = source.slice(
        source.indexOf('function buildAppInput('),
        source.indexOf('\n// ----', source.indexOf('function buildAppInput(') + 1)
    );
    assert.match(buildAppInput, /copyBundledPlugins\(desktop,\s*appInput\)/);
    assert.equal(buildAppInput.includes('plugins/vscode-clangd'), false, 'must not copy only vscode-clangd in stm32 profile');

    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-bundled-plugins-'));
    try {
        const fakeDesktop = path.join(root, 'desktop');
        const appInput = path.join(root, 'app-input');
        for (const pluginName of p.BUNDLED_PLUGIN_DIRS) {
            const dir = path.join(fakeDesktop, 'plugins', pluginName);
            fs.mkdirSync(dir, { recursive: true });
            fs.writeFileSync(path.join(dir, 'package.json'), JSON.stringify({ name: pluginName }) + '\n');
            fs.writeFileSync(path.join(dir, '.DS_Store'), 'junk');
        }
        fs.mkdirSync(path.join(fakeDesktop, 'plugins', 'stray-unvetted-dir'), { recursive: true });

        p.copyBundledPlugins(fakeDesktop, appInput);
        assert.equal(fs.existsSync(path.join(appInput, 'plugins', 'vscode-clangd', 'package.json')), true);
        assert.equal(fs.existsSync(path.join(appInput, 'plugins', 'nodu-arduino-language', 'package.json')), true);
        assert.equal(fs.existsSync(path.join(appInput, 'plugins', 'nodu-arduino-language', '.DS_Store')), false);
        assert.equal(fs.existsSync(path.join(appInput, 'plugins', 'stray-unvetted-dir')), false);
    } finally {
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test('the base macOS artifact has its own name and Windows uses its portable splitter', () => {
    const p = require('./package-electron.cjs');
    assert.doesNotThrow(() => p.validateProfileHost('base', 'darwin'));
    assert.throws(() => p.validateProfileHost('base', 'win32'), /windows-esp32-pack/);
    assert.equal(p.macArtifactStem('2.1.0', 'arm64', 'base'), 'Nodu-2.1.0-base-mac-arm64');
});

test('a locked disk image is verified on an identical snapshot, with no integrity failure suppressed', t => {
    const { verifyMacImage } = require('./package-electron.cjs');
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-verify-image-'));
    t.after(() => fs.rmSync(root, { recursive: true, force: true }));
    const image = path.join(root, 'app.dmg');
    fs.writeFileSync(image, 'release');
    const verify = snapshot => {
        if (snapshot === image) throw Object.assign(new Error('unable to verify'), { stderr: 'Resource temporarily unavailable' });
        assert.equal(fs.readFileSync(snapshot, 'utf8'), 'release');
    };
    verifyMacImage(image, verify);
    assert.throws(() => verifyMacImage(image, () => { throw Error('CRC error'); }), /CRC error/);
    assert.throws(() => verifyMacImage(image, file => { verify(file); throw Error('damaged snapshot'); }), /damaged snapshot/);
    assert.throws(() => verifyMacImage(image, file => { verify(file); fs.writeFileSync(image, 'changed'); }), /changed during/);
    assert.deepEqual(fs.readdirSync(root), ['app.dmg']);
});
