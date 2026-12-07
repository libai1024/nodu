// SPDX-License-Identifier: MIT
// size, test, fonts, upgrade, component and build --size (contracts §4)
// against an injected fake backend: NDJSON, exit codes, backend arguments
// and the people-facing rendering.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const { FakeBackend, failure, tempProject, projectStatus, buildResult, run } = require('./cli-harness.cjs');
const { COMMANDS } = require('../lib/node/cli/commands');
const { parseArgs } = require('../lib/node/cli/args');

function assertNdjson(result) {
    assert.ok(result.json, `stdout must be NDJSON:\n${result.stdout}`);
    result.json.forEach((line, index) => {
        const keys = Object.keys(line);
        if (index === result.json.length - 1) assert.ok(keys.length === 1 && (keys[0] === 'result' || keys[0] === 'error'), JSON.stringify(line));
        else assert.deepEqual(keys.sort(), ['data', 'event'], JSON.stringify(line));
    });
}

const backendFor = (project, handlers = {}, status = {}) => new FakeBackend({ openProject: async () => projectStatus(project, status), cancel: async () => ({ cancelled: true }), ...handlers });

const REPORT = {
    flash: { used: 55_296, size: 64_512, total: 65_536, reserved: 1024, percent: 85.71 },
    ram: { used: 4096, size: 20_480, percent: 20 },
    accounted: { flash: 55_290, ram: 4096 }, padding: { flash: 6, ram: 0 },
    sections: [
        { name: '.isr_vector', bytes: 268, address: '0x08000000', region: 'FLASH', flash: 268, ram: 0 },
        { name: '.text', bytes: 54_000, address: '0x0800010c', region: 'FLASH', flash: 54_000, ram: 0 },
        { name: '.data', bytes: 16, address: '0x20000000', region: 'FLASH+RAM', flash: 16, ram: 16 },
    ],
    topSymbols: [{ name: 'g_font12', bytes: 7_480, section: '.rodata', file: 'App/oled_font12.c', address: '0x08008000', region: 'FLASH', aliases: [] }],
    topFiles: [{ file: 'App/oled_font12.c', flash: 7_480, ram: 0, library: 'project' }, { file: 'ThirdParty/MQTTPacket/src/MQTTPacket.c', flash: 3_100, ram: 12, library: 'MQTTPacket' }],
    libraries: [{ name: 'MQTTPacket', kind: 'library', flash: 6_200, ram: 40, path: 'ThirdParty/MQTTPacket' }, { name: 'HAL', kind: 'hal', flash: 20_000, ram: 100 }],
    bundle: 'e'.repeat(64), buildId: 'b-9',
};

test('every new contract command is registered with help; negative numbers are positionals and -o is a short option', () => {
    const names = COMMANDS.map(command => command.name);
    for (const name of ['size', 'read', 'watch', 'write', 'mem', 'symbols', 'fb', 'test', 'fonts', 'upgrade', 'component']) assert.ok(names.includes(name), name);
    assert.equal(new Set(names).size, names.length);
    const lookup = name => COMMANDS.find(command => command.name === name)?.options ?? [];
    assert.deepEqual(parseArgs(['write', 'g_x', '-12'], lookup).positionals, ['g_x', '-12']);
    assert.deepEqual(parseArgs(['write', 'g_f', '-0.5'], lookup).positionals, ['g_f', '-0.5']);
    assert.equal(parseArgs(['fb', 'oled', '-o', 'a.png'], lookup).options.output, 'a.png');
    assert.deepEqual(parseArgs(['component', 'add', 'rtt', '--set', 'a=1', '--set', 'b=2'], lookup).options.set, ['a=1', 'b=2']);
    assert.equal(parseArgs(['monitor', '--rtt', '--channel', '2'], lookup).options.channel, 2);
});

