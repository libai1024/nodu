const fs = require('fs');
const path = require('path');
const crypto = require('crypto');
const root = '/Users/wangwei/Model/k210-studio';
const desktop = path.join(root, 'desktop');
const output = '/tmp/nodu-workbench-windows-bundle-20261105';
fs.mkdirSync(output, { recursive: true });
const copied = new Set();
const packages = new Set();
function copyFile(file) {
  if (copied.has(file)) return;
  copied.add(file);
  const relative = path.relative(desktop, file);
  if (relative.startsWith('..')) throw new Error('file outside desktop');
  const target = path.join(output, relative);
  fs.mkdirSync(path.dirname(target), { recursive: true });
  fs.copyFileSync(file, target);
  if (!file.endsWith('.js')) return;
  const text = fs.readFileSync(file, 'utf8');
  for (const match of text.matchAll(/require\(["']([^"']+)["']\)/g)) {
    if (match[1].startsWith('.')) copyFile(require.resolve(match[1], { paths: [path.dirname(file)] }));
    else if (['mqtt', '@xmldom/xmldom'].includes(match[1])) copyPackage(match[1], path.dirname(file));
  }
}
function copyPackage(name, from) {
  if (name.startsWith('@types/')) return;
  const resolver = require('module').createRequire(path.join(from, '__bundle_resolver__.cjs'));
  const folder = resolver.resolve.paths(name + '/package.json').map(base => path.join(base, name)).find(candidate => fs.existsSync(path.join(candidate, 'package.json')));
  if (!folder && require('module').builtinModules.includes(name)) return;
  if (!folder) throw new Error('package root missing ' + name);
  if (packages.has(folder)) return;
  packages.add(folder);
  const target = path.join(output, path.relative(desktop, folder));
  fs.mkdirSync(path.dirname(target), { recursive: true });
  fs.cpSync(folder, target, { recursive: true, filter: entry => !entry.endsWith(path.sep + 'node_modules') });
  const manifest = JSON.parse(fs.readFileSync(path.join(folder, 'package.json')));
  for (const dependency of Object.keys(manifest.dependencies || {})) copyPackage(dependency, folder);
}
copyFile(path.join(desktop, 'scope-extension/lib/node/nodu-workbench.js'));
copyFile(path.join(desktop, 'scope-extension/lib/node/nodu-keil-build.js'));
copyPackage('mqtt-packet', desktop);
for (const name of ['workbench-cloud.cjs', 'workbench-keil-import.cjs', 'workbench-profiles.cjs', 'workbench-delivery.cjs', 'workbench-toolkits.cjs', 'workbench-telemetry.cjs', 'workbench-peripherals.cjs', 'workbench-peripheral-runtime.cjs', 'workbench-debug.cjs']) copyFile(path.join(desktop, 'scope-extension/test', name));
for (const part of ['stm32/chips', 'stm32/keil', 'stm32/templates/common', 'peripherals']) {
  fs.cpSync(path.join(desktop, 'scope-extension/resources', part), path.join(output, 'scope-extension/resources', part), { recursive: true });
}
for (const example of ['stm32f103-uart-tutor', 'stm32-sht30-tutor']) {
  fs.cpSync(path.join(desktop, 'examples', example, 'Startup'), path.join(output, 'examples', example, 'Startup'), { recursive: true });
}
const demo = path.join(root, 'artifacts/keil-build-contract-20261102/ui/keil-compatibility-demo');
fs.cpSync(demo, path.join(output, 'fixtures/keil-f103'), { recursive: true, filter: entry => !['build', '.nodu', 'Objects', 'Listings', '.git'].includes(path.basename(entry)) });
const manifest = [...copied].map(file => ({ file: path.relative(desktop, file).replaceAll('\\', '/'), sha256: crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex') }));
fs.writeFileSync(path.join(output, 'module-manifest.json'), JSON.stringify({ preparedAt: new Date().toISOString(), files: manifest, packages: [...packages].map(file => path.relative(desktop, file)) }, null, 2));
console.log(JSON.stringify({ output, modules: copied.size, packages: packages.size }));
