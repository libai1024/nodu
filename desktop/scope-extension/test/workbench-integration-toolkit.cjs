// SPDX-License-Identifier: MIT
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const path = require('node:path');
const os = require('node:os');
const crypto = require('node:crypto');
const { spawn } = require('node:child_process');
const { Client } = require('../resources/embedded-core/client.cjs');
const { handleToolkits } = require('../lib/node/nodu-toolkit-manager');
const sha = bytes => crypto.createHash('sha256').update(bytes).digest('hex');

async function waitUntil(check) {
    for (let index = 0; index < 100; index++) {
        if (await check()) return;
        await new Promise(resolve => setTimeout(resolve, 20));
    }
    assert.fail('Timed out waiting for fixture state');
}

async function fixture(t) {
    const root = await fs.mkdtemp(path.join(os.tmpdir(), 'nodu-toolkit-integration-'));
    const shared = path.join(root, 'shared'), resources = path.join(root, 'resources');
    const projectA = path.join(root, 'a'), projectB = path.join(root, 'b');
    const previous = process.env.NODU_DACIR_HOME;
    process.env.NODU_DACIR_HOME = shared;
    const clients = [];
    let coordinator;
    t.after(async () => {
        clients.forEach(client => client.close());
        await new Promise(resolve => setTimeout(resolve, 250));
        coordinator?.kill();
        if (previous === undefined) delete process.env.NODU_DACIR_HOME; else process.env.NODU_DACIR_HOME = previous;
        await fs.rm(root, { recursive: true, force: true });
    });
    for (const directory of [shared, resources, projectA, projectB]) await fs.mkdir(directory, { recursive: true });
    const native = path.join(root, 'native');
    await fs.writeFile(native, `#!/usr/bin/env node
const fs=require('fs'),path=require('path'),r=require('readline');
const toolkit=process.env.NODU_STM32_TOOLKIT,version=JSON.parse(fs.readFileSync(path.join(toolkit,'toolkit.json'))).version;
r.createInterface({input:process.stdin}).on('line',line=>{
 const {id,method,args}=JSON.parse(line);let result={ok:true,startupToolkit:version};
 fs.appendFileSync(${JSON.stringify(path.join(root, 'calls'))},method+'\\n');
 if(method==='openProject')result={path:args.path,trusted:true,chip:{id:'STM32F103C8Tx'},currentBuild:{bundle:'${'a'.repeat(64)}'},buildStale:false,toolkit:{root:toolkit,version},startupToolkit:version};
 if(method==='listProbes')result=[{id:'TESTSTLINK',serial:'TESTSTLINK'}];
 if(method==='listPorts')result=[{path:'/dev/nodu-fixture'}];
 if(method==='identify')result={matches:null,readProtected:false,uid:'test-uid',startupToolkit:version};
 setTimeout(()=>process.stdout.write(JSON.stringify({id,result})+'\\n'),method==='build'?500:0);
});
`, { mode: 0o755 });
    const openocd = `#!/usr/bin/env node
const net=require('net'),args=process.argv.slice(2),get=n=>Number(args.find(x=>x.startsWith(n+' ')).split(' ')[1]);
const servers=[];const gdb=net.createServer();servers.push(gdb);gdb.listen(get('gdb_port'),'127.0.0.1',()=>process.stderr.write('Listening on port '+get('gdb_port')+' for gdb connections\\n'));
const tcl=net.createServer(socket=>socket.on('data',data=>{socket.write('ok\\x1a');if(data.toString().includes('shutdown')){socket.end();for(const s of servers)s.close();}}));servers.push(tcl);tcl.listen(get('tcl_port'),'127.0.0.1');
`;
    async function toolkit(version, options = {}) {
        const files = [{ path: 'openocd/bin/openocd', size: Buffer.byteLength(openocd), sha256: sha(openocd) }];
        const manifest = { schema: 1, id: 'nodu-stm32-toolkit', version, platform: process.platform, hostArch: process.arch, files, ...options };
        const bytes = JSON.stringify(manifest), digest = sha(bytes);
        const directory = version === 'builtin' ? path.join(root, 'builtin') : path.join(shared, 'toolkits', digest);
        await fs.mkdir(path.join(directory, 'openocd/bin'), { recursive: true });
        await fs.writeFile(path.join(directory, 'openocd/bin/openocd'), openocd, { mode: 0o755 });
        await fs.writeFile(path.join(directory, 'toolkit.json'), bytes);
        return { digest, directory, manifest };
    }
    const builtin = await toolkit('builtin'), alternate = await toolkit('alternate');
    async function select(project, digest) {
        await fs.mkdir(path.join(project, '.nodu'), { recursive: true });
        await fs.writeFile(path.join(project, '.nodu/toolkit-selection.json'), JSON.stringify({ schema: 1, digest, history: [] }));
    }
    await select(projectB, alternate.digest);
    const config = { binary: native, toolkit: builtin.directory, resources, app: 'nodu', role: 'desktop', autostart: false };
    coordinator = spawn(process.execPath, [path.resolve(__dirname, '../resources/embedded-core/service.cjs'), Buffer.from(JSON.stringify(config)).toString('base64')], { stdio: 'ignore', env: process.env });
    async function client() { const value = new Client(config); clients.push(value); await value.connect(); return value; }
    const first = await client(), second = await client();
    return { root, shared, projectA, projectB, builtin, alternate, first, second, client, select, toolkit,
        calls: async () => (await fs.readFile(path.join(root, 'calls'), 'utf8').catch(() => '')).split('\n') };
}

