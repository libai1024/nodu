// SPDX-License-Identifier: MIT
// Two desktop windows on one shared service: a watch session is not taken over silently,
// a second window can join it, and the native session ends with its last subscriber.
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { prepare, start } = require('./observe-harness.cjs');

const skip = prepare();

const MAIN = `#include "main.h"
volatile uint32_t g_shared = 11u;
int main(void)
{
    HAL_Init();
    SystemClock_Config();
    while (1)
    {
        g_shared++;
    }
}
void Error_Handler(void)
{
    while (1)
    {
    }
}
`;

test('watch sessions are shared between windows and close with the last one', { skip, timeout: 600_000 }, async t => {
    const h = await start(t);
    const project = (await h.createProject('shared_demo')).path;
    fs.writeFileSync(path.join(project, 'Core/Src/main.c'), MAIN);
    const built = await h.call('build', { path: project });
    assert.equal(built.ok, true, JSON.stringify(built.diagnostics));
    fs.writeFileSync(path.join(h.fakeDir, 'elf'), path.join(project, '.nodu/artifacts', built.artifact.bundleSha256, 'firmware.elf'));

    const opened = await h.call('observeOpen', { path: project, expressions: ['g_shared', 'uwTick'], intervalMs: 100 });
    const other = h.peer(t);
    await assert.rejects(other.call('observeOpen', { path: project, expressions: ['g_shared'] }), { code: 'observeBusy' });
    const joined = await other.call('observeOpen', { path: project, attach: true });
    assert.equal(joined.session, opened.session);
    assert.equal(joined.shared, true);
    assert.deepEqual(joined.expressions, ['g_shared', 'uwTick'], 'joining does not change what is sampled');
    const sample = async (events, after) => {
        const deadline = Date.now() + 10_000;
        while (!events.some(e => e.event === 'observe.data' && e.data.session === opened.session && e.data.seq > after)) {
            assert.ok(Date.now() < deadline, 'no sample');
            await new Promise(resolve => setTimeout(resolve, 20));
        }
        return Math.max(...events.filter(e => e.event === 'observe.data').map(e => e.data.seq));
    };
    const seq = await sample(other.events, 0);
    await assert.rejects(other.call('observeUpdate', { session: 'o-unknown', intervalMs: 200 }), { code: 'notSubscribed' });
    assert.equal((await other.call('observeClose', { session: opened.session })).shared, true);
    await sample(h.events, seq);
    assert.equal(h.openocdLog().at(-1) === 'EXIT', false, 'the first window still observes');
    const closed = await h.call('observeClose', { session: opened.session });
    assert.equal(closed.state, 'closed');
    await h.waitFor('closed', e => e.event === 'observe.state' && e.data.session === opened.session && e.data.state === 'closed');
    await h.waitFor('OpenOCD shut down', () => h.openocdLog().at(-1) === 'EXIT', 5000);
    assert.ok(!other.events.some(e => e.event === 'observe.state' && e.data.state === 'closed'), 'a window that left gets no further events');
});