test('help lists the new commands and their options', async () => {
    const help = await run(['--help']);
    for (const name of ['size', 'read', 'watch', 'write', 'mem', 'symbols', 'fb', 'test', 'fonts', 'upgrade', 'component']) assert.match(help.stdout, new RegExp(`^  ${name} `, 'm'), name);
    assert.match((await run(['fb', '--help'])).stdout, /-o, --output <文件\.png>/);
    assert.match((await run(['watch', '--help'])).stdout, /--interval <毫秒>/);
    assert.match((await run(['monitor', '--help'])).stdout, /--rtt/);
    const componentHelp = (await run(['component', '--help'])).stdout;
    assert.match(componentHelp, /--set <选项=值>/);
    assert.match(componentHelp, /--set upSize=1024/);
    assert.doesNotMatch(componentHelp, /upBuffer/);
});

test('size prints sections, top symbols, files and libraries; warns at ≥ 80 % and when the build is stale', async t => {
    const { project } = tempProject(t);
    const backend = backendFor(project, { sizeReport: async () => REPORT }, { buildStale: true });
    const human = await run(['size', '--top', '5'], { cwd: project, backend });
    assert.equal(human.code, 0, human.stderr);
    assert.deepEqual(backend.last('sizeReport').args, { path: project, top: 5 });
    const out = human.stdout;
    assert.match(out, /^体积报告（产物 eeeeeeeeeeee）$/m);
    assert.match(out, /^ {2}FLASH {2}54 KiB \/ 63 KiB（85\.7%，末尾保留 1 KiB）$/m);
    assert.match(out, /^ {2}RAM {4}4 KiB \/ 20 KiB（20\.0%）$/m);
    assert.match(out, /Flash 已用 85\.7%/);
    assert.match(out, /源码在这次编译之后有修改/);
    assert.match(out, /^ {2}\.text\s+FLASH\s+54000\s+0x0800010c$/m);
    assert.match(out, /^ {2}\.data\s+FLASH\+RAM\s+16\s+0x20000000$/m);
    assert.match(out, /^ {2}7480\s+FLASH\s+g_font12\s+App\/oled_font12\.c$/m);
    assert.match(out, /^\s+3100\s+12\s+ThirdParty\/MQTTPacket\/src\/MQTTPacket\.c\s+MQTTPacket$/m);
    assert.match(out, /^\s+6200\s+40\s+MQTTPacket\s+library$/m);
    const json = await run(['size', '--bundle', 'f'.repeat(64), '--json'], { cwd: project, backend });
    assertNdjson(json);
    assert.deepEqual(backend.last('sizeReport').args, { path: project, bundle: 'f'.repeat(64) });
    assert.equal(json.last.result.flash.reserved, 1024);
    assert.equal(json.last.result.topSymbols[0].name, 'g_font12');
    const none = await run(['size', '--json'], { cwd: project, backend: backendFor(project, { sizeReport: async () => { throw failure('noBuild', '还没有成功编译的程序。先编译。'); } }) });
    assert.equal(none.code, 1);
    assert.equal(none.last.error.code, 'noBuild');
    assert.equal((await run(['size', '--top', '0', '--json'], { cwd: project })).code, 2);
});

test('build --size forwards size and prints the largest symbols and files; size errors and hooks are reported', async t => {
    const { project } = tempProject(t);
    const size = { ...REPORT, topSymbols: REPORT.topSymbols, topFiles: REPORT.topFiles.slice(0, 1) };
    const backend = backendFor(project, { build: async () => buildResult({ size, hooks: [{ name: 'font', ok: true, ms: 120 }], fonts: [{ name: 'font12', glyphs: 80, bytes: 2048, output: 'App/f.c', changed: true, warnings: [] }] }) });
    const human = await run(['build', '--size'], { cwd: project, backend });
    assert.equal(human.code, 0, human.stderr);
    assert.equal(backend.last('build').args.size, true);
    assert.match(human.stdout, /^钩子 font：完成（120 ms）$/m);
    assert.match(human.stdout, /^字模 font12：80 个字形，2 KiB（已更新）$/m);
    assert.match(human.stdout, /^最大符号：\n\s+7480 B {2}g_font12（App\/oled_font12\.c）$/m);
    assert.match(human.stdout, /^最大文件：\n\s+7480 B {2}App\/oled_font12\.c$/m);
    const sizeError = await run(['build', '--size'], { cwd: project, backend: backendFor(project, { build: async () => buildResult({ sizeError: { code: 'sizeReport', message: 'objdump 无法读取程序' } }) }) });
    assert.match(sizeError.stdout, /体积报告不可用：objdump 无法读取程序/);
    const hookFailed = await run(['build'], { cwd: project, backend: backendFor(project, { build: async () => buildResult({ ok: false, phase: 'hook', code: 'hookTimeout', message: '钩子 font 超时（60 秒）。', errors: 1, artifact: undefined, capacity: undefined }) }) });
    assert.equal(hookFailed.code, 1);
    assert.match(hookFailed.stdout, /编译失败（构建钩子阶段）/);
    assert.match(hookFailed.stdout, /钩子 font 超时（60 秒）。（hookTimeout）/);
});

