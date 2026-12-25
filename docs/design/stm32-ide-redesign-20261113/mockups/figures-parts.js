// 部件示意图：工具栏状态、编辑器槽位、调试侧栏、底部面板、状态栏、提示。
'use strict';

const cell = (title, desc, inner, style = '') => `<div class="cell" style="${style}"><div class="cap"><b>${title}</b>${desc}</div>${inner}</div>`;
const chipBar = dot => `<span class="chip"><span class="dot ${dot}"></span>STM32F103C8T6<span class="muted">ST-LINK</span>${I('chevron-down')}</span>`;
const panel = (inner, style = '') => `<div style="border:1px solid var(--border);border-radius:5px;overflow:hidden;background:var(--editor);display:flex;flex-direction:column;${style}">${inner}</div>`;

// 07 工具栏动作组的四种状态
const lg = (icon, cls, name, keys) => `<span class="lg">${act(cls, icon)}${name}<span>${keys.map(kbd).join('<span class="muted"> 或 </span>')}</span></span>`;
fig('07-toolbar-states', '工具栏动作组：按调试状态原地切换', `<div class="sheet colm" style="gap:22px">
    <div style="display:flex;gap:40px">
        <div style="display:flex;flex-direction:column;gap:18px">
            ${cell('未调试', '编译、烧录、运行之后是调试', `<div class="bar">${chipBar('ok')}${actions('idle')}</div>`)}
            ${cell('准备中', '只有停止可用', `<div class="bar">${chipBar('busy')}${actions('prep')}</div>`)}
        </div>
        <div style="display:flex;flex-direction:column;gap:18px">
            ${cell('运行中', '可以暂停，单步不可用', `<div class="bar">${chipBar('ok')}${actions('run')}</div>`)}
            ${cell('已暂停', '继续、三种单步、重启、停止', `<div class="bar" style="position:relative">${chipBar('ok')}<span class="acts">${act('run', I('debug-continue'))}${act('hov', I('debug-step-over'))}${act('', I('debug-step-into'))}${act('', I('debug-step-out'))}${act('', I('debug-restart'))}${act('stop', I('debug-stop'))}</span><span class="tip" style="left:196px;top:40px">单步越过　${kbd('F10')}</span></div>`)}
        </div>
        ${cell('简洁模式', '同一组按钮悬浮在编辑器顶部，可拖动', strip('static'))}
    </div>
    <div class="legend" style="margin-top:14px">
        ${lg(I('debug-alt'), 'debug', '开始调试', ['F5'])}${lg(I('debug-continue'), 'run', '继续', ['F5'])}${lg(I('debug-pause'), '', '暂停', ['F6'])}${lg(I('debug-step-over'), '', '单步越过', ['F10'])}
        ${lg(I('debug-step-into'), '', '单步进入', ['F11'])}${lg(I('debug-step-out'), '', '跳出', ['Shift+F11', 'Ctrl+F11'])}${lg(I('debug-restart'), '', '重启调试', ['Ctrl+Shift+F5'])}${lg(I('debug-stop'), 'stop', '结束调试', ['Shift+F5', 'Ctrl+F5'])}
    </div></div>`);

