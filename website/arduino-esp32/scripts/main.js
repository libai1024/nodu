// SPDX-License-Identifier: MIT
// Arduino for ESP32 - 离线版交互脚本（零外部依赖，原生 ES Module）

import {
  SITE_CONFIG,
  CHIP_FAMILIES,
  TOOLCHAIN_ITEMS,
  PORTABLE_TREE,
  LIBRARIES,
  LIB_CATEGORIES,
} from '../config/site.js?v=20261226b';

function setupNavigation() {
  const toggle = document.getElementById('ae-nav-toggle');
  const drawer = document.getElementById('ae-nav-drawer');
  const actionbar = document.getElementById('ae-mobile-actionbar');
  const hero = document.querySelector('.ae-hero');

  if (toggle && drawer) {
    const close = () => {
      toggle.setAttribute('aria-expanded', 'false');
      drawer.hidden = true;
    };
    toggle.addEventListener('click', () => {
      const open = toggle.getAttribute('aria-expanded') !== 'true';
      toggle.setAttribute('aria-expanded', String(open));
      drawer.hidden = !open;
    });
    drawer.querySelectorAll('a').forEach((a) => a.addEventListener('click', close));
    document.addEventListener('keydown', (e) => {
      if (e.key === 'Escape' && !drawer.hidden) close();
    });
  }

  if (actionbar && hero && 'IntersectionObserver' in window) {
    const io = new IntersectionObserver(
      (entries) => {
        const visible = entries[0]?.isIntersecting ?? true;
        actionbar.classList.toggle('is-visible', !visible);
        document.body.classList.toggle('has-actionbar', !visible);
      },
      { threshold: 0.08 }
    );
    io.observe(hero);
  }
}

function setupPortableTree() {
  const nav = document.getElementById('ae-tree-nav');
  const pathEl = document.getElementById('ae-tree-path');
  const summaryEl = document.getElementById('ae-tree-summary');
  const bulletsEl = document.getElementById('ae-tree-bullets');
  if (!nav || !pathEl || !summaryEl || !bulletsEl) return;

  function selectNode(id) {
    const node = PORTABLE_TREE.find((item) => item.id === id) || PORTABLE_TREE[0];
    nav.querySelectorAll('.tree-node').forEach((btn) => {
      btn.setAttribute('aria-selected', String(btn.dataset.nodeId === node.id));
    });
    pathEl.textContent = node.path;
    summaryEl.textContent = node.summary;
    bulletsEl.textContent = '';
    node.bullets.forEach((line) => {
      const li = document.createElement('li');
      li.textContent = line;
      bulletsEl.appendChild(li);
    });
  }

  nav.textContent = '';
  PORTABLE_TREE.forEach((node) => {
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'tree-node';
    btn.role = 'tab';
    btn.dataset.nodeId = node.id;
    btn.setAttribute('aria-selected', 'false');

    const title = document.createElement('span');
    title.className = 'tree-node__name';
    title.textContent = node.label;

    const tag = document.createElement('span');
    tag.className = 'tree-node__tag';
    tag.textContent = node.tag;

    btn.append(title, tag);
    btn.addEventListener('click', () => selectNode(node.id));
    nav.appendChild(btn);
  });

  selectNode(PORTABLE_TREE[0].id);
}

function setupVerifyTabs() {
  const tabs = Array.from(document.querySelectorAll('[data-verify-tab]'));
  const panes = {
    summary: document.getElementById('ae-verify-summary'),
    libs: document.getElementById('ae-verify-libs'),
    cmd: document.getElementById('ae-verify-cmd'),
  };

  tabs.forEach((tab) => {
    tab.addEventListener('click', () => {
      const key = tab.getAttribute('data-verify-tab') || 'summary';
      tabs.forEach((t) => t.setAttribute('aria-selected', String(t === tab)));
      Object.entries(panes).forEach(([k, el]) => {
        if (el) el.hidden = k !== key;
      });
    });
  });
}

