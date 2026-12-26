// SPDX-License-Identifier: MIT
// Run the Ubuntu draft script against tiny, local files. No credentials or real gh.
'use strict';
const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const { createHash } = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { test } = require('node:test');
const { parse } = require('yaml');

const workflow = parse(fs.readFileSync(path.join(__dirname, '../../.github/workflows/nodu-windows.yml'), 'utf8'));
const stage = workflow.jobs.stage;
const script = stage.steps.find(step => step.name === 'Upload to an unpublished release only').run;
const version = '1.2.3', prefix = 'Nodu-' + version + '-', commit = 'e'.repeat(40);
const full = prefix + 'win32-x64-setup', base = prefix + 'base-win32-x64-setup', pack = prefix + 'esp32-win32-x64';
const posix = { skip: process.platform === 'win32' ? 'Runs the Ubuntu release step with bash, jq and sha256sum' : false };
const fakeGitHub = `
function gh() {
  test "$1" = release || exit 90
  case "$2" in
    view) cat draft.json ;;
    upload) printf '%s\\n' "$@" > upload.txt ;;
    *) exit 91 ;;
  esac
}
`;

function exercise(delivery, mutate) {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-draft-'));
    const write = (name, contents) => fs.writeFileSync(path.join(dir, name), contents);
    const json = (name, data) => write(name, JSON.stringify(data));
    const expected = [];
    try {
        // Only the commands used by the check are in PATH. There is no fallback GitHub CLI.
        for (const command of ['cat', 'cut', 'jq', 'sha256sum', 'wc']) {
            const file = process.env.PATH.split(path.delimiter).map(parent => path.join(parent, command)).find(p => fs.existsSync(p));
            assert.ok(file, 'Missing ' + command);
            fs.symlinkSync(path.resolve(file), path.join(dir, command));
        }
        for (const [stem, ext, profile] of [[full, 'exe', 'full'], [base, 'exe', 'base'], [pack, 'zip', 'esp32']]) {
            if (profile !== 'full' && delivery === 'full') continue;
            const artifact = stem + '.' + ext, bytes = Buffer.from(artifact);
            const sha256 = createHash('sha256').update(bytes).digest('hex');
            write(artifact, bytes);
            write(stem + '.sha256', sha256 + '  ' + artifact + '\n');
            json(stem + '.manifest.json', { version, profile, artifact, size: bytes.length, sha256, targetPlatform: 'win32-x64',
                sourceCommit: commit, sourceDirty: false });
            expected.push(artifact, stem + '.sha256', stem + '.manifest.json');
            if (ext === 'exe') {
                const report = stem.replace(/-setup$/, '-space.json');
                json(report, { version, profile, commit });
                expected.push(report);
            }
        }
        for (const chip of ['arduino', 'stm32']) {
            const name = prefix + 'win32-x64-' + chip + '-sources.zip';
            write(name, chip);
            expected.push(name);
        }
        expected.push(prefix + 'win32-x64-sources.sha256');
        json('draft.json', { isDraft: true, targetCommitish: commit });
        write('Nodu-unrelated.zip', 'not a release file');
        mutate?.(write, (name, change) => json(name, { ...JSON.parse(fs.readFileSync(path.join(dir, name))), ...change }), dir);
        const proc = spawnSync('/bin/bash', ['--noprofile', '--norc', '-c', fakeGitHub + script], { cwd: dir, encoding: 'utf8',
            env: { PATH: dir, HOME: dir, VERSION: version, DELIVERY: delivery, GITHUB_REPOSITORY: 'test/fixture', GITHUB_SHA: commit } });
        assert.ifError(proc.error);
        const requested = path.join(dir, 'upload.txt');
        if (mutate) {
            assert.notEqual(proc.status, 0);
            assert.equal(fs.existsSync(requested), false);
        } else {
            assert.equal(proc.status, 0, proc.stdout + proc.stderr);
            const args = fs.readFileSync(requested, 'utf8').trim().split('\n');
            assert.deepEqual(args.slice(0, 4), ['release', 'upload', 'v' + version, '-R']);
            assert.equal(args[4], 'test/fixture');
            assert.deepEqual(args.slice(5).sort(), expected.sort());
        }
    } finally { fs.rmSync(dir, { recursive: true, force: true }); }
}

