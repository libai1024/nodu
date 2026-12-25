// SPDX-License-Identifier: MIT
const {test}=require('node:test'),assert=require('node:assert/strict');
const fs=require('node:fs/promises'),os=require('node:os'),path=require('node:path'),{createHash}=require('node:crypto');
const {handleToolkits,validateToolkitManifest,checkToolkitDirectory}=require('../lib/node/nodu-toolkit-manager');
const hash=bytes=>createHash('sha256').update(bytes).digest('hex');
async function pack(root,version,text='executable'){
 await fs.mkdir(path.join(root,'cmake/bin'),{recursive:true});await fs.writeFile(path.join(root,'cmake/bin/cmake'),text,{mode:0o755});
 const manifest={schema:1,id:'nodu-stm32-toolkit',version,platform:process.platform,hostArch:process.arch,files:[{path:'cmake/bin/cmake',size:Buffer.byteLength(text),sha256:hash(text)}]};
 const bytes=JSON.stringify(manifest,null,2)+'\n';await fs.writeFile(path.join(root,'toolkit.json'),bytes);return{manifest,id:hash(bytes),root};
}
async function fixture(t){
 const root=await fs.mkdtemp(path.join(os.tmpdir(),'nodu-toolkit-'));const previous=process.env.NODU_DACIR_HOME;process.env.NODU_DACIR_HOME=path.join(root,'cache');
 t.after(async()=>{if(previous===undefined)delete process.env.NODU_DACIR_HOME;else process.env.NODU_DACIR_HOME=previous;await fs.rm(root,{recursive:true,force:true});});
 const project=path.join(root,'project');await fs.mkdir(project);await fs.writeFile(path.join(project,'nodu.lock.json'),'old-lock');
 const builtin=await pack(path.join(root,'builtin'),'1.0');const source=await pack(path.join(root,'source'),'2.0','new executable');
 const calls=[],host={project:{path:project},toolkit:builtin.root,builtinToolkit:builtin.root,resources:'',dataDir:root,emit(){},request:async(method,args)=>{
  calls.push(method);if(method==='editorProtection')return{ready:true};if(method==='toolkitMaintenance')return{token:'exclusive'};return{};
 }};
 return{root,project,builtin,source,host,calls,call:(action,args={})=>handleToolkits('toolkits.'+action,args,host)};
}
test('manifest validation rejects traversal, path aliases, file-directory collisions and wrong hosts',()=>{
 const file={path:'bin/tool',size:1,sha256:'a'.repeat(64)},base={schema:1,id:'nodu-stm32-toolkit',version:'1',platform:process.platform,hostArch:process.arch,files:[file]};
 for(const name of ['../x','/tmp/x','x\\y','CON','a/b.','toolkit.json'])assert.throws(()=>validateToolkitManifest({...base,files:[{...file,path:name}]}));
 assert.throws(()=>validateToolkitManifest({...base,files:[file,{...file,path:'BIN/TOOL'}]}));
 assert.throws(()=>validateToolkitManifest({...base,files:[{...file,path:'bin'},file]}));
 assert.throws(()=>validateToolkitManifest({...base,platform:'unsupported'}));
});
test('local install verifies bytes, repairs damage and retains executable permissions',async t=>{
 const f=await fixture(t),installed=await f.call('install',{source:f.source.root});assert.equal(installed.id,f.source.id);
 assert.equal((await checkToolkitDirectory(installed.root)).damaged.length,0);
 await fs.writeFile(path.join(installed.root,'cmake/bin/cmake'),'corrupt');
 assert.deepEqual((await f.call('check',{id:installed.id})).damaged,['cmake/bin/cmake']);
 await f.call('repair',{id:installed.id,source:f.source.root});assert.equal((await f.call('check',{id:installed.id})).damaged.length,0);
 if(process.platform!=='win32')assert((await fs.stat(path.join(installed.root,'cmake/bin/cmake'))).mode&0o100);
 assert(f.calls.includes('toolkitMaintenanceRelease'));
});
test('builtin repair uses the effective cached copy and check reports stay compact',async t=>{
 const f=await fixture(t);const installed=await f.call('install',{source:f.builtin.root});
 await fs.writeFile(path.join(f.builtin.root,'cmake/bin/cmake'),'damaged installation source');
 const checked=await f.call('check',{id:'builtin'});assert.equal(checked.damagedCount,0);assert.equal(checked.fileCount,1);assert.equal(checked.manifest,undefined);
 const listed=await f.call('list');assert.equal(listed.entries.find(e=>e.id==='builtin').root,installed.root);assert.equal(listed.entries.find(e=>e.id==='builtin').sourceRoot,f.builtin.root);
});
test('selection releases editor protection before accepting the new toolkit and rollback selects builtin',async t=>{
 const f=await fixture(t);await f.call('install',{source:f.source.root});f.calls.length=0;
 const selected=await f.call('select',{id:f.source.id});assert.equal(selected.digest,f.source.id);
 assert(f.calls.indexOf('releaseEditors')<f.calls.indexOf('acceptToolkit'));
 assert.equal((await f.call('list')).selection.digest,selected.digest);
 const previous=await f.call('rollback');assert.equal(previous.digest,'builtin');assert.equal((await f.call('list')).selection.digest,'builtin');
});
test('failed acceptance restores both selection and the previous lock then reconnects the old toolkit',async t=>{
 const f=await fixture(t);await f.call('install',{source:f.source.root});const base=f.host.request;let accepts=0;
 f.host.request=async(method,args)=>{if(method==='acceptToolkit'&&++accepts===1){await fs.writeFile(path.join(f.project,'nodu.lock.json'),'partial');throw Error('startup failed');}return base(method,args);};
 await assert.rejects(f.call('select',{id:f.source.id}),/startup failed/);
 assert.equal(await fs.readFile(path.join(f.project,'nodu.lock.json'),'utf8'),'old-lock');
 await assert.rejects(fs.stat(path.join(f.project,'.nodu/toolkit-selection.json')),{code:'ENOENT'});assert.equal(accepts,2);
});
test('maintenance rejection and cancellation leave installed toolkit bytes intact',async t=>{
 const f=await fixture(t),installed=await f.call('install',{source:f.source.root});await fs.writeFile(path.join(installed.root,'cmake/bin/cmake'),'old damaged');
 const base=f.host.request;f.host.request=async(method,args)=>{if(method==='toolkitMaintenance')throw Error('in use');return base(method,args);};
 await assert.rejects(f.call('repair',{id:installed.id,source:f.source.root}),/in use/);
 assert.equal(await fs.readFile(path.join(installed.root,'cmake/bin/cmake'),'utf8'),'old damaged');
 const controller=new AbortController();controller.abort();f.host.signal=controller.signal;
 await assert.rejects(f.call('install',{source:f.source.root}));
 const entries=await fs.readdir(path.dirname(installed.root));assert(!entries.some(name=>name.startsWith('.')));
});