const UPGRADE_PREVIEW = {
    from: 1, to: 2, applied: false, notes: ['C 标准由 gnu11 改为 C99 并关闭 GNU 扩展。'],
    files: [
        { path: 'cmake/arm-gcc.cmake', action: 'current' },
        { path: 'CMakePresets.json', action: 'keepModified', proposal: '.nodu/upgrade/CMakePresets.json' },
        { path: 'cmake/nodu.cmake', action: 'replace' },
    ],
};

test('upgrade previews replaced, kept and proposed files with notes; --apply applies; conflicts exit 1', async t => {
    const { project } = tempProject(t);
    const backend = backendFor(project, { upgradeProject: async args => ({ ...UPGRADE_PREVIEW, applied: args.apply }) });
    const preview = await run(['upgrade'], { cwd: project, backend });
    assert.equal(preview.code, 0, preview.stderr);
    assert.deepEqual(backend.last('upgradeProject').args, { path: project, apply: false });
    const lines = preview.stdout.split('\n');
    assert.equal(lines[0], '升级构建文件预览：版本 1 → 2（未修改任何文件）');
    assert.match(lines[1], /^ {2}将替换\s+cmake\/nodu\.cmake$/);
    assert.match(lines[2], /^ {2}保留（已修改）\s+CMakePresets\.json；新版本将写到 \.nodu\/upgrade\/CMakePresets\.json，请手动合并$/);
    assert.match(lines[3], /^ {2}已是最新\s+cmake\/arm-gcc\.cmake$/);
    assert.match(preview.stdout, /说明：\n {2}- C 标准由 gnu11 改为 C99/);
    assert.match(preview.stdout, /nodu upgrade --apply/);
    const applied = await run(['upgrade', '--apply', '--json'], { cwd: project, backend });
    assertNdjson(applied);
    assert.deepEqual(backend.last('upgradeProject').args, { path: project, apply: true });
    assert.equal(applied.last.result.applied, true);
    assert.deepEqual(applied.last.result.notes, UPGRADE_PREVIEW.notes);
    const human = await run(['upgrade', '--apply'], { cwd: project, backend });
    assert.match(human.stdout, /^已升级构建文件：版本 1 → 2$/m);
    assert.match(human.stdout, /新版本已写到 \.nodu\/upgrade\/CMakePresets\.json/);
    const current = await run(['upgrade'], { cwd: project, backend: backendFor(project, { upgradeProject: async () => ({ from: 2, to: 2, applied: false, notes: [], files: [{ path: 'cmake/nodu.cmake', action: 'current' }] }) }) });
    assert.match(current.stdout, /^构建文件已是最新（版本 2）。$/m);
    const conflict = await run(['upgrade', '--json'], { cwd: project, backend: backendFor(project, { upgradeProject: async () => { throw failure('upgradeConflict', '外部工程不能升级构建文件。'); } }) });
    assert.equal(conflict.code, 1);
    assert.equal(conflict.last.error.code, 'upgradeConflict');
});