test('Windows uses pinned first-party actions and keeps verification separate from delivery', () => {
    const steps = workflow.jobs.windows.steps;
    const uses = [...steps, ...stage.steps].filter(step => step.uses);
    for (const step of uses) {
        assert.match(step.uses, /^actions\/(?:checkout|setup-node|upload-artifact|download-artifact)@[a-f0-9]{40}$/);
    }
    const uploads = steps.filter(step => step.uses?.startsWith('actions/upload-artifact@'));
    assert.equal(new Set(uploads.map(step => step.uses)).size, 1);
    const reports = uploads.find(step => step.with.name === 'windows-verification');
    assert.equal(reports.with['retention-days'], 7);
    assert.ok(reports.with.path.trim().split('\n').every(file => file.endsWith('.json')));
    const delivery = uploads.find(step => step.with.name === 'nodu-windows-x64');
    const download = stage.steps.find(step => step.uses?.startsWith('actions/download-artifact@'));
    assert.equal(delivery.if, stage.if);
    assert.deepEqual(download.with, { name: delivery.with.name });
    assert.deepEqual(stage.permissions, { contents: 'write' });
    assert.equal(steps.find(step => step.uses?.startsWith('actions/checkout@')).with['persist-credentials'], false);
});

test('the Windows draft step is restricted to explicit main releases', () => {
    assert.equal(workflow.permissions.contents, 'read');
    assert.equal(stage.if, "github.ref == 'refs/heads/main' && (inputs.delivery == 'full' || inputs.delivery == 'full-and-base')");
});
for (const mode of ['full', 'full-and-base']) {
    test('the draft receives only the agreed files for ' + mode, posix, () => exercise(mode));
    for (const chip of ['arduino', 'stm32']) {
        test(mode + ' rejects an empty ' + chip + ' source archive', posix, () =>
            exercise(mode, write => write(prefix + 'win32-x64-' + chip + '-sources.zip', '')));
    }
}
for (const [reason, change] of Object.entries({
    'altered ZIP': write => write(pack + '.zip', 'changed'),
    'checksum naming another file': (write, _, dir) => write(pack + '.sha256', fs.readFileSync(path.join(dir, base + '.sha256'))),
    'missing source archive': (_, edit, dir) => fs.unlinkSync(path.join(dir, prefix + 'win32-x64-arduino-sources.zip')),
    'missing report': (_, edit, dir) => fs.unlinkSync(path.join(dir, prefix + 'win32-x64-space.json')),
    'inflated size': (_, edit) => edit(pack + '.manifest.json', { size: 1000 }),
    'other platform': (_, edit) => edit(pack + '.manifest.json', { targetPlatform: 'darwin-arm64' }),
    'other commit': (_, edit) => edit(pack + '.manifest.json', { sourceCommit: 'a'.repeat(40) }),
    'dirty tree': (_, edit) => edit(base + '.manifest.json', { sourceDirty: true }),
    'wrong profile': (_, edit) => edit(base + '.manifest.json', { profile: 'full' }),
    'other version': (_, edit) => edit(full + '.manifest.json', { version: '2.0.0' }),
    'unrelated report': (_, edit) => edit(prefix + 'base-win32-x64-space.json', { commit: 'a'.repeat(40) }),
    'published release': (_, edit) => edit('draft.json', { isDraft: false }),
    'unrelated draft': (_, edit) => edit('draft.json', { targetCommitish: 'main' })
})) {
    test('Windows draft rejects ' + reason, posix, () => exercise('full-and-base', change));
}