test('shared service switches the actual native toolkit and keeps seed handshake stable', { skip: process.platform === 'win32', timeout: 15000 }, async t => {
    const f = await fixture(t);
    assert.equal((await f.first.request('openProject', { path: f.projectA })).startupToolkit, 'builtin');
    assert.equal((await f.second.request('openProject', { path: f.projectB })).startupToolkit, 'alternate');
    const late = await f.client();
    assert.equal((await late.request('openProject', { path: f.projectB })).startupToolkit, 'alternate');
    assert.equal((await f.first.request('openProject', { path: f.projectA })).startupToolkit, 'builtin');
});

test('toolkit switch excludes build, monitor, debug and editor leases', { skip: process.platform === 'win32', timeout: 15000 }, async t => {
    const f = await fixture(t);
    await f.first.request('openProject', { path: f.projectA });
    const building = f.first.request('build', { path: f.projectA });
    await waitUntil(async () => (await f.calls()).includes('build'));
    await assert.rejects(f.second.request('openProject', { path: f.projectB }), { code: 'toolkitBusy' });
    await building;
    await f.first.request('openMonitor', { port: '/dev/nodu-fixture', baud: 115200 });
    await assert.rejects(f.second.request('openProject', { path: f.projectB }), { code: 'toolkitBusy' });
    await f.first.request('closeMonitor');
    await f.first.request('reserveEditors', { path: f.projectA, leaseId: 'test-edit', expiresAt: Date.now() + 8000 });
    await assert.rejects(f.second.request('openProject', { path: f.projectB }), { code: 'toolkitBusy' });
    await f.first.request('releaseEditors', { path: f.projectA, leaseId: 'test-edit' });
    await f.first.request('editorPulse', { path: f.projectA, generation: 1, dirty: [] });
    const debug = await f.first.request('debugAcquire', { path: f.projectA });
    await assert.rejects(f.second.request('openProject', { path: f.projectB }), { code: 'toolkitBusy' });
    await f.first.request('debugRelease', { sessionId: debug.sessionId });
    assert.equal((await f.second.request('openProject', { path: f.projectB })).startupToolkit, 'alternate');
});

test('toolkit maintenance excludes requests, enforces ownership and releases on disconnect', { skip: process.platform === 'win32', timeout: 15000 }, async t => {
    const f = await fixture(t);
    await f.first.request('openProject', { path: f.projectA });
    const lease = await f.first.request('toolkitMaintenance', { digest: f.alternate.digest });
    await assert.rejects(f.second.request('openProject', { path: f.projectA }), { code: 'toolkitBusy' });
    await assert.rejects(f.second.request('toolkitMaintenanceRelease', { token: lease.token }), { code: 'toolkitAccess' });
    await f.first.request('toolkitMaintenanceRelease', { token: lease.token });
    assert.equal((await f.second.request('openProject', { path: f.projectA })).startupToolkit, 'builtin');
    await f.first.request('toolkitMaintenance', { digest: f.alternate.digest });
    f.first.close();
    await new Promise(resolve => setTimeout(resolve, 150));
    assert.equal((await f.second.request('openProject', { path: f.projectB })).startupToolkit, 'alternate');
});