const COMPONENTS = { components: [
    { id: 'rtt', version: 1, name: 'RTT 调试通道', description: '经 ST-LINK 收发文本。', installed: false, modified: false, available: true, requires: [], notes: [],
        options: [{ id: 'upSize', label: '上行缓冲', type: 'integer', default: 1024, min: 64, max: 8192 }, { id: 'printf', label: '重定向 printf', type: 'boolean', default: false },
            { id: 'mode', label: '满缓冲', type: 'enum', default: 'skip', values: [{ value: 'skip', label: '丢弃' }, { value: 'block', label: '等待' }] }] },
    { id: 'host-test', version: 1, name: '主机单元测试', description: '', installed: true, installedVersion: 1, modified: true, available: true, requires: [], options: [], notes: [] },
    { id: 'clock-hse72', version: 1, name: 'HSE 72 MHz', description: '', installed: false, modified: false, available: false, reason: '仅支持 STM32F1', requires: [], options: [], notes: [] },
] };

test('component list shows state and options; add converts --set by option type, previews and applies', async t => {
    const { project } = tempProject(t);
    const backend = backendFor(project, {
        listComponents: async () => COMPONENTS,
        addComponent: async args => ({ id: args.id, version: 1, applied: args.apply, options: args.options ?? {}, notes: ['在 main.c 中调用 nodu_rtt_init()。'],
            files: [{ path: 'App/nodu_rtt.c', action: 'create' }, { path: 'App/nodu_rtt.h', action: 'keepModified', proposal: '.nodu/components/rtt/App/nodu_rtt.h' }, { path: 'Core/Src/main.c', action: 'manual', note: '找不到插入位置' }] }),
    });
    const list = await run(['component', 'list'], { cwd: project, backend });
    assert.equal(list.code, 0, list.stderr);
    assert.match(list.stdout, /^rtt\s+v1 {2}RTT 调试通道 — 未安装$/m);
    assert.match(list.stdout, /选项：upSize=1024（上行缓冲：64–8192）；printf=false（重定向 printf）；mode=skip（满缓冲：skip \/ block）/);
    assert.match(list.stdout, /^host-test\s+v1 {2}主机单元测试 — 已安装，文件已修改$/m);
    assert.match(list.stdout, /clock-hse72 {2}v1 {2}HSE 72 MHz — 不适用：仅支持 STM32F1/);
    const preview = await run(['component', 'add', 'rtt', '--set', 'upSize=2048', '--set', 'printf=yes', '--set', 'mode=block'], { cwd: project, backend });
    assert.equal(preview.code, 0, preview.stderr);
    assert.deepEqual(backend.last('addComponent').args, { path: project, id: 'rtt', options: { upSize: 2048, printf: true, mode: 'block' }, apply: false });
    assert.match(preview.stdout, /^预览添加组件 rtt v1（upSize=2048，printf=true，mode=block），未修改任何文件$/m);
    assert.match(preview.stdout, /^ {2}将新建\s+App\/nodu_rtt\.c$/m);
    assert.match(preview.stdout, /^ {2}保留（已修改）\s+App\/nodu_rtt\.h（新版本写到 \.nodu\/components\/rtt\/App\/nodu_rtt\.h）$/m);
    assert.match(preview.stdout, /^ {2}需手动修改\s+Core\/Src\/main\.c（找不到插入位置）$/m);
    assert.match(preview.stdout, /nodu component add rtt --set upSize=2048 --set printf=true --set mode=block --apply/);
    const applied = await run(['component', 'add', 'host-test', '--apply', '--json'], { cwd: project, backend });
    assertNdjson(applied);
    assert.deepEqual(backend.last('addComponent').args, { path: project, id: 'host-test', apply: true });
    assert.equal(applied.last.result.applied, true);
    const calls = backend.count('addComponent');
    for (const [argv, pattern] of [
        [['component', 'add', 'rtt', '--set', 'size=1'], /没有选项 size；可用：upSize、printf、mode/],
        [['component', 'add', 'rtt', '--set', 'upSize=big'], /需要整数/],
        [['component', 'add', 'rtt', '--set', 'mode=wait'], /只能是 skip \/ block/],
        [['component', 'add', 'rtt', '--set', 'printf'], /选项=值/],
        [['component', 'add'], /缺少组件 id/],
        [['component', 'remove', 'rtt'], /只能是 list 或 add/],
        [['component', 'list', 'rtt'], /不接受其他参数/],
    ]) {
        const bad = await run([...argv, '--json'], { cwd: project, backend });
        assert.equal(bad.code, 2, argv.join(' '));
        assert.match(bad.last.error.message, pattern, argv.join(' '));
    }
    assert.equal(backend.count('addComponent'), calls, 'usage errors never reach addComponent');
});

