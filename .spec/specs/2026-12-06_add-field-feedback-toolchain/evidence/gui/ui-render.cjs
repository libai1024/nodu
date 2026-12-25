// SPDX-License-Identifier: MIT
// Real render check of the gui lane: Theia browser backend + shared service + sidecar, temporary
// projects, HOME and data directories, headless Chrome. No probe or board is accessed: device
// actions (observe start, RTT open, framebuffer read, flash, identify) are not clicked.
// Usage: NODU_EMBEDDED_BIN=<sidecar> node ui-render.cjs
'use strict';
const fs = require('node:fs'), fsp = fs.promises, os = require('node:os'), path = require('node:path');
const { spawn } = require('node:child_process');
const readline = require('node:readline');
const repo = '/Users/wangwei/Model/k210-studio', desktop = path.join(repo, 'desktop');
const puppeteer = require(path.join(desktop, 'node_modules/puppeteer-core'));
const evidence = __dirname;
const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
const results = [];
const check = (name, pass, detail) => { results.push({ check: name, pass: !!pass, ...(detail === undefined ? {} : { detail }) }); if (!pass) console.error('FAIL', name, detail ?? ''); };

const sidecar = process.env.NODU_EMBEDDED_BIN || path.join(desktop, 'native/target/release/nodu-embedded');
const toolkit = path.join(desktop, '.tools/stm32/darwin');
const resources = path.join(desktop, 'scope-extension/resources/stm32');

async function createProject(base, name, board, template) {
    const native = spawn(sidecar, ['--resources', resources, '--toolkit', toolkit, '--data-dir', path.join(base, 'create')], { stdio: ['pipe', 'pipe', 'inherit'] });
    return new Promise((resolve, reject) => {
        readline.createInterface({ input: native.stdout }).on('line', line => {
            const reply = JSON.parse(line);
            if (reply.id !== 1) return;
            native.stdin.end();
            reply.error ? reject(new Error(JSON.stringify(reply))) : resolve(reply.result);
        });
        native.once('error', reject);
        native.stdin.write(JSON.stringify({ id: 1, method: 'createProject', args: { parent: path.join(base, 'projects'), name, board, template, method: 'stlink' } }) + '\n');
    });
}