function renderBoardsAndToolchain() {
  const grid = document.getElementById('ae-board-grid');
  if (grid) {
    grid.textContent = '';
    const maxCount = Math.max(...CHIP_FAMILIES.map((c) => c.count));
    CHIP_FAMILIES.forEach((fam) => {
      const card = document.createElement('article');
      card.className = `board-card${fam.featured ? ' board-card--featured' : ''}`;

      const top = document.createElement('div');
      top.className = 'board-card__top';
      const name = document.createElement('h3');
      name.className = 'board-card__name';
      name.textContent = fam.name;
      const count = document.createElement('span');
      count.className = 'board-card__count tabular';
      count.textContent = `${fam.count} 款`;
      top.append(name, count);

      const arch = document.createElement('p');
      arch.className = 'board-card__arch';
      arch.textContent = fam.arch;

      const bar = document.createElement('div');
      bar.className = 'board-card__bar';
      const fill = document.createElement('span');
      fill.style.width = `${Math.max(8, Math.round((fam.count / maxCount) * 100))}%`;
      bar.appendChild(fill);

      const exWrap = document.createElement('div');
      exWrap.className = 'board-card__examples';
      fam.examples.forEach((ex) => {
        const chip = document.createElement('span');
        chip.className = 'mini-tag';
        chip.textContent = ex;
        exWrap.appendChild(chip);
      });

      card.append(top, arch, bar, exWrap);
      grid.appendChild(card);
    });
  }

  const tbody = document.getElementById('ae-toolchain-tbody');
  if (tbody) {
    tbody.textContent = '';
    TOOLCHAIN_ITEMS.forEach((item) => {
      const tr = document.createElement('tr');
      const td1 = document.createElement('td');
      const strong = document.createElement('strong');
      strong.textContent = item.name;
      td1.appendChild(strong);

      const td2 = document.createElement('td');
      const ver = document.createElement('code');
      ver.textContent = item.version;
      td2.appendChild(ver);

      const td3 = document.createElement('td');
      td3.textContent = item.role;

      const td4 = document.createElement('td');
      const lic = document.createElement('code');
      lic.textContent = item.license;
      td4.appendChild(lic);

      tr.append(td1, td2, td3, td4);
      tbody.appendChild(tr);
    });
  }
}

function setupLibraryExplorer() {
  const filtersWrap = document.getElementById('ae-lib-filters');
  const searchInput = document.getElementById('ae-lib-search');
  const countEl = document.getElementById('ae-lib-count');
  const grid = document.getElementById('ae-lib-grid');
  if (!filtersWrap || !searchInput || !countEl || !grid) return;

  let activeCat = 'all';
  let query = '';

  function countForCat(catId) {
    if (catId === 'all') return LIBRARIES.length;
    if (catId === 'verified') return LIBRARIES.filter((l) => l.verified).length;
    return LIBRARIES.filter((l) => l.cat === catId).length;
  }

  function render() {
    const q = query.trim().toLowerCase();
    const filtered = LIBRARIES.filter((lib) => {
      if (activeCat === 'verified' && !lib.verified) return false;
      if (activeCat !== 'all' && activeCat !== 'verified' && lib.cat !== activeCat) return false;
      if (!q) return true;
      const hay = `${lib.name} ${lib.version} ${lib.license} ${lib.desc}`.toLowerCase();
      return hay.includes(q);
    });

    countEl.textContent = `显示 ${filtered.length} / ${LIBRARIES.length} 个预装外部库`;
    grid.textContent = '';

    if (filtered.length === 0) {
      const empty = document.createElement('div');
      empty.className = 'lib-empty';
      empty.textContent = `未匹配到包含“${query}”的内置库，可尝试搜索 OLED、MQTT、WiFi、舵机、MIT 等关键词。`;
      grid.appendChild(empty);
      return;
    }

    filtered.forEach((lib) => {
      const card = document.createElement('article');
      card.className = `lib-card${lib.verified ? ' lib-card--verified' : ''}`;

      const head = document.createElement('div');
      head.className = 'lib-card__head';
      const name = document.createElement('h3');
      name.className = 'lib-card__name';
      name.textContent = lib.name;
      const ver = document.createElement('span');
      ver.className = 'lib-card__ver tabular';
      ver.textContent = `v${lib.version}`;
      head.append(name, ver);

      const desc = document.createElement('p');
      desc.className = 'lib-card__desc';
      desc.textContent = lib.desc;

      const foot = document.createElement('div');
      foot.className = 'lib-card__foot';
      const lic = document.createElement('span');
      lic.textContent = `License: ${lib.license}`;
      foot.appendChild(lic);

      if (lib.verified) {
        const badge = document.createElement('span');
        badge.className = 'lib-verified-tag';
        badge.textContent = '洗手台实测';
        foot.appendChild(badge);
      }

      card.append(head, desc, foot);
      grid.appendChild(card);
    });
  }

  filtersWrap.textContent = '';
  LIB_CATEGORIES.forEach((cat) => {
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'lib-pill';
    btn.setAttribute('aria-pressed', String(cat.id === activeCat));
    btn.textContent = `${cat.label} (${countForCat(cat.id)})`;
    btn.addEventListener('click', () => {
      activeCat = cat.id;
      filtersWrap.querySelectorAll('.lib-pill').forEach((b, idx) => {
        b.setAttribute('aria-pressed', String(LIB_CATEGORIES[idx].id === activeCat));
      });
      render();
    });
    filtersWrap.appendChild(btn);
  });

  searchInput.addEventListener('input', () => {
    query = searchInput.value;
    render();
  });

  render();
}

