// 设计示意图的拼装函数：窗口外壳、工具栏、侧栏、编辑器、底部面板、状态栏。只用于出图。
'use strict';

const FIGS = [];
const fig = (id, title, html, theme = 'dark') => FIGS.push({ id, title, html, theme });

const esc = s => String(s).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
const I = (name, cls = '') => `<i class="codicon codicon-${name} ${cls}"></i>`;
const kbd = keys => keys.split('+').map(k => `<span class="kbd">${k}</span>`).join(' ');
const NEW = '<span class="tag-new">新</span>';

const LOGO = `<svg viewBox="21.75 21.75 56.5 69" width="22" height="26"><path fill="none" stroke="#FFC23D" stroke-width="17.5" stroke-linejoin="round" d="M31.5 50A18.5 18.5 0 0 1 68.5 50"/><g fill="none" stroke="currentColor" stroke-width="17.5"><path d="M31.5 54.5V81M68.5 54.5V72"/></g><circle cx="31.5" cy="81" r="8.75" fill="currentColor"/><circle cx="68.5" cy="72" r="8.75" fill="currentColor"/></svg>`;
const svg = d => `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round">${d}</svg>`;
// 与产品现有的编译 / 烧录 / 运行图标一致（nodu-minimal-action.tsx）
const ICON = {
    build: svg('<path d="M11 2.58a2 2 0 0 1 2 0l7 4.04a2 2 0 0 1 1 1.73v7.3a2 2 0 0 1-1 1.73l-7 4.04a2 2 0 0 1-2 0l-7-4.04a2 2 0 0 1-1-1.73v-7.3a2 2 0 0 1 1-1.73Z"/><path d="m3.4 7.1 8.6 5 8.6-5M12 12v9.7"/>'),
    flash: svg('<path d="M12 3v12m-4-4 4 4 4-4M4 15v4a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-4"/>'),
    run: svg('<path d="M8.15 4.7 19.1 11.45Q20 12 19.1 12.55L8.15 19.3Q7 20 7 18.65V5.35Q7 4 8.15 4.7Z"/>'),
    stop: svg('<rect x="6" y="6" width="12" height="12" rx="2"/>'),
};

