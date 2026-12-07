// SPDX-License-Identifier: MIT
import { DOMParser } from '@xmldom/xmldom';
import type { Element } from '@xmldom/xmldom';
import { commandTokens } from './nodu-keil-project';

export interface ImportIssue { severity: 'error' | 'warning' | 'info'; code: string; message: string; file?: string }
export interface ImportOptions { defines: string[]; undefines: string[]; includes: string[]; flags: string[] }
export interface ImportUnit extends ImportOptions { file: string; group: string; enabled: boolean; type: number }
export interface ImportMemory { flashBase: number; flashSize: number; ramBase: number; ramSize: number; stack: number; heap: number; ramVectors: boolean; ramFunctions: boolean }
export interface ImportTarget {
    name: string; device: string; chip?: string; compiler: 'AC5' | 'AC6'; units: ImportUnit[];
    scatter?: string; memory?: ImportMemory; issues: ImportIssue[]; cpuFlags: string[];
}
export interface ImportInspection {
    file: string; sourceRoot: string; targets: { name: string; device: string; compiler: string }[];
    selected: ImportTarget; fingerprint: string; ready: boolean; fileCount: number; bytes: number;
}

const elements = (node: Element, tag: string): Element[] => Array.from(node.childNodes)
    .filter((child): child is Element => child.nodeType === 1 && (child as Element).tagName === tag);
const child = (node: Element | undefined, path: string): Element | undefined => path.split('/').reduce<Element | undefined>((p, tag) => p && elements(p, tag)[0], node);
const value = (node: Element | undefined, path: string): string => child(node, path)?.textContent?.trim() ?? '';
const number = (text: string, fallback: number): number => text ? Number(text) : fallback;
const unique = (items: string[]): string[] => [...new Set(items)];

/** Delimiters inside quoted macro values belong to the value. */
export function splitKeilList(text: string, macros = false): string[] {
    const items: string[] = []; let token = '', quote = '';
    for (let i = 0; i < text.length; i++) {
        const c = text[i];
        if ((c === '"' || c === "'") && (i === 0 || text[i - 1] !== '\\')) quote = quote === c ? '' : quote || c;
        if (!quote && (c === ';' || macros && (c === ',' || /\s/.test(c)))) {
            if (token.trim()) items.push(token.trim()); token = '';
        } else token += c;
    }
    if (quote) throw new Error('宏或包含路径的引号不完整。');
    if (token.trim()) items.push(token.trim());
    return macros ? items : items.map(item => item.replace(/^"([\s\S]*)"$/, '$1'));
}

function addIssue(target: ImportTarget, code: string, message: string, file?: string, severity: ImportIssue['severity'] = 'error'): void {
    if (!target.issues.some(issue => issue.code === code && issue.message === message && (severity !== 'error' || issue.file === file))) target.issues.push({ code, message, file, severity });
}

function mapMisc(text: string, target: ImportTarget, file?: string): string[] {
    const flags: string[] = [];
    for (const token of commandTokens(text)) {
        if (/^-O[0-3sg]$/.test(token) || /^-f(?:no-)?(?:short-enums|signed-char|unsigned-char|short-wchar|function-sections|data-sections)$/.test(token)
            || /^-std=(?:c90|c99|c11|gnu90|gnu99|gnu11)$/.test(token)) flags.push(token);
        else if (token === '-Oz') { flags.push('-Os'); addIssue(target, 'optimization', 'Arm -Oz 采用 GCC -Os，代码大小和指令布局以导入编译结果为准。', file, 'warning'); }
        else if (token === '--split_sections') flags.push('-ffunction-sections', '-fdata-sections');
        else if (token === '--c99') flags.push('-std=c99');
        else if (token === '--c90') flags.push('-std=c90');
        else if (token === '--enum_is_int') flags.push('-fno-short-enums');
        else if (token === '--signed_chars') flags.push('-fsigned-char');
        else if (token === '--unsigned_chars') flags.push('-funsigned-char');
        else if (token === '--gnu') flags.push('-std=gnu99');
        else if (token === '--apcs=/hardfp' || token === '-mfloat-abi=hard') flags.push('-mfloat-abi=hard');
        else if (/^-mfloat-abi=(soft|softfp)$/.test(token)) flags.push(token);
        else if (token === '--fpu=FPv4-SP' || token === '-mfpu=fpv4-sp-d16') {
            if (target.chip !== 'STM32F407ZGTx') addIssue(target, 'fpu', 'FPU 参数与所选芯片不匹配。', file);
        } else if (['-Ospace', '-Otime', '--locale=C', '-Wno-typedef-redefinition'].includes(token)) {
            addIssue(target, 'compilerHint', `编译器提示 ${token} 使用 GCC 对应默认策略，实际构建记录完整保留。`, file, 'info');
        } else addIssue(target, 'compilerOption', `编译参数 ${token} 尚无已验证的 GCC 映射。`, file);
    }
    return flags;
}