// 08 编辑器槽位与行内交互
const ctx = (...items) => `<div class="menu" style="min-width:210px">${items.join('')}</div>`;
fig('08-editor-gutter', '编辑器：断点、当前行与行内交互', `<div class="sheet" style="gap:28px">
    ${cell('槽位与整行标记', '同一段代码里列出全部八种', panel(tabs({ name: 'main.c', on: true }) + code('main.c', {
        36: { g: 'hint', ann: '鼠标移到槽位：点击或按 F9 添加' },
        38: { g: 'on', ann: '断点已生效' },
        39: { g: 'unv', ann: '未生效，悬停看原因' },
        40: { g: 'off', ann: '已禁用' },
        43: { g: 'cond', ann: '条件断点' },
        45: { g: 'cur', cls: 'cur', ann: '当前执行行' },
        46: { g: 'frame', cls: 'frame', ann: '所选调用帧' },
        47: { g: 'fault', cls: 'fault', ann: '故障出错行' },
    }, { from: 34, to: 49, style: 'padding-bottom:8px' }), 'width:700px'))}
    <div style="display:flex;flex-direction:column;gap:22px">
        <div style="display:flex;gap:20px">
            ${cell('空白槽位右键', '', ctx(mi('添加断点', 'F9'), mi('添加条件断点…'), MS, mi('运行到此行', 'Ctrl+F10')))}
            ${cell('断点上右键', '', ctx(mi('删除断点', 'F9'), mi('编辑条件…'), mi('禁用断点')))}
        </div>
        ${cell('编辑条件', '回车保存，Esc 取消', panel(code('main.c', { 47: { g: 'cond', after: `<div class="zone"><span class="lab">条件</span><span class="mono">sensor.temp &gt; 30</span><span class="car"></span></div>` } }, { from: 46, to: 48, dedent: 8, style: 'padding-bottom:8px' }), 'width:520px'))}
        ${cell('暂停时悬停变量', '显示当前值', panel(code('sensor.c', { 24: { g: 'curbp', cls: 'cur' } }, { from: 23, to: 26, dedent: 4, style: 'padding-bottom:30px', extra: `<div class="hoverbox" style="left:72px;top:48px">sum = 87 <span class="muted">(0x57)</span>　<span class="s-t">uint8_t</span></div>` }), 'width:520px'))}
        ${cell('悬停未生效的断点', '说明原因', `<div style="position:relative;height:30px"><span class="tip" style="position:static;display:inline-block">未生效：硬件断点已用完（6/6）</span></div>`)}
    </div></div>`);

// 09 调试侧栏的五种状态
const sideCol = (title, desc, top, sections) => cell(title, '', `<div class="side solo" style="width:248px;height:452px">${`<div class="side-h">调试</div>`}${top}${sections}</div><div class="cap" style="white-space:normal;width:248px;line-height:18px">${desc}</div>`);
const stale = { stale: true };
fig('09-sidebar-states', '调试侧栏：五种状态', `<div class="sheet" style="gap:18px">
    ${sideCol('未调试', '只有一个主按钮和断点列表。', `<div class="side-pad"><span class="btn pri wide">开始调试　${kbd('F5')}</span><span class="link" style="text-align:center">附加到运行中的程序</span></div>`, secBreakpoints())}
    ${sideCol('准备中', '一行状态，与状态栏文字相同。', `<div class="side-line"><span class="dot busy"></span>正在烧录 37%</div><div class="side-line steps" style="padding-top:0"><span>${I('check')} 编译</span>${I('chevron-right')}<b>烧录</b>${I('chevron-right')}<span>连接</span>${I('chevron-right')}<span>运行到 main</span></div>`, secBreakpoints())}
    ${sideCol('运行中', '数据保留上次的值并变灰，暂停后刷新。', `<div class="side-line"><span class="dot ok"></span>运行中</div>`, sec('变量', VARS.replace('chg', ''), stale) + sec('监视', WATCH, { ...stale, acts: ['add'] }) + sec('调用栈', '', { open: false }) + secBreakpoints())}
    ${sideCol('已暂停', '全部区块可用，变化的值用强调色。', '', pausedSections())}
    ${sideCol('出错', '说明原因并给出下一步，断点保留。', `<div class="card err"><div class="t"><span class="dot err"></span>没有找到 ST-LINK</div><div>请检查 USB 连接。</div><div class="ops"><span class="btn sm">重试</span><span class="btn sm">查看输出</span></div></div>`, secBreakpoints())}
    </div>`);

