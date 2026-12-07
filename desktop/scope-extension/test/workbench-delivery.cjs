// SPDX-License-Identifier: MIT
const {test}=require('node:test'),assert=require('node:assert/strict');
const fs=require('node:fs/promises'),os=require('node:os'),path=require('node:path'),{spawn}=require('node:child_process'),{createInterface}=require('node:readline'),{createHash}=require('node:crypto');
const {createDelivery,absoluteBuildReferences}=require('../lib/node/nodu-delivery');
const {handlePeripherals}=require('../lib/node/nodu-peripherals');
const {newPeripheral}=require('../lib/common/nodu-peripheral');
const {handleBuildProfiles}=require('../lib/node/nodu-build-profiles');
const {handleKeilImport}=require('../lib/node/nodu-keil-import');
const {generateKeil}=require('../lib/node/nodu-keil-project');
const {runWorkbenchTool}=require('../lib/node/nodu-workbench-files');
test('absolute configuration references include foreign roots and Windows paths without treating URLs as paths',()=>{
 for(const text of ['set(ROOT "/other-machine/sdk")','{"sdk":"C:\\\\SDK\\\\include"}','<IncludePath>D:/Project/inc</IncludePath>','-I/vendor/inc'])assert.equal(absoluteBuildReferences(text),true,text);
 for(const text of ['include("${CMAKE_SOURCE_DIR}/cmake/nodu.cmake")','{"repository":"https://github.com/ST/repo.git"}','set(INCLUDE "Drivers/CMSIS/Include")'])assert.equal(absoluteBuildReferences(text),false,text);
});
test('delivery rejects an existing destination and destinations inside the source before export',async t=>{
 const root=await fs.mkdtemp(path.join(os.tmpdir(),'nodu-delivery-path-'));t.after(()=>fs.rm(root,{recursive:true,force:true}));
 const host={project:{path:root},request:async()=>assert.fail('export must not be reached')};
 await assert.rejects(createDelivery({destination:path.join(root,'inside')},host),{code:'deliveryPath'});
 await assert.rejects(createDelivery({destination:root},host),{code:'deliveryExists'});
});
test('cancelled export removes its unpublished staging directory',async t=>{
 const root=await fs.mkdtemp(path.join(os.tmpdir(),'nodu-delivery-cancel-'));t.after(()=>fs.rm(root,{recursive:true,force:true}));
 const source=path.join(root,'source');await fs.mkdir(source);const controller=new AbortController();
 const host={project:{path:source},signal:controller.signal,emit(){},request:async(method,args)=>{
  if(method==='editorProtection')return{ready:true};
  if(method==='exportProject'){await fs.mkdir(args.destination);await fs.writeFile(path.join(args.destination,'copied.c'),'code');controller.abort();}
  return{};
 }};
 await assert.rejects(createDelivery({destination:path.join(root,'deliver')},host),{code:'cancelled'});
 assert.deepEqual(await fs.readdir(root),['source']);
});
const toolkit=process.env.NODU_WORKBENCH_TOOLKIT;
test('standalone F103/F407 deliveries rebuild active profiles and wiring at both staging and final destinations',{skip:!toolkit,timeout:120000},async t=>{
 const root=await fs.mkdtemp(path.join(os.tmpdir(),'nodu-delivery-gcc-')),resources=path.resolve(__dirname,'../resources');
 const child=spawn(path.resolve(__dirname,'../../native/target/release/nodu-embedded'),['--resources',path.join(resources,'stm32'),'--toolkit',toolkit,'--data-dir',path.join(root,'data')]);
 const pending=new Map();let next=0,stderr='';child.stderr.on('data',bytes=>stderr+=bytes);
 const reader=createInterface({input:child.stdout});reader.on('line',line=>{const message=JSON.parse(line),task=pending.get(message.id);if(!task)return;pending.delete(message.id);clearTimeout(task.timer);message.error?task.reject(Error(message.error+' '+JSON.stringify(message.detail))):task.resolve(message.result);});
 child.on('error',error=>{for(const task of pending.values())task.reject(error);});
 child.on('exit',code=>{for(const task of pending.values())task.reject(Error('native exit '+code+' '+stderr));});
 const request=(method,args)=>{if(method==='editorProtection')return Promise.resolve({ready:true});if(['reserveEditors','assertEditorLease','releaseEditors'].includes(method))return Promise.resolve({});return new Promise((resolve,reject)=>{const id=++next,timer=setTimeout(()=>reject(Error('timeout '+method)),90000);pending.set(id,{resolve,reject,timer});child.stdin.write(JSON.stringify({id,method,args})+'\n');});};
 t.after(async()=>{child.kill();reader.close();for(const task of pending.values())clearTimeout(task.timer);await fs.rm(root,{recursive:true,force:true});});
 for (const board of ['chip-f103c8@1','chip-f407zg@1']) {
 const project=await request('createProject',{parent:root,name:board.split('@')[0],board,template:'uart-hello',method:'stlink'});
 const host={project,toolkit,resources,dataDir:path.join(root,'workbench'),request,emit(){}};
 const configuredBefore=await request('configure',{path:project.path,force:true});
 await generateKeil(project,configuredBefore.compileCommands,path.join(resources,'stm32'));
 const originalKeil=await fs.readFile(path.join(project.path,'MDK-ARM/Nodu.uvprojx'),'utf8');
 assert(!originalKeil.includes('nodu_peripherals.c'));
 const wiring={schema:1,components:[newPeripheral('dht11',1)],reservations:[]};
 const proposed=await handlePeripherals('peripherals.preview',{wiring},host);assert.deepEqual(proposed.errors,[]);await handlePeripherals('peripherals.apply',{wiring,token:proposed.token},host);
 await handleBuildProfiles('profiles.save',{revision:0,profile:{id:'delivery',name:'交付',type:'Release',optimization:'s',defines:['DELIVERY_BUILD=1'],includes:[],sources:[],exclude:[],printfFloat:false}},host);
 await handleBuildProfiles('profiles.activate',{revision:1,id:'delivery'},host);
 const destination=path.join(root,'delivered-'+project.chip.id);const result=await createDelivery({destination},host);
 assert.equal(result.report.compilation,'passed');assert.equal(result.report.preset,'release');assert.equal(result.report.wiring.components,1);
 assert.equal(result.report.keil.compatibility,'passed');assert.equal(result.report.keil.supported,true);
 assert(['passed','unavailable'].includes(result.report.keil.compilation));
 const deliveredKeil=await fs.readFile(path.join(destination,'MDK-ARM/Nodu.uvprojx'),'utf8');
 assert.match(deliveredKeil,/nodu_peripherals\.c/);assert.match(deliveredKeil,/nodu_peripheral_config\.c/);
 assert.equal(await fs.readFile(path.join(project.path,'MDK-ARM/Nodu.uvprojx'),'utf8'),originalKeil);
 assert.equal(JSON.parse(await fs.readFile(path.join(destination,'Nodu-Reports/keil-validation.json'),'utf8')).compilation,result.report.keil.compilation);
 await assert.rejects(fs.stat(path.join(destination,'.nodu')),{code:'ENOENT'});
 assert(await fs.stat(path.join(destination,'Firmware/firmware.bin')));await assert.rejects(fs.stat(path.join(destination,'build')),{code:'ENOENT'});
 const sums=await fs.readFile(path.join(destination,'SHA256SUMS.txt'),'utf8');assert.match(sums,/Nodu-Delivery\.json/);assert.match(sums,/nodu-peripherals\.json/);
 for(const line of sums.trim().split('\n')){const [expected,name]=line.split('  ');assert.equal(createHash('sha256').update(await fs.readFile(path.join(destination,name))).digest('hex'),expected,name);}
 const cmake=path.join(toolkit,'cmake/bin/cmake');const configured=await runWorkbenchTool(cmake,['--preset','release'],destination,toolkit);assert.equal(configured.code,0,configured.output);
 const built=await runWorkbenchTool(cmake,['--build','--preset','release'],destination,toolkit);assert.equal(built.code,0,built.output);
 await fs.writeFile(path.join(project.path,'App/unsupported.c'),'#include <memory.h>\nint compatibility_test(void) { return 1; }\n');
 const failed=path.join(root,'rejected-'+project.chip.id);
 await assert.rejects(createDelivery({destination:failed},host),error=>error.code==='keilSource');
 await assert.rejects(fs.stat(failed),{code:'ENOENT'});
 assert(!(await fs.readdir(root)).some(name=>name.startsWith('.rejected-'+project.chip.id+'.nodu-')));
 assert.equal(await fs.readFile(path.join(project.path,'MDK-ARM/Nodu.uvprojx'),'utf8'),originalKeil);
 }
 const source=path.join(root,'keil-source'),keilFile=path.join(source,'MDK-ARM/app.uvprojx');
 await fs.mkdir(path.dirname(keilFile),{recursive:true});await fs.mkdir(path.join(source,'Core'));
 await fs.copyFile(path.join(resources,'stm32/keil/startup_stm32f103xb.s'),path.join(source,'MDK-ARM/startup_stm32f103xb.s'));
 await fs.writeFile(path.join(source,'Core/main.c'),'volatile unsigned counter; void SystemInit(void) {} int main(void) { for (;;) { counter++; } }\n');
 await fs.writeFile(keilFile,`<Project><Targets><Target><TargetName>Imported</TargetName><uAC6>1</uAC6><TargetOption><TargetCommonOption><Device>STM32F103C8</Device><Cpu>IRAM(0x20000000,0x5000) IROM(0x08000000,0x10000)</Cpu></TargetCommonOption><TargetArmAds><Cads><Optim>1</Optim><EnumInt>1</EnumInt><PlainCh>0</PlainCh><uC99>1</uC99><VariousControls><IncludePath>..\\Core</IncludePath></VariousControls></Cads><LDads><umfTarg>1</umfTarg></LDads></TargetArmAds></TargetOption><Groups><Group><GroupName>App</GroupName><Files><File><FileName>main.c</FileName><FileType>1</FileType><FilePath>..\\Core\\main.c</FilePath></File><File><FileName>startup_stm32f103xb.s</FileName><FileType>2</FileType><FilePath>startup_stm32f103xb.s</FilePath></File></Files></Group></Groups></Target></Targets></Project>`);
 await fs.writeFile(path.join(source,'MDK-ARM/archive.uvoptx'),'<Path>C:\\old-computer\\project</Path>');
 const importHost={project:{path:source},toolkit,resources,dataDir:path.join(root,'workbench'),request,emit(){}};
 const inspection=await handleKeilImport('keilImport.inspect',{file:keilFile},importHost);assert.equal(inspection.ready,true,JSON.stringify(inspection));
 const importedPath=path.join(root,'imported');
 await handleKeilImport('keilImport.import',{file:keilFile,destination:importedPath,fingerprint:inspection.fingerprint,operationId:'delivery-integration'},importHost);
 const importedProject=await request('trustProject',{path:importedPath});
 const delivered=await createDelivery({destination:path.join(root,'imported-delivery')},{...importHost,project:importedProject});
 assert.equal(delivered.report.compilation,'passed');
 assert.equal(delivered.report.keil.supported,false);assert.equal(delivered.report.keil.compilation,'not-applicable');
 assert(delivered.report.historicalProjectFiles.includes('Sources/MDK-ARM/archive.uvoptx'));
 const historical=await fs.readFile(path.join(delivered.path,'Nodu-Reports/keil-import-report.json'),'utf8');
 assert(!historical.includes(source));assert.match(historical,/<导入来源>/);
 await assert.rejects(fs.stat(path.join(delivered.path,'keil-import-report.json')),{code:'ENOENT'});
});
