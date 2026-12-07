// 整窗示意图：专业模式与简洁模式，未调试、已暂停、故障，以及浅色主题。
'use strict';

const gear = act('', I('settings-gear'));
const strip = (cls = '', attr = '') => `<div class="strip ${cls}"${attr}>${I('gripper', 'grip')}${act('run', I('debug-continue'))}${act('', I('debug-step-over'))}${act('', I('debug-step-into'))}${act('', I('debug-step-out'))}${act('', I('debug-restart'))}${act('stop', I('debug-stop'))}</div>`;

// 00 功能分布：八个标签页的内容各自去了哪里
const from = t => `<span class="from">原「${t}」</span>`;
const rg = (title, body, style = '') => `<div class="rg" style="${style}"><h4>${title}</h4>${body}</div>`;
const l2 = (...parts) => `<div class="l2">${parts.join('')}</div>`;
fig('00-map', '功能分布：原来八个标签页的内容放到哪里', `<div class="sheet"><div class="map">
    ${rg('标题栏工具栏', l2('<span>设备与下载器</span><span>编译</span><span>烧录</span><span>运行</span><b>调试</b>', '<span class="muted">调试中原地换成</span>', '<b>继续 / 暂停</b><b>单步越过</b><b>单步进入</b><b>跳出</b><b>重启</b><b>停止</b>', from('在线调试')), 'grid-column:1 / 4')}
    ${rg('活动栏', '<span>文件</span><span>搜索</span><b>调试</b>', 'grid-row:2 / 4')}
    ${rg('侧栏 · 调试', '<b>变量</b><b>监视</b><b>调用栈</b><b>断点</b><b>寄存器</b>' + l2(from('在线调试')), 'grid-row:2 / 4')}
    ${rg('编辑器', l2('<b>点行号旁添加断点</b><b>当前行高亮</b><b>悬停看变量值</b>', from('在线调试'))
        + l2('<span class="muted">独立页</span>', '<b>外设组件</b>', from('外设与接线'), '<b>OneNET / MQTT 联调</b>', from('OneNET / MQTT'))
        + rg('对话框', l2('<b>工程设置 ▸ 构建配置</b>', from('构建配置')) + l2('<b>STM32 工具包</b>', from('工具包')) + l2('<b>导入 Keil 工程</b>', from('Keil 导入')) + l2('<b>生成交付包</b>', from('工程交付')), 'margin-top:auto;align-self:flex-end;width:340px;background:var(--surface)'))}
    ${rg('底部面板', l2('<span>构建与下载</span><span>串口监视</span>', '<b>串口曲线</b>', from('运行观测'), '<span>终端</span><span>问题</span>', '<b>内存</b>', from('在线调试')))}
    ${rg('状态栏', l2('<span>芯片</span><span>下载器</span>', '<b>构建配置 ▾</b>', from('构建配置'), '<b>调试状态</b>', from('在线调试')), 'grid-column:1 / 4')}
    </div></div>`);

// 01 专业模式 · 未调试
fig('01-pro-idle', '专业模式 · 未调试', win({
    right: proToolbar('idle', { debug: 1 }),
    left: activityBar('files', { debug: 2 }) + explorer(),
    main: tabs({ name: 'main.c', on: true }, { name: 'sensor.c' })
        + code('main.c', { 39: { g: 'on', n: 3 }, 47: { g: 'cond' } })
        + bottom('构建与下载', BUILD_LOG, { n: { 串口曲线: 4 } }),
    status: statusbar('', { nCfg: 5 }),
}));

// 02 专业模式 · 已暂停
const pausedMain = (n = {}) => tabs({ name: 'main.c' }, { name: 'sensor.c', on: true })
    + code('sensor.c', { 24: { g: 'curbp', cls: 'cur', n: n.line } })
    + bottom('内存', memoryBody(), { debugging: true, n: n.mem ? { 内存: n.mem } : undefined });
const pausedWin = () => win({
    right: proToolbar('stop', { group: 1 }),
    left: activityBar('debug') + debugSide('', pausedSections({ vars: 2 })),
    main: pausedMain({ line: 3, mem: 4 }),
    status: statusbar(sbState('ok', '已暂停 sensor.c:24', 5), { pos: '行 24，列 5' }),
});
fig('02-pro-paused', '专业模式 · 已暂停', pausedWin());