function options(node: Element | undefined, inherited: ImportOptions, target: ImportTarget, file?: string): ImportOptions {
    if (!node) return inherited;
    const defines = splitKeilList(value(node, 'VariousControls/Define'), true);
    const undefines = splitKeilList(value(node, 'VariousControls/Undefine'), true);
    for (const definition of defines) if (!/^[A-Za-z_]\w*(?:=[^\r\n]*)?$/.test(definition)) addIssue(target, 'macro', `宏定义无法映射 ${definition}`, file);
    for (const definition of undefines) if (!/^[A-Za-z_]\w*$/.test(definition)) addIssue(target, 'macro', `取消宏定义无法映射 ${definition}`, file);
    const combined = unique([...inherited.defines, ...defines]);
    const names = new Map<string, string>();
    for (const definition of combined) {
        const name = definition.split('=')[0];
        if (names.has(name) && names.get(name) !== definition) addIssue(target, 'macroOverride', `${name} 在 Target、分组或文件中重复且取值不同，请先明确最终值。`, file);
        names.set(name, definition);
    }
    if (inherited.undefines.some(name => defines.some(definition => definition.split('=')[0] === name))) addIssue(target, 'macroOverride', '文件重新定义了上层取消的宏，请先消除有先后顺序依赖的设置。', file);
    for (const name of ['Ropi', 'Rwpi', 'useXO', 'SplitLS']) if (value(node, name) === '1') addIssue(target, 'compilerOption', `${name} 已启用，需要先适配对应 GCC 语义。`, file);
    const flags = [...inherited.flags];
    const opt = value(node, 'Optim');
    if (opt && opt !== '0') {
        if (/^[1-4]$/.test(opt)) flags.push(`-O${Number(opt) - 1}`);
        else addIssue(target, 'optimization', `无法识别优化级别 ${opt}`, file);
    }
    if (value(node, 'EnumInt') === '0') flags.push('-fshort-enums');
    if (value(node, 'EnumInt') === '1') flags.push('-fno-short-enums');
    if (value(node, 'PlainCh') === '0') flags.push('-funsigned-char');
    if (value(node, 'PlainCh') === '1') flags.push('-fsigned-char');
    if (value(node, 'uC99') === '0') flags.push('-std=c90');
    if (value(node, 'uC99') === '1') flags.push('-std=c99');
    const armclangLanguage = value(node, 'v6Lang');
    if (target.compiler === 'AC6' && armclangLanguage && armclangLanguage !== '0') {
        if (armclangLanguage === '4') flags.push('-std=c99');
        else addIssue(target, 'language', `Armclang 语言模式 ${armclangLanguage} 需要先核对对应的 GCC 标准。`, file);
    }
    if (value(node, 'OneElfS') === '1') flags.push('-ffunction-sections', '-fdata-sections');
    const language = flags.filter(flag => flag.startsWith('-std=')).at(-1);
    flags.push(...mapMisc(value(node, 'VariousControls/MiscControls'), target, file).map(flag => flag === '-std=gnu99' && language === '-std=c90' ? '-std=gnu90' : flag));
    return { defines: combined, undefines: unique([...inherited.undefines, ...undefines]),
        includes: unique([...inherited.includes, ...splitKeilList(value(node, 'VariousControls/IncludePath'))]), flags };
}

