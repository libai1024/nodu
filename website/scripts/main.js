// SPDX-License-Identifier: MIT
// Nodu · 见微 2.0 旗舰 IDE 官网交互脚本（零外部依赖，原生 ES Module）

import { SITE_CONFIG } from '../config/site.js?v=20261226e';

const ACTION_ICONS = {
  build: `
    <path d="M11 2.58a2 2 0 0 1 2 0l7 4.04a2 2 0 0 1 1 1.73v7.3a2 2 0 0 1-1 1.73l-7 4.04a2 2 0 0 1-2 0l-7-4.04A2 2 0 0 1 3 15.65v-7.3a2 2 0 0 1 1-1.73z"/>
    <path d="m3.4 7.1 8.6 5 8.6-5M12 12v9.7"/>
  `,
  flash: `
    <path d="M12 3v12m-4-4 4 4 4-4M4 15v4a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-4"/>
  `,
  run: `
    <path d="M8.15 4.7 19.1 11.45Q20 12 19.1 12.55L8.15 19.3Q7 20 7 18.65V5.35Q7 4 8.15 4.7Z"/>
  `,
  busy: `
    <rect x="6" y="6" width="12" height="12" rx="2"/>
  `,
};

const SANDBOX_COPY = {
  build: {
    badge: '当前模式：仅编译 (Build · #E4B95F)',
    desc: '琥珀金立方体：仅调用 CMake + Ninja + ARM GCC 增量构建并刷新 Flash/RAM 体积明细，不触碰目标开发板。',
  },
  flash: {
    badge: '当前模式：仅烧录 (Flash · #7EA6FF)',
    desc: '探针蓝下载箭头：跳过重复编译，直接将最新 ELF/BIN 经 ST-LINK 或串口 ISP 写入芯片并保护尾部保留扇区。',
  },
  run: {
    badge: '当前模式：编译并烧录 (Run · #6CCFA0)',
    desc: '运行绿圆角三角：一键串联增量编译、保留区校验、固件擦写与硬件复位启动，适合高频改代码即刻看灯。',
  },
};


/* ==================== 1. 站点配置注入与访客系统自动识别 ==================== */
function hydrateSiteConfig() {
  document.querySelectorAll('[data-version-num]').forEach((el) => {
    el.textContent = SITE_CONFIG.version;
  });
  document.querySelectorAll('[data-version-pill]').forEach((el) => {
    const majorMinor = SITE_CONFIG.version.split('.').slice(0, 2).join('.');
    el.textContent = `v${majorMinor}`;
  });

  const linkMap = {
    repo: SITE_CONFIG.repoUrl,
    releases: SITE_CONFIG.releasesUrl,
    issues: SITE_CONFIG.issuesUrl,
    licenses: SITE_CONFIG.docs.licenses,
    docsHome: SITE_CONFIG.docs.home,
    docsCli: SITE_CONFIG.docs.cli,
    docsNoduJson: SITE_CONFIG.docs.noduJson,
    docsKeil: SITE_CONFIG.docs.keil,
  };

  Object.entries(linkMap).forEach(([key, url]) => {
    if (!url) return;
    document.querySelectorAll(`[data-link="${key}"]`).forEach((a) => {
      a.setAttribute('href', url);
    });
  });

  ['macos', 'windows'].forEach((platformKey) => {
    const cfg = SITE_CONFIG.downloads[platformKey];
    if (!cfg) return;
    document.querySelectorAll(`[data-download="${platformKey}"]`).forEach((a) => {
      a.setAttribute('href', cfg.url);
      a.textContent = cfg.label;
      if (cfg.direct) {
        a.removeAttribute('target');
        a.removeAttribute('rel');
      }
    });
    if (cfg.sha256Url) {
      document.querySelectorAll(`[data-download-sha256="${platformKey}"]`).forEach((a) => {
        a.setAttribute('href', cfg.sha256Url);
      });
    }
    if (Array.isArray(cfg.parts)) {
      cfg.parts.forEach((part, idx) => {
        document.querySelectorAll(`[data-download-part="${platformKey}:${idx}"]`).forEach((a) => {
          a.setAttribute('href', part.url);
          a.textContent = part.label;
        });
      });
    }
    if (cfg.releaseUrl) {
      document.querySelectorAll(`[data-download-release="${platformKey}"]`).forEach((a) => {
        a.setAttribute('href', cfg.releaseUrl);
      });
    }
  });

  // 按访客操作系统智能高亮推荐下载项（同时完整保留双平台入口）
  const ua = (navigator.userAgent || '').toLowerCase();
  const isWindows = /windows nt|win64|wow64/.test(ua);
  const isMac = ua.includes('macintosh') && navigator.maxTouchPoints < 2;
  const macCard = document.getElementById('dl-card-macos');
  const winCard = document.getElementById('dl-card-windows');
  const winBtn = document.getElementById('dl-btn-windows');

  if (isWindows) {
    winCard?.classList.add('is-recommended');
    if (winBtn) {
      winBtn.classList.remove('btn--ghost');
      winBtn.classList.add('btn--primary');
    }
  } else if (isMac) {
    macCard?.classList.add('is-recommended');
  }

  // 页脚备案号与联系邮箱：仅在配置非空时渲染，杜绝占位符泄漏
  const legalMeta = document.getElementById('legal-meta');
  if (legalMeta) {
    legalMeta.textContent = '';
    if (SITE_CONFIG.contactEmail) {
      const mail = document.createElement('a');
      mail.href = `mailto:${SITE_CONFIG.contactEmail}`;
      mail.textContent = SITE_CONFIG.contactEmail;
      legalMeta.appendChild(mail);
    }
    if (SITE_CONFIG.icpNumber) {
      const icp = document.createElement('a');
      icp.href = SITE_CONFIG.icpUrl || 'https://beian.miit.gov.cn/';
      icp.target = '_blank';
      icp.rel = 'noopener noreferrer';
      icp.textContent = SITE_CONFIG.icpNumber;
      legalMeta.appendChild(icp);
    }
  }
}