// 03 简洁模式 · 未调试（长按主按钮展开动作）
const fanItem = (x, y, tone, inner) => `<span class="pri-act sm" style="left:${x - 19}px;top:${y - 19}px;--tone:var(--${tone})">${inner}</span>`;
fig('03-simple-idle', '简洁模式 · 未调试，展开动作选择', win({
    mode: 'simple', right: gear,
    left: rail('', 'run'),
    main: tabs({ name: 'main.c', on: true }) + code('main.c', { 39: { g: 'on' }, 47: { g: 'cond' } }),
    status: statusbar('', {}),
    over: fanItem(27, 657, 'build', ICON.build) + fanItem(71, 669, 'flash', ICON.flash) + fanItem(103, 701, 'run', ICON.run)
        + `<span data-n="1" data-np="r" style="position:absolute;left:96px;top:726px;width:38px;height:38px"></span>` + fanItem(115, 745, 'debug', I('debug-alt'))
        + `<span class="tip" style="left:142px;top:733px">调试　${kbd('F5')}</span>`,
}));

// 04 简洁模式 · 已暂停
fig('04-simple-paused', '简洁模式 · 已暂停', win({
    mode: 'simple', right: gear,
    left: rail('debug', 'stop', true) + debugSide('', pausedSections()),
    main: tabs({ name: 'main.c' }, { name: 'sensor.c', on: true })
        + code('sensor.c', { 24: { g: 'curbp', cls: 'cur' } })
        + strip('', ' data-n="1"')
        + bottom('串口监视', SERIAL_LOG, { debugging: true, h: 170 }),
    status: statusbar(sbState('ok', '已暂停 sensor.c:24'), { pos: '行 24，列 5' }),
}));

// 05 故障现场
const FAULT_CARD = `<div class="card err" data-n="1"><div class="t"><span class="dot err"></span>HardFault</div>
    <div>写入了无效地址 <span class="mono">0x40023C10</span>（总线错误）</div>
    <div class="muted">出错位置　dht11_read_raw · dht11.c:48</div>
    <div class="ops"><span class="btn sm">定位出错行</span><span class="btn sm">交给 AI 分析</span></div></div>`;
const FAULT_STACK = row(0, '', `<span class="k muted">HardFault_Handler</span><span class="loc">stm32f1xx_it.c:86</span>`)
    + row(0, '', `<span class="k">dht11_read_raw</span><span class="loc">dht11.c:48</span>`, 'sel')
    + row(0, '', `<span class="k">sensor_read</span><span class="loc">sensor.c:19</span>`) + row(0, '', `<span class="k">main</span><span class="loc">main.c:46</span>`);
fig('05-pro-fault', '专业模式 · 停在 HardFault', win({
    right: proToolbar('stop'),
    left: activityBar('debug') + debugSide(FAULT_CARD,
        sec('变量', row(0, '', kv('raw', '0x20004FC4')) + row(0, '', kv('cfg', '0x40023C10')) + row(0, '', kv('i', '0')))
        + sec('监视', WATCH, { acts: ['add'] }) + sec('调用栈', FAULT_STACK, { tail: 'HardFault' }) + secBreakpoints() + sec('寄存器', '', { open: false })),
    main: tabs({ name: 'main.c' }, { name: 'sensor.c' }, { name: 'dht11.c', on: true })
        + code('dht11.c', { 48: { g: 'fault', cls: 'fault', n: 2 } })
        + bottom('串口监视', SERIAL_LOG, { debugging: true }),
    status: statusbar(sbState('err', '已暂停 · HardFault dht11.c:48', 3), { pos: '行 48，列 9' }),
}));

// 06 浅色主题
fig('06-pro-paused-light', '专业模式 · 已暂停（浅色主题）', win({
    right: proToolbar('stop'),
    left: activityBar('debug') + debugSide('', pausedSections()),
    main: pausedMain(),
    status: statusbar(sbState('ok', '已暂停 sensor.c:24'), { pos: '行 24，列 5' }),
}), 'light');
