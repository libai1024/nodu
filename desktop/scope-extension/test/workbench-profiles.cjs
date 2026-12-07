// SPDX-License-Identifier: MIT
const {test}=require('node:test'),assert=require('node:assert/strict');
const fs=require('node:fs/promises'),os=require('node:os'),path=require('node:path');
const {handleBuildProfiles,validateProfile,profileCmake}=require('../lib/node/nodu-build-profiles');
const {mutateProject,writeTransaction,recoverWorkbenchTransaction,runWorkbenchTool}=require('../lib/node/nodu-workbench-files');
const profile=(id='debug')=>({id,name:id,type:'Debug',optimization:'g',defines:[],includes:[],sources:[],exclude:[],printfFloat:false});
async function fixture(t){
 const root=await fs.mkdtemp(path.join(os.tmpdir(),'nodu-profiles-'));t.after(()=>fs.rm(root,{recursive:true,force:true}));
 await fs.writeFile(path.join(root,'nodu.json'),JSON.stringify({build:{preset:'debug',printfFloat:false},name:'test'}));
 await fs.writeFile(path.join(root,'CMakeLists.txt'),'project(test C)\nadd_executable(firmware main.c)\n');
 await fs.writeFile(path.join(root,'main.c'),'int main(void){return 0;}\n');
 const calls=[],host={project:{path:root},emit(){},resources:'',toolkit:'',dataDir:root,request:async(method,args)=>{
  calls.push({method,args});if(method==='editorProtection')return{ready:true};if(method==='build')return{ok:true};return{};
 }};
 return{root,host,calls,call:(action,args={})=>handleBuildProfiles('profiles.'+action,args,host)};
}
test('profile validation rejects generator expressions, repeated macro names and escaping paths',()=>{
 assert.throws(()=>validateProfile({...profile(),defines:['X=$<TARGET_FILE:evil>']}));
 assert.throws(()=>validateProfile({...profile(),defines:['X=1','X=2']}));
 assert.throws(()=>validateProfile({...profile(),includes:['../other']}));
 assert.throws(()=>validateProfile({...profile(),linkerScript:'C:\\other.ld'}));
 assert.match(profileCmake({...profile(),defines:['LABEL="hello\\\\world"']}),/hello\\\\\\\\world/);
});
test('linker overrides are rejected while legacy records remain readable and can return to project layout', async t => {
 const f = await fixture(t), legacy = { ...profile('legacy'), linkerScript: 'Linker/offset.ld' };
 await assert.rejects(f.call('save', { revision: 0, profile: legacy }), { code: 'profileLinkerUnsupported' });
 await fs.mkdir(path.join(f.root, '.nodu'));
 await fs.mkdir(path.join(f.root, 'cmake'));
 await fs.writeFile(path.join(f.root, '.nodu/build-profiles.json'), JSON.stringify({ schema: 1, revision: 4, active: 'legacy', baseBuild: { preset: 'debug', printfFloat: false }, profiles: [legacy] }));
 await fs.writeFile(path.join(f.root, 'cmake/nodu-profile.cmake'), 'old linker override');
 const listed = await f.call('list');
 assert.equal(listed.profiles[0].linkerScript, 'Linker/offset.ld');
 await assert.rejects(f.call('activate', { id: 'legacy', revision: 4 }), { code: 'profileLinkerUnsupported' });
 await assert.rejects(f.call('batch', { ids: ['legacy'] }), { code: 'profileLinkerUnsupported' });
 const stopped = await f.call('activate', { revision: 4 });
 assert.equal(stopped.active, undefined);
 assert(!/old linker/.test(await fs.readFile(path.join(f.root, 'cmake/nodu-profile.cmake'), 'utf8')));
 const saved = await f.call('save', { revision: stopped.revision, profile: { ...legacy, linkerScript: undefined } });
 assert.equal(saved.profiles[0].linkerScript, undefined);
 assert(!/target_link_options|LINK_DEPENDS/.test(profileCmake(saved.profiles[0])));
});
test('activation and deactivation preserve the original build defaults and enforce revisions',async t=>{
 const f=await fixture(t),before=JSON.parse(await fs.readFile(path.join(f.root,'nodu.json'),'utf8')).build;
 await f.call('save',{revision:0,profile:{...profile('release'),type:'Release',optimization:'s',printfFloat:true}});
 await assert.rejects(f.call('activate',{id:'release',revision:0}),{code:'profileConflict'});
 const active=await f.call('activate',{id:'release',revision:1});
 assert.equal(JSON.parse(await fs.readFile(path.join(f.root,'nodu.json'),'utf8')).build.preset,'release');
 await f.call('activate',{revision:active.revision});
 assert.deepEqual(JSON.parse(await fs.readFile(path.join(f.root,'nodu.json'),'utf8')).build,before);
 assert(f.calls.some(c=>c.method==='assertEditorLease'));
});
test('batch cancellation stops before the next profile and restores all configuration files',async t=>{
 const f=await fixture(t),controller=new AbortController();f.host.signal=controller.signal;
 await f.call('save',{revision:0,profile:profile('first')});await f.call('save',{revision:1,profile:profile('second')});
 const original=await fs.readFile(path.join(f.root,'nodu.json'),'utf8'),cmake=await fs.readFile(path.join(f.root,'CMakeLists.txt'),'utf8');
 const base=f.host.request;let builds=0;
 f.host.request=async(method,args)=>{if(method==='build'){builds++;controller.abort();throw Object.assign(Error('stop'),{code:'cancelled'});}return base(method,args);};
 const result=await f.call('batch',{ids:['first','second']});
 assert.equal(builds,1);assert.equal(result.cancelled,true);assert.equal(result.restored,true);
 assert.equal(await fs.readFile(path.join(f.root,'nodu.json'),'utf8'),original);
 assert.equal(await fs.readFile(path.join(f.root,'CMakeLists.txt'),'utf8'),cmake);
 await assert.rejects(fs.stat(path.join(f.root,'cmake/nodu-profile.cmake')),{code:'ENOENT'});
});
test('batch records failed builds and preserves concurrent user configuration changes',async t=>{
 const f=await fixture(t);await f.call('save',{revision:0,profile:profile('first')});await f.call('save',{revision:1,profile:profile('second')});
 const base=f.host.request;let builds=0;
 f.host.request=async(method,args)=>{if(method==='build'){builds++;return{ok:builds>1,diagnostics:[],output:'large log'};}return base(method,args);};
 const result=await f.call('batch',{ids:['first','second']});assert.deepEqual(result.results.map(r=>r.ok),[false,true]);assert.equal(result.restored,true);assert.equal(result.results[0].build.output,undefined);
 f.host.request=async(method,args)=>{if(method==='build'){await fs.writeFile(path.join(f.root,'nodu.json'),'user configuration');return{ok:false};}return base(method,args);};
 const conflict=await f.call('batch',{ids:['first']});assert.equal(conflict.restored,false);assert.match(conflict.restoreError,/保留/);assert.equal(await fs.readFile(path.join(f.root,'nodu.json'),'utf8'),'user configuration');
});
test('dirty editors block mutation and late lease failure rolls back committed writes',async t=>{
 const f=await fixture(t);let wrote=false;
 f.host.request=async(method)=>method==='editorProtection'?{ready:false,dirty:true}:{};
 await assert.rejects(mutateProject(f.host,async()=>{wrote=true;}),{code:'unsavedEditors'});assert(!wrote);
 let assertions=0;f.host.request=async(method)=>{if(method==='editorProtection')return{ready:true};if(method==='assertEditorLease'&&++assertions===5)throw Error('lease lost');return{};};
 const original=await fs.readFile(path.join(f.root,'nodu.json'),'utf8');
 await assert.rejects(mutateProject(f.host,()=>writeTransaction(f.root,{'nodu.json':'changed'})),/lease lost/);
 assert.equal(await fs.readFile(path.join(f.root,'nodu.json'),'utf8'),original);
});

