// 把 index.html 里的每张示意图导出为 ../images/<编号>.png。
// 用法（在仓库根目录）：node docs/design/stm32-ide-redesign-20261113/mockups/render.cjs [编号前缀…]
// 依赖 desktop/node_modules 里的 puppeteer-core 和 @vscode/codicons，以及本机的 Chrome。
'use strict';
const path = require('path');
const fs = require('fs');
const { pathToFileURL } = require('url');

const root = path.resolve(__dirname, '../../../..');
const puppeteer = require(path.join(root, 'desktop/node_modules/puppeteer-core'));
const chrome = process.env.CHROME_PATH || (process.platform === 'darwin'
    ? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
    : process.platform === 'win32' ? 'C:/Program Files/Google/Chrome/Application/chrome.exe' : '/usr/bin/google-chrome');
const out = path.join(__dirname, '../images');
const only = process.argv.slice(2);

(async () => {
    fs.mkdirSync(out, { recursive: true });
    const browser = await puppeteer.launch({ executablePath: chrome, headless: true, args: ['--allow-file-access-from-files', '--hide-scrollbars'] });
    try {
        const page = await browser.newPage();
        await page.setViewport({ width: 1500, height: 1000, deviceScaleFactor: 2 });
        page.on('pageerror', error => { console.error(`页面脚本出错：${error.message}`); process.exitCode = 1; });
        await page.goto(pathToFileURL(path.join(__dirname, 'index.html')).href);
        await page.waitForFunction(() => document.body.dataset.ready === '1', { timeout: 15000 });
        for (const stage of await page.$$('.stage')) {
            const id = await stage.evaluate(el => el.dataset.id);
            if (only.length && !only.some(prefix => id.startsWith(prefix))) { continue; }
            await stage.screenshot({ path: path.join(out, `${id}.png`) });
            console.log(`${id}.png`);
        }
    } finally { await browser.close(); }
})().catch(error => { console.error(error); process.exit(1); });