// 10 调试侧栏细节
const side = (inner, h = 600) => `<div class="side solo" style="width:272px;height:${h}px;position:relative"><div class="side-h">调试</div>${inner}</div>`;
const VARS_OPEN = row(0, 'open', kv('out', '0x20000048')) + row(1, '', kv('temp', '26')) + row(1, '', kv('humi', '58')) + row(1, '', kv('error_count', '3')) + row(1, '', kv('updated_ms', '12500'))
    + row(0, 'open', kv('raw', '[5]')) + [58, 0, 26, 3, 87].map((v, i) => row(1, '', kv(`[${i}]`, v))).join('')
    + row(0, '', kv('start', '13004')) + row(0, '', kv('sum', '87', true), 'hov');
const BPS_FULL = bpRow('on', 'sensor.c:24') + bpRow('on', 'main.c:39') + bpRow('cond', 'main.c:47', { why: 'sensor.temp &gt; 30' }) + bpRow('on', 'dht11.c:43') + bpRow('on', 'dht11.c:47') + bpRow('on', 'stm32f1xx_it.c:86')
    + bpRow('unv', 'sensor.c:28', { why: '硬件断点已用完', cls: 'hov' });
const reg = (d, name, value, tw = '') => row(d, tw, `<span class="k">${name}</span><span class="v" style="margin-left:auto">${value}</span>`);
const REGS = `<div style="padding:4px 8px 6px"><span class="inp sm">${I('search')}<span class="ph">搜索寄存器</span></span></div>`
    + row(0, 'open', '<span>内核</span>') + reg(1, 'R0', '0x20000048') + reg(1, 'R1', '0x00000005')
    + row(1, '', '<span class="muted">R2 – R12</span>', '') + reg(1, 'SP', '0x20004FD8') + reg(1, 'LR', '0x08000A31') + reg(1, 'PC', '0x08000C1E') + reg(1, 'xPSR', '0x61000000')
    + row(0, 'open', '<span>外设</span>') + reg(1, 'GPIOA', '', 'closed') + reg(1, 'GPIOC', '', 'open') + reg(2, 'CRH', '0x44344444', 'closed') + reg(2, 'ODR', '0x00002000', 'open')
    + reg(3, 'ODR13', '1') + reg(1, 'USART1', '', 'open') + reg(2, 'SR', '0x000000C0', 'closed')
    + row(2, '', `<span class="k">DR</span><span class="v skip" style="margin-left:auto">已跳过，读取会改变状态</span>`)
    + `<div style="padding:8px 12px"><span class="link">加载 SVD…</span></div>`;
fig('10-sidebar-detail', '调试侧栏：变量、监视、断点与寄存器', `<div class="sheet" style="gap:20px">
    ${cell('变量', '结构体、数组可展开；右键菜单', side(sec('变量', VARS_OPEN) + sec('监视', '', { open: false }) + sec('调用栈', '', { open: false })
        + `<div class="menu abs" style="left:96px;top:330px;min-width:170px">${mi('复制值')}${mi('添加到监视')}${mi('以十六进制显示')}</div>`))}
    ${cell('监视与断点', '行内输入；断点用完时的显示', side(sec('变量', '', { open: false })
        + sec('监视', WATCH + `<div style="padding:2px 8px 0 22px"><span class="inp sm foc mono">huart1.Instance-&gt;SR<span class="car"></span></span></div>`, { acts: ['add'] })
        + sec('调用栈', '', { open: false }) + secBreakpoints({ body: BPS_FULL, cnt: '6/6' })))}
    ${cell('寄存器', '内核与外设两组，展开才读取', side(sec('变量', '', { open: false }) + sec('监视', '', { open: false }) + sec('调用栈', '', { open: false }) + sec('断点', '', { open: false, cnt: '3/6' }) + sec('寄存器', REGS)))}
    ${cell('切换调用帧 · 源码已修改', '点调用栈里的帧切换变量与高亮', side(`<div class="card warn"><div class="t"><span class="dot warn"></span>源码已修改</div><div>行号可能与正在运行的程序不对应。</div><div class="ops"><span class="btn sm">重启调试</span></div></div>`
        + sec('变量', '<div class="side-line" style="padding:2px 12px 2px 26px;color:var(--muted)">这一帧没有局部变量</div>') + sec('监视', '', { open: false })
        + sec('调用栈', row(0, '', `<span class="k">sensor_read</span><span class="loc">sensor.c:24</span>`) + row(0, '', `<span class="k">main</span><span class="loc">main.c:46</span>`, 'sel'), { tail: '断点命中' })
        + secBreakpoints()))}
    </div>`);