test('configuration edits wait for a short background configure without retrying writes', async t => {
 const f = await fixture(t);
 const original = f.host.request;
 let acquisitions = 0, writes = 0;
 f.host.request = async (method, args) => {
  if (method === 'reserveEditors' && ++acquisitions < 3) throw Object.assign(Error('configure in progress'), { code: 'editorBusy' });
  return original(method, args);
 };
 await mutateProject(f.host, async () => { writes++; });
 assert.equal(acquisitions, 3);
 assert.equal(writes, 1);
});

test('cancelling while waiting for a busy editor never starts the mutation', async t => {
 const f = await fixture(t), controller = new AbortController();
 f.host.signal = controller.signal;
 f.host.request = async () => { controller.abort(); throw Object.assign(Error('busy'), { code: 'editorBusy' }); };
 await assert.rejects(mutateProject(f.host, async () => assert.fail('cancelled mutation executed')), { code: 'cancelled' });
});
test('persistent transaction recovery preserves bytes and refuses to overwrite later user edits',async t=>{
 const f=await fixture(t);await fs.mkdir(path.join(f.root,'.nodu'));
 const before=Buffer.from([0xff,0x00,0x01]),file=path.join(f.root,'saved.bin');await fs.writeFile(file,'after');
 const journal=path.join(f.root,'.nodu/workbench-transaction.json');
 await fs.writeFile(journal,JSON.stringify({schema:1,records:[{name:'saved.bin',before:before.toString('base64'),after:'after'}]}));
 await recoverWorkbenchTransaction(f.root);assert.deepEqual(await fs.readFile(file),before);
 await fs.writeFile(file,'user');await fs.writeFile(journal,JSON.stringify({schema:1,records:[{name:'saved.bin',before:before.toString('base64'),after:'after'}]}));
 await assert.rejects(recoverWorkbenchTransaction(f.root),{code:'transactionConflict'});assert.equal(await fs.readFile(file,'utf8'),'user');
});
test('tool cancellation kills the spawned compiler process group', {skip:process.platform==='win32'},async t=>{
 const f=await fixture(t),controller=new AbortController(),pidFile=path.join(f.root,'child.pid');
 const script=path.join(f.root,'tree.cjs');
 await fs.writeFile(script,`const{spawn}=require('node:child_process');const fs=require('node:fs');const child=spawn(process.execPath,['-e','setInterval(()=>{},1000)'],{stdio:'ignore'});fs.writeFileSync(process.argv[2],String(child.pid));setInterval(()=>{},1000);`);
 const pending=runWorkbenchTool(process.execPath,[script,pidFile],f.root,f.root,controller.signal);
 for(let i=0;i<100;i++){if(await fs.stat(pidFile).catch(()=>false))break;await new Promise(r=>setTimeout(r,10));}
 const pid=Number(await fs.readFile(pidFile,'utf8'));controller.abort();await assert.rejects(pending,{code:'cancelled'});
 for(let i=0;i<100;i++){try{process.kill(pid,0);}catch(error){if(error.code==='ESRCH')return;}await new Promise(r=>setTimeout(r,10));}
 assert.fail('compiler descendant remained alive');
});
const toolkit=process.env.NODU_WORKBENCH_TOOLKIT;
test('real ARM GCC consumes escaped macros, selected sources and exclusions through generated CMake',{skip:!toolkit,timeout:60000},async t=>{
 const f=await fixture(t);await fs.mkdir(path.join(f.root,'src'));await fs.mkdir(path.join(f.root,'inc'));
 await fs.writeFile(path.join(f.root,'main.c'),'#include "extra.h"\n#ifndef MODE\n#error MODE missing\n#endif\nconst char *label=LABEL;\nint value(void){return MODE+EXTRA;}\n');
 await fs.writeFile(path.join(f.root,'bad.c'),'#error this file must be excluded\n');
 await fs.writeFile(path.join(f.root,'src/add.c'),'int added(void){return 7;}\n');await fs.writeFile(path.join(f.root,'inc/extra.h'),'#define EXTRA 3\n');
 const selected={...profile(),defines:['MODE=2','LABEL="hello\\\\world"'],includes:['inc'],sources:['src/add.c'],exclude:['bad.c']};
 await fs.writeFile(path.join(f.root,'CMakeLists.txt'),'cmake_minimum_required(VERSION 3.24)\nset(CMAKE_SYSTEM_NAME Generic)\nset(CMAKE_TRY_COMPILE_TARGET_TYPE STATIC_LIBRARY)\nproject(check C)\nadd_library(firmware STATIC main.c bad.c)\ninclude(profile.cmake)\n');
 await fs.writeFile(path.join(f.root,'profile.cmake'),profileCmake(selected));
 const cmake=path.join(toolkit,'cmake/bin/cmake');
 const configured=await runWorkbenchTool(cmake,['-S','.', '-B','build','-G','Ninja',`-DCMAKE_C_COMPILER=${path.join(toolkit,'arm-gnu/bin/arm-none-eabi-gcc'+(process.platform==='win32'?'.exe':''))}`],f.root,toolkit);
 assert.equal(configured.code,0,configured.output);const built=await runWorkbenchTool(cmake,['--build','build','--verbose'],f.root,toolkit);
 assert.equal(built.code,0,built.output);assert.match(built.output,/add\.c/);assert(!/bad\.c\.o/.test(built.output));
 assert((await fs.readFile(path.join(f.root,'build/libfirmware.a'))).includes(Buffer.from('hello\\world\0')));
});