/* ==================== 2. 顶栏移动端抽屉与底部常驻条 ==================== */
function setupNavigation() {
  const toggle = document.getElementById('nav-toggle');
  const drawer = document.getElementById('nav-drawer');
  const actionbar = document.getElementById('mobile-actionbar');
  const hero = document.querySelector('.hero');

  if (toggle && drawer) {
    const closeDrawer = () => {
      toggle.setAttribute('aria-expanded', 'false');
      drawer.hidden = true;
    };

    toggle.addEventListener('click', () => {
      const nextOpen = toggle.getAttribute('aria-expanded') !== 'true';
      toggle.setAttribute('aria-expanded', String(nextOpen));
      drawer.hidden = !nextOpen;
    });

    drawer.querySelectorAll('a').forEach((link) => {
      link.addEventListener('click', closeDrawer);
    });

    document.addEventListener('keydown', (e) => {
      if (e.key === 'Escape' && !drawer.hidden) {
        closeDrawer();
      }
    });
  }

  if (actionbar && hero && 'IntersectionObserver' in window) {
    const io = new IntersectionObserver(
      (entries) => {
        const heroVisible = entries[0]?.isIntersecting ?? true;
        actionbar.classList.toggle('is-visible', !heroVisible);
        document.body.classList.toggle('has-actionbar', !heroVisible);
      },
      { threshold: 0.08 }
    );
    io.observe(hero);
  }
}