// 11 底部面板 · 内存
fig('11-bottom-memory', '底部面板：内存（只在调试时出现）', `<div class="sheet">${panel(bottom('内存', memoryBody(), { debugging: true, h: 176 }), 'width:1080px;border-top:0')}</div>`);

// 12 底部面板 · 串口曲线
function plot() {
    const W = 660, H = 150, n = 60;
    const t = Array.from({ length: n }, (_, i) => 26 + Math.sin(i / 7) * 1.2 + (i > 42 ? (i - 42) * 0.35 : 0));
    const h = Array.from({ length: n }, (_, i) => 58 - Math.sin(i / 9) * 2.5 - (i > 42 ? (i - 42) * 0.25 : 0));
    const y = v => H - 8 - (v - 20) / (70 - 20) * (H - 16);
    const line = (data, color) => `<polyline fill="none" stroke="${color}" stroke-width="1.6" points="${data.map((v, i) => `${(i / (n - 1) * W).toFixed(1)},${y(v).toFixed(1)}`).join(' ')}"/>`;
    const grid = [20, 30, 40, 50, 60, 70].map(v => `<line x1="0" x2="${W}" y1="${y(v)}" y2="${y(v)}" stroke="var(--border)" stroke-width="1"/><text x="${W + 8}" y="${y(v) + 4}" fill="var(--muted)" font-size="11">${v}</text>`).join('');
    return `<svg width="${W + 34}" height="${H}" viewBox="0 0 ${W + 34} ${H}">${grid}<line x1="0" x2="${W}" y1="${y(30)}" y2="${y(30)}" stroke="var(--warn)" stroke-width="1" stroke-dasharray="4 4"/>${line(h, '#6CCFC0')}${line(t, '#7EA6F2')}</svg>`;
}
const numInp = v => `<span class="inp sm mono" style="width:46px;justify-content:flex-end">${v}</span>`;
fig('12-bottom-plotter', '底部面板：串口曲线（原「运行观测」）', `<div class="sheet">${panel(bottom('串口曲线', `<div class="bp-bar"><span class="dot ok"></span><span style="color:var(--text2)">COM3 · 115200</span><span class="grow"></span><span class="btn sm">暂停</span><span class="btn sm">清空</span><span class="btn sm">导出 CSV</span><span class="btn sm" data-n="2">交给 AI 分析</span></div>
    <div style="display:flex;gap:20px;padding:12px;flex:1;min-height:0"><div>${plot()}</div>
    <table class="tbl" style="width:auto;align-self:flex-start" data-n="1"><tr><th>字段</th><th>最新值</th><th>下限</th><th>上限</th><th>状态</th></tr>
    <tr><td><span class="pill"><span class="dot" style="background:#7EA6F2"></span>T</span></td><td class="mono">31</td><td>${numInp(0)}</td><td>${numInp(30)}</td><td><span class="pill c-warn"><span class="dot warn"></span>超出上限 4 次</span></td></tr>
    <tr><td><span class="pill"><span class="dot" style="background:#6CCFC0"></span>H</span></td><td class="mono">54</td><td>${numInp(20)}</td><td>${numInp(80)}</td><td><span class="pill"><span class="dot ok"></span>正常</span></td></tr></table></div>`, { h: 236 }), 'width:1080px;border-top:0')}</div>`);

