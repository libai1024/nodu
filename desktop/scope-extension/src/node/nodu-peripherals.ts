// SPDX-License-Identifier: MIT
import { createHash, randomUUID } from 'crypto';
import { promises as fs } from 'fs';
import { basename, dirname, join, relative, resolve, sep } from 'path';
import { WorkbenchHost } from '../common/nodu-workbench';
import { PERIPHERAL_CATALOG, PERIPHERAL_VERSION, PeripheralPreview, PeripheralStatus, PeripheralWiring } from '../common/nodu-peripheral';
import { detectPeripheralResources, generatePeripheralConfig, parseWiring, validateWiring } from './nodu-peripheral-wiring';

const wiringFile = 'nodu-peripherals.json';
const lockFile = 'nodu-peripherals.lock.json';
const mainFile = 'Core/Src/main.c';
const sha = (value: string): string => createHash('sha256').update(value).digest('hex');
const json = (value: unknown): string => JSON.stringify(value, null, 2) + '\n';
interface DriverLock { schema: 1; version: string; files: Record<string, string> }
interface FileChange { path: string; before: string | null; after: string }
interface Journal { schema: 1; id: string; files: FileChange[] }
const managedFiles = new Set([mainFile, wiringFile, lockFile, 'App/nodu_peripherals.h',
    'App/NoduPeripherals/nodu_peripherals.c', 'App/NoduPeripherals/nodu_peripheral_config.c', 'App/NoduPeripherals/LICENSE']);
const includeBlock = '/* NODU PERIPHERALS INCLUDE BEGIN */\n#include "nodu_peripherals.h"\n/* NODU PERIPHERALS INCLUDE END */';
const initBlock = '/* NODU PERIPHERALS INIT BEGIN */\n    if (Nodu_PeripheralsInit() != NODU_IO_OK) { Error_Handler(); }\n    /* NODU PERIPHERALS INIT END */';

async function readOptional(path: string): Promise<string | null> {
    try { return await fs.readFile(path, 'utf8'); } catch (error) {
        if ((error as NodeJS.ErrnoException).code === 'ENOENT') { return null; }
        throw error;
    }
}
async function safePath(root: string, name: string): Promise<string> {
    if (!name || name.split('/').some(part => !part || part === '..' || part === '.') || /[\\:\x00-\x1f]/.test(name)) { throw new Error('外设文件路径无效。'); }
    let target = root;
    for (const part of name.split('/')) {
        target = join(target, part);
        const stat = await fs.lstat(target).catch(error => {
            if ((error as NodeJS.ErrnoException).code !== 'ENOENT') { throw error; }
            return undefined;
        });
        if (stat?.isSymbolicLink()) { throw new Error(`外设文件不允许使用符号链接 ${name}`); }
    }
    return target;
}
async function readProjectFile(root: string, name: string): Promise<string | null> {
    const path = await safePath(root, name);
    const stat = await fs.stat(path).catch(error => {
        if ((error as NodeJS.ErrnoException).code !== 'ENOENT') { throw error; }
        return undefined;
    });
    if (stat && (!stat.isFile() || stat.size > 2 * 1024 * 1024)) { throw new Error(`外设文件过大或不是普通文件 ${name}`); }
    return readOptional(path);
}
async function writeAtomic(root: string, name: string, text: string): Promise<void> {
    const path = await safePath(root, name);
    await fs.mkdir(dirname(path), { recursive: true });
    const temp = `${path}.nodu-${randomUUID()}`;
    try { await fs.writeFile(temp, text, { flag: 'wx' }); await fs.rename(temp, path); }
    finally { await fs.rm(temp, { force: true }); }
}
async function recoverTransaction(root: string): Promise<void> {
    const journalPath = '.nodu/peripheral-transaction.json';
    const raw = await readProjectFile(root, journalPath);
    if (!raw) { return; }
    const journal = JSON.parse(raw) as Journal;
    if (journal.schema !== 1 || !Array.isArray(journal.files) || journal.files.length > managedFiles.size
        || journal.files.some(file => !managedFiles.has(file.path) || typeof file.after !== 'string' || file.before !== null && typeof file.before !== 'string')) {
        throw new Error('外设事务记录损坏，请从 .nodu/peripheral-backups 恢复。');
    }
    for (const file of [...journal.files].reverse()) {
        const current = await readProjectFile(root, file.path);
        if (current === file.before) { continue; }
        if (current !== file.after) { throw new Error(`外设事务中断后 ${file.path} 又被修改，已保留该文件和备份，请人工合并。`); }
        if (file.before === null) { await fs.rm(await safePath(root, file.path)); }
        else { await writeAtomic(root, file.path, file.before); }
    }
    await fs.rm(await safePath(root, journalPath));
}
async function withProjectLock<T>(root: string, work: () => Promise<T>): Promise<T> {
    await fs.mkdir(await safePath(root, '.nodu'), { recursive: true });
    const path = await safePath(root, '.nodu/peripheral-write.lock');
    const token = randomUUID();
    let handle;
    try { handle = await fs.open(path, 'wx'); } catch (error) {
        if ((error as NodeJS.ErrnoException).code !== 'EEXIST') { throw error; }
        let owner: { pid?: number; token?: string } = {};
        try { owner = JSON.parse(await fs.readFile(path, 'utf8')); } catch { /* A crashed writer may leave an empty lock. */ }
        let alive = true;
        if (owner.pid) { try { process.kill(owner.pid, 0); } catch (e) { alive = (e as NodeJS.ErrnoException).code !== 'ESRCH'; } }
        else { alive = Date.now() - (await fs.stat(path)).mtimeMs < 30000; }
        if (alive) { throw new Error('另一个窗口正在更新外设，请稍后重试。'); }
        await fs.rm(path);
        handle = await fs.open(path, 'wx');
    }
    await handle.writeFile(json({ pid: process.pid, token }));
    await handle.close();
    try { await recoverTransaction(root); return await work(); }
    finally {
        const owner = JSON.parse(await fs.readFile(path, 'utf8').catch(() => '{}')) as { token?: string };
        if (owner.token === token) { await fs.rm(path, { force: true }); }
    }
}