/* One interactive editor. The introduction yields to the first user gesture. */
function setupStudio() {
  const studio = document.querySelector('.studio');
  const workbench = document.getElementById('workbench');
  const app = workbench.querySelector('.nodu-app');
  const focus = document.getElementById('focus-toggle');
  const dialog = document.getElementById('focus-window');
  const motion = matchMedia('(prefers-reduced-motion: reduce)');
  const compact = matchMedia('(max-width: 700px)');
  const rail = document.getElementById('nm2-explorer');
  const files = document.getElementById('nm2-files-btn');
  const quick = document.getElementById('nm2-quick-pop');
  const filter = quick.querySelector('input');
  const settings = document.getElementById('nm2-prefs-pop');
  const device = document.getElementById('nm2-dev-pop');
  const search = document.getElementById('nm2-search-btn');
  const fan = document.getElementById('nm2-fan');
  const action = document.getElementById('nm2-action-btn');
  const icon = document.getElementById('nm2-action-svg');
  const output = document.getElementById('console');
  const terminal = document.getElementById('nm2-out-btn');
  const completion = document.getElementById('nm2-clangd');
  const code = document.getElementById('nm2-active-code');
  const led = app.querySelector('.led-state');
  let typing;
  let busy;
  let panelTrigger;
  let probe = 'ST-LINK V2';

  function resizeEditor() {
    rail.hidden = compact.matches;
    files.setAttribute('aria-pressed', String(!rail.hidden));
    document.getElementById('editor-size').textContent = String(parseFloat(getComputedStyle(code.parentNode).fontSize));
  }
  resizeEditor();
  compact.addEventListener('change', resizeEditor);

  function expand(open) {
    closePopovers();
    if (open) {
      dialog.append(workbench);
      dialog.showModal();
    } else {
      studio.append(workbench);
    }
    const label = open ? '退出全屏' : '放大工作台';
    focus.title = label;
    focus.setAttribute('aria-label', label);
    focus.setAttribute('aria-pressed', String(open));
    document.body.classList.toggle('focused', open);
    focus.focus({ preventScroll: true });
  }
  focus.addEventListener('click', () => dialog.open ? dialog.close() : expand(true));
  dialog.addEventListener('close', () => expand(false));

  const panels = [quick, settings, device, fan];
  function closePopovers() {
    panels.forEach((panel) => { panel.hidden = true; });
    if (panelTrigger) {
      panelTrigger.setAttribute(panelTrigger.hasAttribute('aria-expanded') ? 'aria-expanded' : 'aria-pressed', 'false');
      panelTrigger = null;
    }
    action.classList.remove('is-open');
    action.setAttribute('aria-expanded', 'false');
  }
  const quickFiles = [...quick.querySelectorAll('[data-quick-open]')];
  function filterFiles() {
    const term = filter.value.toLowerCase().trim();
    quickFiles.forEach((item) => { item.hidden = !item.textContent.toLowerCase().includes(term); });
    quick.querySelector('.no-file').hidden = quickFiles.some((item) => !item.hidden);
  }
  filter.addEventListener('input', filterFiles);
  filter.addEventListener('keydown', (event) => {
    if (event.key === 'Enter') quickFiles.find((item) => !item.hidden)?.click();
  });
  function toggle(panel, trigger) {
    const visible = panel.hidden || trigger !== panelTrigger;
    closePopovers();
    if (!visible) return;
    panel.hidden = false;
    panelTrigger = trigger;
    trigger.setAttribute(trigger.hasAttribute('aria-expanded') ? 'aria-expanded' : 'aria-pressed', 'true');
    if (panel === quick) {
      filter.value = '';
      filterFiles();
      filter.focus({ preventScroll: true });
    }
  }
  for (const [id, panel] of [['search', quick], ['find', quick], ['gear', settings], ['dev', device]]) {
    const trigger = document.getElementById('nm2-' + id + '-btn');
    trigger.addEventListener('click', () => toggle(panel, trigger));
  }
  document.addEventListener('pointerdown', (event) => {
    if (!panels.some((panel) => panel.contains(event.target)) && !panelTrigger?.contains(event.target) && !action.contains(event.target)) closePopovers();
    if (compact.matches && !rail.contains(event.target) && !files.contains(event.target)) showFiles(false);
  });
  document.addEventListener('keydown', (event) => {
    if (event.key === 'Escape' && panels.some((panel) => !panel.hidden)) {
      event.preventDefault();
      (panelTrigger || action).focus({ preventScroll: true });
      closePopovers();
    }
    if (event.key === '/' && !event.metaKey && !event.ctrlKey && !event.altKey &&
        !event.target.matches('input,textarea,[contenteditable]') && workbench.getBoundingClientRect().bottom > 100) {
      event.preventDefault();
      toggle(quick, search);
    }
  });
  const themes = [...settings.querySelectorAll('[data-stage-theme]')];
  themes.forEach((button) => button.addEventListener('click', () => {
    app.dataset.ideTheme = button.dataset.stageTheme;
    themes.forEach((item) => item.setAttribute('aria-pressed', String(item === button)));
  }));
  const probes = device.querySelectorAll('[data-probe]');
  probes.forEach((button) => button.addEventListener('click', () => {
    probe = button.dataset.probe;
    probes.forEach((item) => item.setAttribute('aria-pressed', String(item === button)));
    document.getElementById('nm2-status-probe').textContent = probe + ' 已就绪';
    document.getElementById('nm2-probe-status').textContent = probe === '串口 ISP' ? 'USART1 115200 bps 就绪' : 'SWD 4.0 MHz 在线';
    document.getElementById('flash-method').textContent = probe === '串口 ISP' ? '"serial"' : '"stlink"';
  }));

  function showFiles(visible) {
    rail.hidden = !visible;
    files.setAttribute('aria-pressed', String(visible));
  }
  files.addEventListener('click', () => showFiles(rail.hidden));
  function openFile(key) {
    closePopovers();
    if (compact.matches) showFiles(false);
    workbench.querySelectorAll('[data-tab-file]').forEach((tab) => {
      const selected = tab.dataset.tabFile === key;
      tab.setAttribute('aria-selected', String(selected));
      document.getElementById('nm2-code-' + tab.dataset.tabFile).hidden = !selected;
    });
    workbench.querySelectorAll('[data-open-file]').forEach((item) => item.classList.toggle('is-active', item.dataset.openFile === key));
  }
  workbench.querySelectorAll('[data-tab-file],[data-open-file],[data-quick-open]').forEach((item) => {
    item.addEventListener('click', () => openFile(item.dataset.tabFile || item.dataset.openFile || item.dataset.quickOpen));
  });

  // Keep the editor usable during the short typing and LED preview.
  const initial = code.innerHTML;
  function resetCompletion() {
    clearInterval(typing);
    code.innerHTML = initial;
    completion.hidden = false;
    led.classList.remove('active', 'steady');
  }
  function complete(write) {
    clearInterval(typing);
    const line = write ? 'HAL_GPIO_WritePin' : 'HAL_GPIO_TogglePin';
    code.innerHTML = '    <span class="tok-f">' + line + '</span>(GPIOC, GPIO_PIN_13' +
      (write ? ', GPIO_PIN_RESET' : '') + ');<button id="retry-code" class="nm-mini-pill" title="重试补全" aria-label="重试补全">↺</button>';
    completion.hidden = true;
    document.getElementById('retry-code').addEventListener('click', resetCompletion);
  }
  completion.querySelectorAll('button').forEach((choice) => {
    choice.addEventListener('click', () => complete(choice.dataset.completeAlt === 'write'));
  });
  let introTimer;
  let pulseTimer;
  function stopIntro() {
    clearInterval(typing);
    clearTimeout(introTimer);
    clearTimeout(pulseTimer);
    action.classList.remove('preview-pulse');
    if (!document.getElementById('retry-code') && completion.hidden) resetCompletion();
  }
  if (!motion.matches) {
    const symbol = code.querySelector('.tok-f');
    const text = symbol.textContent;
    let index = 4;
    symbol.textContent = text.slice(0, index);
    completion.hidden = true;
    typing = setInterval(() => {
      symbol.textContent = text.slice(0, ++index);
      if (index >= text.length) resetCompletion();
    }, 90);
    introTimer = setTimeout(() => {
      complete(false);
      action.classList.add('preview-pulse');
      pulseTimer = setTimeout(() => led.classList.add('active'), 580);
    }, 2550);
    const introListeners = new AbortController();
    for (const event of ['pointerdown', 'keydown', 'wheel', 'touchstart', 'focusin']) {
      document.addEventListener(event, () => {
        introListeners.abort();
        stopIntro();
      }, { passive: true, signal: introListeners.signal });
    }
    motion.addEventListener('change', stopIntro, { once: true });
  }

  function showConsole(visible) {
    output.hidden = !visible;
    terminal.setAttribute('aria-pressed', String(visible));
  }
  const outputs = output.querySelectorAll('[data-output]');
  function switchOutput(key) {
    for (const tab of outputs) {
      const selected = tab.dataset.output === key;
      tab.setAttribute('aria-selected', String(selected));
      document.getElementById('out-' + tab.dataset.output).hidden = !selected;
    }
  }
  outputs.forEach((tab) => tab.addEventListener('click', () => switchOutput(tab.dataset.output)));
  terminal.addEventListener('click', () => showConsole(output.hidden));
  document.getElementById('close-console').addEventListener('click', () => showConsole(false));

  function run() {
    if (busy) return;
    if (!document.getElementById('retry-code')) complete(false);
    showConsole(true);
    switchOutput('build');
    const mode = action.dataset.action;
    const write = code.textContent.includes('WritePin');
    const log = document.getElementById('out-build');
    const rtt = document.getElementById('out-rtt');
    const messages = ['Nodu 模拟终端 · STM32F103C8T6'];
    if (mode !== 'flash') messages.push('arm-none-eabi-gcc  Core/Src/main.c', 'Linking  firmware.elf    6,548 B');
    if (mode !== 'build') messages.push(probe + '  写入并校验固件', write ? '运行中 · PC13 输出低电平' : '运行中 · PC13 每 500 ms 翻转');
    else messages.push('编译完成');
    led.classList.remove('active', 'steady');
    action.classList.add('is-busy');
    action.disabled = true;
    icon.innerHTML = ACTION_ICONS.busy;
    log.replaceChildren();
    function append() {
      const row = document.createElement('div');
      row.textContent = messages.shift();
      log.append(row);
      log.scrollTop = log.scrollHeight;
      if (messages.length) {
        if (motion.matches) append();
        else busy = setTimeout(append, 310);
        return;
      }
      busy = null;
      row.className = 'nm-log-ok';
      action.disabled = false;
      icon.innerHTML = ACTION_ICONS[mode];
      action.classList.remove('is-busy');
      if (mode !== 'build') {
        led.classList.toggle('steady', write);
        led.classList.add('active');
        rtt.textContent = write ? 'GPIOC · PC13 = LOW' : '[00:00.500] LED ON\n[00:01.000] LED OFF\n[00:01.500] LED ON';
      }
    }
    append();
  }
  let longPress;
  let openedByPress = false;
  function openFan() {
    closePopovers();
    fan.hidden = false;
    action.classList.add('is-open');
    action.setAttribute('aria-expanded', 'true');
  }
  action.addEventListener('pointerdown', (event) => {
    if (event.button !== 0) return;
    openedByPress = false;
    longPress = setTimeout(() => { openedByPress = true; openFan(); }, 480);
  });
  for (const event of ['pointerup', 'pointerleave', 'pointercancel']) {
    action.addEventListener(event, () => clearTimeout(longPress));
  }
  action.addEventListener('contextmenu', (event) => { event.preventDefault(); openFan(); });
  action.addEventListener('keydown', (event) => {
    if (event.key === 'ArrowUp') {
      event.preventDefault();
      openFan();
      fan.querySelector('[aria-checked="true"]').focus({ preventScroll: true });
    }
  });
  action.addEventListener('click', () => {
    if (openedByPress) { openedByPress = false; return; }
    if (!fan.hidden) closePopovers();
    else run();
  });
  const choices = fan.querySelectorAll('button');
  choices.forEach((choice) => choice.addEventListener('click', () => {
    const mode = choice.dataset.action;
    openedByPress = false;
    action.dataset.action = mode;
    const label = { build: '编译', flash: '烧录', run: '运行' }[mode];
    action.title = '点击模拟' + label + '，长按或右键切换模式';
    action.setAttribute('aria-label', '模拟' + label + '，长按、右键或按上方向键切换模式');
    icon.innerHTML = ACTION_ICONS[mode];
    choices.forEach((item) => item.setAttribute('aria-checked', String(item === choice)));
    closePopovers();
    action.focus({ preventScroll: true });
  }));
}

