// SPDX-License-Identifier: MIT
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const path = require('node:path');
const os = require('node:os');
const crypto = require('node:crypto');
const { spawn } = require('node:child_process');
const { Client } = require('../resources/embedded-core/client.cjs');

test('shared debug owns OpenOCD, excludes other clients and releases on disconnect', { skip: process.platform === 'win32', timeout: 20000 }, async t => {
    const root = await fs.mkdtemp(path.join(os.tmpdir(), 'nodu-debug-shared-'));
    const shared = path.join(root, 'shared'), project = path.join(root, 'project'), toolkit = path.join(root, 'toolkit'), resources = path.join(root, 'resources');
    const previous = process.env.NODU_DACIR_HOME;
    process.env.NODU_DACIR_HOME = shared;
    let first, second, coordinator;
    t.after(async () => {
        first?.close(); second?.close();
        await new Promise(resolve => setTimeout(resolve, 250));
        coordinator?.kill();
        if (previous === undefined) delete process.env.NODU_DACIR_HOME; else process.env.NODU_DACIR_HOME = previous;
        await fs.rm(root, { recursive: true, force: true });
    });
    await Promise.all([fs.mkdir(project, { recursive: true }), fs.mkdir(resources, { recursive: true }), fs.mkdir(path.join(toolkit, 'openocd/bin'), { recursive: true })]);
    const native = path.join(root, 'fake-native');
    await fs.writeFile(native, `#!/usr/bin/env node
const r=require('readline');
r.createInterface({input:process.stdin}).on('line',line=>{
 const {id,method,args}=JSON.parse(line);let result={ok:true};
 if(method==='openProject')result={trusted:true,chip:{id:'STM32F103C8Tx'},currentBuild:{bundle:'${'a'.repeat(64)}'},buildStale:false};
 if(method==='listProbes')result=[{id:'TESTSTLINK',serial:'TESTSTLINK'}];
 if(method==='identify')result={matches:null,readProtected:false,uid:'test-uid'};
 process.stdout.write(JSON.stringify({id,result})+'\\n');
});
`, { mode: 0o755 });
    const openocd = path.join(toolkit, 'openocd/bin/openocd');
    const source = `#!/usr/bin/env node
const net=require('net'),args=process.argv.slice(2);const get=n=>Number(args.find(x=>x.startsWith(n+' ')).split(' ')[1]);
const servers=[];const gdb=net.createServer();servers.push(gdb);gdb.listen(get('gdb_port'),'127.0.0.1',()=>process.stderr.write('Listening on port '+get('gdb_port')+' for gdb connections\\n'));
const tcl=net.createServer(socket=>socket.on('data',data=>{socket.write('ok\\x1a');if(data.toString().includes('shutdown')){socket.end();for(const s of servers)s.close();}}));servers.push(tcl);tcl.listen(get('tcl_port'),'127.0.0.1');
`;
    await fs.writeFile(openocd, source, { mode: 0o755 });
    await fs.writeFile(path.join(toolkit, 'toolkit.json'), JSON.stringify({ version: 'test', files: [{ path: 'openocd/bin/openocd', size: Buffer.byteLength(source), sha256: crypto.createHash('sha256').update(source).digest('hex') }] }));
    const config = { binary: native, toolkit, resources, app: 'nodu', role: 'desktop', autostart: false };
    coordinator = spawn(process.execPath, [path.resolve(__dirname, '../resources/embedded-core/service.cjs'), Buffer.from(JSON.stringify(config)).toString('base64')], { stdio: 'ignore', env: process.env });
    first = new Client(config); second = new Client(config);
    await first.request('editorPulse', { path: project, generation: 1, dirty: [] });
    const lease = await first.request('debugAcquire', { path: project });
    assert(lease.sessionId); assert(lease.port > 0);
    assert.equal(lease.identity.uid, 'test-uid');
    await assert.rejects(second.request('debugAcquire', { path: project }), { code: 'deviceBusy' });
    await assert.rejects(second.request('identify', { path: project, method: 'stlink' }), { code: 'debugBusy' });
    await assert.rejects(second.request('build', { path: project }), { code: 'debugBusy' });
    await assert.rejects(second.request('reserveEditors', { path: project, leaseId: 'edit', expiresAt: Date.now() + 8000 }), { code: 'editorBusy' });
    await assert.rejects(second.request('debugRelease', { sessionId: lease.sessionId }), { code: 'debugSession' });
    assert.equal((await first.request('debugHeartbeat', { sessionId: lease.sessionId })).active, true);
    assert.equal((await first.request('debugRelease', { sessionId: lease.sessionId })).released, true);
    await first.request('editorPulse', { path: project, generation: 2, dirty: [] });
    const again = await first.request('debugAcquire', { path: project });
    first.close();
    await new Promise(resolve => setTimeout(resolve, 400));
    assert.equal((await second.request('identify', { path: project, method: 'stlink' })).uid, 'test-uid');
    await assert.rejects(second.request('debugHeartbeat', { sessionId: again.sessionId }), { code: 'debugSession' });
    await second.request('reserveEditors', { path: project, leaseId: 'edit', expiresAt: Date.now() + 8000 });
    await assert.rejects(second.request('identify', { path: project, method: 'stlink' }), { code: 'editorBusy' });
    await assert.rejects(second.request('configure', { path: project }), { code: 'editorBusy' });
    await second.request('releaseEditors', { path: project, leaseId: 'edit' });
    assert.equal((await second.request('identify', { path: project, method: 'stlink' })).uid, 'test-uid');
});