test('in-flight observeOpen blocks debugAcquire and non-owner device cancel, and RTT is isolated per subscriber', { skip, timeout: 600_000 }, async t => {
    const h = await start(t);
    const project = (await h.createProject('shared_rtt_mutex')).path;
    await h.call('addComponent', { path: project, id: 'rtt', options: { upSize: 256 }, apply: true });
    fs.writeFileSync(path.join(project, 'Core/Src/main.c'), `#include "main.h"\n#include "nodu_rtt.h"\nvolatile uint32_t g_shared = 11u;\nint main(void) { HAL_Init(); SystemClock_Config(); nodu_rtt_init(); while (1) { char c; g_shared++; if (nodu_rtt_read(&c, 1u) == 1u) (void)nodu_rtt_write(&c, 1u); } }\nvoid Error_Handler(void) { while (1) {} }\n`);
    const built = await h.call('build', { path: project });
    assert.equal(built.ok, true, JSON.stringify(built.diagnostics));
    fs.writeFileSync(path.join(h.fakeDir, 'elf'), path.join(project, '.nodu/artifacts', built.artifact.bundleSha256, 'firmware.elf'));

    const other = h.peer(t);
    await other.server.request('editorPulse', { path: project, dirty: [], generation: 1 });

    // Hold OpenOCD startup in-flight for 450 ms so peer calls overlap with `observeOpen`.
    fs.writeFileSync(path.join(h.fakeDir, 'init-delay-ms'), '450');
    try {
        const opening = h.call('observeOpen', { path: project, expressions: ['g_shared'], intervalMs: 100 });
        await new Promise(resolve => setTimeout(resolve, 100));
        await assert.rejects(
            other.server.request('debugAcquire', { path: project }),
            error => error.code === 'deviceBusy' || error.code === 'observeBusy',
            'debugAcquire must not slip in while observeOpen is starting',
        );
        await assert.rejects(
            other.call('cancel', { queue: 'device' }),
            { code: 'notOwner' },
            'another client cannot cancel an in-flight observation request',
        );
        const opened = await opening;
        assert.equal(opened.state, 'running');
        await h.call('observeClose', { session: opened.session });
        await h.waitFor('OpenOCD shut down after observeClose', () => h.openocdLog().at(-1) === 'EXIT', 5000);
    } finally {
        fs.rmSync(path.join(h.fakeDir, 'init-delay-ms'), { force: true });
    }

    // RTT status is filtered per subscriber, and cross-channel rttOpen is refused with observeBusy.
    const rttOpened = await h.call('rttOpen', { path: project, channel: 0 });
    assert.equal(rttOpened.open, true);
    assert.equal(rttOpened.port, 'rtt:0');
    assert.equal((await h.call('rttStatus')).open, true);

    const peerStatus = await other.call('rttStatus');
    assert.equal(peerStatus.open, false, 'unsubscribed window sees closed RTT state');
    assert.equal(peerStatus.state, 'closed');
    assert.equal(peerStatus.busyElsewhere, true);
    await assert.rejects(other.call('rttWrite', { text: 'nope\n' }), { code: 'notSubscribed' });
    const noopClose = await other.call('rttClose', {});
    assert.equal(noopClose.open, false, 'unsubscribed rttClose returns closed view without affecting owner');
    assert.equal((await h.call('rttStatus')).open, true);

    // Requesting a different RTT channel from another client must not tear down channel 0.
    await assert.rejects(other.call('rttOpen', { path: project, channel: 1 }), { code: 'observeBusy' });
    assert.equal((await h.call('rttStatus')).session, rttOpened.session);

    // Requesting the same RTT channel shares the session cleanly.
    const sharedRtt = await other.call('rttOpen', { path: project, channel: 0 });
    assert.equal(sharedRtt.session, rttOpened.session);
    assert.equal(sharedRtt.shared, true);
    assert.equal((await other.call('rttStatus')).open, true);

    // Leaving from the second client returns closed to it while keeping the first client open.
    const leftRtt = await other.call('rttClose', {});
    assert.equal(leftRtt.open, false);
    assert.equal(leftRtt.shared, true);
    assert.equal((await other.call('rttStatus')).open, false);
    assert.equal((await h.call('rttStatus')).open, true);

    const finalClose = await h.call('rttClose', {});
    assert.equal(finalClose.open, false);
    await h.waitFor('OpenOCD shut down after rttClose', () => h.openocdLog().at(-1) === 'EXIT', 5000);
});

