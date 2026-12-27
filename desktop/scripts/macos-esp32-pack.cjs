// SPDX-License-Identifier: MIT
'use strict';
const fs = require('node:fs');
const path = require('node:path');
const { execFileSync } = require('node:child_process');
const { validateBundle, sha256File } = require('./package-arduino.cjs');

// Called on a staged, thin arm64 build after all nested code has been signed.
// The resulting descriptor is sealed by the outer application's signature.
function splitMacResources(appPath, output, packageRoot) {
    const app = path.join(appPath, 'Contents/Resources/app'), host = 'darwin-arm64';
    const resources = path.join(app, 'node_modules/@scope/studio-extension/resources');
    const offline = path.join(resources, 'arduino/offline');
    const bundle = path.join(offline, host), bin = path.join(resources, 'bin', host);
    for (const dir of [app, bundle, bin]) {
        if (!fs.realpathSync(dir).startsWith(fs.realpathSync(packageRoot) + path.sep)) {
            throw new Error('Only a staged application can be split');
        }
    }
    const file = path.join(app, 'build-info.json');
    const info = JSON.parse(fs.readFileSync(file, 'utf8'));
    const manifest = validateBundle(bundle, host);
    if (info.profile !== 'base' || info.sourceDirty !== false || manifest.sourceDelivery !== 'external-offer') {
        throw new Error('Expected a clean macOS base application with matching source offers');
    }
    const pin = JSON.parse(execFileSync('python3', ['-I', path.join(__dirname, 'esp32-pack.py'), '--app', app, '--output', output],
        { encoding: 'utf8', maxBuffer: 2 * 1024 * 1024, timeout: 600_000 }));
    const zip = path.join(output, `Nodu-${info.version}-esp32-${host}.zip`);
    if (pin.name !== path.basename(zip) || pin.host !== host || pin.schema !== 2 || pin.version !== info.version
        || pin.size !== fs.statSync(zip).size || pin.sha256 !== sha256File(zip)
        || pin.manifestSha256 !== sha256File(path.join(bundle, 'manifest.json'))) {
        throw new Error('ESP32 base application and companion ZIP disagree');
    }
    const offer = 'sources/CORRESPONDING-SOURCES.json';
    const bytes = fs.readFileSync(path.join(bundle, offer));
    for (const directory of ['cli', 'data', 'downloads', 'native', 'sources']) {
        fs.rmSync(path.join(bundle, directory), { recursive: true });
    }
    fs.mkdirSync(path.join(bundle, 'sources'));
    fs.writeFileSync(path.join(bundle, offer), bytes);
    for (const name of ['ARDUINO-LANGUAGE-TOOLS.json', 'arduino-clangd', 'arduino-language-server']) {
        fs.rmSync(path.join(bin, name), { recursive: true });
    }
    fs.writeFileSync(path.join(offline, 'required.json'), JSON.stringify({ schemaVersion: 1, hosts: [host], optionalPack: pin }) + '\n');
    fs.writeFileSync(file, JSON.stringify({ ...info, esp32Package: pin.sha256 }, null, 2) + '\n');
    console.log(`package-electron: ${pin.name} (${pin.size} bytes)`);
}
module.exports = { splitMacResources };
