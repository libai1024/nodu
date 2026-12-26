// SPDX-License-Identifier: MIT
import { createHash } from 'crypto';
import { spawn } from 'child_process';
import { promises as fs } from 'fs';
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from 'path';
import type { WorkbenchHost } from '../common/nodu-workbench';
import { ImportInspection, ImportTarget, ImportUnit, parseKeilProject, parseKeilScatter } from './nodu-keil-import-model';

export const KEIL_IMPORT_ACTIONS = ['keilImport.inspect', 'keilImport.import', 'keilImport.cancel'] as const;
const active = new Map<string, AbortController>();
const skipped = new Set(['.git', '.nodu', '.cache', '.theia', '.vscode', 'node_modules', 'build', 'dist', 'Objects', 'Listings', 'Debug', 'Release']);
const hash = (value: string | Buffer): string => createHash('sha256').update(value).digest('hex');
const slash = (value: string): string => value.replace(/\\/g, '/');
const inside = (root: string, file: string): boolean => { const name = relative(root, file); return name === '' || name !== '..' && !name.startsWith(`..${sep}`) && !isAbsolute(name); };
const fail = (code: string, message: string): never => { throw Object.assign(new Error(message), { code }); };
const issue = (target: ImportTarget, code: string, message: string, file?: string, severity: 'error' | 'warning' | 'info' = 'error'): void => { target.issues.push({ severity, code, message, file }); };
const requireString = (args: Record<string, unknown>, key: string): string => typeof args[key] === 'string' && (args[key] as string).trim() ? (args[key] as string).trim() : fail('badRequest', `缺少 ${key}。`);
const checkCancelled = (signal?: AbortSignal): void => { if (signal?.aborted) fail('cancelled', '已取消 Keil 导入。'); };

interface Snapshot { files: Map<string, Buffer>; directories: Set<string>; bytes: number }
interface Prepared { inspection: ImportInspection; snapshot: Snapshot; units: ImportUnit[]; resources: string; startup?: Buffer; runtime: boolean }

async function snapshot(root: string, signal?: AbortSignal): Promise<Snapshot> {
    const result: Snapshot = { files: new Map(), directories: new Set(['']), bytes: 0 };
    async function walk(folder: string): Promise<void> {
        for (const entry of (await fs.readdir(folder, { withFileTypes: true })).sort((a, b) => a.name.localeCompare(b.name))) {
            checkCancelled(signal);
            if (skipped.has(entry.name) || entry.name === '.DS_Store') continue;
            const file = join(folder, entry.name), name = slash(relative(root, file));
            if (entry.isSymbolicLink()) fail('keilImportPath', `工程包含符号链接，请先将实际依赖放入工程目录 ${name}`);
            if (entry.isDirectory()) {
                if (result.directories.size >= 20000) fail('keilImportSize', '源工程目录数量超过 20000，请缩小源工程根目录。');
                result.directories.add(name); await walk(file);
            }
            else if (entry.isFile()) {
                const size = (await fs.stat(file)).size;
                if (result.files.size >= 20000 || size > 32 * 1024 * 1024 || result.bytes + size > 256 * 1024 * 1024) fail('keilImportSize', '工程超过 20000 文件、单文件 32 MB 或总计 256 MB 的导入上限，请选择只包含工程及依赖的根目录。');
                const data = await fs.readFile(file);
                result.files.set(name, data); result.bytes += data.length;
            }
        }
    }
    await walk(root);
    return result;
}

function mapPath(raw: string, file: string, root: string): string {
    if (!raw || /[;\r\n\0$]/.test(raw) || /^[A-Za-z]:/.test(raw) && process.platform !== 'win32') fail('keilImportPath', `路径包含未解析的变量、列表分隔符或非本机绝对路径 ${raw}`);
    const absolute = resolve(dirname(file), slash(raw));
    if (!inside(root, absolute)) fail('keilImportPath', `依赖位于源工程根目录之外 ${raw}，请选择包含该依赖的源工程根目录。`);
    return slash(relative(root, absolute));
}