function targetMemory(node: Element, target: ImportTarget): ImportMemory | undefined {
    const memory = child(node, 'TargetOption/TargetArmAds/ArmAdsMisc/OnChipMemories');
    const cpu = value(node, 'TargetOption/TargetCommonOption/Cpu');
    const fromCpu = (name: string) => new RegExp(`${name}\\((0x[\\da-f]+),(0x[\\da-f]+)\\)`, 'i').exec(cpu);
    const flash = fromCpu('IROM'), ram = fromCpu('IRAM');
    const result = {
        flashBase: number(value(memory, 'IROM/StartAddress'), flash ? Number(flash[1]) : NaN),
        flashSize: number(value(memory, 'IROM/Size'), flash ? Number(flash[2]) : NaN),
        ramBase: number(value(memory, 'IRAM/StartAddress'), ram ? Number(ram[1]) : NaN),
        ramSize: number(value(memory, 'IRAM/Size'), ram ? Number(ram[2]) : NaN),
        stack: 0x400, heap: 0x200, ramVectors: false, ramFunctions: false
    };
    if (!target.scatter && Object.values(result).some(v => typeof v === 'number' && !Number.isFinite(v))) addIssue(target, 'memory', '工程未提供明确 Flash/RAM 地址和大小。');
    return result;
}

