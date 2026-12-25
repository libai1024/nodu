// Windows-only software acceptance. All writes stay under this validation directory.
const fs = require('node:fs/promises');
const path = require('node:path');
const crypto = require('node:crypto');
const { verifyKeilCompilation } = require('./scope-extension/lib/node/nodu-keil-build');
const { handleKeilImport } = require('./scope-extension/lib/node/nodu-keil-import');
const { NoduWorkbench } = require('./scope-extension/lib/node/nodu-workbench');
const root = __dirname;
const suffix = process.env.NODU_ACCEPTANCE_RUN ? '-' + process.env.NODU_ACCEPTANCE_RUN : '';
const outputs = 'outputs' + suffix;
const toolkit = process.env.NODU_TEST_TOOLKIT;
const resources = path.join(root, 'scope-extension/resources/stm32');
const source = path.join(root, 'fixtures/keil-f103');
const file = path.join(source, 'MDK-ARM/Nodu.uvprojx');
async function digest(file) { return crypto.createHash('sha256').update(await fs.readFile(file)).digest('hex'); }
(async () => {
  const report = { platform: process.platform, node: process.version, startedAt: new Date().toISOString(), toolkit, checks: [] };
  if (process.platform !== 'win32' || !toolkit) throw new Error('Requires Windows with NODU_TEST_TOOLKIT');
  const before = await digest(file);
  const host = { project: { path: source, trusted: true, manifest: { build: { external: true } }, toolkit: { root: toolkit }, chip: JSON.parse(await fs.readFile(path.join(resources, 'chips/STM32F103C8Tx.json'))) }, resources, toolkit, dataDir: path.join(root, 'private'), emit() {}, async request(method) { if (method === 'cancel') return {}; throw new Error('Unexpected native request ' + method); } };
  const workbench = new NoduWorkbench();
  try {
    const keil = await verifyKeilCompilation(file, new AbortController().signal, text => console.log(text));
    if (keil.compilation !== 'passed' || keil.targets.length !== 2) throw new Error('Both AC5 and AC6 must compile');
    report.checks.push({ name: 'Keil AC5/AC6 original project compilation', ...keil });
    await fs.mkdir(path.join(root, outputs), { recursive: true });
    for (const target of ['Nodu AC6', 'Nodu AC5']) {
      const inspected = await workbench.handle('keilImport.inspect', { file, target }, host);
      if (!inspected.ready) throw new Error('Preflight blocked ' + JSON.stringify(inspected.selected.issues));
      const imported = await workbench.handle('keilImport.import', { file, target, fingerprint: inspected.fingerprint, destination: path.join(root, outputs, target.replace(' ', '-')), operationId: target.replace(' ', '-') }, host);
      report.checks.push({ name: target + ' -> GCC through workbench', destination: imported.destination, build: imported.build });
      // The original Keil project is also buildable inside the portable source copy.
      const copied = await verifyKeilCompilation(path.join(imported.destination, 'Sources/MDK-ARM/Nodu.uvprojx'), new AbortController().signal, text => console.log(text));
      report.checks.push({ name: target + ' imported source copy AC5/AC6', ...copied });
    }
    if (before !== await digest(file)) throw new Error('Original fixture project changed');
    report.checks.push({ name: 'source project integrity', passed: true, sha256: before });
    const cloud = await workbench.handle('cloud.status', {}, host);
    if (cloud.mqtt.status !== 'disconnected') throw new Error('Cloud must not connect automatically');
    report.checks.push({ name: 'normal workbench Cloud status', passed: true });
    const inspected = await workbench.handle('keilImport.inspect', { file }, host);
    const pending = workbench.handle('keilImport.import', { file, fingerprint: inspected.fingerprint, destination: path.join(root, outputs, 'cancelled'), operationId: 'cancel-normal-entry' }, host);
    const cancelled = pending.then(() => { throw new Error('Expected cancellation'); }, error => { if (error.code !== 'cancelled') throw error; });
    await new Promise(done => setTimeout(done, 5));
    await workbench.handle('workbench.cancel', {}, host);
    await cancelled;
    if (await fs.access(path.join(root, outputs, 'cancelled')).then(() => true, () => false)) throw new Error('Cancelled import published a directory');
    report.checks.push({ name: 'normal workbench global cancellation', passed: true });
    report.passed = true;
  } catch (error) { report.passed = false; report.error = { message: error.message, code: error.code, detail: error.detail }; process.exitCode = 1; }
  finally { await workbench.dispose(); report.completedAt = new Date().toISOString(); await fs.writeFile(path.join(root, 'windows-acceptance' + suffix + '.json'), JSON.stringify(report, null, 2)); console.log(JSON.stringify(report, null, 2)); }
})().catch(error => { console.error(error); process.exitCode = 1; });