async function prepareMain(project) {
    const manifestFile = path.join(project, 'nodu.json');
    const manifest = JSON.parse(await fsp.readFile(manifestFile, 'utf8'));
    manifest.build = { ...manifest.build, libraries: { scan: ['ThirdParty', 'Lib'] },
        hooks: { preBuild: [{ name: 'stamp', run: ['/bin/sh', 'tools/stamp.sh'], outputs: ['App/stamp.h'], timeoutSec: 30 }] } };
    manifest.flash = { ...manifest.flash, reserveTailKiB: 4 };
    manifest.debug = { watch: ['uwTick', 'SystemCoreClock', 'g_fb[0]'], framebuffers: [{ name: 'oled', symbol: 'g_fb', width: 128, height: 64, format: 'ssd1306' }] };
    await fsp.writeFile(manifestFile, JSON.stringify(manifest, null, 2) + '\n');
    await fsp.mkdir(path.join(project, 'ThirdParty/minilib'), { recursive: true });
    await fsp.mkdir(path.join(project, 'tools'), { recursive: true });
    await fsp.mkdir(path.join(project, 'App'), { recursive: true });
    await fsp.writeFile(path.join(project, 'tools/stamp.sh'), 'echo "#define NODU_STAMP 1" > App/stamp.h\n');
    await fsp.writeFile(path.join(project, 'ThirdParty/minilib/minilib.h'), '#pragma once\nextern volatile const unsigned char big_table[];\nextern unsigned char g_fb[1024];\nint minilib_touch(void);\n');
    await fsp.writeFile(path.join(project, 'ThirdParty/minilib/minilib.c'), '#include "minilib.h"\nvolatile const unsigned char big_table[48000] = { 1, 2, 3 };\nunsigned char g_fb[1024];\nint minilib_touch(void) { g_fb[0] = big_table[0]; return g_fb[0]; }\n');
    const main = path.join(project, 'Core/Src/main.c');
    const source = await fsp.readFile(main, 'utf8');
    await fsp.writeFile(main, source.replace(/int main\(void\)\s*\{/, match => `int minilib_touch(void);\n${match}\n  (void)minilib_touch();`));
}

async function prepareLegacy(project) {
    await fsp.copyFile(path.join(desktop, 'native/crates/nodu-embedded/fixtures/nodu.c11.cmake'), path.join(project, 'cmake/nodu.cmake'));
    const manifestFile = path.join(project, 'nodu.json');
    const manifest = JSON.parse(await fsp.readFile(manifestFile, 'utf8'));
    delete manifest.schema; delete manifest.build?.libraries;
    manifest.flash = { ...manifest.flash, reserveTailKiB: 1 };
    await fsp.writeFile(manifestFile, JSON.stringify(manifest, null, 2) + '\n');
}

(async () => {
    const base = await fsp.mkdtemp(path.join(os.tmpdir(), 'nodu-gui-render-'));
    const home = path.join(base, 'home'), profile = path.join(base, 'profile');
    for (const dir of [home, profile, path.join(base, 'projects')]) await fsp.mkdir(dir, { recursive: true });
    const main = (await createProject(base, 'field-gui', 'bluepill-f103c8@1', 'empty')).path;
    const legacy = (await createProject(base, 'legacy-gui', 'bluepill-f103c8@1', 'empty')).path;
    await prepareMain(main); await prepareLegacy(legacy);
    const port = 4300 + Math.floor(Math.random() * 400);
    const log = fs.createWriteStream(path.join(evidence, 'ui-backend.log'));
    const app = path.join(desktop, 'browser-app');
    const env = { ...process.env, HOME: home, THEIA_CONFIG_DIR: path.join(profile, 'config'), NODU_DACIR_HOME: path.join(base, 'dacir'), NODU_EMBEDDED_HOME: path.join(base, 'embedded'),
        NODU_EMBEDDED_BIN: sidecar, PATH: `/opt/homebrew/opt/node@24/bin:/usr/bin:/bin:/usr/sbin:/sbin` };
    delete env.ELECTRON_RUN_AS_NODE;
    const server = spawn('/opt/homebrew/opt/node@24/bin/node', ['lib/backend/main.js', fs.realpathSync(main), `--plugins=local-dir:${path.join(desktop, 'plugins')}`, '--hostname=127.0.0.1', `--port=${port}`], { cwd: app, env, detached: true, stdio: ['ignore', 'pipe', 'pipe'] });
    server.stdout.pipe(log); server.stderr.pipe(log);
    let browser, page;
    const errors = [];
    const shot = async name => { await delay(350); await page.screenshot({ path: path.join(evidence, `${name}.png`) }); };
    /** Run a command from the palette by its exact label (`分类: 标签` or `标签`). */
    const command = async label => {
        await page.keyboard.press('Escape'); await page.keyboard.press('F1'); await page.waitForSelector('.quick-input-widget', { visible: true });
        await page.keyboard.type(label);
        const pick = () => page.evaluate(wanted => {
            const rows = [...document.querySelectorAll('.quick-input-list .monaco-list-row')];
            const name = row => (row.querySelector('.label-name')?.textContent ?? row.getAttribute('aria-label') ?? '').trim();
            const row = rows.find(r => name(r) === wanted || name(r).endsWith(': ' + wanted) || name(r).endsWith('：' + wanted));
            if (row) { row.dispatchEvent(new MouseEvent('mousedown', { bubbles: true })); row.click(); }
            return !!row;
        }, label);
        let found = false;
        for (let i = 0; i < 24 && !(found = await pick()); i++) await delay(250);
        if (!found) console.error('command not found in palette:', label);
        await delay(800);
        return found;
    };
    const waitText = (text, selector = 'body', timeout = 30000) => page.waitForFunction((t, s) => [...document.querySelectorAll(s)].some(n => n.textContent.includes(t)), { timeout }, text, selector);
    const clickText = async (text, selector = 'button') => {
        await page.waitForFunction((t, s) => [...document.querySelectorAll(s)].some(b => b.textContent.trim() === t && !b.disabled && b.offsetParent), { timeout: 20000 }, text, selector);
        await page.evaluate((t, s) => [...document.querySelectorAll(s)].find(b => b.textContent.trim() === t && !b.disabled && b.offsetParent).click(), text, selector);
        await delay(300);
    };
    const overflow = selector => page.$eval(selector, node => ({ client: node.clientWidth, scroll: node.scrollWidth }));
    try {
        for (let n = 0; ; n++) { try { if ((await fetch(`http://127.0.0.1:${port}`)).ok) break; } catch { /* starting */ } if (n > 150) throw new Error('backend did not start'); await delay(300); }
        browser = await puppeteer.launch({ executablePath: '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome', headless: true, userDataDir: path.join(base, 'chrome'), defaultViewport: { width: 1440, height: 960 } });
        page = await browser.newPage();
        page.on('pageerror', error => errors.push(String(error)));
        await page.goto(`http://127.0.0.1:${port}`, { waitUntil: 'domcontentloaded' });
        await page.waitForSelector('.theia-ApplicationShell', { timeout: 90000 }); await delay(5000);

        /* build: trust once, hooks, reserve, ≥ 80 % Flash */
        for (let attempt = 0; ; attempt++) {
            await delay(2000);
            await command('编译');
            try { await clickText('信任并编译', '.dialogOverlay button'); break; } catch (error) { if (attempt >= 3) throw error; }
        }
        await waitText('编译成功', 'body', 240000);
        await command('显示构建与下载'); await delay(800);
        await waitText('体积明细', '.nodu-c-output');
        const capacity = await page.evaluate(() => ({
            flash: document.querySelector('.nodu-c-meter-bar[aria-label^="Flash"]')?.getAttribute('aria-label'),
            reserved: !!document.querySelector('.nodu-c-meter-reserved'),
            open: document.querySelector('.nodu-size-toggle')?.getAttribute('aria-expanded'),
            symbols: [...document.querySelectorAll('.nodu-size-list .nodu-size-name')].map(n => n.textContent).slice(0, 5),
            links: [...document.querySelectorAll('.nodu-size-list button.nodu-size-file')].map(n => n.title).slice(0, 5),
        }));
        check('capacity shows the reserved tail and the size list opens at >= 80 % Flash', capacity.reserved && /保留/.test(capacity.flash ?? '') && capacity.open === 'true' && capacity.symbols.includes('big_table'), capacity);
        await shot('01-capacity-size-dark');
        await page.evaluate(() => [...document.querySelectorAll('.nodu-size-list button.nodu-size-file')].find(b => b.title.startsWith('ThirdParty/'))?.click());
        await delay(1200);
        const opened = await page.evaluate(() => document.querySelector('.theia-editor-container, .monaco-editor') && [...document.querySelectorAll('.p-TabBar-tabLabel, .lm-TabBar-tabLabel')].map(n => n.textContent));
        check('a size row opens its source file', (opened || []).some(label => label.includes('minilib.c')), opened);
        await command('显示构建与下载'); await delay(500);
        const hookOutput = await page.evaluate(() => [...document.querySelectorAll('.nodu-c-log')].map(n => n.textContent).join('\n'));
        check('the preBuild hook result appears in the build output', /构建钩子 stamp 完成/.test(hookOutput));

        /* monitor: RTT beside serial ports, no port needed, not opened (no probe access) */
        await command('显示串口监视器'); await delay(800);
        await page.evaluate(() => [...document.querySelectorAll('button.nodu-select[aria-label="串口"]')].find(b => b.offsetParent)?.click());
        await page.waitForSelector('.nodu-select-menu', { visible: true });
        await page.evaluate(() => [...document.querySelectorAll('.nodu-select-option')].find(o => o.textContent.includes('RTT'))?.click());
        await delay(600);
        const monitor = await page.evaluate(() => ({
            source: [...document.querySelectorAll('button.nodu-select[aria-label="串口"]')].find(b => b.offsetParent)?.textContent,
            baud: [...document.querySelectorAll('button.nodu-select[aria-label="波特率"]')].some(b => b.offsetParent),
            open: [...document.querySelectorAll('.nodu-c-monitor-conn button, .nodu-c-monitor-bar button')].filter(b => b.offsetParent).map(b => [b.textContent, b.disabled]),
            input: document.querySelector('.nodu-c-monitor-input input')?.getAttribute('aria-label'),
        }));
        check('RTT is a monitor source without a serial port or baud rate', /RTT/.test(monitor.source ?? '') && !monitor.baud && monitor.input === '发送到 RTT', monitor);
        await shot('02-monitor-rtt-dark');

        /* project settings */
        await command('工程设置…');
        await page.waitForSelector('.nodu-settings', { visible: true }); await shot('03-settings-general-dark');
        await page.focus('#nodu-settings-tab-general'); await page.keyboard.press('ArrowDown'); await delay(300);
        const focused = await page.evaluate(() => [document.activeElement?.id, document.querySelector('.nodu-settings [role=tab][aria-selected=true]')?.id]);
        check('settings pages move with the arrow keys', focused[0] === 'nodu-settings-tab-build' && focused[1] === 'nodu-settings-tab-build', focused);
        await waitText('minilib', '.nodu-settings'); await shot('04-settings-build-dark');
        const build = await page.evaluate(() => ({ preset: document.querySelector('button.nodu-select[aria-label="构建配置"]')?.textContent, libraries: [...document.querySelectorAll('.nodu-settings-table tbody th')].map(n => n.title), hooks: document.querySelector('.nodu-settings-hooks')?.textContent }));
        check('build page lists scanned libraries and read-only hooks', build.libraries.includes('ThirdParty/minilib') && /tools\/stamp\.sh/.test(build.hooks ?? ''), build);
        await page.click('button.nodu-select[aria-label="构建配置"]'); await page.waitForSelector('.nodu-select-menu', { visible: true });
        const presets = await page.$$eval('.nodu-select-option', options => options.map(o => o.textContent));
        check('size-debug preset is offered', presets.some(text => text.includes('体积优先调试')), presets);
        await page.keyboard.press('Escape'); await delay(200);
        await page.click('#nodu-settings-tab-flash'); await delay(300);
        const reserve = await page.evaluate(() => ({ value: document.querySelector('button.nodu-select[aria-label="Flash 末尾保留区"]')?.textContent, range: document.querySelector('.nodu-settings-reserve')?.textContent }));
        check('the Flash reserve shows the configured size and address range', /4 KB/.test(reserve.value ?? '') && /0x0800F000/.test(reserve.range ?? ''), reserve);
        await shot('05-settings-flash-dark');
        await page.setViewport({ width: 800, height: 800 }); await delay(500);
        const dialogOverflow = await overflow('.nodu-settings');
        check('settings fit an 800 px window', dialogOverflow.scroll <= dialogOverflow.client + 1, dialogOverflow);
        await shot('06-settings-flash-800');
        await page.setViewport({ width: 1440, height: 960 }); await delay(300);
        await clickText('取消', '.nodu-settings button');

        /* components */
        await command('添加固件组件…');
        await page.waitForSelector('.nodu-component-list button', { visible: true, timeout: 30000 });
        await shot('07-components-dark');
        await clickText('预览变更', '.nodu-components button');
        await page.waitForSelector('.nodu-components .nodu-file-list', { visible: true, timeout: 30000 });
        const preview = await page.$$eval('.nodu-components .nodu-file-list li', rows => rows.map(r => r.textContent));
        check('a component preview lists the files it would write', preview.length > 0, preview.slice(0, 6));
        await shot('08-components-preview-dark');
        await clickText('取消', '.nodu-components button');

        /* nodu on PATH: status only (installing could reach system directories) */
        await command('安装 nodu 命令到 PATH…');
        await page.waitForSelector('.nodu-cli', { visible: true });
        await page.waitForFunction(() => !document.querySelector('.nodu-cli-state')?.textContent.includes('正在检查'), { timeout: 30000 });
        const cli = await page.evaluate(() => document.querySelector('.nodu-cli')?.innerText);
        check('the PATH dialog shows the current state', /已安装|未安装|PATH 中已有其他 nodu|cliStatus/.test(cli ?? ''), cli);
        await shot('09-cli-dark');
        await page.keyboard.press('Escape'); await delay(300);

        /* live observation: idle state only */
        await command('实时观测');
        await page.waitForSelector('.nodu-observe', { visible: true, timeout: 30000 });
        const observe = await page.evaluate(() => ({ names: [...document.querySelectorAll('.nodu-observe-name')].map(n => n.textContent), start: [...document.querySelectorAll('.nodu-observe button')].find(b => b.textContent.includes('开始观测'))?.disabled, canvas: !!document.querySelector('.nodu-observe-canvas') }));
        check('observation starts from debug.watch with the framebuffer mirror', observe.names.join() === 'uwTick,SystemCoreClock,g_fb[0]' && observe.start === false && observe.canvas, observe);
        await page.focus('.nodu-observe input[aria-label="变量表达式"]'); await page.keyboard.type('big_'); await delay(1200);
        const suggestions = await page.$$eval('.nodu-observe datalist option', options => options.map(o => o.value));
        check('expression suggestions come from the ELF symbols', suggestions.some(value => value.includes('big_table')), suggestions.slice(0, 8));
        await page.keyboard.type('table[1]'); await page.keyboard.press('Enter'); await delay(400);
        const added = await page.$$eval('.nodu-observe-name', nodes => nodes.map(n => n.textContent));
        check('an expression can be added with the keyboard', added.includes('big_table[1]'), added);
        const tabs = [];
        await page.focus('#nodu-wb-tab-observe');
        for (let i = 0; i < 12; i++) { await page.keyboard.press('Tab'); tabs.push(await page.evaluate(() => { const a = document.activeElement; return `${a?.tagName.toLowerCase()}:${a?.getAttribute('aria-label') || a?.textContent?.trim().slice(0, 12)}`; })); }
        check('observation controls are reachable with Tab', tabs.some(t => t.includes('采样间隔')) && tabs.some(t => t.includes('开始观测')) && tabs.some(t => t.includes('移除')), tabs);
        await shot('10-observe-dark');
        await page.setViewport({ width: 800, height: 800 }); await delay(500);
        const workbench = await overflow('.nodu-workbench');
        check('observation fits an 800 px window without horizontal scrolling', workbench.scroll <= workbench.client + 1, workbench);
        await shot('11-observe-800');
        await page.setViewport({ width: 1440, height: 960 }); await delay(300);

        /* light theme */
        await command('切换深浅主题'); await delay(800);
        await shot('12-observe-light');
        await command('显示构建与下载'); await delay(600); await shot('13-capacity-size-light');
        await command('工程设置…'); await page.waitForSelector('.nodu-settings', { visible: true }); await page.click('#nodu-settings-tab-build'); await delay(400); await shot('14-settings-build-light');
        await clickText('取消', '.nodu-settings button');

        /* legacy project: manifest error, upgrade */
        await page.goto('about:blank');
        await page.goto(`http://127.0.0.1:${port}/#${fs.realpathSync(legacy)}`, { waitUntil: 'domcontentloaded' });
        await page.waitForSelector('.theia-ApplicationShell', { timeout: 90000 }); await delay(5000);
        await page.waitForFunction(() => [...document.querySelectorAll('#theia-statusBar .element')].some(e => e.textContent.includes('nodu.json')), { timeout: 30000 });
        const statusItems = await page.$$eval('#theia-statusBar .element', items => items.map(i => i.textContent.trim()).filter(Boolean));
        check('a manifest error appears in the status bar', statusItems.some(t => t.includes('nodu.json')), statusItems);
        await page.click('.scope-device-chip'); await delay(700);
        const alert = await page.evaluate(() => document.querySelector('.nodu-c-manifest-error')?.innerText);
        check('the device popover explains the manifest error with upgrade and nodu.json entries', /升级构建文件/.test(alert ?? '') && /打开 nodu\.json/.test(alert ?? ''), alert);
        await shot('15-manifest-error-light');
        await page.evaluate(() => [...document.querySelectorAll('.nodu-c-manifest-error button')].find(b => b.textContent.includes('升级构建文件'))?.click());
        await page.waitForSelector('.nodu-upgrade', { visible: true, timeout: 30000 });
        await page.waitForFunction(() => !document.querySelector('.nodu-upgrade')?.textContent.includes('正在检查'), { timeout: 30000 });
        const upgrade = await page.evaluate(() => document.querySelector('.nodu-upgrade')?.innerText);
        check('the upgrade preview lists replaced and kept files and behaviour notes', /将更新/.test(upgrade ?? '') && /cmake\/nodu\.cmake/.test(upgrade ?? ''), upgrade);
        await shot('16-upgrade-preview-light');
        await clickText('升级', '.nodu-upgrade button');
        await waitText('已升级', '.nodu-upgrade', 30000);
        await shot('17-upgrade-applied-light');
        await clickText('关闭', '.nodu-upgrade button'); await delay(1500);
        const after = await page.$$eval('#theia-statusBar .element', items => items.map(i => i.textContent.trim()).filter(Boolean));
        check('the manifest error clears after the upgrade', !after.some(t => t.includes('nodu.json')), after);
        await command('切换深浅主题'); await delay(800);
        await shot('18-after-upgrade-dark');
        check('no browser runtime errors', errors.length === 0, errors);
    } catch (error) {
        check('script', false, String(error?.stack || error));
        if (page) { try { await page.screenshot({ path: path.join(evidence, 'ui-failure.png') }); } catch { /* closed */ } }
    } finally {
        if (browser) await browser.close();
        try { process.kill(-server.pid, 'SIGTERM'); } catch { /* exited */ }
        await delay(1500); log.end();
        await fsp.writeFile(path.join(evidence, 'ui-render.json'), JSON.stringify({ at: new Date().toISOString(), sidecar, base, results }, null, 2) + '\n');
        console.log(JSON.stringify(results, null, 2));
        if (results.some(r => !r.pass)) process.exitCode = 1;
    }
})();