test('fonts lists generated tables and warnings without failing', async t => {
    const { project } = tempProject(t);
    const backend = backendFor(project, { generateFonts: async () => ({ fonts: [{ name: 'font12', glyphs: 312, bytes: 7480, output: 'App/oled_font12.c', header: 'App/oled_font12.h', changed: false,
        warnings: [{ code: 'missingGlyphs', message: '字体中没有这些字，已用占位字形', chars: ['℃', '①'] }] }] }) });
    const human = await run(['fonts'], { cwd: project, backend });
    assert.equal(human.code, 0, human.stderr);
    assert.match(human.stdout, /^字模 font12：312 个字形，7\.3 KiB → App\/oled_font12\.c、App\/oled_font12\.h（无变化）$/m);
    assert.match(human.stdout, /^ {2}警告：字体中没有这些字，已用占位字形：℃①$/m);
    const json = await run(['fonts', '--json'], { cwd: project, backend });
    assertNdjson(json);
    assert.equal(json.last.result.fonts[0].warnings[0].code, 'missingGlyphs');
    const empty = await run(['fonts'], { cwd: project, backend: backendFor(project, { generateFonts: async () => ({ fonts: [] }) }) });
    assert.match(empty.stdout, /没有配置字模/);
    const broken = await run(['fonts', '--json'], { cwd: project, backend: backendFor(project, { generateFonts: async () => { throw failure('fontNotFound', '找不到字体 fonts/a.bdf。'); } }) });
    assert.equal(broken.code, 1);
});

const CASES = [
    { name: 'ring_basic', ok: true, ms: 2, output: '' },
    { name: 'parse_float', ok: false, ms: 1, output: 'NODU_TEST_FAIL ...', failures: [{ file: 'tests/test_parse.c', line: 42, message: 'EXPECT_NEAR(v, 2.5, 0.01) 实际 2.4' }] },
    { name: 'overflow', ok: false, ms: 3, crashed: true, output: '==123==ERROR: AddressSanitizer: heap-buffer-overflow\nREAD of size 4' },
];

