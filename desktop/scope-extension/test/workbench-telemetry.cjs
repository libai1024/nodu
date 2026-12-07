// SPDX-License-Identifier: MIT
const {test}=require('node:test'),assert=require('node:assert/strict');
const fs=require('node:fs/promises'),os=require('node:os'),path=require('node:path');
const {TelemetryRecorder,parseTelemetry}=require('../lib/node/nodu-telemetry');
const bundle='a'.repeat(64);
function fixture(){let now=0;const recorder=new TelemetryRecorder(()=>now);const host={project:{path:'/project',currentBuild:{bundle},buildStale:false},request:async()=>({open:true,state:'open',port:'/dev/test',sessionId:'session-1',path:'/project'})};return{recorder,host,setTime:value=>now=value,call:(action,args={})=>recorder.handle('telemetry.'+action,args,host),send:(text,extra={})=>recorder.observe('monitor.data',{port:'/dev/test',sessionId:'session-1',data:Buffer.from(text).toString('base64'),...extra})};}
test('telemetry retains finite numeric values and excludes credentials or text',()=>{
 assert.deepEqual({...parseTelemetry('{"temp":21,"secret":"hidden","token":123,"bad":null}')},{temp:21});
 assert.deepEqual({...parseTelemetry('temp=2.5 humidity:45 status=failed')},{temp:2.5,humidity:45});
 assert.equal(parseTelemetry('token=123 secret=456'),undefined);assert.equal(parseTelemetry('temp=1e999'),undefined);
 assert.equal(parseTelemetry('product_key=123 deviceKey=456 config.password=789 pwd=123'),undefined);
});
test('capture bounds distinct field names across records',async()=>{
 const f=fixture();await f.call('start');
 for(let i=0;i<33;i++)f.send(`channel${i}=${i}\n`);
 const report=await f.call('status');assert.equal(report.active,false);assert.equal(report.series.length,32);assert.match(report.error,/32/);
 assert.equal(report.firmwareVerification,'unverified');
});
test('capture requires an open identified session and current build',async()=>{
 const f=fixture();f.host.request=async()=>({port:'/dev/test',open:true,state:'open'});
 await assert.rejects(f.call('start'),{code:'monitorClosed'});
 f.host.request=async()=>({port:'/dev/test',open:true,state:'open',sessionId:'s',path:'/other'});
 await assert.rejects(f.call('start'),{code:'monitorClosed'});
});
test('split data, wrong ports, oversized records and changed sessions remain isolated',async()=>{
 const f=fixture();await f.call('start');f.send('tem');f.send('p=21\n');
 assert.equal((await f.call('status')).samples[0].values.temp,21);
 f.send('temp=99\n',{port:'/dev/other'});assert.equal((await f.call('status')).samples.length,1);
 f.send('x'.repeat(9000));f.send('temp=999\n');assert.equal((await f.call('status')).samples.length,1);
 f.send('temp=22\n');assert.equal((await f.call('status')).samples.length,2);
 f.send('temp=100\n',{sessionId:'other'});const result=await f.call('status');assert.equal(result.active,false);assert.match(result.error,/会话/);assert.equal(result.samples.length,2);
});
test('missing fields time out from capture start, limits count anomalies, and stopped reports freeze time',async()=>{
 const f=fixture();await f.call('start',{limits:{temp:{min:0,max:30,timeoutMs:100},humidity:{timeoutMs:100}}});
 f.setTime(50);f.send('temp=40\n');f.setTime(120);
 let result=await f.call('status');assert.equal(result.series.find(s=>s.name==='temp').abnormal,1);assert.equal(result.series.find(s=>s.name==='humidity').timedOut,true);
 await f.call('stop');f.setTime(10000);result=await f.call('status');assert.equal(result.series.find(s=>s.name==='temp').timedOut,false);
});
test('new builds and flash start invalidate the recorded firmware association',async()=>{
 const f=fixture();await f.call('start');f.host.project.buildStale=true;assert.equal((await f.call('status')).active,false);
 f.host.project.buildStale=false;await f.call('start');f.recorder.observe('flash.started',{path:'/project'});assert.equal((await f.call('status')).active,false);
});
test('saved reports contain numerical observations and no original serial payload',async t=>{
 const root=await fs.mkdtemp(path.join(os.tmpdir(),'nodu-telemetry-'));t.after(()=>fs.rm(root,{recursive:true,force:true}));
 const f=fixture();f.host.project.path=root;f.host.request=async()=>({open:true,state:'open',port:'/dev/test',sessionId:'session-1',path:root});
 await f.call('start');f.send('temp=23 token=123 password=unreadable\n');const result=await f.call('export');
 const text=await fs.readFile(result.path,'utf8');assert(!text.includes('unreadable'));assert(!text.includes('123'));assert.equal(JSON.parse(text).samples[0].values.temp,23);
});