function hydrateDownloads() {
  const cfg = SITE_CONFIG.downloads.windows;
  const pendingEl = document.getElementById('ae-dl-pending');
  const actionsEl = document.getElementById('ae-dl-ready-actions');
  const primaryEl = document.getElementById('ae-dl-primary');
  const shaEl = document.getElementById('ae-dl-sha256');
  const partsEl = document.getElementById('ae-dl-parts');

  if (!cfg) return;

  if (!cfg.ready) {
    if (pendingEl) {
      pendingEl.hidden = false;
      pendingEl.textContent = cfg.pendingNote;
    }
    if (primaryEl) {
      primaryEl.setAttribute('href', SITE_CONFIG.releasesUrl);
      primaryEl.setAttribute('target', '_blank');
      primaryEl.setAttribute('rel', 'noopener noreferrer');
      primaryEl.textContent = '前往 GitHub Releases 查看发布进度';
    }
    if (shaEl) {
      shaEl.setAttribute('href', '#compliance');
      shaEl.textContent = '查看组件版本与协议';
    }
    if (partsEl) partsEl.hidden = true;
    return;
  }

  if (pendingEl) pendingEl.hidden = true;
  if (actionsEl) actionsEl.hidden = false;
  if (primaryEl) {
    primaryEl.setAttribute('href', cfg.url);
    primaryEl.textContent = `直接下载 ${cfg.fileName}`;
  }
  if (shaEl) {
    shaEl.setAttribute('href', cfg.sha256Url);
  }
  if (partsEl && Array.isArray(cfg.parts) && cfg.parts.length > 0) {
    partsEl.hidden = false;
    partsEl.textContent = '';
    const label = document.createElement('span');
    label.style.cssText = 'font-size: 12px; color: var(--fg-muted);';
    label.textContent = '分卷镜像：';
    partsEl.appendChild(label);
    cfg.parts.forEach((p) => {
      const a = document.createElement('a');
      a.className = 'dl-part-chip';
      a.href = p.url;
      a.textContent = p.label;
      partsEl.appendChild(a);
    });
  }
}

document.addEventListener('DOMContentLoaded', () => {
  requestAnimationFrame(() => {
    document.documentElement.classList.add('m-entered');
  });
  setupNavigation();
  setupPortableTree();
  setupVerifyTabs();
  renderBoardsAndToolchain();
  setupLibraryExplorer();
  hydrateDownloads();
});