// ---------- C 语法着色 ----------
const KW = new Set('static const if else while for return int void char unsigned struct typedef true false break continue switch case sizeof extern volatile'.split(' '));
const TY = /^(u?int(8|16|32|64)_t|size_t|bool|SensorData|GPIO_TypeDef|UART_HandleTypeDef|HAL_StatusTypeDef)$/;
function hl(s) {
    let out = '', i = 0;
    const push = (c, t) => { out += c ? `<span class="s-${c}">${esc(t)}</span>` : esc(t); };
    while (i < s.length) {
        const r = s.slice(i); let m;
        if ((m = r.match(/^\/\*.*?\*\//)) || (m = r.match(/^\/\/.*/))) { push('c', m[0]); }
        else if ((m = r.match(/^"(?:[^"\\]|\\.)*"/))) { push('s', m[0]); }
        else if ((m = r.match(/^#\s*\w+/))) { push('k', m[0]); }
        else if ((m = r.match(/^(0x[0-9A-Fa-f]+|\d+)[uUlL]*\b/))) { push('n', m[0]); }
        else if ((m = r.match(/^[A-Za-z_]\w*/))) {
            const w = m[0], next = s.slice(i + w.length);
            push(KW.has(w) ? 'k' : TY.test(w) ? 't' : /^\s*\(/.test(next) ? 'f' : '', w);
        } else { m = [r[0]]; push(/[{}()[\];,]/.test(r[0]) ? 'p' : '', r[0]); }
        i += m[0].length;
    }
    return out;
}

const SRC = {
    'main.c': [28, `/* USER CODE BEGIN PV */
static uint32_t tick_ms;
static uint8_t rx_buf[64];
static SensorData sensor;
/* USER CODE END PV */

int main(void)
{
    HAL_Init();
    SystemClock_Config();
    MX_GPIO_Init();
    MX_USART1_UART_Init();
    sensor_init(&sensor);

    while (1) {
        if (HAL_GetTick() - tick_ms >= 500) {
            tick_ms = HAL_GetTick();
            HAL_GPIO_TogglePin(LED_GPIO_Port, LED_Pin);
            sensor_read(&sensor);
            printf("T=%d H=%d\\r\\n", sensor.temp, sensor.humi);
        }
    }
}`],
    'sensor.c': [10, `#include "sensor.h"
#include "dht11.h"

/* 读取一次温湿度，校验失败时累加错误计数 */
bool sensor_read(SensorData *out)
{
    uint8_t raw[5] = {0};
    uint32_t start = HAL_GetTick();

    if (!dht11_read_raw(raw)) {
        out->error_count++;
        return false;
    }
    uint8_t sum = raw[0] + raw[1] + raw[2] + raw[3];
    if (sum != raw[4]) {
        out->error_count++;
        return false;
    }
    out->humi = raw[0];
    out->temp = raw[2];
    out->updated_ms = start;
    return true;
}`],
    'dht11.c': [36, `/* 读取 5 字节原始数据：湿度、温度与校验和 */

bool dht11_read_raw(uint8_t *raw)
{
    volatile uint32_t *cfg = (uint32_t *)0x40023C10;

    dht11_start();
    if (!wait_level(GPIO_PIN_RESET, 100)) {
        return false;
    }
    for (int i = 0; i < 5; i++) {
        raw[i] = read_byte();
        *cfg |= raw[i];
    }
    return true;
}`],
};

const gsvg = (inner, cls) => `<svg class="g ${cls}" viewBox="0 0 16 16">${inner}</svg>`;
const DOT = '<circle cx="8" cy="8" r="5" fill="currentColor"/>';
const ARROW = 'M2.5 4.2h6.3L13.6 8l-4.8 3.8H2.5z';
const GLYPH = {
    on: gsvg(DOT, 'bp'), off: gsvg(DOT, 'bp off'), hint: gsvg(DOT, 'bp hint'),
    cond: gsvg(DOT + '<path d="M5.4 6.6h5.2M5.4 9.4h5.2" stroke="var(--editor)" stroke-width="1.4"/>', 'bp'),
    unv: gsvg('<circle cx="8" cy="8" r="4.3" fill="none" stroke="currentColor" stroke-width="1.4"/>', 'bp unv'),
    cur: gsvg(`<path d="${ARROW}" fill="currentColor"/>`, 'arrow'),
    // 当前行同时有断点：箭头轮廓里放红点
    curbp: gsvg('<path d="M1.2 2.8h8.2L15 8l-5.6 5.2H1.2z" fill="none" stroke="var(--accent)" stroke-width="1.4" stroke-linejoin="round"/><circle cx="6.4" cy="8" r="2.7" fill="var(--error)"/>', ''),
    frame: gsvg(`<path d="${ARROW}" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/>`, 'arrow frame'),
    fault: I('error', 'flt'),
};
/**
 * 代码区。opts: from / to 行号范围，dedent 去掉的行首空格数，extra 叠加的 HTML。marks: { 行号: { g: 槽位图标 key, cls: 'cur' | 'frame' | 'fault', ann: 右侧标注, n: 标注编号, after: 行后插入的 HTML } }
 */
function code(file, marks = {}, opts = {}) {
    const [start, text] = SRC[file];
    const from = opts.from ?? start, to = opts.to ?? 9999;
    const rows = text.split('\n').map((raw, i) => {
        const n = start + i; if (n < from || n > to) { return ''; }
        const line = raw.slice(Math.min(opts.dedent || 0, raw.length - raw.trimStart().length));
        const m = marks[n] || {};
        return `<div class="ln ${m.cls || ''}"><span class="gm">${m.g ? GLYPH[m.g] : ''}</span><span class="no">${n}</span><span class="tx">${hl(line)}${m.n ? `<span class="anchor" data-n="${m.n}" data-np="m"></span>` : ''}</span>${m.ann ? `<span class="ann">${m.ann}</span>` : ''}</div>${m.after || ''}`;
    }).join('');
    return `<div class="code"${opts.style ? ` style="${opts.style}"` : ''}>${rows}${opts.extra || ''}</div>`;
}

// ---------- 工具栏 ----------
const act = (cls, inner, attr = '') => `<span class="act ${cls}"${attr}>${inner}</span>`;
/** state: idle | prep | run | stop */
function actions(state, n = {}) {
    const a = k => n[k] ? ` data-n="${n[k]}" data-np="u"` : '';
    if (state === 'idle') {
        return `<span class="acts"${a('group')}>${act('build', ICON.build)}${act('flash', ICON.flash)}${act('run', ICON.run)}${act('debug', I('debug-alt'), a('debug'))}${act('dis', ICON.stop)}</span>`;
    }
    if (state === 'prep') {
        return `<span class="acts"${a('group')}>${act('dis', ICON.build)}${act('dis', ICON.flash)}${act('dis', ICON.run)}${act('dis', I('debug-alt'))}${act('stop', ICON.stop)}</span>`;
    }
    const run = state === 'run', d = run ? 'dis' : '';
    return `<span class="acts"${a('group')}>${run ? act('', I('debug-pause')) : act('run', I('debug-continue'))}${act(d, I('debug-step-over'))}${act(d, I('debug-step-into'))}${act(d, I('debug-step-out'))}${act('', I('debug-restart'))}${act('stop', I('debug-stop'))}</span>`;
}
function proToolbar(state, n = {}) {
    const dot = state === 'idle' ? 'ok' : state === 'prep' ? 'busy' : 'ok';
    return `<span class="chip"><span class="dot ${dot}"></span>STM32F103C8T6<span class="muted">ST-LINK</span>${I('chevron-down')}</span>${actions(state, n)}
        <span class="teach">AI 教学<span class="sw"><i></i></span></span>${act('', I('ellipsis'))}${act('', I('settings-gear'))}`;
}
function titlebar(mode, right = '') {
    return `<div class="tb"><span class="lights"><i></i><i></i><i></i></span><span class="cmd">${I('search')}f103-uart-demo</span><span class="tb-r">${right}</span></div>`;
}

// ---------- 活动栏 / 功能栏 ----------
function activityBar(active, n = {}) {
    const it = (key, icon, badge = '') => `<span class="it ${active === key ? 'on' : ''}"${n[key] ? ` data-n="${n[key]}"` : ''}>${I(icon)}${badge}</span>`;
    return `<div class="ab"><span class="logo">${LOGO}</span>${it('files', 'files')}${it('search', 'search')}${it('debug', 'debug-alt')}</div>`;
}
/** 简洁模式功能栏。primary: build | flash | run | stop；debugIcon: 会话期间才出现的调试图标 */
function rail(active, primary = 'run', debugIcon = false, extra = '') {
    const it = (key, icon) => `<span class="it ${active === key ? 'on' : ''}">${I(icon)}</span>`;
    const tone = primary === 'stop' ? 'error' : primary;
    return `<div class="ab"><span class="logo">${LOGO}</span>${it('files', 'folder')}${it('search', 'search')}${it('device', 'circuit-board')}${it('terminal', 'terminal')}${debugIcon ? it('debug', 'debug-alt') : ''}
        <span class="sp"></span>${extra}<span class="pri-act" data-pri style="--tone: var(--${tone})">${ICON[primary]}</span></div>`;
}

// ---------- 侧栏 ----------
const sec = (title, body, o = {}) => `<div class="sec-h"${o.n ? ` data-n="${o.n}" data-np="r"` : ''}>${I(o.open === false ? 'chevron-right' : 'chevron-down')}${title}${o.cnt ? `<span class="cnt">${o.cnt}</span>` : ''}${o.tail ? `<span class="tail">${o.tail}</span>` : ''}${o.acts ? `<span class="acts-s">${o.acts.map(a => I(a)).join('')}</span>` : ''}</div>${o.open === false ? '' : `<div class="sec-b ${o.stale ? 'stale' : ''}">${body}</div>`}`;
/** 树行。d: 缩进层级；tw: 'open' | 'closed' | ''（无展开箭头） */
const row = (d, tw, inner, cls = '') => `<div class="row ${cls}" style="--d:${d}">${tw === 'open' ? I('chevron-down') : tw === 'closed' ? I('chevron-right') : '<span class="tw"></span>'}${inner}</div>`;
const kv = (k, v, chg = false) => `<span class="k">${k}:</span><span class="v ${chg ? 'chg' : ''}">${v}</span>`;
const cb = on => `<span class="cb ${on ? 'on' : ''}">${on ? I('check') : ''}</span>`;
const bpRow = (state, where, o = {}) => `<div class="row ${o.cls || ''}" style="--d:0">${cb(state !== 'off')}<span class="bpg">${GLYPH[state]}</span><span${state === 'off' ? ' class="muted"' : ''}>${where}</span>${o.why ? `<span class="why">${o.why}</span>` : ''}</div>`;

const BPS = bpRow('on', 'sensor.c:24') + bpRow('on', 'main.c:39') + bpRow('cond', 'main.c:47', { why: 'sensor.temp &gt; 30' }) + bpRow('off', 'dht11.c:52');
const secBreakpoints = (o = {}) => sec('断点', o.body || BPS, { cnt: o.cnt || '3/6', acts: ['activate-breakpoints', 'close-all'], n: o.n });
const VARS = row(0, 'closed', kv('out', '0x20000048')) + row(0, 'closed', kv('raw', '[5]')) + row(0, '', kv('start', '13004')) + row(0, '', kv('sum', '87', true));
const WATCH = row(0, '', kv('sensor.error_count', '3')) + row(0, '', kv('tick_ms', '12500')) + row(0, '', kv('rx_buf[0]', "0x54 'T'"));
const STACK = row(0, '', `<span class="k">sensor_read</span><span class="loc">sensor.c:24</span>`, 'sel') + row(0, '', `<span class="k">main</span><span class="loc">main.c:46</span>`);

function explorer() {
    const d = (depth, name, open) => `<div class="row" style="--d:${depth}">${I(open ? 'chevron-down' : 'chevron-right')}<span>${name}</span></div>`;
    const f = (depth, name, cls = '') => `<div class="row ${cls}" style="--d:${depth}"><span class="tw"></span><span>${name}</span></div>`;
    return `<div class="side"><div class="side-h">资源管理器</div><div class="tree">
        ${d(0, 'f103-uart-demo', true)}${d(1, 'Core', true)}${d(2, 'Inc', false)}${d(2, 'Src', true)}
        ${f(3, 'dht11.c')}${f(3, 'main.c', 'sel')}${f(3, 'sensor.c')}${f(3, 'stm32f1xx_it.c')}
        ${d(1, 'Drivers', false)}${d(1, 'MDK-ARM', false)}${f(1, 'CMakeLists.txt')}${f(1, 'nodu.json')}</div></div>`;
}
/** 调试侧栏。top: 侧栏顶部内容（状态行、卡片）；sections: 区块 HTML */
function debugSide(top, sections, cls = '') {
    return `<div class="side ${cls}"><div class="side-h">调试</div>${top}${sections}</div>`;
}
const pausedSections = (n = {}) => sec('变量', VARS, { n: n.vars }) + sec('监视', WATCH, { acts: ['add'] }) + sec('调用栈', STACK, { tail: '断点命中' }) + secBreakpoints({ n: n.bps }) + sec('寄存器', '', { open: false });

// ---------- 编辑器标签 / 底部面板 / 状态栏 ----------
const tabs = (...items) => `<div class="tabs">${items.map(t => `<span class="tab ${t.on ? 'on' : ''}">${t.icon ? I(t.icon) : '<span class="ci">C</span>'}${t.name}${t.on ? I('close') : ''}</span>`).join('')}</div>`;
/** 底部面板。debugging: 是否显示「内存」标签 */
function bottom(active, body, o = {}) {
    const names = ['构建与下载', '串口监视', '串口曲线', '终端', '问题', ...(o.debugging ? ['内存'] : [])];
    const tab = name => `<span class="bt ${name === active ? 'on' : ''}"${o.n && o.n[name] ? ` data-n="${o.n[name]}" data-np="t"` : ''}>${name}${name === '问题' && o.problems ? `<span class="n">${o.problems}</span>` : ''}</span>`;
    return `<div class="bpn" style="height:${o.h || 200}px"><div class="bp-h">${names.map(tab).join('')}<span class="bp-a">${(o.acts || []).map(a => I(a)).join('')}${I('chevron-up')}${I('close')}</span></div>${body}</div>`;
}
const BUILD_LOG = `<div class="bp-b">[编译] f103-uart-demo · Debug
[1/3] Building C object Core/Src/main.c.obj
[2/3] Linking C executable f103-uart-demo.elf
[3/3] 生成 f103-uart-demo.bin
Flash 2.2 KB / 64 KB (3.4%) · RAM 1.6 KB / 20 KB (8.0%)
<span class="c-ok">编译完成，用时 1.8 s</span></div>`;
const SERIAL_LOG = `<div class="bp-bar"><span class="dot ok"></span>COM3 · 115200<span class="grow"></span>时间戳　自动滚动</div><div class="bp-b">T=26 H=58
T=26 H=58
T=26 H=57
T=26 H=58
T=27 H=58</div>`;
function memoryBody() {
    const text = 'T=26 H=58\r\nT=26 H=58\r\nT=26 H=57\r\nT=27 H=5';
    const bytes = Array.from({ length: 64 }, (_, i) => i < text.length ? text.charCodeAt(i) : 0);
    const changed = new Set([33, 34, 35, 36, 37, 38, 39, 40]);
    let rows = '';
    for (let r = 0; r < 4; r++) {
        const slice = bytes.slice(r * 16, r * 16 + 16);
        const hex = slice.map((b, i) => { const h = b.toString(16).toUpperCase().padStart(2, '0'); return (changed.has(r * 16 + i) ? `<span class="chg">${h}</span>` : h) + (i === 7 ? '  ' : ' '); }).join('');
        const asc = slice.map((b, i) => { const c = b >= 32 && b < 127 ? esc(String.fromCharCode(b)) : '.'; return changed.has(r * 16 + i) ? `<span class="chg">${c}</span>` : c; }).join('');
        rows += `<span class="a">${(0x20000008 + r * 16).toString(16).toUpperCase().padStart(8, '0')}</span><span class="b">${hex}</span><span class="t">${asc}</span>`;
    }
    return `<div class="bp-bar"><span>地址或表达式</span><span class="inp sm mono" style="width:190px">&amp;rx_buf</span><span class="mono">0x20000008</span><span style="margin-left:12px">长度</span><span class="inp sm mono" style="width:76px">64${I('chevron-down')}</span></div><div class="hex">${rows}</div>`;
}
/** 状态栏。debug: 调试状态项 HTML（未调试时为空）；o.pos 为 false 时不显示光标位置（非代码页） */
function statusbar(debug = '', o = {}) {
    return `<div class="sb ${o.cls || ''}"><span class="it"><span class="st">ST</span>STM32F103C8T6</span><span class="it">ST-LINK</span><span class="it"${o.nCfg ? ` data-n="${o.nCfg}" data-np="t"` : ''}>${o.cfg || 'Debug'}${I('chevron-down')}</span>${debug}
        <span class="r">${o.pos === false ? '' : `<span class="it">${o.pos || '行 46，列 13'}</span>`}<span class="it">Flash 3.4%</span>${o.pos === false ? '' : '<span class="it">UTF-8</span><span class="it">空格: 4</span><span class="it">C</span>'}<span class="it">${I('bell')}</span></span></div>`;
}
const sbState = (dot, text, n) => `<span class="it"${n ? ` data-n="${n}" data-np="t"` : ''}><span class="dot ${dot}"></span>${text}</span>`;

// ---------- 窗口 ----------
/** mode: pro | simple。right: 标题栏右侧；left: 活动栏 + 侧栏；main: 编辑区；status: 状态栏；over: 叠加层 */
function win(o) {
    return `<div class="win ${o.mode || 'pro'}">${titlebar(o.mode, o.right || '')}<div class="body">${o.left || ''}<div class="main">${o.main || ''}</div>${o.mode === 'simple' ? '' : `<div class="rr">${act('', I('sparkle'))}</div>`}</div>${o.status || ''}${o.over || ''}</div>`;
}

// ---------- 对话框 ----------
const dlg = (title, body, footer, style = '', cls = '') => `<div class="dlg ${cls}" style="${style}"><div class="dlg-h">${title}${I('close', 'x')}</div>${body}${footer ? `<div class="dlg-f">${footer}</div>` : ''}</div>`;
const fld = (label, inner) => `<div class="fld"><label>${label}</label>${inner}</div>`;
const pathPick = (path, label = '浏览…') => `<div class="hrow"><span class="inp ro grow mono" style="font-size:12px">${path}</span><span class="btn">${label}</span></div>`;
const chk = (on, text) => `<span class="chk"><i class="${on ? 'on' : ''}">${on ? I('check') : ''}</i>${text}</span>`;
const mi = (label, kb = '', cls = '', pre = '') => `<div class="mi ${cls}">${pre}${label}${kb ? `<span class="kb">${kb}</span>` : ''}</div>`;
const MS = '<div class="ms"></div>';
