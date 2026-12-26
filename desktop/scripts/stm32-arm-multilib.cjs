// SPDX-License-Identifier: MIT
'use strict';

const { release, gcc, cortexM, omitWindows } = require('./stm32-arm-multilib.json');
const gccRoot = 'arm-gnu/lib/gcc/arm-none-eabi/' + gcc;
const newlibRoot = 'arm-gnu/arm-none-eabi/lib';
const cppRoot = 'arm-gnu/arm-none-eabi/include/c++/' + gcc + '/arm-none-eabi';

// Limit exclusions to the reviewed target directories in this exact upstream
// release. Default compiler probes, host tools, unknown files and notices stay.
const exclusions = [gccRoot, newlibRoot, cppRoot].flatMap(root => omitWindows.map(dir => root + '/' + dir + '/'));
function unusedWindowsLibrary(name) {
    return name.startsWith('arm-gnu/') && exclusions.some(prefix => name.startsWith(prefix));
}

// Called for directories as well as for files. Keep all parents of a selected
// ABI without retaining the other variants below the same CPU directory.
function skipDarwinLibrary(relative) {
    if (/^(?:libstdc\+\+|libsupc\+\+|libgfortran|libcaf_single|finclude)/.test(relative.split('/').at(-1))) return true;
    if (/^(?:arm|plugin|install-tools)(?:\/|$)/.test(relative)) return true;
    if (!relative.startsWith('thumb/')) return false;
    return !cortexM.some(dir => relative === dir || relative.startsWith(dir + '/') || dir.startsWith(relative + '/'));
}

function checkArmLibraries(manifest) {
    const windows = manifest.platform === 'win32';
    if (!windows && manifest.platform !== 'darwin') return;
    const arm = manifest.components?.armGnu;
    if (arm?.path !== 'arm-gnu' || arm.version !== release) {
        throw new Error('STM32 工具包需要已核对的 Arm GNU ' + release);
    }
    const files = new Set(manifest.files.map(f => f.path.replaceAll('\\', '/')));
    const requireFile = name => {
        if (!files.has(name)) throw new Error('STM32 目标运行库或工具缺失，请重新准备工具包（' + name + '）');
    };
    for (const tool of ['gcc', 'gdb', 'nm', 'objcopy', 'size', ...(windows ? ['g++'] : [])]) {
        requireFile('arm-gnu/bin/arm-none-eabi-' + tool + (windows ? '.exe' : ''));
    }
    // The Windows archive puts Nano and C++ runtime libraries in GCC's tree.
    // The Darwin C-only archive uses the target sysroot for Nano.
    for (const dir of [...cortexM, ...(windows ? ['thumb/nofp'] : [])]) {
        for (const file of ['libgcc.a', 'crtbegin.o', 'crtend.o']) requireFile(gccRoot + '/' + dir + '/' + file);
        for (const file of ['libc.a', 'libm.a', 'libnosys.a', 'crt0.o', 'nano.specs', 'nosys.specs']) {
            requireFile(newlibRoot + '/' + dir + '/' + file);
        }
        for (const file of ['libc_nano.a', 'libg_nano.a']) {
            requireFile((windows ? gccRoot : newlibRoot) + '/' + dir + '/' + file);
        }
        if (windows) {
            for (const file of ['libstdc++.a', 'libstdc++_nano.a', 'libsupc++.a']) requireFile(gccRoot + '/' + dir + '/' + file);
            requireFile(cppRoot + '/' + dir + '/bits/c++config.h');
        }
    }
}
module.exports = { checkArmLibraries, unusedWindowsLibrary, skipDarwinLibrary };
