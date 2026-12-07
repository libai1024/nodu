const fs = require('node:fs/promises');
const path = require('node:path');
const { MiProcess, miQuote } = require('./scope-extension/lib/node/nodu-debug-mi');
const { runWorkbenchTool } = require('./scope-extension/lib/node/nodu-workbench-files');
(async () => {
  const root = __dirname, toolkit = process.env.NODU_TEST_TOOLKIT, checks = [];
  const gdb = new MiProcess(path.join(toolkit, 'arm-gnu/bin/arm-none-eabi-gdb.exe'), root);
  try {
    const version = await gdb.command('-gdb-version');
    await gdb.command('-file-exec-and-symbols ' + miQuote(path.join(root, 'outputs/Nodu-AC6/ImportVerification/firmware.elf')));
    const size = await gdb.command('-data-evaluate-expression "sizeof(int)"');
    if (size.results.value !== '4') throw new Error('Wrong target type size');
    const breakpoint = await gdb.command('-break-insert main');
    if (!breakpoint.results.bkpt || !String(breakpoint.results.bkpt.addr).startsWith('0x0800')) throw new Error('ELF symbol resolution failed');
    checks.push({name:'real Windows GDB MI start/load ELF/evaluate/set local breakpoint',passed:true,result:version.class,intSize:size.results.value,breakpoint:breakpoint.results.bkpt});
  } finally { await gdb.close(); }
  const runtime = path.join(root, 'process-smoke'); await fs.mkdir(runtime,{recursive:true});
  const script = path.join(runtime,'tree.cjs'), pidFile = path.join(runtime,'child.pid');
  await fs.writeFile(script, `const {spawn}=require('child_process');const fs=require('fs');const child=spawn(process.execPath,['-e','setInterval(()=>{},1000)'],{stdio:'ignore'});fs.writeFileSync(process.argv[2],String(child.pid));setInterval(()=>{},1000);`);
  const controller = new AbortController();
  const pending = runWorkbenchTool(process.execPath,[script,pidFile],runtime,toolkit,controller.signal);
  const expected = pending.then(()=>{throw new Error('Cancellation expected');},error=>{if(error.code!=='cancelled')throw error;});
  for(let i=0;i<100;i++){if(await fs.stat(pidFile).catch(()=>false))break;await new Promise(done=>setTimeout(done,20));}
  const pid = Number(await fs.readFile(pidFile,'utf8'));controller.abort();await expected;
  let alive=true;
  for(let i=0;i<100;i++){try{process.kill(pid,0);}catch(error){if(error.code==='ESRCH'){alive=false;break;}throw error;}await new Promise(done=>setTimeout(done,20));}
  if(alive)throw new Error('Cancelled compiler child remained alive');
  checks.push({name:'Windows taskkill compiler process tree cancellation',passed:true});
  const report={passed:true,platform:process.platform,checks,completedAt:new Date().toISOString()};
  await fs.writeFile(path.join(root,'debug-process-smoke.json'),JSON.stringify(report,null,2));console.log(JSON.stringify(report,null,2));
})().catch(error=>{console.error(error);process.exitCode=1;});