export function parseKeilProject(text: string): ImportTarget[] {
    if (text.length > 8 * 1024 * 1024 || /<!DOCTYPE|<!ENTITY/i.test(text)) throw new Error('Keil XML 超出大小限制或包含不支持的实体声明。');
    const doc = new DOMParser({ onError: (level, message) => { if (level !== 'warning') throw new Error(`Keil XML 无效 ${message}`); } }).parseFromString(text, 'application/xml');
    if (doc.documentElement?.tagName !== 'Project') throw new Error('请选择 Keil .uvproj 或 .uvprojx 工程。');
    const nodes = Array.from(doc.getElementsByTagName('Target')).filter(node => node.parentNode?.nodeName === 'Targets');
    if (!nodes.length || nodes.length > 100) throw new Error('工程目标数量无效。');
    const names = new Set<string>();
    return nodes.map(node => {
        const name = value(node, 'TargetName'), device = value(node, 'TargetOption/TargetCommonOption/Device');
        if (!name || names.has(name)) throw new Error('Keil Target 名称缺失或重复。');
        names.add(name);
        const chip = /^STM32F103C8(?:T[6x])?$/i.test(device) ? 'STM32F103C8Tx' : /^STM32F407ZG(?:T[6x])?$/i.test(device) ? 'STM32F407ZGTx' : undefined;
        const target: ImportTarget = { name, device, chip, compiler: value(node, 'uAC6') === '1' ? 'AC6' : 'AC5', units: [], issues: [],
            cpuFlags: chip === 'STM32F407ZGTx' ? ['-mcpu=cortex-m4', '-mthumb', '-mfpu=fpv4-sp-d16', '-mfloat-abi=softfp'] : ['-mcpu=cortex-m3', '-mthumb', '-mfloat-abi=soft'] };
        if (!chip) addIssue(target, 'chip', `芯片 ${device || '未指定'} 需要增加验证，目前支持 STM32F103C8 与 STM32F407ZG。`);
        const cpu = value(node, 'TargetOption/TargetCommonOption/Cpu');
        const core = /CPUTYPE\("?(Cortex-[A-Za-z0-9-]+)"?\)/i.exec(cpu)?.[1].toLowerCase();
        if (core && core !== (chip === 'STM32F407ZGTx' ? 'cortex-m4' : 'cortex-m3')) addIssue(target, 'cpu', 'Keil CPU 内核与 Device 芯片不一致。');
        if (/\bEBIG\b/i.test(cpu) || value(node, 'TargetOption/TargetArmAds/ArmAdsMisc/BigEnd') === '1') addIssue(target, 'endianness', '大端目标需要单独适配，当前 STM32 导入使用小端。');
        for (const field of ['Ir2Chk', 'Im2Chk']) if (value(node, `TargetOption/TargetArmAds/ArmAdsMisc/${field}`) === '1') addIssue(target, 'memoryRegion', '工程启用了额外内存区域，需要先提供对应的链接映射。');
        if (value(node, 'TargetOption/TargetArmAds/Aads/VariousControls/MiscControls')) addIssue(target, 'assemblerOption', '工程包含自定义 Arm 汇编参数，需要先适配。');
        for (const hook of ['BeforeCompile', 'BeforeMake', 'AfterMake']) {
            const config = child(node, `TargetOption/TargetCommonOption/${hook}`);
            if (config && Array.from(config.childNodes).some(n => /RunUserProg/.test(n.nodeName) && n.textContent?.trim() === '1')) addIssue(target, 'buildHook', `${hook} 包含启用的自定义命令，请先迁移该构建步骤。`);
        }
        const linker = child(node, 'TargetOption/TargetArmAds/LDads');
        target.scatter = value(linker, 'ScatterFile') || undefined;
        if (value(linker, 'umfTarg') === '1') target.scatter = undefined;
        for (const field of ['Misc', 'MiscControls', 'IncludeLibs']) if (value(linker, field)) addIssue(target, 'linkerOption', `链接设置 ${field} 尚未映射 ${value(linker, field)}`);
        for (const field of ['noStLib', 'Ropi', 'Rwpi']) if (value(linker, field) === '1') addIssue(target, 'linkerOption', `链接设置 ${field} 需要先适配。`);
        target.memory = targetMemory(node, target);
        const base = options(child(node, 'TargetOption/TargetArmAds/Cads'), { defines: [], undefines: [], includes: [], flags: ['-std=c99', '-funsigned-char', '-fshort-enums'] }, target);
        const abi = base.flags.filter(flag => flag.startsWith('-mfloat-abi=')).at(-1) ?? target.cpuFlags.find(flag => flag.startsWith('-mfloat-abi='))!;
        target.cpuFlags = target.cpuFlags.map(flag => flag.startsWith('-mfloat-abi=') ? abi : flag);
        if (chip === 'STM32F103C8Tx' && abi !== '-mfloat-abi=soft') addIssue(target, 'fpu', 'Cortex-M3 工程需要 soft 浮点 ABI。');
        const groups = child(node, 'Groups');
        if (groups) for (const group of elements(groups, 'Group')) {
            const groupName = value(group, 'GroupName');
            const groupEnabled = value(group, 'GroupOption/CommonProperty/IncludeInBuild') !== '0';
            const groupOptions = groupEnabled ? options(child(group, 'GroupOption/GroupArmAds/Cads'), base, target, groupName) : base;
            const files = child(group, 'Files');
            if (!files) continue;
            for (const file of elements(files, 'File')) {
                const filePath = value(file, 'FilePath');
                const enabled = groupEnabled && value(file, 'FileOption/CommonProperty/IncludeInBuild') !== '0';
                const unit = { file: filePath, group: groupName, enabled, type: number(value(file, 'FileType'), 1), ...(enabled ? options(child(file, 'FileOption/FileArmAds/Cads'), groupOptions, target, filePath) : groupOptions) };
                if (!filePath) addIssue(target, 'file', `${groupName} 中有空文件路径。`);
                if (enabled && !/\.(?:c|s|h|inc)$/i.test(filePath)) addIssue(target, 'fileType', `文件类型需要适配 ${filePath}`, filePath);
                if (enabled && value(file, 'FileOption/CommonProperty/UseCPPCompiler') === '1') addIssue(target, 'cpp', '该文件使用 C++ 编译器，当前导入器支持 C。', filePath);
                if (enabled && unit.flags.filter(flag => flag.startsWith('-mfloat-abi=')).at(-1) && unit.flags.filter(flag => flag.startsWith('-mfloat-abi=')).at(-1) !== abi) addIssue(target, 'fileAbi', '文件级浮点 ABI 与 Target 不一致，需要先统一 ABI。', filePath);
                if (enabled) for (const field of ['RVCTCodeConst', 'RVCTZI', 'RVCTOtherData', 'CustomArgument', 'IncludeLibraryModules']) if (value(file, `FileOption/CommonProperty/${field}`)) addIssue(target, 'fileOption', `文件级 ${field} 配置需要先适配。`, filePath);
                if (enabled && /\.c$/i.test(filePath) && unit.type !== 1) addIssue(target, 'fileType', 'C 源文件的 Keil 文件类型需要先设为 C。', filePath);
                target.units.push(unit);
            }
        }
        if (!target.units.some(unit => unit.enabled && /\.c$/i.test(unit.file))) addIssue(target, 'sources', '所选 Target 没有启用的 C 源文件。');
        return target;
    });
}

