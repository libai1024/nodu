// SPDX-License-Identifier: MIT
import { FILE_HELP, LIBRARIES, LIB_CATEGORIES } from '../config/site.js?v=20261226c';

const byId = (id) => document.getElementById(id);
const menu = byId('menu');
function toggleMenu(open) {
  byId('nav').classList.toggle('open', open);
  menu.setAttribute('aria-expanded', String(open));
}
menu.addEventListener('click', () => toggleMenu(menu.getAttribute('aria-expanded') !== 'true'));
document.addEventListener('click', (event) => {
  if (!menu.contains(event.target)) toggleMenu(false);
});
document.addEventListener('keydown', (event) => {
  if (event.key === 'Escape' && menu.getAttribute('aria-expanded') === 'true') {
    toggleMenu(false);
    menu.focus();
  }
});

let timer;
async function copy(text, prompt) {
  try {
    await navigator.clipboard.writeText(text);
    byId('notice').textContent = '已复制' + prompt;
    clearTimeout(timer);
    timer = setTimeout(() => { byId('notice').textContent = ''; }, 2100);
  } catch {
    window.prompt('请手动复制' + prompt, text);
  }
}
document.querySelectorAll('[data-copy]').forEach((button) => {
  button.addEventListener('click', () => copy(byId(button.dataset.copy).textContent,
    button.dataset.copy === 'digest' ? '校验值' : '校验命令'));
});

const files = document.querySelectorAll('[data-file]');
files.forEach((button) => {
  button.addEventListener('click', () => {
    files.forEach((item) => item.setAttribute('aria-pressed', String(item === button)));
    const [title, description] = FILE_HELP[button.dataset.file];
    byId('file-title').textContent = title;
    byId('file-text').textContent = description;
  });
});

const normalize = (str) => str.toLowerCase().replace(/[\s_./-]+/g, '');
const family = (mcu) => mcu ? mcu.toUpperCase().replace(/^ESP32(.+)/, 'ESP32-$1') : '通用';
const order = ['esp32s3', 'esp32c3', 'esp32', 'esp32s2', 'esp32c6', 'esp32c5', 'esp32p4', 'esp32h2'];
const priority = (board) => {
  const i = order.indexOf(board.id);
  return i >= 0 ? i : board.hidden ? 100 : 50;
};
function element(tag, className, text) {
  const item = document.createElement(tag);
  item.className = className;
  item.textContent = text;
  return item;
}

function record(item, boards) {
  const row = element('div', 'row', '');
  const name = element('div', 'item-name', item.name);
  if (item.hidden) name.append(element('small', '', '默认隐藏'));
  row.append(name);
  if (boards) {
    const caption = element('div', 'caption', family(item.mcu));
    const fqbn = 'esp32:esp32:' + item.id;
    caption.append(element('code', '', fqbn));
    const button = element('button', '', '复制 FQBN');
    button.setAttribute('aria-label', '复制 ' + item.name + ' 的 FQBN');
    button.prepend(document.querySelector('[data-copy="digest"] svg').cloneNode(true));
    button.addEventListener('click', () => copy(fqbn, '板卡标识'));
    row.append(caption, button);
  } else {
    const version = element('div', 'version', 'v' + item.version);
    if (item.source) {
      const link = element('a', '', '源码');
      link.href = item.source;
      link.setAttribute('aria-label', '下载 ' + item.name + ' 的源码');
      version.append('  ', link);
    }
    row.append(element('div', 'caption', item.desc), version);
  }
  return row;
}