export function integratePeripheralMain(source: string, enabled: boolean): string {
    let text = source;
    for (const [name, expected] of [['INCLUDE', includeBlock], ['INIT', initBlock]]) {
        const pattern = new RegExp(`/\\* NODU PERIPHERALS ${name} BEGIN \\*/[\\s\\S]*?/\\* NODU PERIPHERALS ${name} END \\*/`, 'g');
        const matches = [...text.matchAll(pattern)];
        if (matches.length > 1 || matches.some(match => match[0] !== expected)) { throw new Error(`main.c 中的 ${name} 外设接入区已修改，请保留修改并人工合并。`); }
        if (!enabled) { text = text.replace(pattern, ''); }
    }
    if (!enabled) { return text; }
    if (!text.includes(includeBlock)) {
        const matches = [...text.matchAll(/^\s*#include\s+"main\.h"[^\n]*$/gm)];
        if (matches.length !== 1) { throw new Error('未找到唯一的 main.h 引入位置，无法自动接入。请在 main.c 添加 #include "main.h"。'); }
        text = text.replace(matches[0][0], `${matches[0][0]}\n${includeBlock}`);
    }
    if (!text.includes(initBlock)) {
        if (text.includes('/* USER CODE BEGIN 2 */')) { text = text.replace('/* USER CODE BEGIN 2 */', `/* USER CODE BEGIN 2 */\n    ${initBlock}`); }
        else {
            const matches = [...text.matchAll(/^[ \t]*SystemClock_Config\s*\(\s*\)\s*;[^\n]*$/gm)];
            if (matches.length !== 1) { throw new Error('未找到唯一的 SystemClock_Config() 调用或 USER CODE BEGIN 2 接入位置。'); }
            text = text.replace(matches[0][0], `${matches[0][0]}\n    ${initBlock}`);
        }
    }
    return text;
}
async function driverFiles(resources: string, wiring: PeripheralWiring): Promise<Record<string, string>> {
    const source = join(basename(resources) === 'stm32' ? dirname(resources) : resources, 'peripherals', PERIPHERAL_VERSION);
    const [header, implementation, license] = await Promise.all([
        fs.readFile(join(source, 'nodu_peripherals.h'), 'utf8'), fs.readFile(join(source, 'nodu_peripherals.c'), 'utf8'), fs.readFile(join(source, 'LICENSE'), 'utf8'),
    ]);
    return {
        'App/nodu_peripherals.h': header,
        'App/NoduPeripherals/nodu_peripherals.c': implementation,
        'App/NoduPeripherals/nodu_peripheral_config.c': generatePeripheralConfig(wiring.components),
        'App/NoduPeripherals/LICENSE': license,
    };
}
async function status(root: string): Promise<PeripheralStatus> {
    const text = await readProjectFile(root, wiringFile);
    const wiring = text ? parseWiring(JSON.parse(text), true) : { schema: 1 as const, components: [], reservations: [] };
    const rawLock = await readProjectFile(root, lockFile);
    const lock = rawLock ? JSON.parse(rawLock) as DriverLock : undefined;
    if (lock && (lock.schema !== 1 || !lock.files || Object.keys(lock.files).length > 4
        || Object.keys(lock.files).some(name => !managedFiles.has(name) || !name.startsWith('App/')))) { throw new Error('外设版本锁格式无效。'); }
    const modifiedFiles: string[] = [];
    for (const [name, digest] of Object.entries(lock?.files ?? {})) {
        const current = await readProjectFile(root, name);
        if (current === null || sha(current) !== digest) { modifiedFiles.push(name); }
    }
    const main = await readProjectFile(root, mainFile);
    return { wiring, revision: sha(text ?? ''), catalog: PERIPHERAL_CATALOG, detected: await detectPeripheralResources(root), modifiedFiles,
        integrated: !!main?.includes(initBlock) };
}
async function preview(root: string, wiring: PeripheralWiring, host: WorkbenchHost): Promise<PeripheralPreview> {
    const current = await status(root);
    const validation = validateWiring(host.project.chip.id, wiring, current.detected);
    for (const path of current.modifiedFiles) { validation.errors.push({ message: `${path} 已被编辑，更新前请合并用户修改。` }); }
    const files = await driverFiles(host.resources, wiring);
    const main = await readProjectFile(root, mainFile);
    if (!main) { validation.errors.push({ message: '缺少 Core/Src/main.c，当前工程无法自动接入。' }); }
    else {
        try { files[mainFile] = integratePeripheralMain(main, wiring.components.length > 0); }
        catch (error) { validation.errors.push({ message: String((error as Error).message) }); }
    }
    files[wiringFile] = json(wiring);
    const hashes = Object.fromEntries(Object.entries(files).filter(([name]) => name.startsWith('App/')).map(([name, text]) => [name, sha(text)]));
    const currentLock = await readProjectFile(root, lockFile);
    if (!currentLock) {
        for (const name of Object.keys(hashes)) {
            if (await readProjectFile(root, name) !== null) { validation.errors.push({ message: `${name} 已存在，无法覆盖未纳入版本管理的文件。` }); }
        }
    }
    files[lockFile] = json({ schema: 1, version: PERIPHERAL_VERSION, files: hashes });
    const changes: PeripheralPreview['files'] = [];
    for (const [path, after] of Object.entries(files)) {
        const before = await readProjectFile(root, path);
        if (before !== after) { changes.push({ path, before: before ?? '', after }); }
    }
    const token = sha(json({ wiring, changes, revision: current.revision, detected: current.detected }));
    return { token, ...validation, files: changes };
}
async function applyChanges(root: string, changes: PeripheralPreview['files']): Promise<string> {
    const id = randomUUID();
    const files: FileChange[] = [];
    for (const change of changes) {
        const before = await readProjectFile(root, change.path);
        if ((before ?? '') !== change.before) { throw new Error(`${change.path} 已变化，请重新预览。`); }
        files.push({ ...change, before });
        if (before !== null) { await writeAtomic(root, `.nodu/peripheral-backups/${id}/${change.path}`, before); }
    }
    await writeAtomic(root, '.nodu/peripheral-transaction.json', json({ schema: 1, id, files } satisfies Journal));
    try {
        for (const file of files) {
            if (await readProjectFile(root, file.path) !== file.before) { throw new Error(`${file.path} 在更新期间变化，正在恢复事务。`); }
            await writeAtomic(root, file.path, file.after);
        }
        await fs.rm(await safePath(root, '.nodu/peripheral-transaction.json'));
    } catch (error) { await recoverTransaction(root); throw error; }
    return join(root, '.nodu/peripheral-backups', id);
}

function testMain(component: string, kind: string, baud: number): string {
    return `/* Bounded one-module test. The original project remains in its own folder. */
#include "main.h"
#include "nodu_peripherals.h"
#include <stdio.h>

volatile NoduPeripheralReading nodu_test_result;
volatile uint32_t nodu_test_finished;
int main(void)
{
    NoduPeripheralReading reading = {0};
    NoduPeripheralResult status;
    HAL_Init();
    SystemClock_Config();
    Board_DebugUartInit(${baud});
    printf("\\r\\nNODU_TEST ${component} ${kind} START\\r\\n");
    status = Nodu_PeripheralsInit(); /* Establish inactive actuator outputs first. */
    if (status == NODU_IO_OK) {
        HAL_Delay(2100); /* Sensor power-up settling, including DHT11. */
        status = Nodu_PeripheralTest(0, &reading);
    }
    reading.status = status;
    nodu_test_result = reading;
    nodu_test_finished = 1;
    printf("NODU_TEST ${component} DONE status=%u temp_tenths=%ld humidity_tenths=%lu lux_milli=%lu\\r\\n",
        (unsigned)status, (long)reading.temperature_tenths, (unsigned long)reading.humidity_tenths, (unsigned long)reading.lux_milli);
    printf("NODU_TEST outputs_restore_attempted=1; display/sound/relay require observation\\r\\n");
    while (1) { HAL_Delay(100); }
}
void Error_Handler(void)
{
    Nodu_PeripheralStop();
    __disable_irq();
    while (1) { }
}
`;
}

async function prepareTest(root: string, args: Record<string, unknown>, host: WorkbenchHost): Promise<unknown> {
    const current = await status(root);
    const component = current.wiring.components.find(c => c.id === args.component);
    if (!component) { throw new Error('请先保存组件与实际接线。'); }
    if (component.version !== PERIPHERAL_VERSION) { throw new Error('请先预览并应用组件版本更新，再创建测试工程。'); }
    const wiring: PeripheralWiring = { schema: 1, components: [component], reservations: [] };
    const validation = validateWiring(host.project.chip.id, wiring, current.detected);
    if (validation.errors.length) { throw new Error(validation.errors.map(error => error.message).join('\n')); }
    const parent = join(host.dataDir, 'peripheral-tests');
    await fs.mkdir(parent, { recursive: true });
    const created = await host.request('createProject', { parent, name: `test-${component.id}-${randomUUID().slice(0, 8)}`,
        board: host.project.manifest.target.board, template: 'uart-hello', method: host.project.flashMethod }) as { path?: string; manifest?: { monitor?: { baud?: number } } };
    if (!created.path) { throw new Error('测试工程创建失败，未返回工程位置。'); }
    const projectPath = await fs.realpath(created.path);
    const realParent = await fs.realpath(parent);
    if (!relative(realParent, projectPath) || relative(realParent, projectPath).startsWith('..' + sep) || dirname(projectPath) !== realParent) { throw new Error('测试工程位置无效。'); }
    const detected = await detectPeripheralResources(projectPath);
    const conflicts = validateWiring(host.project.chip.id, wiring, detected).errors;
    if (conflicts.length) { throw new Error(`测试串口与接线冲突 ${conflicts.map(error => error.message).join(' ')}`); }
    const files = await driverFiles(host.resources, wiring);
    const baud = created.manifest?.monitor?.baud ?? 115200;
    if (!Number.isInteger(baud) || baud < 1200 || baud > 4000000) { throw new Error('测试工程串口波特率无效。'); }
    files[mainFile] = testMain(component.id, component.kind, baud);
    files[wiringFile] = json(wiring);
    files[lockFile] = json({ schema: 1, version: PERIPHERAL_VERSION, files: Object.fromEntries(Object.entries(files).filter(([name]) => name.startsWith('App/')).map(([name, text]) => [name, sha(text)])) });
    files['peripheral-test.json'] = json({ schema: 1, originalProject: root, component: component.id, driver: PERIPHERAL_VERSION, maxDurationMs: 8000,
        resultCodes: ['IO_OK', 'TIMEOUT', 'NACK', 'CHECKSUM', 'WAIT', 'STOPPED', 'ARGUMENT'], observationRequired: ['ssd1306', 'relay', 'buzzer'].includes(component.kind) });
    for (const [path, text] of Object.entries(files)) { await writeAtomic(projectPath, path, text); }
    const build = await host.request('build', { path: projectPath });
    return { path: projectPath, originalProject: root, component: component.id, build, baud, maxDurationMs: 8000 };
}

export async function handlePeripherals(action: string, args: Record<string, unknown>, host: WorkbenchHost): Promise<unknown> {
    if (!['STM32F103C8Tx', 'STM32F407ZGTx'].includes(host.project.chip.id) || host.project.manifest.build?.external || host.project.manifest.build?.sourceOnly) {
        throw new Error('外设组件支持原生 F103C8 / F407ZG HAL 工程。请先完成工程适配。');
    }
    const root = await fs.realpath(host.project.path);
    if (typeof args.path === 'string' && await fs.realpath(resolve(args.path)) !== root) { throw new Error('工程已切换，请重新打开外设面板。'); }
    if (action === 'peripherals.status') { return withProjectLock(root, () => status(root)); }
    if (action === 'peripherals.prepareTest') { return withProjectLock(root, () => prepareTest(root, args, host)); }
    if (action !== 'peripherals.preview' && action !== 'peripherals.apply') { throw new Error('未知外设操作。'); }
    if (!args.wiring || JSON.stringify(args.wiring).length > 65536) { throw new Error('接线档案缺失或过大。'); }
    const wiring = parseWiring(args.wiring);
    return withProjectLock(root, async () => {
        const proposed = await preview(root, wiring, host);
        if (action === 'peripherals.preview') { return proposed; }
        if (typeof args.token !== 'string' || args.token !== proposed.token) { throw new Error('源文件或接线已变化，请重新预览后应用。'); }
        if (proposed.errors.length) { throw new Error(proposed.errors.map(error => error.message).join('\n')); }
        const backup = await applyChanges(root, proposed.files);
        host.emit('peripherals.changed', { path: root });
        return { ...await status(root), backup };
    });
}
