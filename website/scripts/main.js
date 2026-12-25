// SPDX-License-Identifier: MIT
// Nodu · 见微 2.0 旗舰 IDE 官网交互脚本（零外部依赖，原生 ES Module）

import { SITE_CONFIG } from '../config/site.js?v=20261226a';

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

const prefersReducedMotion = () =>
  window.matchMedia && window.matchMedia('(prefers-reduced-motion: reduce)').matches;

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
  const isWindows = ua.includes('win');
  const macCard = document.getElementById('dl-card-macos');
  const winCard = document.getElementById('dl-card-windows');
  const winBtn = document.getElementById('dl-btn-windows');
  const heroDlText = document.getElementById('hero-os-dl-text');

  if (isWindows) {
    winCard?.classList.add('is-recommended');
    if (winBtn) {
      winBtn.classList.remove('btn--ghost');
      winBtn.classList.add('btn--primary');
    }
    if (heroDlText) {
      heroDlText.textContent = '下载 Windows 离线完整包 (x64)';
    }
  } else {
    macCard?.classList.add('is-recommended');
    if (heroDlText) {
      heroDlText.textContent = '下载 macOS 离线完整包 (Apple Silicon)';
    }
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

/* ==================== 3. 1240px 1:1 真实 IDE 主舞台（三步全流程 + 自动演示 + 双主题） ==================== */
function setupMonumentalStage() {
  const ideWindows = Array.from(document.querySelectorAll('[data-ide-window]'));
  const themeButtons = Array.from(document.querySelectorAll('[data-stage-theme]'));
  const toggleThemeBtns = Array.from(document.querySelectorAll('[data-toggle-ide-theme]'));
  const stepTabs = Array.from(document.querySelectorAll('.stage-step[data-step]'));
  const panes = {
    1: document.getElementById('st-pane-1'),
    2: document.getElementById('st-pane-2'),
    3: document.getElementById('st-pane-3'),
  };

  let currentTheme = 'dark';
  let currentStep = 1;
  let autoplayTimers = [];
  let flashTimers = [];
  let isAutoplaying = false;
  let customNameEdited = false;

  // ---------- 3.1 芯片墨 / 丝印白实时主题切换 ----------
  function setIdeTheme(nextTheme) {
    currentTheme = nextTheme === 'light' ? 'light' : 'dark';
    ideWindows.forEach((win) => {
      win.setAttribute('data-ide-theme', currentTheme);
    });
    themeButtons.forEach((btn) => {
      btn.setAttribute('aria-pressed', String(btn.dataset.stageTheme === currentTheme));
    });
  }

  themeButtons.forEach((btn) => {
    btn.addEventListener('click', (e) => {
      e.stopPropagation();
      setIdeTheme(btn.dataset.stageTheme);
    });
  });

  toggleThemeBtns.forEach((btn) => {
    btn.addEventListener('click', (e) => {
      e.stopPropagation();
      setIdeTheme(currentTheme === 'dark' ? 'light' : 'dark');
    });
  });

  // ---------- 3.2 关闭步骤 02 所有浮层与三圆弧 ----------
  const quickPop = document.getElementById('nm2-quick-pop');
  const prefsPop = document.getElementById('nm2-prefs-pop');
  const devPop = document.getElementById('nm2-dev-pop');
  const fanMenu = document.getElementById('nm2-fan');
  const nm2ActionBtn = document.getElementById('nm2-action-btn');
  const nm2SearchBtn = document.getElementById('nm2-search-btn');
  const nm2GearBtn = document.getElementById('nm2-gear-btn');
  const nm2DevBtn = document.getElementById('nm2-dev-btn');
  const nm2FindBtn = document.getElementById('nm2-find-btn');

  function closeAllStagePopovers() {
    if (quickPop) quickPop.hidden = true;
    if (prefsPop) prefsPop.hidden = true;
    if (devPop) devPop.hidden = true;
    if (fanMenu) fanMenu.hidden = true;
    nm2ActionBtn?.classList.remove('is-open');
    nm2SearchBtn?.setAttribute('aria-expanded', 'false');
    nm2GearBtn?.setAttribute('aria-expanded', 'false');
    nm2DevBtn?.setAttribute('aria-pressed', 'false');
    nm2FindBtn?.setAttribute('aria-pressed', 'false');
  }

  document.addEventListener('click', () => {
    closeAllStagePopovers();
  });

  [quickPop, prefsPop, devPop, fanMenu].forEach((pop) => {
    pop?.addEventListener('click', (e) => {
      e.stopPropagation();
    });
  });

  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      closeAllStagePopovers();
    }
  });

  // ---------- 3.3 步骤 03 流式编译烧录与目标板 PC13 点亮动画 ----------
  const nm3ActionBtn = document.getElementById('nm3-action-btn');
  const nm3ActionSvg = document.getElementById('nm3-action-svg');
  const nm3PhasePill = document.getElementById('nm3-phase-pill');
  const nm3LogLines = document.getElementById('nm3-log-lines');
  const nm3StatusDot = document.getElementById('nm3-status-dot');
  const nm3StatusText = document.getElementById('nm3-status-text');
  const pcbBox = document.getElementById('hw-pcb-box');
  const pc13State = document.getElementById('hw-pc13-state');

  function clearFlashTimers() {
    flashTimers.forEach((id) => window.clearTimeout(id));
    flashTimers = [];
  }

  function renderCompletedFlashState() {
    nm3ActionBtn?.classList.remove('is-busy');
    if (nm3ActionSvg) nm3ActionSvg.innerHTML = ACTION_ICONS.run;
    if (nm3PhasePill) {
      nm3PhasePill.style.color = 'var(--ide-ok)';
      nm3PhasePill.textContent = '✓ 编译与烧录完成 (1.42 s)';
    }
    if (nm3LogLines) {
      nm3LogLines.innerHTML = `
        <div>[1/3] Ninja + arm-none-eabi-gcc 14.2.1 (-Os -g3) → build/size-debug/firmware.elf</div>
        <div>[2/3] 校验保留区契约：避开尾部 4 KB (0x0800F000–0x0800FFFF)，已同步生成 Keil .uvprojx</div>
        <div>[3/3] OpenOCD 0.12 · ST-LINK SWD 4000 kHz → 擦除扇区 0..6、写入 6,548 B、CRC 校验一致</div>
        <div class="nm-log-ok">✓ 硬件复位已启动：目标板 PC13 正以 500 ms 周期翻转点亮</div>
      `;
    }
    nm3StatusDot?.classList.remove('is-busy');
    if (nm3StatusText) nm3StatusText.textContent = '目标板运行中 · SWD 4.0 MHz';
    pcbBox?.classList.add('is-blinking');
    if (pc13State) {
      pc13State.style.color = 'var(--nd-signal)';
      pc13State.textContent = '500 ms 周期闪烁';
    }
  }

  function runStep3FlashSequence() {
    clearFlashTimers();

    // 切回「构建与下载」标签以便完整观察烧录流
    activateBottomTab('build');

    if (prefersReducedMotion()) {
      renderCompletedFlashState();
      return;
    }

    nm3ActionBtn?.classList.add('is-busy');
    if (nm3ActionSvg) nm3ActionSvg.innerHTML = ACTION_ICONS.busy;
    if (nm3PhasePill) {
      nm3PhasePill.style.color = 'var(--ide-accent)';
      nm3PhasePill.textContent = '正在增量编译与擦写芯片…';
    }
    nm3StatusDot?.classList.add('is-busy');
    if (nm3StatusText) nm3StatusText.textContent = 'nodu-probe 独占烧录中…';
    pcbBox?.classList.remove('is-blinking');
    if (pc13State) {
      pc13State.style.color = 'var(--ide-muted)';
      pc13State.textContent = 'SWD 复位擦写中…';
    }

    if (nm3LogLines) {
      nm3LogLines.innerHTML =
        '<div>[1/3] Ninja + arm-none-eabi-gcc 14.2.1 (-Os -g3) → 正在编译 Core/Src/main.c…</div>';
    }

    flashTimers.push(
      window.setTimeout(() => {
        if (!nm3LogLines) return;
        nm3LogLines.innerHTML = `
          <div>[1/3] Ninja + arm-none-eabi-gcc 14.2.1 (-Os -g3) → build/size-debug/firmware.elf</div>
          <div>[2/3] 校验保留区契约：避开尾部 4 KB (0x0800F000–0x0800FFFF)，已同步生成 Keil .uvprojx</div>
        `;
      }, 280)
    );

    flashTimers.push(
      window.setTimeout(() => {
        if (!nm3LogLines) return;
        nm3LogLines.innerHTML = `
          <div>[1/3] Ninja + arm-none-eabi-gcc 14.2.1 (-Os -g3) → build/size-debug/firmware.elf</div>
          <div>[2/3] 校验保留区契约：避开尾部 4 KB (0x0800F000–0x0800FFFF)，已同步生成 Keil .uvprojx</div>
          <div>[3/3] OpenOCD 0.12 · ST-LINK SWD 4000 kHz → 擦除扇区 0..6、写入 6,548 B、CRC 校验一致</div>
        `;
      }, 580)
    );

    flashTimers.push(
      window.setTimeout(() => {
        renderCompletedFlashState();
      }, 920)
    );
  }

  // ---------- 3.4 三步舞台切换与自动演示控制 ----------
  const autoplayBtn = document.getElementById('stage-autoplay-btn');
  const autoplayIcon = document.getElementById('stage-autoplay-icon');
  const autoplayLabel = document.getElementById('stage-autoplay-label');
  const heroAutoplayCta = document.getElementById('hero-autoplay-cta');

  function stopAutoplay() {
    autoplayTimers.forEach((id) => window.clearTimeout(id));
    autoplayTimers = [];
    isAutoplaying = false;
    if (autoplayBtn) {
      autoplayBtn.classList.remove('is-playing');
      autoplayBtn.setAttribute('aria-pressed', 'false');
    }
    if (autoplayIcon) autoplayIcon.textContent = '▶';
    if (autoplayLabel) autoplayLabel.textContent = '自动演示';
  }

  function activateStageStep(stepNum, { fromAutoplay = false, animateFlash = true } = {}) {
    if (!fromAutoplay && isAutoplaying) {
      stopAutoplay();
    }
    currentStep = Number(stepNum);
    closeAllStagePopovers();

    stepTabs.forEach((tab) => {
      const matched = Number(tab.dataset.step) === currentStep;
      tab.setAttribute('aria-selected', String(matched));
    });

    Object.entries(panes).forEach(([num, pane]) => {
      if (!pane) return;
      pane.hidden = Number(num) !== currentStep;
    });

    if (currentStep === 3) {
      if (animateFlash) {
        runStep3FlashSequence();
      } else {
        renderCompletedFlashState();
      }
    } else {
      clearFlashTimers();
    }
  }

  stepTabs.forEach((tab) => {
    tab.addEventListener('click', () => {
      activateStageStep(Number(tab.dataset.step));
    });
  });

  document.querySelectorAll('[data-goto-step]').forEach((btn) => {
    btn.addEventListener('click', () => {
      activateStageStep(Number(btn.getAttribute('data-goto-step')));
    });
  });

  // ---------- 3.5 步骤 01：新建项目表单联动 ----------
  const nameInput = document.getElementById('np-name-input');
  const locInput = document.getElementById('np-loc-input');
  const mcuInput = document.getElementById('np-mcu-input');
  const chipButtons = Array.from(document.querySelectorAll('[data-chip-preset]'));
  const resetBtn = document.getElementById('np-reset-btn');
  const submitBtn = document.getElementById('np-submit-btn');

  function syncProjectIdentity() {
    const projName = (nameInput?.value || '').trim() || 'hello-stm32f103';
    const mcuName = (mcuInput?.value || '').trim() || 'STM32F103C8T6';
    if (locInput) {
      locInput.value = `~/Projects/${projName}`;
    }
    document.querySelectorAll('[data-sync-proj]').forEach((el) => {
      el.textContent = projName;
    });
    document.querySelectorAll('[data-sync-mcu]').forEach((el) => {
      el.textContent = mcuName;
    });
  }

  nameInput?.addEventListener('input', () => {
    customNameEdited = true;
    syncProjectIdentity();
  });

  mcuInput?.addEventListener('input', () => {
    syncProjectIdentity();
  });

  chipButtons.forEach((btn) => {
    btn.addEventListener('click', () => {
      if (isAutoplaying) stopAutoplay();
      chipButtons.forEach((b) => b.classList.remove('is-selected'));
      btn.classList.add('is-selected');
      const preset = btn.dataset.chipPreset || 'STM32F103';
      const mcu = btn.dataset.mcu || 'STM32F103C8T6';
      if (mcuInput) mcuInput.value = mcu;
      if (!customNameEdited && nameInput) {
        nameInput.value = `hello-${preset.toLowerCase()}`;
      }
      syncProjectIdentity();
    });
  });

  resetBtn?.addEventListener('click', () => {
    if (isAutoplaying) stopAutoplay();
    customNameEdited = false;
    if (nameInput) nameInput.value = 'hello-stm32f103';
    if (mcuInput) mcuInput.value = 'STM32F103C8T6';
    chipButtons.forEach((b) => {
      b.classList.toggle('is-selected', b.dataset.chipPreset === 'STM32F103');
    });
    resetClangdState();
    syncProjectIdentity();
  });

  submitBtn?.addEventListener('click', () => {
    syncProjectIdentity();
    activateStageStep(2);
  });

  // ---------- 3.6 步骤 02：极简模式文件切换、clangd 补全、浮层与三圆弧 ----------
  const explorer = document.getElementById('nm2-explorer');
  const filesBtn = document.getElementById('nm2-files-btn');
  const outBtn = document.getElementById('nm2-out-btn');
  const codeMain = document.getElementById('nm2-code-main');
  const codeJson = document.getElementById('nm2-code-json');
  const activeCodeSpan = document.getElementById('nm2-active-code');
  const clangdBox = document.getElementById('nm2-clangd');
  const completeBtn = document.getElementById('nm2-complete-btn');
  const nm2ActionSvg = document.getElementById('nm2-action-svg');
  const fanTrigger = document.getElementById('nm2-fan-trigger');
  const runTrigger = document.getElementById('nm2-run-trigger');
  const jumpProBtn = document.getElementById('nm2-jump-pro');

  function openEditorFile(fileKey) {
    const isJson = fileKey === 'json';
    if (codeMain) codeMain.hidden = isJson;
    if (codeJson) codeJson.hidden = !isJson;
    document.querySelectorAll('[data-tab-file]').forEach((tab) => {
      tab.setAttribute('aria-selected', String(tab.getAttribute('data-tab-file') === fileKey));
    });
    document.querySelectorAll('[data-open-file]').forEach((item) => {
      item.classList.toggle('is-active', item.getAttribute('data-open-file') === fileKey);
    });
  }

  document.querySelectorAll('[data-open-file]').forEach((btn) => {
    btn.addEventListener('click', () => openEditorFile(btn.getAttribute('data-open-file')));
  });
  document.querySelectorAll('[data-tab-file]').forEach((btn) => {
    btn.addEventListener('click', () => openEditorFile(btn.getAttribute('data-tab-file')));
  });
  document.querySelectorAll('[data-quick-open]').forEach((btn) => {
    btn.addEventListener('click', () => {
      openEditorFile(btn.getAttribute('data-quick-open'));
      closeAllStagePopovers();
    });
  });

  filesBtn?.addEventListener('click', () => {
    if (!explorer) return;
    const nextVisible = explorer.hidden;
    explorer.hidden = !nextVisible;
    filesBtn.setAttribute('aria-pressed', String(nextVisible));
  });

  function togglePopover(pop, trigger, attrName) {
    const willOpen = pop ? pop.hidden : false;
    closeAllStagePopovers();
    if (pop && willOpen) {
      pop.hidden = false;
      trigger?.setAttribute(attrName, 'true');
    }
  }

  nm2SearchBtn?.addEventListener('click', (e) => {
    e.stopPropagation();
    togglePopover(quickPop, nm2SearchBtn, 'aria-expanded');
  });

  nm2FindBtn?.addEventListener('click', (e) => {
    e.stopPropagation();
    togglePopover(quickPop, nm2FindBtn, 'aria-pressed');
  });

  nm2GearBtn?.addEventListener('click', (e) => {
    e.stopPropagation();
    togglePopover(prefsPop, nm2GearBtn, 'aria-expanded');
  });

  nm2DevBtn?.addEventListener('click', (e) => {
    e.stopPropagation();
    togglePopover(devPop, nm2DevBtn, 'aria-pressed');
  });

  outBtn?.addEventListener('click', () => {
    activateStageStep(3);
  });

  jumpProBtn?.addEventListener('click', () => {
    closeAllStagePopovers();
    document.getElementById('pro-cli')?.scrollIntoView({ behavior: 'smooth' });
  });

  // 设备弹层烧录通道切换
  const probeSegBtns = Array.from(document.querySelectorAll('#nm2-probe-seg button[data-probe]'));
  const probeStatus = document.getElementById('nm2-probe-status');
  const statusProbe = document.getElementById('nm2-status-probe');

  probeSegBtns.forEach((btn) => {
    btn.addEventListener('click', () => {
      const probe = btn.dataset.probe || 'ST-LINK V2';
      probeSegBtns.forEach((b) => b.setAttribute('aria-pressed', String(b === btn)));
      if (probe === '串口 ISP') {
        if (probeStatus) probeStatus.textContent = 'USART1 115200 bps 就绪';
        if (statusProbe) statusProbe.textContent = '串口 ISP 已就绪';
      } else {
        if (probeStatus) probeStatus.textContent = 'SWD 4.0 MHz 在线';
        if (statusProbe) statusProbe.textContent = 'ST-LINK V2 已就绪';
      }
    });
  });

  // clangd 点击补全与还原
  function resetClangdState() {
    if (activeCodeSpan) {
      activeCodeSpan.innerHTML =
        '    <span class="tok-f">HAL_GPIO_Tog</span><span style="border-left: 2px solid var(--nd-blue); margin-left: 1px;">&nbsp;</span>';
    }
    if (clangdBox) clangdBox.hidden = false;
  }

  function applyClangdCompletion(kind = 'toggle') {
    if (!activeCodeSpan) return;
    const expr =
      kind === 'write'
        ? '<span class="tok-f">HAL_GPIO_WritePin</span>(GPIOC, GPIO_PIN_13, GPIO_PIN_RESET);'
        : '<span class="tok-f">HAL_GPIO_TogglePin</span>(GPIOC, GPIO_PIN_13);';
    activeCodeSpan.innerHTML = `    ${expr} <button type="button" class="nm-mini-pill" id="nm2-undo-complete" style="margin-left: 8px; padding: 0 6px; font-family: var(--font-sans); font-size: 11px;">↺ 重试补全</button>`;
    if (clangdBox) clangdBox.hidden = true;
    document.getElementById('nm2-undo-complete')?.addEventListener('click', (e) => {
      e.stopPropagation();
      resetClangdState();
    });
  }

  completeBtn?.addEventListener('click', () => applyClangdCompletion('toggle'));
  document.querySelectorAll('[data-complete-alt]').forEach((btn) => {
    btn.addEventListener('click', () => applyClangdCompletion('write'));
  });

  // 1:1 左下角 44px 圆钮（短按执行、长按 480ms 或右键展开 76px 三圆弧、圆弧仅切换模式不直接执行）
  let longPressTimer = 0;
  let openedByLongPress = false;

  function openRadialFan() {
    closeAllStagePopovers();
    if (fanMenu) fanMenu.hidden = false;
    nm2ActionBtn?.classList.add('is-open');
  }

  function setStagePrimaryAction(action) {
    if (!nm2ActionBtn || !nm2ActionSvg) return;
    nm2ActionBtn.dataset.action = action;
    nm2ActionSvg.innerHTML = ACTION_ICONS[action] || ACTION_ICONS.run;
    fanMenu?.querySelectorAll('.nm-fan-circle').forEach((circle) => {
      circle.setAttribute('aria-checked', String(circle.getAttribute('data-action') === action));
    });
  }

  nm2ActionBtn?.addEventListener('pointerdown', (e) => {
    if (e.button !== 0) return;
    openedByLongPress = false;
    window.clearTimeout(longPressTimer);
    longPressTimer = window.setTimeout(() => {
      openedByLongPress = true;
      openRadialFan();
    }, 480);
  });

  ['pointerup', 'pointerleave', 'pointercancel'].forEach((evt) => {
    nm2ActionBtn?.addEventListener(evt, () => {
      window.clearTimeout(longPressTimer);
    });
  });

  nm2ActionBtn?.addEventListener('contextmenu', (e) => {
    e.preventDefault();
    e.stopPropagation();
    openRadialFan();
  });

  nm2ActionBtn?.addEventListener('click', (e) => {
    e.stopPropagation();
    if (openedByLongPress) {
      openedByLongPress = false;
      return;
    }
    if (fanMenu && !fanMenu.hidden) {
      closeAllStagePopovers();
      return;
    }
    applyClangdCompletion('toggle');
    activateStageStep(3);
  });

  fanMenu?.querySelectorAll('.nm-fan-circle').forEach((circle) => {
    circle.addEventListener('click', (e) => {
      e.stopPropagation();
      const nextAction = circle.getAttribute('data-action') || 'run';
      setStagePrimaryAction(nextAction);
      closeAllStagePopovers();
    });
  });

  fanTrigger?.addEventListener('click', (e) => {
    e.stopPropagation();
    if (fanMenu && !fanMenu.hidden) {
      closeAllStagePopovers();
    } else {
      openRadialFan();
    }
  });

  runTrigger?.addEventListener('click', () => {
    applyClangdCompletion('toggle');
    activateStageStep(3);
  });

  // ---------- 3.7 步骤 03 底部面板三标签切换与重放 ----------
  const bottomTabs = Array.from(document.querySelectorAll('[data-b-tab]'));
  const bottomPanes = {
    build: document.getElementById('nm3-bpane-build'),
    rtt: document.getElementById('nm3-bpane-rtt'),
    size: document.getElementById('nm3-bpane-size'),
  };

  function activateBottomTab(key) {
    bottomTabs.forEach((t) => {
      t.setAttribute('aria-selected', String(t.getAttribute('data-b-tab') === key));
    });
    Object.entries(bottomPanes).forEach(([k, pane]) => {
      if (pane) pane.hidden = k !== key;
    });
  }

  bottomTabs.forEach((tab) => {
    tab.addEventListener('click', () => {
      if (isAutoplaying) stopAutoplay();
      activateBottomTab(tab.getAttribute('data-b-tab') || 'build');
    });
  });

  document.getElementById('nm3-replay-btn')?.addEventListener('click', () => {
    if (isAutoplaying) stopAutoplay();
    runStep3FlashSequence();
  });

  nm3ActionBtn?.addEventListener('click', () => {
    if (isAutoplaying) stopAutoplay();
    runStep3FlashSequence();
  });

  // ---------- 3.8 一键自动演示三步全流程 ----------
  function startAutoplay() {
    stopAutoplay();
    isAutoplaying = true;
    if (autoplayBtn) {
      autoplayBtn.classList.add('is-playing');
      autoplayBtn.setAttribute('aria-pressed', 'true');
    }
    if (autoplayIcon) autoplayIcon.textContent = '■';
    if (autoplayLabel) autoplayLabel.textContent = '演示中（点击停止）';

    resetClangdState();
    openEditorFile('main');
    activateStageStep(1, { fromAutoplay: true });

    const step2Delay = prefersReducedMotion() ? 600 : 1700;
    const completeDelay = prefersReducedMotion() ? 1100 : 3000;
    const fanDelay = prefersReducedMotion() ? 1500 : 4100;
    const step3Delay = prefersReducedMotion() ? 2000 : 5300;
    const finishDelay = prefersReducedMotion() ? 2400 : 6800;

    autoplayTimers.push(
      window.setTimeout(() => {
        activateStageStep(2, { fromAutoplay: true });
      }, step2Delay)
    );

    autoplayTimers.push(
      window.setTimeout(() => {
        applyClangdCompletion('toggle');
      }, completeDelay)
    );

    autoplayTimers.push(
      window.setTimeout(() => {
        openRadialFan();
      }, fanDelay)
    );

    autoplayTimers.push(
      window.setTimeout(() => {
        activateStageStep(3, { fromAutoplay: true, animateFlash: true });
      }, step3Delay)
    );

    autoplayTimers.push(
      window.setTimeout(() => {
        stopAutoplay();
        if (autoplayLabel) autoplayLabel.textContent = '重新演示';
      }, finishDelay)
    );
  }

  autoplayBtn?.addEventListener('click', () => {
    if (isAutoplaying) {
      stopAutoplay();
    } else {
      startAutoplay();
    }
  });

  heroAutoplayCta?.addEventListener('click', () => {
    document.getElementById('stage-anchor')?.scrollIntoView({ behavior: 'smooth', block: 'start' });
    startAutoplay();
  });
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
  setupMonumentalStage();
  setupBentoArcSandbox();
  setupArchAndTerminal();

  requestAnimationFrame(() => {
    document.documentElement.classList.add('m-entered');
  });
}

if (document.readyState === 'loading') {
  document.addEventListener('DOMContentLoaded', boot, { once: true });
} else {
  boot();
}