function catalog(inventory) {
  const query = byId('query');
  const category = byId('category');
  const tabs = document.querySelectorAll('[data-view]');
  const versions = new Map(inventory.libraries.map((lib) => [lib.name, lib]));
  const data = {
    boards: inventory.boards.slice().sort((a, b) => priority(a) - priority(b) || a.name.localeCompare(b.name)),
    libraries: LIBRARIES.map((lib) => ({ ...lib, ...versions.get(lib.name) })),
  };
  const families = Array.from(new Set(data.boards.map((board) => board.mcu).filter(Boolean)));
  const groups = {
    boards: [{ id: 'all', label: '全部芯片' }, ...families.map((id) => ({ id, label: family(id) })),
      { id: 'hidden', label: '默认隐藏' }],
    libraries: LIB_CATEGORIES,
  };
  for (const item of data.boards) {
    item.key = normalize([item.name, item.id, item.mcu, 'esp32:esp32:' + item.id].join(' '));
  }
  for (const item of data.libraries) {
    item.key = normalize([item.name, item.version, item.desc, groups.libraries.find((c) => c.id === item.cat)?.label].join(' '));
  }

  let view = location.hash === '#libraries' ? 'libraries' : 'boards';
  let page = 1;
  const limit = 6;
  function updateTabs() {
    for (const button of tabs) {
      button.setAttribute('aria-pressed', String(button.dataset.view === view));
    }
    category.replaceChildren(...groups[view].map(({ id, label }) => new Option(label, id)));
  }

  function render(searchBoth = false) {
    const term = normalize(query.value);
    const matches = (item) => item.key.includes(term);
    const other = view === 'boards' ? 'libraries' : 'boards';
    if (searchBoth && category.value === 'all' && term && !data[view].some(matches) && data[other].some(matches)) {
      view = other;
      updateTabs();
    }
    const filter = category.value;
    const isBoard = view === 'boards';
    const found = data[view].filter((item) => matches(item) && (
      filter === 'all' || item.cat === filter || item.mcu === filter ||
      (filter === 'hidden' && item.hidden) || (filter === 'verified' && item.verified)
    ));
    const pages = Math.ceil(found.length / limit);
    const start = (page - 1) * limit;
    const results = byId('results');
    results.replaceChildren(...found.slice(start, start + limit).map((item) => record(item, isBoard)));
    if (!found.length) {
      const empty = element('div', 'empty', '');
      const reset = element('button', '', '清除搜索与筛选');
      reset.addEventListener('click', () => {
        query.value = '';
        category.value = 'all';
        render();
        query.focus();
      });
      empty.append(element('p', '', '当前清单中没有匹配项。试试简短型号或切换类别。'), reset);
      results.append(empty);
    }
    byId('count').textContent = '共 ' + found.length + (isBoard ? ' 条板卡定义' : ' 个预装库');
    byId('page').textContent = pages ? page + ' / ' + pages : '0 / 0';
    byId('prev').disabled = page <= 1;
    byId('next').disabled = page >= pages;
    byId('catalog-help').textContent = isBoard
      ? '按 IDE 菜单名称或型号搜索。命令行编译可复制 FQBN。'
      : '按库名或用途搜索，查看版本和对应源码。';
  }

  function choose(next, resetQuery = false) {
    view = next;
    page = 1;
    if (resetQuery) query.value = '';
    updateTabs();
    render();
  }
  for (const button of tabs) {
    button.addEventListener('click', () => choose(button.dataset.view, true));
  }
  window.addEventListener('hashchange', () => {
    if (['#boards', '#libraries'].includes(location.hash)) choose(location.hash.slice(1), true);
  });
  query.addEventListener('input', () => { page = 1; render(true); });
  category.addEventListener('change', () => { page = 1; render(); });
  for (const [id, delta] of [['prev', -1], ['next', 1]]) {
    byId(id).addEventListener('click', () => {
      page += delta;
      render();
      if (byId('catalog-ui').getBoundingClientRect().top < 0) {
        byId('catalog-ui').scrollIntoView({ block: 'start' });
      }
    });
  }
  choose(view);
  byId('catalog-status').hidden = true;
  byId('catalog-ui').hidden = false;
}

function release(inventory) {
  const { download, unpackedBytes, verifications } = inventory;
  if (download) {
    const readable = (bytes) => (bytes / 2 ** 30).toFixed(2) + ' GiB';
    document.querySelectorAll('[data-size]').forEach((el) => { el.textContent = readable(download.bytes); });
    byId('unpacked').textContent = '，解压后约 ' + readable(unpackedBytes);
    byId('digest').textContent = download.sha256;
    byId('digest').parentElement.hidden = false;
  }
  document.querySelectorAll('[data-test]').forEach((element) => {
    const result = verifications.find(({ id }) => id === element.dataset.test);
    if (result?.status === 'passed') element.textContent = '通过 · ' + result.durationSeconds + ' 秒';
  });
}
fetch('./config/inventory.json?v=20261226c').then((response) => {
  if (!response.ok) throw new Error('Inventory unavailable');
  return response.json();
}).then((inventory) => {
  release(inventory);
  catalog(inventory);
}).catch(() => {
  byId('query').disabled = true;
  byId('query').placeholder = '未能加载清单，请刷新重试';
});