// 13 状态栏
const sbRow = (title, desc, debug, o = {}) => cell(title, desc, statusbar(debug, { cls: 'solo', ...o }).replace('class="sb solo"', 'class="sb solo" style="width:860px"'));
fig('13-statusbar', '状态栏：调试状态、构建配置与下载器选择', `<div class="sheet" style="gap:36px">
    <div style="display:flex;flex-direction:column;gap:16px">
        ${sbRow('未调试', '没有调试项；构建配置可点击切换', '')}
        ${sbRow('准备中', '显示当前步骤', sbState('busy', '调试准备 · 烧录 37%'))}
        ${sbRow('运行中', '', sbState('ok', '运行中'))}
        ${sbRow('已暂停', '点击跳到当前行', sbState('ok', '已暂停 sensor.c:24'), { pos: '行 24，列 5' })}
        ${sbRow('故障', '', sbState('err', '已暂停 · HardFault dht11.c:48'), { pos: '行 48，列 9' })}
        ${sbRow('出错', '点击打开输出', sbState('err', '调试未启动：没有找到 ST-LINK'))}
    </div>
    <div style="display:flex;flex-direction:column;gap:22px">
        ${cell('点击「Debug」', '选择构建配置', `<div class="quick" style="width:400px"><span class="inp"><span class="ph">选择构建配置</span></span>
            ${mi(`Debug<span class="d">-Og，带调试信息</span>`, '', 'on', I('check', 'ck'))}${mi(`Release<span class="d">-O2</span>`, '', '', '<span class="ck"></span>')}${mi(`Release-Size<span class="d">-Os</span>`, '', '', '<span class="ck"></span>')}
            ${MS}${mi('新建构建配置…', '', '', I('add'))}${mi('管理构建配置…', '', '', I('settings-gear'))}</div>`)}
        ${cell('点击设备按钮', '接了多个下载器时在这里选', `<div class="menu" style="width:400px;padding:8px"><div class="mh">下载器</div>
            ${mi(`ST-LINK/V2<span class="kb mono">066DFF57…</span>`, '', '', '<span class="rad on"></span>')}${mi(`ST-LINK/V2-1<span class="kb mono">0672FF48…</span>`, '', '', '<span class="rad"></span>')}
            ${MS}<div class="mh">下载方式</div>${mi('ST-LINK（SWD）', '', '', '<span class="rad on"></span>')}${mi(`串口（ISP）<span class="kb">不支持调试</span>`, '', '', '<span class="rad"></span>')}</div>`)}
    </div></div>`);

// 14 提示与确认
const toast = (icon, cls, text, ...ops) => `<div class="toast"><div class="m">${I(icon, cls)}<span>${text}</span></div>${ops.length ? `<div class="ops">${ops.join('')}</div>` : ''}</div>`;
fig('14-prompts', '提示与确认', `<div class="sheet" style="gap:28px">
    ${cell('首次调试、烧录或修改工程', '确认一次', dlg('信任这个工程？', `<div class="dlg-b"><div>调试、烧录和修改工程文件前需要确认一次。</div><div class="mono muted" style="font-size:12px">~/Projects/f103-uart-demo</div></div>`, `<span class="btn">取消</span><span class="btn pri">信任并继续</span>`, 'width:380px'))}
    <div style="display:flex;flex-direction:column;gap:16px">
        ${cell('板内程序与当前工程不同', '自动烧录后告知', toast('info', 'c-busy', '板内程序与当前工程不同，已备份原程序并烧录当前固件。', '<span class="btn sm">查看备份</span>'))}
        ${cell('工程使用串口下载', '', toast('warning', 'c-warn', '这个工程用串口（ISP）下载，调试需要 ST-LINK。', '<span class="btn sm pri">切换为 ST-LINK</span>'))}
    </div>
    <div style="display:flex;flex-direction:column;gap:16px">
        ${cell('编译失败', '打开「问题」面板，不进入调试', toast('error', 'c-err', '编译失败，有 2 个错误。', '<span class="btn sm">查看问题</span>'))}
        ${cell('调试期间修改了源码', '', toast('warning', 'c-warn', '源码已修改，行号可能与正在运行的程序不对应。', '<span class="btn sm">重启调试</span>'))}
    </div></div>`);