test('coordinator cleans up silently closed observe entries and never spawns halting OpenOCD alongside live observe', { skip: process.platform === 'win32', timeout: 120_000 }, async t => {
    const os = require('node:os');
    const crypto = require('node:crypto');
    const { toolkit, extension } = require('./observe-harness.cjs');
    if (!fs.existsSync(path.join(toolkit, 'toolkit.json'))) { t.skip(`no toolkit at ${toolkit}`); return; }
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'nodu-coord-race-')));
    const prevDacir = process.env.NODU_DACIR_HOME, prevEmb = process.env.NODU_EMBEDDED_HOME;
    process.env.NODU_DACIR_HOME = path.join(tmp, 'd');
    process.env.NODU_EMBEDDED_HOME = path.join(tmp, 'e');
    fs.mkdirSync(process.env.NODU_DACIR_HOME, { recursive: true });
    fs.mkdirSync(process.env.NODU_EMBEDDED_HOME, { recursive: true });
    const proj = path.join(tmp, 'p');
    fs.mkdirSync(proj, { recursive: true });
    fs.writeFileSync(path.join(proj, 'nodu.json'), JSON.stringify({ schema: 1 }));

    const tk = path.join(tmp, 'tk');
    fs.mkdirSync(path.join(tk, 'openocd/bin'), { recursive: true });
    for (const name of fs.readdirSync(toolkit)) {
        if (name !== 'openocd' && name !== 'toolkit.json') fs.symlinkSync(path.join(toolkit, name), path.join(tk, name));
    }
    for (const name of fs.readdirSync(path.join(toolkit, 'openocd'))) {
        if (name !== 'bin') fs.symlinkSync(path.join(toolkit, 'openocd', name), path.join(tk, 'openocd', name));
    }
    const fakeOcd = path.join(tk, 'openocd/bin/openocd');
    const ocdSrc = `#!/usr/bin/env node\nconst a=process.argv,g=a[a.findIndex(x=>x.startsWith('gdb_port '))]?.split(' ')[1]||3333;\nprocess.stderr.write('Listening on port '+g+' for gdb connections\\n');\nsetInterval(()=>{},1000);\nprocess.on('SIGTERM',()=>process.exit(0));\n`;
    fs.writeFileSync(fakeOcd, ocdSrc, { mode: 0o755 });
    const manifest = JSON.parse(fs.readFileSync(path.join(toolkit, 'toolkit.json'), 'utf8'));
    const entry = manifest.files.find(x => x.path === 'openocd/bin/openocd');
    entry.size = fs.statSync(fakeOcd).size;
    entry.sha256 = crypto.createHash('sha256').update(fs.readFileSync(fakeOcd)).digest('hex');
    fs.writeFileSync(path.join(tk, 'toolkit.json'), JSON.stringify(manifest));

    // Fake sidecar: `observeClose` returns `{state: 'closed'}` WITHOUT emitting an `observe.state` event
    // when `args.silent` or `silentClose` is active, testing stale observer map cleanup.
    const sc = path.join(tmp, 'sc');
    const scSrc = `#!/usr/bin/env node\nconst rl=require('readline').createInterface({input:process.stdin});\nlet w=null,live=false,q=Promise.resolve();\nconst s=o=>process.stdout.write(JSON.stringify(o)+'\\n');\nrl.on('line',l=>{\n  const{id,method,args={}}=JSON.parse(l);\n  if(method==='ping')return s({id,ok:true,result:{}});\n  if(method==='openProject')return setTimeout(()=>s({id,ok:true,result:{path:args.path,trusted:true,chip:{id:'STM32F103C8Tx'},currentBuild:{bundle:'aa'},buildStale:false}}),60);\n  if(method==='listProbes')return s({id,ok:true,result:[{id:'usb:1-2',serial:'F1'}]});\n  if(method==='observeClose'){w=null;live=false;return s({id,ok:true,result:{session:args.session,state:'closed'}});}\n  q=q.then(async()=>{\n    if(method==='observeOpen'){await new Promise(r=>setTimeout(r,100));w='o-1';live=true;s({id,ok:true,result:{session:'o-1',state:'running',path:args.path}});}\n    else if(method==='identify'){if(w)live=true;s({id,ok:true,result:{matches:null,readProtected:false,liveAfterIdentify:live}});}\n  });\n});\n`;
    fs.writeFileSync(sc, scSrc, { mode: 0o755 });

    const { Client } = require(path.join(extension, 'resources/embedded-core/client.cjs'));
    const mk = () => new Client({ binary: sc, resources: path.join(extension, 'resources/stm32'), fonts: path.join(extension, 'resources/fonts'), toolkit: tk, app: 'nodu', role: 'desktop' });
    const c1 = mk(), c2 = mk();
    t.after(() => {
        c1.close(); c2.close();
        if (prevDacir === undefined) delete process.env.NODU_DACIR_HOME; else process.env.NODU_DACIR_HOME = prevDacir;
        if (prevEmb === undefined) delete process.env.NODU_EMBEDDED_HOME; else process.env.NODU_EMBEDDED_HOME = prevEmb;
        fs.rmSync(tmp, { recursive: true, force: true });
    });

    await c1.request('ping', {}, 10_000);
    await c2.request('editorPulse', { path: proj, dirty: [] }, 10_000);

    // 1. Concurrent `observeOpen` + `debugAcquire` must reject `debugAcquire` instead of starting both.
    const [obs, dbgErr] = await Promise.all([
        c1.request('observeOpen', { path: proj, expressions: ['uwTick'] }, 10_000),
        new Promise(r => setTimeout(r, 15)).then(() => c2.request('debugAcquire', { path: proj }, 10_000).then(() => null, err => err)),
    ]);
    assert.equal(obs.session, 'o-1');
    assert.ok(dbgErr && (dbgErr.code === 'deviceBusy' || dbgErr.code === 'observeBusy'), `expected busy error, got ${JSON.stringify(dbgErr)}`);

    // 2. `observeClose` returning `{state: 'closed'}` without an `observe.state` event still removes the entry,
    // so a subsequent `debugAcquire` succeeds instead of permanently reporting `observeBusy`.
    const closed = await c1.request('observeClose', { session: obs.session }, 10_000);
    assert.equal(closed.state, 'closed');
    await c2.request('editorPulse', { path: proj, dirty: [], generation: 2 }, 10_000);
    const dbg = await c2.request('debugAcquire', { path: proj }, 10_000);
    assert.equal(dbg.identity.liveAfterIdentify, false);
    await c2.request('debugRelease', { sessionId: dbg.sessionId }, 10_000);
});

test('a client with an older embedded core is told to close the old app', { skip, timeout: 300_000 }, async t => {
    const h = await start(t);
    await h.call('ping');
    const old = path.join(h.root, 'old-core');
    fs.cpSync(path.join(h.ext, 'resources/embedded-core'), old, { recursive: true });
    fs.appendFileSync(path.join(old, 'profiles.json'), '\n');
    const { Client } = require(path.join(old, 'client.cjs'));
    const client = new Client({ binary: process.env.NODU_EMBEDDED_BIN, resources: path.join(h.ext, 'resources/stm32'), toolkit: process.env.NODU_STM32_TOOLKIT, app: 'nodu', role: 'desktop', autostart: false });
    t.after(() => client.close());
    await assert.rejects(client.request('ping', {}, 10_000), error => error.code === 'versionMismatch' && /请关闭仍在运行的旧版 Nodu\/DACIR 后重试/.test(error.message));
});