/* ==================== 4. Bento 三圆弧交互沙盒 ==================== */
function setupBentoArcSandbox() {
  const sbMainBtn = document.getElementById('sb-main-btn');
  const sbMainSvg = document.getElementById('sb-main-svg');
  const sbBadge = document.getElementById('sb-badge');
  const sbDesc = document.getElementById('sb-desc');
  const sbCircles = Array.from(document.querySelectorAll('[data-sb-action]'));

  function selectSandboxAction(action) {
    const meta = SANDBOX_COPY[action] || SANDBOX_COPY.run;
    if (sbMainBtn) sbMainBtn.dataset.action = action;
    if (sbMainSvg) sbMainSvg.innerHTML = ACTION_ICONS[action] || ACTION_ICONS.run;
    if (sbBadge) sbBadge.textContent = meta.badge;
    if (sbDesc) sbDesc.textContent = meta.desc;
    sbCircles.forEach((btn) => {
      btn.setAttribute('aria-checked', String(btn.getAttribute('data-sb-action') === action));
    });
  }

  sbCircles.forEach((btn) => {
    btn.addEventListener('click', () => {
      selectSandboxAction(btn.getAttribute('data-sb-action') || 'run');
    });
  });

  sbMainBtn?.addEventListener('click', () => {
    const order = ['run', 'build', 'flash'];
    const cur = sbMainBtn.dataset.action || 'run';
    const next = order[(order.indexOf(cur) + 1) % order.length];
    selectSandboxAction(next);
  });
}

