const fs=require('node:fs'),path=require('node:path'),{spawn}=require('node:child_process');
const puppeteer=require('/Users/wangwei/Model/k210-studio/desktop/node_modules/puppeteer-core');
const repo='/Users/wangwei/Model/k210-studio',evidence=path.join(repo,'.spec/specs/2026-11-04_add-embedded-workbench/evidence');
const runtime=JSON.parse(fs.readFileSync(path.join(evidence,'ui-runtime.json'))),ui=JSON.parse(fs.readFileSync(path.join(evidence,'ui-acceptance.json')));
const delay=ms=>new Promise(r=>setTimeout(r,ms));
(async()=>{
 const profile=path.join(runtime.base,'electron-'+Date.now());fs.mkdirSync(profile,{recursive:true});
 const log=fs.createWriteStream(path.join(evidence,'electron-smoke.log'));
 const app=spawn('/opt/homebrew/opt/node@24/bin/node',['scripts/launch.cjs','electron',ui.project,'--remote-debugging-port=9377'],{cwd:path.join(repo,'desktop'),detached:true,env:{...process.env,PATH:'/opt/homebrew/opt/node@24/bin:'+process.env.PATH,NODU_PORT:'4299',NODU_PROFILE_DIR:profile,NODU_DACIR_HOME:path.join(profile,'shared'),NODU_EMBEDDED_HOME:path.join(profile,'data')},stdio:['ignore','pipe','pipe']});app.stdout.pipe(log);app.stderr.pipe(log);
 let browser;
 try{
  for(let n=0;n<240;n++){try{const r=await fetch('http://127.0.0.1:9377/json/version');if(r.ok)break;}catch{}if(n===239)throw Error('Electron CDP unavailable');await delay(500);}
  browser=await puppeteer.connect({browserURL:'http://127.0.0.1:9377',defaultViewport:null});
  let page;for(let n=0;n<100;n++){page=(await browser.pages()).find(p=>p.url().includes('4299'));if(page)break;await delay(300);}if(!page)throw Error('Workbench page absent');
  const errors=[];page.on('pageerror',e=>errors.push(String(e)));
  await page.waitForSelector('.theia-ApplicationShell',{timeout:60000});await delay(3000);
  await page.keyboard.press('F1');await delay(300);await page.keyboard.type('开发工作台');await delay(500);await page.keyboard.press('Enter');await page.waitForSelector('.nodu-workbench-tabs',{timeout:30000});
  await delay(800);const tabs=await page.$$eval('.nodu-workbench-tabs button',xs=>xs.map(e=>e.textContent.trim()));if(tabs.length!==8)throw Error('Expected 8 panes');
  await page.screenshot({path:path.join(evidence,'electron-workbench.png')});
  const result={passed:true,at:new Date().toISOString(),project:ui.project,tabs,errors,url:page.url()};fs.writeFileSync(path.join(evidence,'electron-smoke.json'),JSON.stringify(result,null,2));console.log(JSON.stringify(result));
 }catch(error){fs.writeFileSync(path.join(evidence,'electron-smoke.json'),JSON.stringify({passed:false,error:String(error)}));throw error;}
 finally{if(browser)await browser.disconnect();try{process.kill(-app.pid,'SIGTERM');}catch{}await delay(2000);log.end();}
})().catch(e=>{console.error(e);process.exitCode=1;});
