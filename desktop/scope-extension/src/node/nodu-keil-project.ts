// SPDX-License-Identifier: MIT
import { createHash, randomUUID } from 'crypto';
import { execFile, spawn } from 'child_process';
import { promises as fs } from 'fs';
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from 'path';
import { DOMParser, XMLSerializer } from '@xmldom/xmldom';
import type { Document, Element } from '@xmldom/xmldom';
import { ProjectStatus } from '../common/nodu-embedded-protocol';
import { KeilLayout, readLinkerLayout, scatterFor } from './nodu-keil-layout';
import { checkCompilerArguments, sourceCompatibility, CompatibilityIssue } from './nodu-keil-compatibility';
import { KeilResult, KeilStatus, keilLibraryOf, keilLibraryRoots, supportsKeil } from '../common/nodu-keil';

const PROJECT = 'Nodu.uvprojx';
const STATE = '.nodu-keil.json';
const names = ['Nodu AC6', 'Nodu AC5'];
function deviceInfo(project: ProjectStatus) {
    const clock = project.manifest.build?.clockHz ?? project.board?.clock?.sysclk ?? (project.chip.id === 'STM32F407ZGTx' ? 168000000 : 64000000);
    return project.chip.id === 'STM32F407ZGTx'
        ? { clock, device: 'STM32F407ZG', startup: 'startup_stm32f407xx.s', cpu: 'Cortex-M4', algorithm: 'STM32F4xx_1024', svd: 'STM32F40x.svd', series: 'STM32F4xx' }
        : { clock, device: 'STM32F103C8', startup: 'startup_stm32f103xb.s', cpu: 'Cortex-M3', algorithm: 'STM32F10x_128', svd: 'STM32F103xx.svd', series: 'STM32F1xx' };
}
/** µVision Warnings drop-down: 1 = No Warnings (AC5 -W). Nodu targets already use it; quiet files pin it. */
const targetWarnings = 1, noWarnings = 1;
const stLinkDriver = 'STLink\\ST-LINKIII-KEIL_SWO.dll';
const legacyStLinkDriver = 'BIN\\' + stLinkDriver;
const fail = (code: string, message: string): never => { throw Object.assign(new Error(message), { code }); };
const sha = (data: string | Buffer) => createHash('sha256').update(data).digest('hex');
const exists = async (path: string) => fs.lstat(path).then(() => true, () => false);
const xml = (value: string) => value.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;').replace(/'/g, '&apos;');
const win = (path: string) => path.replace(/\//g, '\\');
const within = (root: string, file: string) => { const rel = relative(root, file); return rel === '' || (!isAbsolute(rel) && rel !== '..' && !rel.startsWith(`..${sep}`)); };
interface SourceOptions { defines: string[]; includes: string[]; optimize?: string; quiet?: boolean }
/** GCC -O level -> µVision drop-down index and the literal flag kept in MiscControls (AC5 also sets oTime). */
const optimization: Record<string, { ac6: [number, string]; ac5: [number, string, number] }> = {
    '0': { ac6: [1, '-O0'], ac5: [1, '-O0', 0] },
    '1': { ac6: [2, '-O1'], ac5: [2, '-O1', 0] },
    'g': { ac6: [2, '-O1'], ac5: [2, '-O1', 0] },
    '2': { ac6: [3, '-O2'], ac5: [3, '-Otime -O2', 1] },
    '3': { ac6: [4, '-O3'], ac5: [4, '-Otime -O3', 1] },
    's': { ac6: [6, '-Os'], ac5: [3, '-Ospace -O2', 0] },
    'z': { ac6: [7, '-Oz'], ac5: [4, '-Ospace -O3', 0] },
};
function gccOptimization(args: string[]): string | undefined {
    const level = args.filter(a => /^-O(?:\d*|s|z|g)$/.test(a)).at(-1)?.slice(2);
    return level === undefined ? undefined : level === '' ? '1' : /^\d+$/.test(level) ? String(Math.min(Number(level), 3)) : level;
}
type CompileEntry = { file: string; directory: string; command?: string; arguments?: string[] };
interface State { schema: 1; generated: string; assets: Record<string, string>; fingerprint: string }

/** CMake's compile database quotes paths with spaces on both Windows and Unix. No shell is executed. */
export function commandTokens(command: string): string[] {
    const tokens: string[] = []; let value = '', quote = '';
    for (let i = 0; i < command.length; i++) {
        const c = command[i];
        if ((c === '"' || c === "'") && (!quote || quote === c)) { quote = quote ? '' : c; continue; }
        if (c === '\\' && command[i + 1] === '"') { value += command[++i]; continue; }
        if (/\s/.test(c) && !quote) { if (value) { tokens.push(value); value = ''; } } else { value += c; }
    }
    if (quote) fail('keilConfiguration', '编译参数的引号不完整，无法生成 Keil 工程。');
    if (value) tokens.push(value);
    return tokens;
}

function parse(text: string): Document {
    if (/<!DOCTYPE|<!ENTITY/i.test(text)) fail('keilConflict', 'Keil 工程包含不支持的 XML 声明，未修改文件。');
    return new DOMParser({ onError: level => { if (level !== 'warning') fail('keilConflict', 'Keil 工程 XML 无效，未修改文件。'); } }).parseFromString(text, 'application/xml');
}
const children = (node: Element, tag: string): Element[] => Array.from(node.childNodes).filter((child): child is Element => child.nodeType === 1 && (child as Element).tagName === tag);
function at(node: Element, path: string): Element | undefined {
    return path.split('/').reduce<Element | undefined>((parent, tag) => parent && children(parent, tag)[0], node);
}
const canonical = (node: Element): string => JSON.stringify([node.tagName, Array.from(node.attributes).map(a => [a.name, a.value]).sort(), Array.from(node.childNodes).filter(n => n.nodeType === 1 || !!n.textContent?.trim()).map(n => n.nodeType === 1 ? canonical(n as Element) : n.textContent?.trim())]);
const targets = (doc: Document): Element[] => Array.from(doc.getElementsByTagName('Target')).filter(t => t.parentNode?.nodeName === 'Targets');

/** Repair only Nodu's former invalid default; retain all user-selected drivers and settings. */
function repairStLinkPaths(text: string): string {
    if (!text.includes(legacyStLinkDriver)) return text;
    const doc = parse(text);
    let changed = false;
    for (const tag of ['Driver', 'Flash2', 'pMon', 'tDll']) {
        for (const node of Array.from(doc.getElementsByTagName(tag))) {
            if (node.textContent === legacyStLinkDriver) { node.textContent = stLinkDriver; changed = true; }
        }
    }
    return changed ? new XMLSerializer().serializeToString(doc) : text;
}

/** Merge only fields generated by Nodu. Debug settings, custom groups and user targets survive updates. */
export function mergeProject(current: string, baseline: string, desired: string): string {
    const doc = parse(current), old = parse(baseline), next = parse(desired);
    for (const desiredTarget of targets(next)) {
        const name = at(desiredTarget, 'TargetName')?.textContent;
        const find = (d: Document) => targets(d).find(t => at(t, 'TargetName')?.textContent === name);
        const target = find(doc), before = find(old);
        if (!target || !before) fail('keilConflict', `Keil 中的 ${name} 目标已被删除或重命名；原文件已保留。`);
        const managed = ['TargetOption/TargetCommonOption/Device', 'TargetOption/TargetCommonOption/Cpu',
            'TargetOption/TargetArmAds/Cads/Optim', 'TargetOption/TargetArmAds/Cads/VariousControls/Define', 'TargetOption/TargetArmAds/Cads/VariousControls/IncludePath'];
        for (const path of managed) {
            const a = at(target!, path), b = at(before!, path), c = at(desiredTarget, path)!;
            if (!a || !b) fail('keilConflict', `Keil 的 ${path} 配置已改变；原文件已保留。`);
            if (canonical(a!) !== canonical(b!) && canonical(a!) !== canonical(c)) fail('keilConflict', 'Keil 中由 Nodu 维护的编译配置已手动修改。请先合并这些配置；Nodu 没有覆盖原工程。');
            a!.parentNode!.replaceChild(doc.importNode(c, true), a!);
        }
        for (const path of ['TargetOption/TargetArmAds/Cads/EnumInt', 'TargetOption/TargetArmAds/Cads/VariousControls/MiscControls', 'TargetOption/TargetArmAds/LDads/ScatterFile', 'TargetOption/TargetArmAds/ArmAdsMisc/OnChipMemories']) {
            const a = at(target!, path), b = at(before!, path), c = at(desiredTarget, path);
            if (a && b && c && canonical(a) === canonical(b)) a.parentNode!.replaceChild(doc.importNode(c, true), a);
        }
        const groupParent = at(target!, 'Groups');
        if (!groupParent) fail('keilConflict', 'Keil 文件分组已改变，未覆盖原工程。');
        const groupName = (g: Element) => at(g, 'GroupName')?.textContent;
        const desiredGroups = children(at(desiredTarget, 'Groups')!, 'Group'), baseGroups = children(at(before!, 'Groups')!, 'Group');
        let placed: Element | undefined;
        for (const group of desiredGroups) {
            const label = groupName(group);
            const match = children(groupParent!, 'Group').find(g => groupName(g) === label);
            const base = baseGroups.find(g => groupName(g) === label);
            if (!match && !base) {
                // A newly declared library: insert after the preceding Nodu group, before any later user group.
                const added = doc.importNode(group, true) as Element;
                groupParent!.insertBefore(added, placed ? placed.nextSibling : groupParent!.firstChild);
                placed = added;
                continue;
            }
            if (!base) fail('keilConflict', `Keil 中已有自建分组 ${label}，与 Nodu 的库分组同名。请先重命名该分组；原工程未覆盖。`);
            if (!match) fail('keilConflict', `Keil 的 ${label} 分组已改变，未覆盖原工程。`);
            // Keep per-file settings written by µVision for every unchanged source path.
            const oldPaths = children(at(base!, 'Files')!, 'File').map(f => at(f, 'FilePath')?.textContent);
            const currentFiles = children(at(match!, 'Files')!, 'File');
            if (JSON.stringify(currentFiles.map(f => at(f, 'FilePath')?.textContent).sort()) !== JSON.stringify(oldPaths.sort())) fail('keilConflict', `Keil 的 ${label} 文件列表已手动修改，请先合并；原工程未覆盖。`);
            const imported = doc.importNode(group, true) as Element;
            for (const f of children(at(imported, 'Files')!, 'File')) {
                const retained = currentFiles.find(o => at(o, 'FilePath')?.textContent === at(f, 'FilePath')?.textContent);
                if (retained) {
                    const kept = doc.importNode(retained, true) as Element;
                    const baseFile = children(at(base!, 'Files')!, 'File').find(o => at(o, 'FilePath')?.textContent === at(f, 'FilePath')?.textContent);
                    const defaults = at(f, 'FileOption');
                    if (defaults) {
                        let option = at(kept, 'FileOption');
                        if (!option) { option = doc.importNode(defaults, true) as Element; kept.appendChild(option); }
                        if (!at(option, 'CommonProperty')) option.insertBefore(doc.importNode(at(defaults, 'CommonProperty')!, true), option.firstChild);
                        if (!at(option, 'FileArmAds')) option.appendChild(doc.importNode(at(defaults, 'FileArmAds')!, true));
                        const currentCads = at(option, 'FileArmAds/Cads'), baseCads = baseFile && at(baseFile, 'FileOption/FileArmAds/Cads');
                        if (currentCads && baseCads && canonical(currentCads) === canonical(baseCads)) currentCads.parentNode!.replaceChild(doc.importNode(at(defaults, 'FileArmAds/Cads')!, true), currentCads);
                    }
                    for (const field of ['Define', 'IncludePath']) {
                        const path = `FileOption/FileArmAds/Cads/VariousControls/${field}`;
                        const a = at(kept, path), b = baseFile && at(baseFile, path), c = at(f, path);
                        if (!b && !c) continue;
                        if ((a?.textContent ?? '') !== (b?.textContent ?? '') && (a?.textContent ?? '') !== (c?.textContent ?? '')) fail('keilConflict', `Keil 中 ${at(f, 'FileName')?.textContent} 的文件级 ${field} 已修改，未覆盖。`);
                        if (c || b) {
                            let parent = kept;
                            for (const name of path.split('/').slice(0, -1)) { let next = children(parent, name)[0]; if (!next) { next = doc.createElement(name); parent.appendChild(next); } parent = next; }
                            if (a && c) parent.replaceChild(doc.importNode(c, true), a);
                            else if (a) a.textContent = '';
                            else if (c) parent.appendChild(doc.importNode(c, true));
                        }
                    }
                    const controls = at(kept, 'FileOption/FileArmAds/Cads/VariousControls');
                    if (controls) for (const tag of ['MiscControls', 'Define', 'Undefine', 'IncludePath']) {
                        const node = children(controls, tag)[0] ?? doc.createElement(tag);
                        controls.appendChild(node);
                    }
                    f.parentNode!.replaceChild(kept, f);
                }
            }
            match!.parentNode!.replaceChild(imported, match!);
            placed = imported;
        }
        // A removed library takes only the files Nodu generated for it; user additions and their group stay.
        for (const base of baseGroups) {
            const label = groupName(base);
            if (desiredGroups.some(g => groupName(g) === label)) continue;
            const match = children(groupParent!, 'Group').find(g => groupName(g) === label);
            if (!match) continue;
            const generated = new Set(children(at(base, 'Files') ?? base, 'File').map(f => at(f, 'FilePath')?.textContent));
            const files = at(match, 'Files');
            for (const file of files ? children(files, 'File') : []) if (generated.has(at(file, 'FilePath')?.textContent)) files!.removeChild(file);
            if (!files || !children(files, 'File').length) groupParent!.removeChild(match);
        }
    }
    return new XMLSerializer().serializeToString(doc);
}

const runtime = `/* Nodu: Arm C library UART retarget; independent of GNU/newlib syscalls. */
#include <stdio.h>
#include <stdint.h>
#if defined(__ARMCC_VERSION) && (__ARMCC_VERSION >= 6000000)
__asm(".global __use_no_semihosting");
#ifndef __MICROLIB
__asm(".global __ARM_use_no_argv\\n__ARM_use_no_argv:\\n");
#endif
#else
#pragma import(__use_no_semihosting)
#endif
int Board_DebugWrite(const char *data, int len);
void _ttywrch(int ch);
void _sys_exit(int status);
char *_sys_command_string(char *cmd, int len);
__attribute__((weak)) int Board_DebugWrite(const char *data, int len) { (void)data; return len; }
#ifndef __MICROLIB
#if defined(__CC_ARM) || !defined(__STRICT_ANSI__) || __FILE_INCOMPLETE
struct __FILE { int handle; };
#endif
FILE __stdout;
#endif
int fputc(int ch, FILE *stream) { char byte = (char)ch; (void)stream; Board_DebugWrite(&byte, 1); return ch; }
void _ttywrch(int ch) { (void)fputc(ch, NULL); }
void _sys_exit(int status) { (void)status; for (;;) {} }
char *_sys_command_string(char *cmd, int len) { (void)len; return cmd; }
`;

function projectXml(defines: string[], includes: string[], app: string[], libraries: [string, string[]][], hal: string[], release: boolean, layout: KeilLayout, device: ReturnType<typeof deviceInfo>, units: Map<string, SourceOptions>): string {
    const compilerOptions = (i: number, defines: string[], includes: string[], unit?: SourceOptions) => {
        const level = unit?.optimize ? optimization[unit.optimize] : undefined;
        const [optim, flags, time]: [number, string | undefined, number] = !level ? [release ? 4 : 1, undefined, 0] : i === 0 ? [...level.ac6, 0] : level.ac5;
        return `<Cads><interw>1</interw><Optim>${optim}</Optim><oTime>${time}</oTime><SplitLS>0</SplitLS><OneElfS>1</OneElfS><Strict>0</Strict><EnumInt>1</EnumInt><PlainCh>0</PlainCh><Ropi>0</Ropi><Rwpi>0</Rwpi><wLevel>${unit?.quiet ? noWarnings : targetWarnings}</wLevel><uThumb>0</uThumb><uSurpInc>0</uSurpInc><uC99>1</uC99><useXO>0</useXO><v6Lang>4</v6Lang><v6LangP>1</v6LangP><VariousControls><MiscControls>${i === 0 ? `-Wno-typedef-redefinition ${flags ?? '-Oz'} -ffunction-sections -fdata-sections${device.cpu === 'Cortex-M4' ? ' -mfpu=fpv4-sp-d16 -mfloat-abi=hard' : ''}${unit?.quiet ? ' -w' : ''}` : `--gnu ${flags ?? '-Ospace -O2'} --locale=C --split_sections${device.cpu === 'Cortex-M4' ? ' --fpu=FPv4-SP --apcs=/hardfp' : ''}`}</MiscControls><Define>${xml(defines.join(','))}</Define><Undefine></Undefine><IncludePath>${xml(includes.map(win).join(';'))}</IncludePath></VariousControls></Cads>`;
    };
    const fileOptions = (file: string, i: number): string => {
        const unit = units.get(file);
        if (!unit) return '';
        return `<FileOption><CommonProperty><UseCPPCompiler>0</UseCPPCompiler><RVCTCodeConst></RVCTCodeConst><RVCTZI></RVCTZI><RVCTOtherData></RVCTOtherData><ModuleSelection>0</ModuleSelection><IncludeInBuild>1</IncludeInBuild><AlwaysBuild>0</AlwaysBuild><GenerateAssemblyFile>0</GenerateAssemblyFile><AssembleAssemblyFile>0</AssembleAssemblyFile><PublicsOnly>0</PublicsOnly><StopOnExitCode>3</StopOnExitCode><CustomArgument></CustomArgument><IncludeLibraryModules></IncludeLibraryModules></CommonProperty><FileArmAds>${compilerOptions(i, unit.defines, unit.includes, unit)}</FileArmAds></FileOption>`;
    };
    const group = (name: string, files: string[], i: number) => `<Group><GroupName>${xml(name)}</GroupName><Files>${files.map(file => `<File><FileName>${xml(basename(file.replace(/\\/g, '/')))}</FileName><FileType>${/\.s$/i.test(file) ? 2 : 1}</FileType><FilePath>${xml(win(file))}</FilePath>${fileOptions(file, i)}</File>`).join('')}</Files></Group>`;
    const flash = stLinkDriver;
    return `<?xml version="1.0" encoding="UTF-8"?>\n<Project xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="project_projx.xsd"><SchemaVersion>2.1</SchemaVersion><Header>### uVision Project, (C) Keil Software</Header><Targets>${names.map((name, i) => `<Target><TargetName>${name}</TargetName><ToolsetNumber>0x4</ToolsetNumber><ToolsetName>ARM-ADS</ToolsetName><uAC6>${i === 0 ? 1 : 0}</uAC6><TargetOption>
<TargetCommonOption><Device>${device.device}</Device><Vendor>STMicroelectronics</Vendor><Cpu>IRAM(0x${layout.ramBase.toString(16)},0x${layout.ramSize.toString(16)}) IROM(0x${layout.flashBase.toString(16)},0x${layout.flashSize.toString(16)}) CPUTYPE("${device.cpu}") ${device.cpu === 'Cortex-M4' ? 'FPU2 ' : ''}CLOCK(${device.clock}) ELITTLE</Cpu><FlashDriverDll>UL2CM3(-S0 -C0 -P0 -FD20000000 -FC800 -FN1 -FF0${device.algorithm} -FS08000000 -FL0${device.device === 'STM32F407ZG' ? '100000' : '10000'} -FP0($$Device:${device.device}$Flash\\${device.algorithm}.FLM))</FlashDriverDll><SFDFile>$$Device:${device.device}$SVD\\${device.svd}</SFDFile><UseEnv>0</UseEnv><OutputDirectory>.\\Objects\\AC${i === 0 ? 6 : 5}\\</OutputDirectory><OutputName>firmware</OutputName><CreateExecutable>1</CreateExecutable><CreateHexFile>1</CreateHexFile><DebugInformation>1</DebugInformation><BrowseInformation>0</BrowseInformation><ListingPath>.\\Listings\\AC${i === 0 ? 6 : 5}\\</ListingPath><HexFormatSelection>1</HexFormatSelection></TargetCommonOption>
<CommonProperty><UseCPPCompiler>0</UseCPPCompiler><IncludeInBuild>1</IncludeInBuild><StopOnExitCode>3</StopOnExitCode></CommonProperty>
<DllOption><SimDllName>SARMCM3.DLL</SimDllName><SimDlgDll>DCM.DLL</SimDlgDll><SimDlgDllArguments>-pCM3</SimDlgDllArguments><TargetDllName>SARMCM3.DLL</TargetDllName><TargetDlgDll>TCM.DLL</TargetDlgDll><TargetDlgDllArguments>-pCM3</TargetDlgDllArguments></DllOption>
<DebugOption><Simulator><UseSimulator>0</UseSimulator></Simulator><Target><UseTarget>1</UseTarget><LoadApplicationAtStartup>1</LoadApplicationAtStartup><RunToMain>1</RunToMain></Target><RunDebugAfterBuild>0</RunDebugAfterBuild><TargetSelection>11</TargetSelection><TargetDlls><Driver>${flash}</Driver></TargetDlls></DebugOption>
<Utilities><Flash1><UseTargetDll>1</UseTargetDll><UseExternalTool>0</UseExternalTool><RunIndependent>0</RunIndependent><UpdateFlashBeforeDebugging>1</UpdateFlashBeforeDebugging><DriverSelection>4096</DriverSelection></Flash1><bUseTDR>1</bUseTDR><Flash2>${flash}</Flash2></Utilities>
<TargetArmAds><ArmAdsMisc><AdsCpuType>"${device.cpu}"</AdsCpuType><hadIROM>1</hadIROM><hadIRAM>1</hadIRAM><useUlib>1</useUlib><RoSelD>3</RoSelD><RwSelD>3</RwSelD><Ir1Chk>1</Ir1Chk><Im1Chk>1</Im1Chk><OnChipMemories><IRAM><Type>0</Type><StartAddress>0x${layout.ramBase.toString(16)}</StartAddress><Size>0x${layout.ramSize.toString(16)}</Size></IRAM><IROM><Type>1</Type><StartAddress>0x${layout.flashBase.toString(16)}</StartAddress><Size>0x${layout.flashSize.toString(16)}</Size></IROM><OCR_RVCT4><Type>1</Type><StartAddress>0x${layout.flashBase.toString(16)}</StartAddress><Size>0x${layout.flashSize.toString(16)}</Size></OCR_RVCT4><OCR_RVCT9><Type>0</Type><StartAddress>0x${layout.ramBase.toString(16)}</StartAddress><Size>0x${layout.ramSize.toString(16)}</Size></OCR_RVCT9></OnChipMemories><AdsLmap>1</AdsLmap><AdsLszi>1</AdsLszi></ArmAdsMisc>
${compilerOptions(i, defines, includes)}<Aads><interw>1</interw><Ropi>0</Ropi><Rwpi>0</Rwpi><thumb>1</thumb><SplitLS>0</SplitLS><SwStkChk>0</SwStkChk><NoWarn>0</NoWarn><uSurpInc>0</uSurpInc><useXO>0</useXO><VariousControls><MiscControls></MiscControls><Define></Define><Undefine></Undefine><IncludePath></IncludePath></VariousControls></Aads><LDads><umfTarg>0</umfTarg><noStLib>0</noStLib><RepFail>1</RepFail><useFile>1</useFile><ScatterFile>.\\${device.device}.sct</ScatterFile></LDads></TargetArmAds>
</TargetOption><Groups>${group('Nodu Application', app, i)}${libraries.map(([name, files]) => group(name, files, i)).join('')}${group('Nodu HAL', hal, i)}${group('Nodu Startup', [device.startup, 'retarget_arm.c'], i)}</Groups></Target>`).join('')}</Targets></Project>\n`;
}

function optionsXml(device: ReturnType<typeof deviceInfo>): string {
    const config = `-O206 -S0 -C0 -P00 -N00("ARM CoreSight SW-DP") -D00(1BA01477) -L00(0) -TO18 -TC1000000 -TP21 -TDS8007 -TDT0 -TDC1F -TIEFFFFFFFF -TIP8 -FO15 -FD20000000 -FC800 -FN1 -FF0${device.algorithm}.FLM -FS08000000 -FL0${device.device === 'STM32F407ZG' ? '100000' : '10000'} -FP0($$Device:${device.device}$Flash\\${device.algorithm}.FLM)`;
    return `<?xml version="1.0" encoding="UTF-8"?><ProjectOpt xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="project_optx.xsd"><SchemaVersion>1.0</SchemaVersion><Header>### uVision Project, (C) Keil Software</Header>${names.map(name => `<Target><TargetName>${name}</TargetName><ToolsetNumber>0x4</ToolsetNumber><ToolsetName>ARM-ADS</ToolsetName><TargetOption><DebugOpt><uSim>0</uSim><uTrg>1</uTrg><tLdApp>1</tLdApp><tGomain>1</tGomain><nTsel>11</nTsel><pMon>${stLinkDriver}</pMon></DebugOpt><TargetDriverDllRegistry><SetRegEntry><Number>0</Number><Key>ST-LINKIII-KEIL_SWO</Key><Name>${xml(config)}</Name></SetRegEntry></TargetDriverDllRegistry></TargetOption></Target>`).join('')}</ProjectOpt>`;
}

async function safeFile(path: string, root: string): Promise<void> {
    const actual = await fs.realpath(path);
    if (!within(root, actual)) fail('keilPath', '工程引用了目录外的文件，无法生成可移动的 Keil 工程。');
    if ((await fs.lstat(path)).isSymbolicLink()) fail('keilPath', 'Keil 工程生成不跟随符号链接。');
}
async function collect(dir: string, root: string, out: Map<string, Buffer>, prefix: string): Promise<void> {
    await safeFile(dir, root);
    for (const entry of await fs.readdir(dir, { withFileTypes: true })) {
        const full = join(dir, entry.name), rel = `${prefix}/${entry.name}`;
        if (entry.isSymbolicLink()) fail('keilPath', `工具包包含符号链接：${rel}`);
        if (entry.isDirectory()) await collect(full, root, out, rel);
        else if (entry.isFile()) out.set(rel, await fs.readFile(full));
    }
}
async function atomic(path: string, data: string | Buffer): Promise<void> {
    await fs.mkdir(dirname(path), { recursive: true });
    const temp = `${path}.${randomUUID()}.tmp`;
    try { await fs.writeFile(temp, data, { flag: 'wx' }); await fs.rename(temp, path); }
    finally { await fs.rm(temp, { force: true }); }
}

export async function generateKeil(project: ProjectStatus, compileFile: string, resources: string, buildReservation?: string): Promise<KeilResult> {
    if (!supportsKeil(project)) fail('keilUnsupported', '支持 Nodu 原生 STM32F103C8T6 / STM32F407ZGT6 工程。');
    if (!project.trusted) fail('untrusted', '请先信任当前工程，再生成 Keil 配置。');
    const root = await fs.realpath(project.path);
    const lockDir = join(root, '.nodu');
    await fs.mkdir(lockDir, { recursive: true }); await safeFile(lockDir, root);
    const reservation = await fs.readFile(join(lockDir, 'keil-check.lock'), 'utf8').catch(() => undefined);
    if (reservation !== undefined && reservation !== buildReservation) fail('keilBusy', '这个工程正在进行编译兼容验证，请等待当前编译结束。');
    const lock = join(lockDir, 'keil-update.lock');
    const handle = await fs.open(lock, 'wx').catch(() => fail('keilLocked', '另一个窗口正在维护 Keil 工程。若 Nodu 曾异常退出，请关闭所有窗口后删除 .nodu/keil-update.lock 再试。'));
    try { return await generateLocked(project, compileFile, resources); }
    finally { await handle.close(); await fs.rm(lock, { force: true }); }
}

async function generateLocked(project: ProjectStatus, compileFile: string, resources: string): Promise<KeilResult> {
    if (!supportsKeil(project)) fail('keilUnsupported', '支持 Nodu 原生 F103C8 / F407ZG 工程；外部 CMake 工程需先适配构建语义。');
    if (!project.trusted) fail('untrusted', '请先信任当前工程，再生成 Keil 配置。');
    const root = await fs.realpath(project.path), dest = join(root, 'MDK-ARM');
    if (await exists(dest)) await safeFile(dest, root);
    const statePath = join(dest, STATE), file = join(dest, PROJECT);
    let state: State | undefined;
    if (await exists(statePath)) {
        await safeFile(statePath, root); state = JSON.parse(await fs.readFile(statePath, 'utf8'));
        if (state?.schema !== 1 || !state.assets || typeof state.generated !== 'string') fail('keilConflict', 'Keil 自动维护记录无效，未覆盖现有工程。');
    } else if (await exists(dest) && (await fs.readdir(dest)).length) fail('keilConflict', 'MDK-ARM 已有其他工程，未覆盖。请先移动或重命名该目录。');
    const toolkit = project.toolkit.root;
    if (!toolkit) fail('toolkitBroken', 'STM32 工具包不可用。');
    const sdk = await fs.realpath(join(toolkit!, 'sdk', project.chip.sdk.dir));
    const localDrivers = join(root, 'Drivers'), device = deviceInfo(project);
    const sdkRoot = await exists(join(localDrivers, `${device.series}_HAL_Driver`)) ? root : sdk;
    await safeFile(compileFile, root);
    const entries: CompileEntry[] = JSON.parse(await fs.readFile(compileFile, 'utf8'));
    const layout = await readLinkerLayout(project, compileFile);
    const app: string[] = [], hal: string[] = [], defines = new Set<string>(), includes = new Set<string>();
    const libraryRoots = keilLibraryRoots(project.manifest), libraryFiles = new Map<string, string[]>();
    const mapPath = async (value: string, directory: string): Promise<string> => {
        const source = resolve(directory, value), full = await fs.realpath(source);
        if (within(join(sdkRoot, 'Drivers'), full)) {
            await safeFile(source, sdkRoot);
            return `Drivers/${relative(join(sdkRoot, 'Drivers'), full).replace(/\\/g, '/')}`;
        }
        await safeFile(source, root);
        return relative(dest, full).replace(/\\/g, '/');
    };
    const units = new Map<string, SourceOptions>(), diagnosticFlags = new Set<string>();
    for (const entry of entries) {
        const full = resolve(entry.directory, entry.file);
        if (basename(full).toLowerCase() === device.startup) {
            await safeFile(full, root);
            const actual = await fs.readFile(full, 'utf8');
            const original = await fs.readFile(join(sdk, 'Drivers/CMSIS/Device/ST', device.series, 'Source/Templates/gcc', device.startup), 'utf8');
            const code = (text: string) => text.replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*/g, '').replace(/\s/g, '');
            if (code(actual) !== code(original)) fail('keilStartup', `${relative(root, full)} 含自定义启动代码，必须先提供等价的 Arm 启动文件，不能直接替换成通用启动文件。`);
            continue;
        }
        if (/[/\\]Core[/\\]Src[/\\]syscalls\.c$/i.test(full)) {
            const syscalls = await fs.readFile(full, 'utf8');
            const canonical = (text: string) => text.replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*/g, '').replace(/\s/g, '');
            const original = await fs.readFile(join(resources, 'templates/common/Core/Src/syscalls.c'), 'utf8');
            if (canonical(syscalls) !== canonical(original)) fail('keilRuntime', '自定义 syscalls.c 需要移植到 Arm C 运行库，未静默丢弃。');
            continue;
        }
        if (!/\.c$/i.test(full)) fail('keilUnsupported', '这个工程包含额外汇编或非 C 源文件，需要先完成对应的 Keil 适配。');
        const mapped = await mapPath(full, entry.directory);
        const library = mapped.startsWith('Drivers/') ? undefined : keilLibraryOf(relative(root, await fs.realpath(full)).replace(/\\/g, '/'), libraryRoots);
        if (library) libraryFiles.set(library, [...libraryFiles.get(library) ?? [], mapped]);
        else (mapped.startsWith('Drivers/') ? hal : app).push(mapped);
        const args = entry.arguments || commandTokens(entry.command || '');
        checkCompilerArguments(args, mapped);
        if (args.includes('-fstack-usage')) diagnosticFlags.add('-fstack-usage (GCC .su diagnostic files are not emitted by Arm Compiler)');
        const cpu = args.find(a => a.startsWith('-mcpu=')), abi = args.find(a => a.startsWith('-mfloat-abi='));
        if (cpu && cpu !== `-mcpu=${device.cpu.toLowerCase()}` || abi && abi !== `-mfloat-abi=${device.cpu === 'Cortex-M4' ? 'hard' : 'soft'}`) fail('keilCompiler', `${mapped} 的 CPU/FPU ABI 选项与所选芯片配置不一致，未忽略这些参数。`);
        const unitDefines: string[] = [], unitIncludes: string[] = [];
        for (let i = 0; i < args.length; i++) {
            const arg = args[i];
            if (arg === '-I' || arg === '-isystem') unitIncludes.push(await mapPath(args[++i], entry.directory));
            else if (arg.startsWith('-I')) unitIncludes.push(await mapPath(arg.slice(2), entry.directory));
            else if (arg.startsWith('-isystem')) unitIncludes.push(await mapPath(arg.slice(8), entry.directory));
            else if (arg === '-D') { defines.add(args[++i]); unitDefines.push(args[i]); }
            else if (arg.startsWith('-D')) { defines.add(arg.slice(2)); unitDefines.push(arg.slice(2)); }
        }
        const names = new Set<string>();
        for (const value of unitDefines) {
            const name = value.split('=')[0];
            if (names.has(name)) fail('keilCompiler', `${mapped} 重复定义 ${name}，请先消除有先后顺序依赖的宏。`);
            names.add(name);
        }
        for (const value of unitIncludes) includes.add(value);
        units.set(mapped, { defines: unitDefines, includes: [...new Set(unitIncludes)], optimize: gccOptimization(args), quiet: args.includes('-w') });
    }
    if (!app.length || !hal.length || !defines.has(project.chip.id === 'STM32F407ZGTx' ? 'STM32F407xx' : 'STM32F103xB')) fail('keilConfiguration', '构建信息不完整，请检查 Nodu 工程的 CMake 配置。');
    if ([...defines, ...includes].some(s => /[;\r\n]/.test(s))) fail('keilConfiguration', '宏或路径包含 Keil 不支持的分隔符。');
    const all = [...units.values()], applicationUnits = app.map(path => units.get(path)!);
    const commonDefines = all[0].defines.filter(d => all.every(u => u.defines.includes(d)));
    // With libraries, Target includes are what user code is compiled with; library-private paths stay per file.
    const scope = libraryFiles.size ? applicationUnits : all, first = scope[0];
    let prefix = first.includes.length;
    for (const unit of scope) { let n = 0; while (n < prefix && unit.includes[n] === first.includes[n]) n++; prefix = n; }
    const commonIncludes = first.includes.slice(0, prefix);
    const levels = new Map<string | undefined, number>();
    for (const unit of applicationUnits) levels.set(unit.optimize, (levels.get(unit.optimize) ?? 0) + 1);
    const baseline = [...levels].reduce((best, level) => level[1] > best[1] ? level : best)[0];
    const libraryPaths = new Set([...libraryFiles.values()].flat());
    const overrides = new Map([...units].map(([path, unit]) => [path, libraryPaths.has(path)
        ? { defines: unit.defines, includes: unit.includes, optimize: unit.optimize !== baseline ? unit.optimize : undefined, quiet: unit.quiet }
        : { defines: unit.defines, includes: unit.includes }]));
    const shared = (root: string) => [...libraryFiles.keys()].filter(other => basename(other).toLowerCase() === basename(root).toLowerCase()).length > 1;
    const libraryGroups = [...libraryFiles].map(([root, files]): [string, string[]] => [`Lib ${shared(root) ? root : basename(root)}`, [...new Set(files)].sort()])
        .sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0);
    const desired = projectXml(commonDefines, commonIncludes, [...new Set(app)].sort(), libraryGroups, [...new Set(hal)].sort(), project.preset === 'release', layout, device, overrides);
    const assets = new Map<string, Buffer>();
    await collect(join(sdkRoot, 'Drivers'), sdkRoot, assets, 'Drivers');
    for (const header of ['cmsis_compiler.h', 'cmsis_armcc.h', 'cmsis_armclang.h', device.cpu === 'Cortex-M4' ? 'core_cm4.h' : 'core_cm3.h']) {
        if (!assets.has(`Drivers/CMSIS/Include/${header}`)) fail('keilSdkMissing', `SDK 缺少 Arm Compiler 必需的 ${header}；不能用 GCC 专用头文件代替。请修复或更新完整 STM32 工具包后重试。`);
    }
    const startup = (await fs.readFile(join(resources, 'keil', device.startup), 'utf8'))
        .replace(/(Stack_Size\s+EQU\s+)0x[\da-f]+/i, (_match, prefix: string) => `${prefix}0x${layout.stack.toString(16)}`)
        .replace(/(Heap_Size\s+EQU\s+)0x[\da-f]+/i, (_match, prefix: string) => `${prefix}0x${layout.heap.toString(16)}`);
    assets.set(device.startup, Buffer.from('; Nodu: stack and heap sizes translated from the project GNU linker script.\n' + startup));
    const vectorBlock = /^__Vectors\s+[\s\S]*?^__Vectors_End/m.exec(startup)?.[0] ?? '';
    const vectorBytes = [...vectorBlock.matchAll(/^\s+DCD\s+([^;\r\n]+)/gm)].reduce((bytes, m) => bytes + 4 * m[1].split(',').length, 0);
    assets.set('retarget_arm.c', Buffer.from(runtime)); assets.set(`${device.device}.sct`, Buffer.from(scatterFor(layout, device.startup, vectorBytes)));
    assets.set('compatibility.json', Buffer.from(JSON.stringify({ schema: 1, sourceSharing: true, layout, compiler: { enums: '32-bit (GCC ABI)', ac5: 'C99, UTF-8 locale C', optimization: 'size', sourceContract: 'ISO C99; standard headers; no automatic source rewriting', diagnosticDifferences: [...diagnosticFlags] } }, null, 2) + '\n'));
    assets.set('LICENSE-startup.md', await fs.readFile(join(resources, project.chip.id === 'STM32F407ZGTx' ? 'keil/LICENSE-f4.md' : 'keil/LICENSE.md')));
    assets.set('startup-sources.json', await fs.readFile(join(resources, 'keil/sources.json')));
    const issues: CompatibilityIssue[] = [];
    const checked = new Set<string>();
    const inspect = async (file: string): Promise<void> => {
        const full = await fs.realpath(file);
        if (checked.has(full) || !within(root, full) || within(dest, full)) return;
        checked.add(full);
        const text = await fs.readFile(full, 'utf8');
        issues.push(...sourceCompatibility(relative(root, full).replace(/\\/g, '/'), text));
        for (const m of text.matchAll(/^[ \t]*#[ \t]*include\s*[<"]([^>"]+)[>"]/gm)) {
            for (const dir of [dirname(full), ...[...includes].filter(p => !p.startsWith('Drivers/')).map(p => resolve(dest, p))]) {
                const next = resolve(dir, m[1]);
                if (within(root, next) && await exists(next)) { await safeFile(next, root); await inspect(next); break; }
            }
        }
    };
    for (const path of [...app, ...libraryPaths]) await inspect(resolve(dest, path));
    if (issues.length) {
        const first = issues[0];
        throw Object.assign(new Error(`${first.file}:${first.line}:${first.column}: ${first.message} ${first.fix}（共 ${issues.length} 项，未修改业务源码）`), { code: 'keilSource', detail: { diagnostics: issues } });
    }
    const hashes = Object.fromEntries([...assets].map(([name, data]) => [name, sha(data)]));
    const fingerprint = sha(JSON.stringify([desired, hashes]));
    // Preflight every destination, including ancestors, before modifying any file.
    let repair = false;
    for (const [name, data] of assets) {
        const path = join(dest, name);
        let parent = dirname(path);
        while (within(dest, parent)) { if (await exists(parent)) await safeFile(parent, root); if (parent === dest) break; parent = dirname(parent); }
        if (await exists(path)) {
            await safeFile(path, root);
            const actual = sha(await fs.readFile(path));
            if (actual !== sha(data) && actual !== state?.assets[name]) fail('keilConflict', `${name} 已在外部修改，未覆盖。请先合并修改。`);
        } else { repair = true; }
    }
    let merged = desired, repairedDriver = false, projectChanged = false;
    if (state) {
        if (!await exists(file)) fail('keilConflict', 'Keil 工程文件已被移走，自动维护已停止。');
        await safeFile(file, root);
        const current = await fs.readFile(file, 'utf8'), repaired = repairStLinkPaths(current);
        // User scatter/startup overrides survive, but must still honor the GNU memory contract.
        for (const target of targets(parse(current))) {
            if (!names.includes(at(target, 'TargetName')?.textContent ?? '')) continue;
            const scatter = at(target, 'TargetOption/TargetArmAds/LDads/ScatterFile')?.textContent;
            if (scatter && scatter.replace(/\\/g, '/').replace(/^\.\//, '') !== `${device.device}.sct`) {
                const path = resolve(dest, scatter.replace(/\\/g, '/')); await safeFile(path, root);
                const text = (await fs.readFile(path, 'utf8')).replace(/\/\*[\s\S]*?\*\/|;[^\n]*/g, '');
                const load = /^\s*\w+\s+(0x[\da-f]+)\s+(0x[\da-f]+)\s*\{/im.exec(text);
                if (!load || Number(load[1]) !== layout.flashBase || Number(load[2]) !== layout.flashSize - (layout.reserve ?? 0)) fail('keilConflict', '自定义 Keil scatter 的应用 Flash 范围与 GNU 链接脚本不一致或无法确认；请先合并，未覆盖原配置。');
                if (layout.ramFunctions && !text.includes('.RamFunc') || layout.ramVectors && !text.includes('.ram_vectors')) fail('keilConflict', '自定义 Keil scatter 缺少工程所需的 RAM 函数或向量表段，未生成不等价的配置。');
                for (const group of children(at(target, 'Groups')!, 'Group')) {
                    if (at(group, 'GroupOption/CommonProperty/IncludeInBuild')?.textContent === '0') continue;
                    for (const unit of children(at(group, 'Files')!, 'File')) {
                        if (at(unit, 'FileOption/CommonProperty/IncludeInBuild')?.textContent === '0') continue;
                        const source = at(unit, 'FilePath')?.textContent ?? '';
                        if (!/\.s$/i.test(source)) continue;
                        const path = resolve(dest, source.replace(/\\/g, '/')); await safeFile(path, root);
                        const asm = await fs.readFile(path, 'utf8');
                        for (const [name, expected] of [['Stack_Size', layout.stack], ['Heap_Size', layout.heap]] as const) {
                            const value = new RegExp(`^${name}\\s+EQU\\s+(0x[\\da-f]+|[0-9]+)`, 'im').exec(asm)?.[1];
                            if (value && Number(value) !== expected) fail('keilConflict', `自定义启动文件 ${source} 的 ${name} 与 GNU 链接脚本不一致，请先合并。`);
                        }
                    }
                }
            }
        }
        repairedDriver = repaired !== current;
        merged = mergeProject(repaired, state.generated, desired);
        projectChanged = canonical(parse(current).documentElement!) !== canonical(parse(merged).documentElement!);
    }
    const options = join(dest, 'Nodu.uvoptx');
    if (await exists(options)) await safeFile(options, root);
    const previousOptions = await exists(options) ? await fs.readFile(options, 'utf8') : undefined;
    const nextOptions = previousOptions === undefined ? optionsXml(device) : repairStLinkPaths(previousOptions);
    const changed = !state || state.fingerprint !== fingerprint || repair || repairedDriver || projectChanged || previousOptions !== nextOptions;
    if (!changed) return { path: file, changed: false, created: false };
    for (const [name, data] of assets) {
        if (!await exists(join(dest, name)) || sha(await fs.readFile(join(dest, name))) !== hashes[name]) await atomic(join(dest, name), data);
    }
    if (previousOptions !== nextOptions) await atomic(options, nextOptions);
    await atomic(file, merged);
    await atomic(statePath, JSON.stringify({ schema: 1, generated: desired, assets: hashes, fingerprint } satisfies State, null, 2));
    await atomic(join(dest, 'README-Nodu.md'), '# Keil 工程\n\n打开 Nodu.uvprojx。Nodu AC6 使用 Arm Compiler 6；Nodu AC5 兼容 Arm Compiler 5。安装与芯片匹配的 STM32F1xx/F4xx DFP，并使用已授权的编译器。工程源码与 Nodu 共用，HAL/CMSIS 随此目录携带，无需下载。\n\n仅将编译器专用启动及运行库文件放在 MDK-ARM 中。ST-LINK/SWD 下载配置为初始预设，硬件烧写需使用正确接线的开发板。\n\nnodu.json 声明的第三方库各自位于 Lib <库名> 分组，库的宏、头文件路径、关闭警告和优化等级按实际 CMake 编译命令写在对应文件上。\n\nNodu 更新自己的文件分组、宏、包含路径和芯片配置；保留 Keil 调试设置和自建分组。若这些托管配置被手动改动，更新会停止并保留原文件。\n');
    return { path: file, changed, created: !state };
}

let installation: Promise<string | undefined> | undefined;
export function findKeil(): Promise<string | undefined> {
    if (process.platform !== 'win32') return Promise.resolve(undefined);
    return installation ??= (async () => {
        for (const key of ['HKLM\\SOFTWARE\\WOW6432Node\\Keil\\Products\\MDK', 'HKLM\\SOFTWARE\\Keil\\Products\\MDK']) {
            const output = await new Promise<string>(resolve => execFile('reg.exe', ['query', key, '/v', 'Path'], { windowsHide: true, timeout: 5000 }, (error, stdout) => resolve(error ? '' : stdout)));
            const path = output.match(/\bPath\s+REG_(?:EXPAND_)?SZ\s+(.+)/i)?.[1]?.trim();
            if (path) {
                const exe = join(path, '..', 'UV4', 'UV4.exe');
                if (await exists(exe)) return exe;
            }
        }
        return undefined;
    })();
}
export async function keilStatus(project: ProjectStatus): Promise<KeilStatus> {
    const supported = supportsKeil(project), file = join(await fs.realpath(project.path), 'MDK-ARM', PROJECT);
    return { supported, generated: await exists(file), autoSync: project.manifest.keil?.autoSync === true,
        canOpen: !!await findKeil(), projectFile: file, reason: supported ? undefined : '支持 Nodu 原生 STM32F103C8T6 / STM32F407ZGT6 工程。' };
}
export async function openKeil(project: ProjectStatus): Promise<{ path: string }> {
    if (!supportsKeil(project)) fail('keilUnsupported', '支持 Nodu 原生 STM32F103C8T6 / STM32F407ZGT6 工程。');
    if (!project.trusted) fail('untrusted', '请先信任工程再打开 Keil。');
    const executable = await findKeil();
    if (!executable) fail('keilUnavailable', '这台电脑没有可用的 Keil 5。仍可生成工程并在 Windows 上打开。');
    // The Rust sidecar canonicalizes Windows roots with a \\?\ prefix. µVision expects a normal drive path.
    const root = await fs.realpath(project.path), path = join(root, 'MDK-ARM', PROJECT); await safeFile(path, root);
    await new Promise<void>((resolve, reject) => { const child = spawn(executable!, [path], { detached: true, stdio: 'ignore', windowsHide: false }); child.once('error', reject); child.once('spawn', () => { child.unref(); resolve(); }); });
    return { path };
}
