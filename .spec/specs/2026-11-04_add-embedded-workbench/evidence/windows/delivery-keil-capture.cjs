// Validation-only observer. Production inputs and return values pass through unchanged.
const fs = require('node:fs/promises');
const path = require('node:path');
const assert = require('node:assert/strict');
const { createHash } = require('node:crypto');
const service = require('./scope-extension/lib/node/nodu-delivery');
const original = service.createDelivery;
const evidenceRoot = path.join(__dirname, 'delivery-keil-contract');
const records = [];
service.createDelivery = async function (args, host) {
  const result = await original(args, host);
  const keil = result.report.keil;
  if (keil.supported) {
    assert.equal(keil.compilation, 'passed', 'Windows with installed Keil must perform real compiler validation');
    assert.deepEqual(keil.targets.map(target => target.name).sort(), ['Nodu AC5', 'Nodu AC6']);
  }
  const label = result.report.chip + (keil.supported ? '-native' : '-imported');
  const destination = path.join(evidenceRoot, label);
  await fs.mkdir(destination, { recursive: true });
  for (const relative of ['Nodu-Delivery.json','SHA256SUMS.txt','nodu-peripherals.json','MDK-ARM/Nodu.uvprojx','Nodu-Reports','README-Nodu-export.md','交付说明.md']) {
    const source = path.join(result.path, relative);
    if (!await fs.stat(source).catch(() => false)) continue;
    await fs.mkdir(path.dirname(path.join(destination, relative)), { recursive: true });
    await fs.cp(source,path.join(destination,relative),{recursive:true});
  }
  const files = [];
  for (const target of keil.targets) {
    assert(!path.isAbsolute(target.log));
    assert(!target.log.includes('..'));
    const text = await fs.readFile(path.join(result.path,target.log),'utf8');
    for (const forbidden of [host.project.path,host.project.path.replaceAll('\\','/'),host.toolkit,host.toolkit.replaceAll('\\','/')]) assert(!text.includes(forbidden),'Compiler log contains source or toolkit root');
    assert(!/\.delivered-[^\s\\/]+\.nodu-[a-f0-9-]+/i.test(text),'Compiler log contains unpublished staging directory');
    files.push({path:target.log,sha256:createHash('sha256').update(text).digest('hex'),warnings:target.warnings});
  }
  records.push({chip:result.report.chip,gcc:result.report.compilation,keil,portableCompilerLogs:true,logs:files});
  await fs.writeFile(path.join(evidenceRoot,'summary.json'),JSON.stringify({platform:process.platform,checks:records},null,2));
  return result;
};