/* ==================== 5. Rust 2.0 架构脉冲控制与 CLI/MCP 终端复制 ==================== */
function setupArchAndTerminal() {
  const archCard = document.getElementById('arch-diagram-card');
  const archToggle = document.getElementById('arch-toggle');

  archToggle?.addEventListener('click', () => {
    if (!archCard) return;
    const paused = archCard.classList.toggle('is-paused');
    archToggle.setAttribute('aria-pressed', String(paused));
    archToggle.textContent = paused ? '恢复脉冲' : '暂停脉冲';
  });

  const termTabs = Array.from(document.querySelectorAll('[data-term-tab]'));
  const termPanes = {
    build: document.getElementById('term-pane-build'),
    rtt: document.getElementById('term-pane-rtt'),
    mcp: document.getElementById('term-pane-mcp'),
  };
  const copyBtn = document.getElementById('term-copy-btn');
  let activeTermKey = 'build';

  termTabs.forEach((tab) => {
    tab.addEventListener('click', () => {
      activeTermKey = tab.getAttribute('data-term-tab') || 'build';
      termTabs.forEach((t) => {
        t.setAttribute('aria-selected', String(t === tab));
      });
      Object.entries(termPanes).forEach(([key, pane]) => {
        if (pane) pane.hidden = key !== activeTermKey;
      });
      if (copyBtn) copyBtn.textContent = '复制代码';
    });
  });

  copyBtn?.addEventListener('click', async () => {
    const pane = termPanes[activeTermKey];
    if (!pane) return;
    const raw = (pane.textContent || '')
      .split('\n')
      .map((line) => (line.startsWith('$ ') ? line.slice(2) : line))
      .filter((line, idx) => (activeTermKey === 'mcp' ? true : idx === 0))
      .join('\n')
      .trim();

    try {
      await navigator.clipboard.writeText(raw);
      copyBtn.textContent = '✓ 已复制';
    } catch {
      copyBtn.textContent = '请手动复制';
    }
    window.setTimeout(() => {
      copyBtn.textContent = '复制代码';
    }, 1800);
  });
}

/* ==================== 6. 启动入口 ==================== */
function boot() {
  hydrateSiteConfig();
  setupNavigation();
  setupStudio();
  setupBentoArcSandbox();
  setupArchAndTerminal();

}

if (document.readyState === 'loading') {
  document.addEventListener('DOMContentLoaded', boot, { once: true });
} else {
  boot();
}