const assemblyCode = (text: string): string => text.replace(/;[^\n]*/g, '').replace(/\b(Stack_Size|Heap_Size)\s+EQU\s+(?:0x[\da-f]+|\d+)/gi, '$1 EQU NODU_SIZE').replace(/\s+/g, '').toLowerCase();
const sourceCode = (text: string): string => text.replace(/\/\*[\s\S]*?\*\//g, '').replace(/\s+/g, '');
// Exact known Nodu Arm retarget implementation. Changed/custom runtimes require explicit porting.
const noduArmRuntime = 'cfac662df2cec6842a0dfddc92ca0dbb59e5c021c679b68af1a15f07c3ed36f9';

async function inspect(args: Record<string, unknown>, host: WorkbenchHost, signal?: AbortSignal): Promise<Prepared> {
    const requestedFile = resolve(requireString(args, 'file'));
    if (!/\.uvprojx?$/i.test(requestedFile)) fail('badRequest', '请选择 .uvproj 或 .uvprojx 文件。');
    if ((await fs.lstat(requestedFile)).isSymbolicLink()) fail('keilImportPath', 'Keil 工程文件不能是符号链接。');
    const file = await fs.realpath(requestedFile);
    const root = await fs.realpath(typeof args.sourceRoot === 'string' && args.sourceRoot.trim()
        ? args.sourceRoot.trim() : basename(dirname(file)).toUpperCase() === 'MDK-ARM' ? dirname(dirname(file)) : dirname(file));
    if (!inside(root, file)) fail('keilImportPath', 'Keil 工程文件必须位于所选源工程根目录内。');
    const state = await snapshot(root, signal), xml = state.files.get(slash(relative(root, file)));
    if (!xml) fail('keilImportPath', 'Keil 工程文件位于排除的构建或缓存目录。');
    const targets = parseKeilProject(xml!.toString('utf8'));
    const selected = typeof args.target === 'string' ? targets.find(target => target.name === args.target) : targets[0];
    if (!selected) fail('badRequest', '所选 Keil Target 已不存在，请重新预检。');
    const target = selected!;
    const resources = await fs.access(join(host.resources, 'chips')).then(() => host.resources, () => join(host.resources, 'stm32'));
    const units: ImportUnit[] = [];
    const compiled = new Set<string>();
    for (const unit of target.units) {
        if (!unit.enabled) continue;
        try {
            const mapped = mapPath(unit.file, file, root);
            if (!state.files.has(mapped)) throw new Error(`找不到源文件 ${unit.file}`);
            if (/\.(?:c|s)$/i.test(mapped)) {
                if (compiled.has(mapped)) throw new Error(`源文件在所选 Target 中重复出现 ${unit.file}`);
                compiled.add(mapped);
            }
            const includes = [slash(relative(root, dirname(file))), ...unit.includes.map(path => mapPath(path, file, root))];
            for (const include of includes) if (!state.directories.has(include)) throw new Error(`找不到包含目录 ${include}`);
            units.push({ ...unit, file: mapped, includes: [...new Set(includes)] });
        } catch (error) { issue(target, 'path', error instanceof Error ? error.message : String(error), unit.file); }
    }
    const startupUnits = units.filter(unit => /\.s$/i.test(unit.file));
    if (target.chip === 'STM32F103C8Tx') {
        const drivers = units.filter(unit => /^stm32f10x_[a-z0-9_]+\.c$/i.test(basename(unit.file)));
        for (const name of ['STM32F10X_MD', 'USE_STDPERIPH_DRIVER']) {
            const missing = drivers.filter(unit => unit.undefines.includes(name) || !unit.defines.some(def => def.split('=')[0] === name));
            if (missing.length) issue(target, 'splMacro',
                '检测到 F103 标准外设库。' + missing.length + ' 个驱动源文件的编译选项缺少 ' + name + '，请核对工程宏或头文件内的定义。导入不会自动补写。',
                missing[0].file, 'warning');
        }
    }
    if (startupUnits.length !== 1) issue(target, 'startup', `需要一个已验证的 ST 启动文件，当前启用 ${startupUnits.length} 个汇编文件。`);
    let startup: Buffer | undefined, runtime = false;
    if (target.chip && startupUnits.length === 1) {
        const chip = JSON.parse(await fs.readFile(join(resources, 'chips', `${target.chip}.json`), 'utf8'));
        const unit = startupUnits[0], contents = state.files.get(unit.file)!.toString('utf8');
        const standard = await fs.readFile(join(resources, 'keil', chip.startup), 'utf8');
        if (assemblyCode(contents) !== assemblyCode(standard)) issue(target, 'startup', '启动文件含自定义汇编或尚未验证的版本，需要先提供对应的 GNU 启动实现。', unit.file);
        else {
            const size = (name: string): number => Number(new RegExp(`\\b${name}\\s+EQU\\s+(0x[\\da-f]+|\\d+)`, 'i').exec(contents)?.[1]);
            if (target.memory) { target.memory.stack = size('Stack_Size'); target.memory.heap = size('Heap_Size'); }
            startup = await fs.readFile(join(host.toolkit, 'sdk', chip.sdk.dir, 'Drivers/CMSIS/Device/ST', chip.series, 'Source/Templates/gcc', chip.startup));
            issue(target, 'startupMapped', '标准 ST Arm 启动文件转换为同芯片 GNU 启动文件，保留堆栈容量和原文件副本。', unit.file, 'info');
        }
        if (target.scatter && target.memory) {
            try {
                const path = mapPath(target.scatter, file, root), content = state.files.get(path);
                if (!content) throw new Error(`找不到 Scatter 文件 ${target.scatter}`);
                target.memory = parseKeilScatter(content.toString('utf8'), target.memory);
            } catch (error) { issue(target, 'scatter', error instanceof Error ? error.message : String(error), target.scatter); }
        }
        const memory = target.memory;
        if (memory && memory.flashBase !== chip.flash.base) {
            issue(target, 'flashOrigin', `工程 Flash 起始地址为 0x${memory.flashBase.toString(16).padStart(8, '0')}，当前烧写链路要求 0x${chip.flash.base.toString(16).padStart(8, '0')}。请先将 Bootloader 偏移工程适配到支持该加载地址的烧写流程。`);
        }
        if (memory && (![memory.flashBase, memory.flashSize, memory.ramBase, memory.ramSize, memory.stack, memory.heap].every(Number.isSafeInteger)
            || memory.flashBase < chip.flash.base || memory.flashSize <= 0 || memory.flashBase + memory.flashSize > chip.flash.base + chip.flash.size
            || memory.ramBase < chip.ram.base || memory.ramSize <= 0 || memory.ramBase + memory.ramSize > chip.ram.base + chip.ram.size
            || memory.stack < 8 || memory.stack % 8 || memory.heap < 0 || memory.heap % 8 || memory.heap + memory.stack >= memory.ramSize)) issue(target, 'memory', '内存范围或堆栈配置超出所选芯片容量。');
    }
    for (const unit of units.filter(entry => /\.c$/i.test(entry.file))) {
        const contents = state.files.get(unit.file)!.toString('utf8');
        if (hash(sourceCode(contents)) === noduArmRuntime) {
            unit.enabled = false; runtime = true;
            issue(target, 'runtimeMapped', 'Nodu Arm UART 运行库转换为 newlib Board_DebugWrite 接口。', unit.file, 'info');
        } else if (/#pragma\s+import\s*\(\s*__use_no_semihosting|\bFILE\s+__stdout\b/.test(contents)) issue(target, 'runtime', '该文件包含自定义 Arm 标准输入输出适配，需要先提供已验证的 newlib 接口。', unit.file);
    }
    issue(target, 'runtimeLibrary', 'GNU C 运行库使用 newlib-nano。导入会执行真实 GCC 构建，硬件时序、printf 和配置保留仍需实板验收。', undefined, 'warning');
    const digest = createHash('sha256').update('nodu-keil-import-v1').update(target.name);
    for (const [name, content] of state.files) digest.update(name).update('\0').update(content).update('\0');
    const inspection: ImportInspection = { file, sourceRoot: root, targets: targets.map(item => ({ name: item.name, device: item.device, compiler: item.compiler })),
        selected: target, fingerprint: digest.digest('hex'), ready: !target.issues.some(item => item.severity === 'error'), fileCount: state.files.size, bytes: state.bytes };
    return { inspection, snapshot: state, units, resources, startup, runtime };
}

function cmakeQuote(value: string): string {
    // CMake bracket arguments disable variable expansion. Semicolon is forbidden because it splits source lists.
    if (/[;\r\n\0]/.test(value)) fail('keilImportCmake', '路径或宏包含 CMake 列表分隔符，需先调整该配置。');
    let delimiter = '=';
    while (value.includes(`]${delimiter}]`)) delimiter += '=';
    return `[${delimiter}[${value}]${delimiter}]`;
}

function generateCmake(prepared: Prepared): string {
    const target = prepared.inspection.selected;
    const units = prepared.units.filter(unit => unit.enabled && /\.c$/i.test(unit.file));
    const sources = units.map(unit => `Sources/${unit.file}`);
    const lines = ['cmake_minimum_required(VERSION 3.24)', 'project(nodu_keil_import LANGUAGES C ASM)', 'set(CMAKE_EXPORT_COMPILE_COMMANDS ON)',
        'set(CMAKE_C_STANDARD 99)', 'set(CMAKE_C_STANDARD_REQUIRED ON)', 'add_executable(firmware',
        ...sources.map(file => `  ${cmakeQuote(file)}`), '  Startup/startup.s', '  cmake/nodu-runtime.c', ')',
        `target_compile_options(firmware PRIVATE ${target.cpuFlags.join(' ')} -g3 -ffunction-sections -fdata-sections -fdiagnostics-plain-output -fdiagnostics-column-unit=byte)`];
    for (const unit of units) {
        const file = cmakeQuote(`Sources/${unit.file}`);
        lines.push(`set_property(SOURCE ${file} PROPERTY COMPILE_DEFINITIONS ${unit.defines.map(cmakeQuote).join(' ')})`);
        lines.push(`set_property(SOURCE ${file} PROPERTY INCLUDE_DIRECTORIES ${unit.includes.map(path => `"\${CMAKE_CURRENT_SOURCE_DIR}/Sources/${path.replace(/\\/g, '/').replace(/"/g, '\\"').replace(/\$/g, '\\$')}"`).join(' ')})`);
        lines.push(`set_property(SOURCE ${file} PROPERTY COMPILE_OPTIONS ${[...unit.flags, ...unit.undefines.map(name => `-U${name}`)].map(cmakeQuote).join(' ')})`);
    }
    lines.push(`target_link_options(firmware PRIVATE ${target.cpuFlags.join(' ')} -nostartfiles --specs=nano.specs --specs=nosys.specs "-T\${CMAKE_CURRENT_SOURCE_DIR}/Linker/FLASH.ld" -Wl,--gc-sections -Wl,-Map=firmware.map -Wl,--print-memory-usage)`,
        'set_target_properties(firmware PROPERTIES SUFFIX .elf LINK_DEPENDS "${CMAKE_CURRENT_SOURCE_DIR}/Linker/FLASH.ld")',
        'add_custom_command(TARGET firmware POST_BUILD',
        '  COMMAND ${CMAKE_OBJCOPY} -O binary $<TARGET_FILE_NAME:firmware> firmware.bin',
        '  COMMAND ${CMAKE_OBJCOPY} -O ihex $<TARGET_FILE_NAME:firmware> firmware.hex',
        '  WORKING_DIRECTORY "$<TARGET_FILE_DIR:firmware>" VERBATIM)', '');
    return lines.join('\n');
}

async function writeProject(staging: string, prepared: Prepared, host: WorkbenchHost): Promise<void> {
    const target = prepared.inspection.selected, memory = target.memory!;
    const write = async (name: string, data: string | Buffer): Promise<void> => { const file = join(staging, name); await fs.mkdir(dirname(file), { recursive: true }); await fs.writeFile(file, data, { flag: 'wx' }); };
    for (const [name, content] of prepared.snapshot.files) await write(`Sources/${name}`, content);
    await write('Startup/startup.s', prepared.startup!);
    const hex = (n: number): string => `0x${n.toString(16)}`;
    let linker = (await fs.readFile(join(prepared.resources, 'templates/common/Linker/FLASH.ld'), 'utf8'))
        .replaceAll('{{MCU_NAME}}', target.device).replace('{{MEMORY}}', `  FLASH (rx) : ORIGIN = ${hex(memory.flashBase)}, LENGTH = ${hex(memory.flashSize)}\n  RAM (xrw) : ORIGIN = ${hex(memory.ramBase)}, LENGTH = ${hex(memory.ramSize)}`)
        .replace('_Min_Heap_Size = 0x200;', `_Min_Heap_Size = ${hex(memory.heap)};`).replace('_Min_Stack_Size = 0x800;', `_Min_Stack_Size = ${hex(memory.stack)};`);
    if (memory.ramFunctions) linker = linker.replace('*(.data*)', '*(.data*) *(.RamFunc*)');
    if (memory.ramVectors) linker = linker.replace('  _sidata =', '  .ram_vectors (NOLOAD) : { . = ALIGN(512); KEEP(*(.ram_vectors)) . = ORIGIN(RAM) + 0x200; } > RAM\n  _sidata =');
    await write('Linker/FLASH.ld', linker);
    await write('CMakeLists.txt', generateCmake(prepared));
    const toolchain = await fs.readFile(join(prepared.resources, 'templates/common/cmake/arm-gcc.cmake'));
    await write('cmake/gcc-arm-none-eabi.cmake', toolchain);
    const presets = JSON.parse(await fs.readFile(join(prepared.resources, 'templates/common/CMakePresets.json'), 'utf8'));
    presets.configurePresets[0].toolchainFile = '${sourceDir}/cmake/gcc-arm-none-eabi.cmake';
    await write('CMakePresets.json', JSON.stringify(presets, null, 2));
    let runtime = '/* GNU startup runtime hooks. */\n__attribute__((weak)) void _init(void) {}\n__attribute__((weak)) void _fini(void) {}\n';
    if (prepared.runtime) runtime = (await fs.readFile(join(prepared.resources, 'templates/common/Core/Src/syscalls.c'), 'utf8')).replace('#include "main.h"', '/* Retarget depends only on Board_DebugWrite. */');
    await write('cmake/nodu-runtime.c', runtime);
    const board = target.chip === 'STM32F407ZGTx' ? 'chip-f407zg@1' : 'chip-f103c8@1';
    await write('nodu.json', JSON.stringify({ schema: 1, kind: 'stm32-hal', name: target.name,
        target: { mcu: target.chip, board }, build: { preset: 'debug', external: true }, flash: { method: 'stlink' }, monitor: { baud: 115200, encoding: 'utf-8' } }, null, 2));
    const toolkit = JSON.parse(await fs.readFile(join(host.toolkit, 'toolkit.json'), 'utf8'));
    await write('nodu.lock.json', JSON.stringify({ schema: 1, toolkit: { id: toolkit.id, version: toolkit.version } }, null, 2));
    await write('README-Keil-import.md', `# Keil 导入工程\n\n选择的 Target 为 ${target.name}，芯片为 ${target.device}。\n\n原工程文件副本位于 Sources。Nodu 使用根目录 CMakeLists.txt 明确列出的源文件、逐文件宏和包含路径，新增源文件时请加入该清单。原 Keil 工程的构建脚本未执行。\n\n导入报告为 keil-import-report.json，真实编译日志为 keil-import-build.log。导入使用 newlib-nano，并将已核对的 ST 启动文件转换为 GNU 版本。导入编译成功后请在 Nodu 打开本目录、信任工程并正常编译，再进行实板验收。\n\n本工程采用外部 CMake 构建入口。Sources 中的 Keil 文件保留导入时状态。\n`);
}

async function run(executable: string, args: string[], cwd: string, environment: NodeJS.ProcessEnv, signal: AbortSignal, onOutput: (text: string) => void): Promise<void> {
    checkCancelled(signal);
    await new Promise<void>((resolveRun, reject) => {
        const child = spawn(executable, args, { cwd, env: environment, shell: false, windowsHide: true, detached: process.platform !== 'win32', stdio: ['ignore', 'pipe', 'pipe'] });
        let timedOut = false;
        let forceTimer: NodeJS.Timeout | undefined;
        const stop = (): void => {
            if (!child.pid) return;
            if (process.platform === 'win32') {
                const killer = spawn(join(process.env.SystemRoot ?? 'C:\\Windows', 'System32/taskkill.exe'), ['/PID', String(child.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' });
                killer.once('error', () => { child.kill(); });
            } else {
                try { process.kill(-child.pid, 'SIGTERM'); } catch { child.kill(); }
                forceTimer = setTimeout(() => { try { process.kill(-child.pid!, 'SIGKILL'); } catch { /* The process group has exited. */ } }, 2000);
                forceTimer.unref();
            }
        };
        const timeout = setTimeout(() => { timedOut = true; stop(); }, 180000);
        signal.addEventListener('abort', stop, { once: true });
        child.stdout.on('data', data => onOutput(data.toString())); child.stderr.on('data', data => onOutput(data.toString()));
        const finish = (): void => { clearTimeout(timeout); if (forceTimer) clearTimeout(forceTimer); signal.removeEventListener('abort', stop); };
        child.once('error', error => { finish(); reject(error); });
        child.once('close', code => {
            finish();
            if (signal.aborted) reject(Object.assign(new Error('已取消 Keil 导入。'), { code: 'cancelled' }));
            else if (timedOut) reject(Object.assign(new Error('导入编译超过 180 秒。'), { code: 'timeout' }));
            else if (code !== 0) reject(Object.assign(new Error(`GCC 构建未通过，退出码 ${code}。`), { code: 'keilImportBuild' }));
            else resolveRun();
        });
    });
}

async function importProject(args: Record<string, unknown>, host: WorkbenchHost): Promise<unknown> {
    const operation = requireString(args, 'operationId');
    if (!/^[A-Za-z0-9_-]{1,100}$/.test(operation)) fail('badRequest', '导入操作编号无效。');
    const operationKey = `${host.project.path}\0${operation}`;
    if (active.has(operationKey)) fail('busy', '该导入操作正在执行。');
    const controller = new AbortController(); active.set(operationKey, controller);
    const abort = (): void => controller.abort();
    host.signal?.addEventListener('abort', abort, { once: true });
    if (host.signal?.aborted) controller.abort();
    let staging: string | undefined, reservation: string | undefined, reservationOwned = false, log = '';
    try {
        const prepared = await inspect(args, host, controller.signal), report = prepared.inspection;
        if (report.fingerprint !== requireString(args, 'fingerprint')) fail('keilImportChanged', '源工程内容已变化，请重新预检并审阅报告。');
        if (!report.ready) fail('keilImportUnsupported', '预检包含阻止项，请先处理报告中的问题。');
        const requested = requireString(args, 'destination');
        if (!isAbsolute(requested)) fail('badRequest', '目标目录必须使用绝对路径。');
        const destination = join(await fs.realpath(dirname(resolve(requested))), basename(resolve(requested)));
        if (inside(report.sourceRoot, destination) || inside(destination, report.sourceRoot)) fail('keilImportPath', '目标目录与源工程根目录必须互相独立。');
        if (await fs.lstat(destination).then(() => true, () => false)) fail('exists', '目标目录已存在，请选择新的目录。');
        reservation = join(dirname(destination), `.${basename(destination)}.nodu-keil-import.lock`);
        const lock = await fs.open(reservation, 'wx').catch(() => fail('busy', '另一个导入正在使用该目标目录。'));
        reservationOwned = true; await lock.close();
        staging = await fs.mkdtemp(join(dirname(destination), `.${basename(destination)}.nodu-import-`));
        await writeProject(staging, prepared, host);
        checkCancelled(controller.signal);
        const extension = process.platform === 'win32' ? '.exe' : '';
        const cmake = join(host.toolkit, 'cmake/bin', `cmake${extension}`);
        const path = ['cmake', 'ninja', 'arm-gnu'].map(component => join(host.toolkit, component, 'bin')).join(process.platform === 'win32' ? ';' : ':');
        const environment: NodeJS.ProcessEnv = { ...process.env, PATH: path + (process.platform === 'win32' ? `;${join(process.env.SystemRoot ?? 'C:\\Windows', 'System32')}` : ':/usr/bin:/bin'), NODU_STM32_TOOLKIT: host.toolkit, LC_ALL: 'C', LANG: 'C' };
        for (const name of Object.keys(environment)) if (/^(?:CMAKE_|CFLAGS$|CXXFLAGS$|ASMFLAGS$|LDFLAGS$)/.test(name)) delete environment[name];
        const output = (text: string): void => { log = (log + text).slice(-2 * 1024 * 1024); host.emit('keilImport.output', { operationId: operation, text }); };
        await run(cmake, ['--preset', 'debug'], staging, environment, controller.signal, output);
        await run(cmake, ['--build', '--preset', 'debug', '--parallel', '2'], staging, environment, controller.signal, output);
        const firmware = await fs.readFile(join(staging, 'build/debug/firmware.bin'));
        if (!firmware.length) fail('keilImportBuild', 'GCC 没有生成有效的固件。');
        checkCancelled(controller.signal);
        // CMake caches encode the staging path. Preserve verified outputs separately and rebuild normally after opening.
        await fs.mkdir(join(staging, 'ImportVerification'));
        for (const name of ['firmware.elf', 'firmware.bin', 'firmware.hex', 'firmware.map']) await fs.copyFile(join(staging, 'build/debug', name), join(staging, 'ImportVerification', name));
        await fs.rm(join(staging, 'build'), { recursive: true, force: true });
        const result = { ...report, destination, build: { status: 'passed', compiler: 'GCC', firmwareBytes: firmware.length, sha256: hash(firmware), verifiedAt: new Date().toISOString() } };
        await fs.writeFile(join(staging, 'keil-import-report.json'), JSON.stringify(result, null, 2));
        await fs.writeFile(join(staging, 'keil-import-build.log'), log);
        // The exclusive sibling lock serializes Nodu imports. Recheck before the single-directory publication.
        if (await fs.lstat(destination).then(() => true, () => false)) fail('exists', '目标目录在导入期间已创建，已保留该目录。');
        await fs.rename(staging, destination);
        staging = undefined;
        return result;
    } catch (error) {
        const failure = error instanceof Error ? error : new Error(String(error));
        if (log) Object.assign(failure, { detail: { log: log.slice(-30000) } });
        throw failure;
    } finally {
        if (staging) await fs.rm(staging, { recursive: true, force: true });
        if (reservationOwned && reservation) await fs.unlink(reservation).catch(() => undefined);
        host.signal?.removeEventListener('abort', abort);
        active.delete(operationKey);
    }
}

export async function handleKeilImport(action: string, args: Record<string, unknown>, host: WorkbenchHost): Promise<unknown> {
    if (action === 'keilImport.inspect') return (await inspect(args, host, host.signal)).inspection;
    if (action === 'keilImport.import') return importProject(args, host);
    if (action === 'keilImport.cancel') {
        const controller = active.get(`${host.project.path}\0${requireString(args, 'operationId')}`);
        controller?.abort(); return { cancelled: !!controller };
    }
    return fail('badRequest', '未知 Keil 导入操作。');
}
