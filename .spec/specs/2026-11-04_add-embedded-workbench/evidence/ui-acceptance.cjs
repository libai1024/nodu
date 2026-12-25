const fs=require('node:fs');
const fsp=fs.promises;
const path=require('node:path');
const {spawn}=require('node:child_process');
const puppeteer=require('/Users/wangwei/Model/k210-studio/desktop/node_modules/puppeteer-core');
const assert=require('node:assert/strict');
const repo='/Users/wangwei/Model/k210-studio';
const evidence=path.join(repo,'.spec/specs/2026-11-04_add-embedded-workbench/evidence');
const runtime=JSON.parse(fs.readFileSync(path.join(evidence,'ui-runtime.json')));
const results=[];
const delay=ms=>new Promise(r=>setTimeout(r,ms));
async function click(page,text){await page.waitForFunction(text=>[...document.querySelectorAll('.nodu-workbench button')].some(b=>b.textContent.trim()===text&&!b.disabled),{timeout:20000},text);const h=await page.evaluateHandle(text=>[...document.querySelectorAll('.nodu-workbench button')].find(b=>b.textContent.trim()===text),text);const el=h.asElement();assert(el,'button '+text);assert(await el.evaluate(e=>!e.disabled),'enabled '+text);await el.click();await h.dispose();}
async function field(page,label,value){const h=await page.evaluateHandle(label=>[...document.querySelectorAll('.nodu-workbench label')].find(l=>l.childNodes[0]?.textContent.trim()===label)?.querySelector('input,textarea,select'),label);const el=h.asElement();assert(el,'field '+label);const tag=await el.evaluate(e=>e.tagName);if(tag==='SELECT')await el.select(value);else{await el.click();await el.evaluate(e=>e.select());await page.keyboard.press('Backspace');await el.type(value);}await h.dispose();}
async function waitText(page,text,timeout=15000){await page.waitForFunction(text=>document.querySelector('.nodu-workbench')?.textContent.includes(text),{timeout},text);}
async function tab(page,text){await click(page,text);await delay(500);}
(async()=>{
 const run=Date.now();const profile=path.join(runtime.base,'acceptance-'+run);await fsp.mkdir(profile,{recursive:true});
 const native=spawn(path.join(repo,'desktop/native/target/release/nodu-embedded'),['--resources',path.join(repo,'desktop/scope-extension/resources/stm32'),'--toolkit',path.join(repo,'desktop/.tools/stm32/darwin'),'--data-dir',path.join(profile,'shared/native')],{stdio:['pipe','pipe','pipe']});
 const fixture=await new Promise((resolve,reject)=>{const rl=require('node:readline').createInterface({input:native.stdout});rl.on('line',line=>{const r=JSON.parse(line);if(r.id===1){r.error?reject(Error(r.error)):resolve(r.result);native.stdin.end();}});native.once('error',reject);native.stdin.write(JSON.stringify({id:1,method:'createProject',args:{parent:path.join(runtime.base,'projects'),name:'ui-'+run,board:'generic-f103c8@1',template:'empty',method:'stlink'}})+'\n');});
 runtime.project=fixture.path;
 const port=4298;
 const output=fs.createWriteStream(path.join(evidence,'ui-backend.log'));
 const server=spawn('/opt/homebrew/opt/node@24/bin/node',['scripts/launch.cjs','browser',runtime.project],{cwd:path.join(repo,'desktop'),detached:true,env:{...process.env,PATH:'/opt/homebrew/opt/node@24/bin:'+process.env.PATH,NODU_PROFILE_DIR:profile,NODU_PORT:String(port),NODU_DACIR_HOME:path.join(profile,'shared'),NODU_EMBEDDED_HOME:path.join(profile,'data')},stdio:['ignore','pipe','pipe']});server.stdout.pipe(output);server.stderr.pipe(output);
 let browser,page;
 try{
  for(let n=0;n<100;n++){try{const r=await fetch('http://127.0.0.1:'+port);if(r.ok)break;}catch{}if(n===99)throw Error('backend unavailable');await delay(300);}
  browser=await puppeteer.launch({executablePath:'/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',headless:true,userDataDir:path.join(profile,'chrome'),defaultViewport:{width:1440,height:1050}});
  page=await browser.newPage();const errors=[];page.on('pageerror',e=>errors.push(String(e)));
  await page.goto('http://127.0.0.1:'+port,{waitUntil:'domcontentloaded'});await page.waitForSelector('.theia-ApplicationShell',{timeout:60000});await delay(4000);
  await page.keyboard.press('F1');await delay(250);await page.keyboard.type('开发工作台');await delay(400);await page.keyboard.press('Enter');await page.waitForSelector('.nodu-workbench-tabs');await delay(1200);
  const trust=await page.evaluate(()=>[...document.querySelectorAll('.nodu-workbench button')].some(b=>b.textContent.includes('信任此工程')));if(trust){await click(page,'信任此工程并启用开发操作');await delay(700);}
  const tabs=await page.$$eval('.nodu-workbench-tabs button',buttons=>buttons.map(b=>b.textContent));assert.equal(tabs.length,8);results.push({check:'eight registered production panes',pass:true,tabs});
  await tab(page,'构建配置');await waitText(page,'保存配置');
  const profileName='UI验收-'+run,profileId='ui-'+run;
  await field(page,'配置名称',profileName);await field(page,'配置 ID',profileId);await field(page,'宏定义，每行一项','UI_ACCEPTANCE=1');await click(page,'保存配置');await waitText(page,profileName);results.push({check:'save build profile via RPC and editor lease',pass:true});
  await click(page,'使用');await waitText(page,'当前使用');await click(page,'批量编译验收');await waitText(page,'本批次已结束',180000);await waitText(page,'通过');results.push({check:'profile activate and actual Keil-gated GCC batch build',pass:true});
  await tab(page,'外设与接线');await waitText(page,'检查并预览');await field(page,'组件','bh1750');await click(page,'添加组件');
  const checkbox=await page.$('.nodu-workbench input[type=checkbox]');assert(checkbox);if(!await checkbox.evaluate(e=>e.checked))await checkbox.click();
  await click(page,'检查并预览');await waitText(page,'应用后');await click(page,'应用变更');await waitText(page,'接线与版本已保存');results.push({check:'peripheral review and transactional apply via actual GUI',pass:true});
  await page.$eval('.nodu-workbench',e=>e.scrollTop=0);await page.screenshot({path:path.join(evidence,'peripherals-desktop.png'),fullPage:true});
  await tab(page,'工程交付');await field(page,'交付目录',path.join(runtime.base,'ui-delivery-'+run));await click(page,'生成并验收交付包');await waitText(page,'独立编译验收通过',180000);results.push({check:'delivery independent GCC rebuild and report publication',pass:true});
  await page.screenshot({path:path.join(evidence,'delivery-desktop.png'),fullPage:true});
  await tab(page,'工具包');await waitText(page,'随程序提供');await click(page,'检查');await waitText(page,'完整性检查通过',180000);results.push({check:'toolkit integrity check via actual manager',pass:true});
  await tab(page,'OneNET / MQTT');await waitText(page,'物模型');await field(page,'或粘贴物模型',JSON.stringify({properties:[{identifier:'temperature',name:'温度',accessMode:'r',dataType:{type:'float',specs:{min:-40,max:125,step:0.1,unit:'°C'}}}]}));await click(page,'校验并导入物模型');await waitText(page,'1 个属性');results.push({check:'cloud model import without live cloud credentials',pass:true});
  await page.$eval('.nodu-workbench',e=>e.scrollTop=0);await page.screenshot({path:path.join(evidence,'cloud-desktop.png'),fullPage:true});
  await tab(page,'Keil 导入');await field(page,'Keil 工程文件',path.join(repo,'artifacts/keil-build-contract-20261102/ui/keil-compatibility-demo/MDK-ARM/Nodu.uvprojx'));await field(page,'新工程目录',path.join(runtime.base,'ui-keil-import-'+run));await click(page,'预检工程');await waitText(page,'转换报告',60000);await click(page,'编译并导入新目录');await waitText(page,'导入与 GCC 编译已通过',180000);results.push({check:'Keil target inspection and actual GCC import through GUI',pass:true});await page.screenshot({path:path.join(evidence,'keil-import-desktop.png'),fullPage:true});
  await tab(page,'运行观测');await click(page,'开始采集');await waitText(page,'请先');assert((await page.$eval('.nodu-workbench',e=>e.textContent)).includes('请先'));results.push({check:'telemetry rejects absent real serial connection',pass:true});
  await tab(page,'在线调试');await page.screenshot({path:path.join(evidence,'workbench-desktop.png'),fullPage:true});
  await page.setViewport({width:800,height:800});await delay(400);await page.screenshot({path:path.join(evidence,'workbench-small.png'),fullPage:true});
  const overflow=await page.$eval('.nodu-workbench',e=>({width:e.clientWidth,scroll:e.scrollWidth}));assert(overflow.scroll<=overflow.width+1);results.push({check:'800px window without horizontal page overflow',pass:true,overflow});
  assert.equal(errors.length,0);results.push({check:'browser runtime errors',pass:true,errors});
  fs.writeFileSync(path.join(evidence,'ui-acceptance.json'),JSON.stringify({at:new Date().toISOString(),project:runtime.project,results},null,2));console.log(JSON.stringify(results,null,2));
 }catch(error){if(page){console.log('UI FAILURE TEXT',await page.evaluate(()=>document.querySelector('.nodu-workbench')?.innerText));await page.screenshot({path:path.join(evidence,'ui-failure.png'),fullPage:true});}results.push({check:'failure',pass:false,error:String(error)});fs.writeFileSync(path.join(evidence,'ui-acceptance.json'),JSON.stringify({results},null,2));throw error;}
 finally{if(browser)await browser.close();try{process.kill(-server.pid,'SIGTERM');}catch{}await delay(1500);output.end();}
})().catch(e=>{console.error(e);process.exitCode=1;});