test('test reports cases and sanitizers, exits 1 on failures, 3 without a host compiler, and forwards its output events', async t => {
    const { project } = tempProject(t);
    const backend = backendFor(project, { test: async (args, { backend: fake }) => {
        fake.emit('test.output', { testId: 't1', path: project, phase: 'configure', line: '-- Configuring done' });
        fake.emit('test.output', { testId: 'x', path: '/elsewhere', phase: 'run', line: 'noise' });
        fake.emit('test.output', { testId: 't1', path: project, phase: 'run', line: 'NODU_TEST ring_basic ok 2' });
        return { ok: false, total: 3, passed: 1, failed: 2, cases: CASES, sanitizers: ['address', 'undefined'], ms: 3200, filter: args.filter };
    } });
    const json = await run(['test', '--filter', 'parse', '--json'], { cwd: project, backend });
    assert.equal(json.code, 1);
    assertNdjson(json);
    assert.deepEqual(backend.last('test').args, { path: project, filter: 'parse' });
    await run(['test', '--timeout', '30', '--json'], { cwd: project, backend });
    assert.deepEqual(backend.last('test').args, { path: project, timeoutSec: 30 });
    assert.equal((await run(['test', '--timeout', '601', '--json'], { cwd: project })).code, 2);
    assert.deepEqual(json.json.filter(line => line.event === 'test.output').map(line => line.data.line), ['-- Configuring done', 'NODU_TEST ring_basic ok 2']);
    assert.equal(json.last.result.failed, 2);
    const human = await run(['test'], { cwd: project, backend });
    assert.equal(human.code, 1);
    assert.deepEqual(backend.last('test').args, { path: project });
    assert.match(human.stdout, /^✓ ring_basic（2 ms）$/m);
    assert.match(human.stdout, /^✗ parse_float（1 ms）\n {4}tests\/test_parse\.c:42: EXPECT_NEAR/m);
    assert.match(human.stdout, /^✗ overflow（3 ms） {2}崩溃\n {4}│ ==123==ERROR: AddressSanitizer: heap-buffer-overflow/m);
    assert.match(human.stdout, /^主机测试：3 个用例，1 个通过，2 个失败（ASan\+UBSan，用时 3\.2 s）$/m);
    const passing = await run(['test'], { cwd: project, backend: backendFor(project, { test: async () => ({ ok: true, total: 1, passed: 1, failed: 0, cases: CASES.slice(0, 1), sanitizers: [], ms: 900, notices: ['未启用 ASan：编译器不支持。'] }) }) });
    assert.equal(passing.code, 0);
    assert.match(passing.stdout, /未启用检查器/);
    assert.match(passing.stdout, /^注意：未启用 ASan：编译器不支持。$/m);
    const noTests = await run(['test'], { cwd: project, backend: backendFor(project, { test: async () => ({ ok: false, total: 0, passed: 0, failed: 0, cases: [], sanitizers: [], ms: 1, unavailable: { code: 'noTests', message: '工程没有 tests/CMakeLists.txt。' } }) }) });
    assert.equal(noTests.code, 1);
    assert.match(noTests.stdout, /nodu component add host-test --apply/);
    const noCompiler = await run(['test', '--json'], { cwd: project, backend: backendFor(project, { test: async () => ({ ok: false, total: 0, passed: 0, failed: 0, cases: [], sanitizers: [], ms: 1, unavailable: { code: 'noHostCompiler', message: '没有找到主机 C 编译器。' } }) }) });
    assert.equal(noCompiler.code, 3);
    assert.equal(noCompiler.last.result.unavailable.code, 'noHostCompiler');
});

test('Ctrl-C during test sends exactly one build-queue cancel for this project', async t => {
    const { project } = tempProject(t);
    let harness, release;
    const backend = backendFor(project, { test: () => new Promise((_, reject) => { release = () => reject(failure('cancelled', '测试已停止。')); setImmediate(() => harness.interrupt()); }) });
    backend.handlers.cancel = async args => { backend.log.push(`cancel:${args.queue}:${args.path}`); setTimeout(release, 10); return { cancelled: true }; };
    const result = await run(['test', '--json'], { cwd: project, backend, onStart: value => { harness = value; } });
    assert.equal(result.code, 1);
    assert.equal(result.last.error.code, 'cancelled');
    assert.deepEqual(backend.log.filter(line => line.startsWith('cancel:')), [`cancel:build:${project}`]);
    assert.equal(backend.last('test').signal, undefined, 'the backend is not asked to cancel a second time');
});

test('status shows the reserve, build-file version and manifest problems', async t => {
    const { project } = tempProject(t);
    const status = { reserve: { bytes: 1024, start: 0x0800fc00, startHex: '0x0800FC00' }, buildFiles: { version: 1, latest: 2, upgradable: true, modified: [], outdated: ['build.libraries'] },
        manifestError: { code: 'buildFilesOutdated', message: '清单用到了版本 2 的字段。' } };
    const human = await run(['status'], { cwd: project, backend: backendFor(project, {}, status) });
    assert.equal(human.code, 0, human.stderr);
    assert.match(human.stdout, /^ {2}Flash 保留区：末尾 1 KiB（自 0x0800FC00）$/m);
    assert.match(human.stdout, /^ {2}构建文件：版本 1，可升级到 2（nodu upgrade 预览）；清单用到了新版本才支持的 build\.libraries$/m);
    assert.match(human.stdout, /^ {2}清单问题：清单用到了版本 2 的字段。（buildFilesOutdated）$/m);
});
