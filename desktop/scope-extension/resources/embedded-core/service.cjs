// SPDX-License-Identifier: MIT
// Thin native coordinator launcher shim (`nodu-embedded --coordinator`).
const fs = require('node:fs');
const path = require('node:path');
const { spawn } = require('node:child_process');

const rawConfig = process.argv[2] || '';

function isNativeCoordinatorBinary(candidate) {
    if (!candidate || typeof candidate !== 'string') return false;
    let fd;
    try {
        const stat = fs.statSync(candidate);
        if (!stat.isFile() || stat.size <= 4) return false;
        fd = fs.openSync(candidate, 'r');
        const header = Buffer.alloc(4);
        const bytesRead = fs.readSync(fd, header, 0, 4, 0);
        if (bytesRead < 4) return false;
        if (header[0] === 0x23 && header[1] === 0x21) return false;
        return true;
    } catch {
        return false;
    } finally {
        if (fd !== undefined) {
            try { fs.closeSync(fd); } catch {}
        }
    }
}

function resolveCoordinatorBinary() {
    const exe = process.platform === 'win32' ? 'nodu-embedded.exe' : 'nodu-embedded';
    const platArch = `${process.platform}-${process.arch}`;

    const explicit = process.env.NODU_COORDINATOR_BIN;
    if (explicit !== undefined && explicit !== '') {
        const resolvedExplicit = path.resolve(explicit);
        if (!isNativeCoordinatorBinary(resolvedExplicit)) {
            process.stderr.write(
                `nodu-coordinator: NODU_COORDINATOR_BIN does not point to a valid native binary: ${resolvedExplicit}\n` +
                'Unset NODU_COORDINATOR_BIN or point it to a compiled nodu-embedded native executable (not a #! script).\n',
            );
            process.exit(1);
        }
        return resolvedExplicit;
    }

    const rawCandidates = [
        path.resolve(__dirname, '..', 'bin', platArch, exe),
        path.resolve(__dirname, '../../../native/target/release', exe),
        path.resolve(__dirname, '../../../native/target/debug', exe),
        path.resolve(process.cwd(), 'scope-extension/resources/bin', platArch, exe),
        path.resolve(process.cwd(), 'resources', 'bin', platArch, exe),
        path.resolve(process.cwd(), 'native/target/release', exe),
        path.resolve(process.cwd(), '../native/target/release', exe),
        path.resolve(process.cwd(), 'desktop/scope-extension/resources/bin', platArch, exe),
        path.resolve(process.cwd(), 'desktop/native/target/release', exe),
        process.env.NODU_EMBEDDED_BIN ? path.resolve(process.env.NODU_EMBEDDED_BIN) : '',
        path.resolve(process.cwd(), 'native/target/debug', exe),
        path.resolve(process.cwd(), '../native/target/debug', exe),
        path.resolve(process.cwd(), 'desktop/native/target/debug', exe),
    ];

    const tried = [];
    for (const candidate of rawCandidates) {
        if (!candidate || tried.includes(candidate)) continue;
        tried.push(candidate);
        if (isNativeCoordinatorBinary(candidate)) {
            return candidate;
        }
    }

    process.stderr.write(
        `nodu-coordinator native binary (${exe}) not found.\n` +
        'Attempted candidate paths:\n' +
        tried.map(p => `  - ${p}`).join('\n') +
        '\nBuild `cargo build -p nodu-embedded` in `desktop/native` or set `NODU_COORDINATOR_BIN` to the compiled native binary.\n',
    );
    process.exit(1);
}

const coordBin = resolveCoordinatorBinary();
const child = spawn(coordBin, ['--coordinator', '--core-root', __dirname, '--config', rawConfig], {
    stdio: 'inherit',
    windowsHide: true,
    env: process.env,
});
for (const sig of ['SIGTERM', 'SIGINT']) {
    process.on(sig, () => { try { child.kill(sig); } catch {} });
}
child.on('error', error => {
    process.stderr.write(`nodu-coordinator launch failed: ${error.message}\n`);
    process.exit(1);
});
child.on('exit', (code, signal) => {
    process.exit(code ?? (signal === 'SIGTERM' || signal === 'SIGINT' ? 0 : 1));
});