/** Accept only explicit standard RO/RW regions, with optional RAM vectors/functions and a top-of-RAM stack. */
export function parseKeilScatter(text: string, fallback: ImportMemory): ImportMemory {
    const clean = text.replace(/;[^\n]*/g, '').replace(/\/\*[\s\S]*?\*\//g, '').trim();
    const load = /^\w+\s+(0x[\da-f]+|\d+)\s+(0x[\da-f]+|\d+)\s*\{([\s\S]*)\}$/i.exec(clean);
    if (!load) throw new Error('Scatter 需要单个显式地址和大小的加载区。');
    const regions: { name: string; base: number; size: number; uninit: boolean; body: string }[] = [];
    const pattern = /(\w+)\s+(0x[\da-f]+|\d+)\s+(UNINIT\s+)?(0x[\da-f]+|\d+)\s*\{([^{}]*)\}/gi;
    const body = load[3].replace(pattern, (_all, name, address, uninit, size, content) => {
        regions.push({ name, base: Number(address), size: Number(size), uninit: !!uninit, body: content.trim() }); return '';
    });
    if (body.trim()) throw new Error('Scatter 包含未适配的表达式、断言或多重加载区。');
    const ro = regions.find(region => /\.ANY\s*\(\s*\+RO\s*\)/i.test(region.body));
    const rw = regions.find(region => /\.ANY\s*\(\s*\+RW\s+\+ZI\s*\)/i.test(region.body));
    const stack = regions.find(region => /\(STACK\)/i.test(region.body));
    const vectors = regions.find(region => /\(\.ram_vectors\)/.test(region.body));
    if (!ro || !rw || regions.length !== 2 + Number(!!stack) + Number(!!vectors) || ro.uninit || rw.uninit) throw new Error('Scatter 的执行区放置规则尚未适配。');
    const roExtra = ro.body.replace(/[\w.*]+\s*\(\s*RESET\s*,\s*\+First\s*\)/gi, '').replace(/\*\s*\(\s*InRoot\$\$Sections\s*\)/g, '').replace(/\.ANY\s*\(\s*\+RO\s*\)/gi, '').trim();
    const rwExtra = rw.body.replace(/\.ANY\s*\(\s*\+RW\s+\+ZI\s*\)/gi, '').replace(/\*\s*\(\s*\.RamFunc\*?\s*\)/g, '').trim();
    if (roExtra || rwExtra || ro.base !== Number(load[1]) || ro.size !== Number(load[2])) throw new Error('Scatter 有额外的段选择、执行区偏移或加载区限制，需先手动适配。');
    if (stack && (!stack.uninit || !/^[\w.*]+\s*\(STACK\)$/.test(stack.body) || stack.base !== rw.base + rw.size || stack.size !== fallback.stack)) throw new Error('Scatter 的栈位置或大小与启动文件不一致。');
    if (vectors && (!vectors.uninit || vectors.size !== 0x200 || vectors.base + vectors.size !== rw.base || !/^\*\s*\(\.ram_vectors\)$/.test(vectors.body))) throw new Error('Scatter 的 RAM 向量表配置尚未适配。');
    return { ...fallback, flashBase: ro.base, flashSize: ro.size, ramBase: vectors?.base ?? rw.base,
        ramSize: rw.size + (stack?.size ?? 0) + (vectors?.size ?? 0), ramVectors: !!vectors, ramFunctions: /\.RamFunc/.test(rw.body) };
}