test('simultaneous different-project calls never reuse a native process from the other toolkit', { skip: process.platform === 'win32', timeout: 15000 }, async t => {
    const f = await fixture(t);
    for (let attempt = 0; attempt < 6; attempt++) {
        const results = await Promise.allSettled([
            f.first.request('openProject', { path: f.projectA }),
            f.first.request('openProject', { path: f.projectB }),
        ]);
        for (const [index, result] of results.entries()) {
            if (result.status === 'fulfilled') assert.equal(result.value.startupToolkit, index ? 'alternate' : 'builtin');
            else assert.equal(result.reason.code, 'toolkitBusy');
        }
    }
});

test('unvalidated cached manifests cannot use traversal, empty files or linked executables', { skip: process.platform === 'win32', timeout: 15000 }, async t => {
    const f = await fixture(t);
    const traversal = await f.toolkit('traversal', { files: [{ path: '../outside', size: 1, sha256: sha('x') }] });
    await f.select(f.projectB, traversal.digest);
    await assert.rejects(f.second.request('openProject', { path: f.projectB }));
    const empty = await f.toolkit('empty', { files: [] });
    await f.select(f.projectB, empty.digest);
    await assert.rejects(f.second.request('openProject', { path: f.projectB }), /清单|工具包|文件/);
    const linked = await f.toolkit('linked');
    const executable = path.join(linked.directory, 'openocd/bin/openocd'), outside = path.join(f.root, 'outside-executable');
    await fs.rename(executable, outside); await fs.symlink(outside, executable);
    await f.select(f.projectB, linked.digest);
    await assert.rejects(f.second.request('openProject', { path: f.projectB }), /符号|工具包|路径/);
    assert.equal((await f.first.request('openProject', { path: f.projectA })).startupToolkit, 'builtin');
});

test('failed toolkit selection with an active serial session restores metadata through the real edit lease', { skip: process.platform === 'win32', timeout: 15000 }, async t => {
    const f = await fixture(t);
    const status = await f.first.request('openProject', { path: f.projectA });
    const originalLock = JSON.stringify({ toolkit: 'original-toolkit', schema: 1 });
    await fs.writeFile(path.join(f.projectA, 'nodu.lock.json'), originalLock);
    await f.first.request('editorPulse', { path: f.projectA, generation: 1, dirty: [] });
    await f.first.request('openMonitor', { port: '/dev/nodu-fixture', baud: 115200 });
    const host = { project: status, dataDir: f.root, resources: f.root, toolkit: f.builtin.directory, builtinToolkit: f.builtin.directory, emit() {},
        request: async (method, args) => {
            const result = await f.first.request(method, args);
            if (method === 'reserveEditors') await f.first.request('editorPulse', { path: f.projectA, generation: 1, dirty: [], leaseId: args.leaseId, ready: true });
            return result;
        } };
    await assert.rejects(handleToolkits('toolkits.select', { id: f.alternate.digest }, host), { code: 'toolkitBusy' });
    await assert.rejects(fs.stat(path.join(f.projectA, '.nodu/toolkit-selection.json')), { code: 'ENOENT' });
    assert.equal(await fs.readFile(path.join(f.projectA, 'nodu.lock.json'), 'utf8'), originalLock);
    assert.equal((await f.first.request('openProject', { path: f.projectA })).startupToolkit, 'builtin');
    assert.equal((await f.first.request('monitorStatus')).state, 'open');
    await f.first.request('closeMonitor');
    await handleToolkits('toolkits.select', { id: f.alternate.digest }, host);
    assert.equal((await f.first.request('openProject', { path: f.projectA })).startupToolkit, 'alternate');
});
