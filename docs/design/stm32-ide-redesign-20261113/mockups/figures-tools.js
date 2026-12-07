// 其余七项功能的新位置：菜单、工程设置、工具包、Keil 导入、外设组件、交付包、云联调。
'use strict';

const menuCell = (title, desc, items, w = 236) => cell(title, desc, `<div class="menu" style="min-width:${w}px">${items.join('')}</div>`);
const sel = (value, w = '') => `<span class="inp" style="${w ? `width:${w}px;` : ''}justify-content:space-between">${value}${I('chevron-down')}</span>`;
const inp = (value, cls = '') => `<span class="inp ${cls}">${value}</span>`;
const okLine = (icon, cls, text) => `<div class="hrow" style="align-items:flex-start;line-height:19px">${I(icon, cls)}<span>${text}</span></div>`;

// 15 菜单
fig('15-menus', '菜单：调试命令与归位后的入口', `<div class="sheet" style="gap:22px">
    ${menuCell('调试 · 未调试', '菜单栏新增', [mi('开始调试', 'F5'), mi('附加到运行中的程序'), MS, mi('切换断点', 'F9'), mi('禁用全部断点'), mi('删除全部断点')])}
    ${menuCell('调试 · 已暂停', '', [mi('继续', 'F5'), mi('暂停', 'F6', 'dis'), mi('单步越过', 'F10'), mi('单步进入', 'F11'), mi('跳出', 'Shift+F11'), mi('运行到光标', 'Ctrl+F10'), MS,
        mi('重启调试', 'Ctrl+Shift+F5'), mi('结束调试', 'Shift+F5'), MS, mi('切换断点', 'F9'), mi('禁用全部断点'), mi('删除全部断点'), MS, mi('捕获故障现场')], 250)}
    ${menuCell('项目菜单', '去掉「开发工作台…」', [mi('新建文件'), mi('新建项目…'), mi('新建 C 模块…'), mi('打开…'), MS, mi('导出独立工程…'), mi(`生成交付包…${NEW}`), MS, mi('保存到电脑'), mi('另存为…'), MS,
        mi('选择项目芯片…'), mi('工程设置…'), mi('STM32 工具包…'), mi(`外设组件…${NEW}`)], 220)}
    <div style="display:flex;flex-direction:column;gap:22px">
        ${menuCell('文件 ▸ Keil 工程', '', [mi(`导入 Keil 工程…${NEW}`), mi('更新 Keil 工程'), mi('在 Keil 中打开')], 220)}
        ${menuCell('工具', '', [mi(`选择开发板<span class="kb">${I('chevron-right')}</span>`), mi('（现有项不变）', '', 'dis'), MS, mi(`OneNET / MQTT 联调${NEW}`)], 220)}
    </div></div>`);

// 16 工程设置 · 构建配置
const cfgRow = (name, type, opt, state, cls = '') => `<tr class="${cls}"><td>${name}</td><td>${type}</td><td class="mono">${opt}</td><td>${state}</td></tr>`;
fig('16-project-settings', '工程设置：构建配置页', `<div class="sheet">${dlg('工程设置', `<div style="display:flex;height:452px">
    <div class="nav"><span class="ni">常规</span><span class="ni on">构建配置</span><span class="ni">下载与调试</span></div>
    <div class="dlg-b grow" style="gap:14px">
        <div><div class="hrow" style="margin-bottom:4px"><span class="sub">配置</span><span class="grow"></span><span class="acts-s">${I('add')}${I('copy')}${I('trash')}</span></div>
        <table class="tbl"><tr><th>名称</th><th>构建类型</th><th>优化</th><th>状态</th></tr>
            ${cfgRow('Debug', 'Debug', '-Og', '<span class="pill"><span class="dot ok"></span>当前使用</span>', 'sel')}${cfgRow('Release', 'Release', '-O2', '')}${cfgRow('Release-Size', 'Release', '-Os', '')}</table></div>
        <div style="display:grid;grid-template-columns:1.4fr 1fr 1fr;gap:12px">${fld('名称', inp('Debug'))}${fld('构建类型', sel('Debug'))}${fld('优化等级', sel('-Og'))}</div>
        ${fld('宏定义', `<div class="hrow" style="flex-wrap:wrap"><span class="tagc">USE_HAL_DRIVER${I('close')}</span><span class="tagc">STM32F103xB${I('close')}</span><span class="tagc">DEBUG=1${I('close')}</span><span class="btn sm">${I('add')}添加</span></div>`)}
        ${fld('头文件目录', `<div class="hrow" style="flex-wrap:wrap"><span class="tagc">Core/Inc${I('close')}</span><span class="tagc">Drivers/CMSIS/Include${I('close')}</span><span class="btn sm">添加目录…</span></div>`)}
        <div class="hrow muted" style="font-size:12px">${I('chevron-right')}高级：额外源码、排除源码</div>
    </div></div>`, `<span class="btn l" data-n="1">全部编译验证</span><span class="btn">取消</span><span class="btn pri">保存</span>`, 'width:760px')}</div>`);

// 17 工程设置 · 下载与调试
fig('17-project-settings-debug', '工程设置：下载与调试页', `<div class="sheet">${dlg('工程设置', `<div style="display:flex;height:300px">
    <div class="nav"><span class="ni">常规</span><span class="ni">构建配置</span><span class="ni on">下载与调试</span></div>
    <div class="dlg-b grow" style="gap:14px">
        <div class="sub">调试</div>
        ${chk(true, '开始调试后停在 main()')}
        ${fld('外设寄存器定义（SVD）', `<div class="hrow"><span class="inp ro grow">随工具包内置 · STM32F103xx.svd</span><span class="btn">浏览…</span></div>`)}
        <div class="sub" style="margin-top:6px">串口下载</div>
        ${chk(false, 'DTR/RTS 自动下载')}
    </div></div>`, `<span class="btn">取消</span><span class="btn pri">保存</span>`, 'width:760px')}</div>`);

// 18 STM32 工具包
fig('18-toolkit', 'STM32 工具包：组件与已安装版本', `<div class="sheet">${dlg('STM32 工具包', `<div class="dlg-b" style="gap:14px">
    <div class="hrow"><span class="sub">当前工程使用 2026.11.0</span><span class="muted" style="font-size:12px">1.2 GB</span><span class="grow"></span><span class="pill"><span class="dot ok"></span>检查通过</span></div>
    <table class="tbl"><tr><th>组件</th><th>版本</th><th>占用</th><th>许可</th></tr>
        <tr><td>arm-none-eabi-gcc</td><td class="mono">13.3.1</td><td>812 MB</td><td><span class="link">GPL-3.0</span></td></tr>
        <tr><td>OpenOCD</td><td class="mono">0.12.0</td><td>24 MB</td><td><span class="link">GPL-2.0</span></td></tr>
        <tr><td>CMake、Ninja</td><td class="mono">3.30 / 1.12</td><td>96 MB</td><td><span class="link">BSD-3-Clause</span></td></tr>
        <tr><td>STM32CubeF1、STM32CubeF4</td><td class="mono">1.8.6 / 1.28.1</td><td>268 MB</td><td><span class="link">BSD-3-Clause</span></td></tr></table>
    <div><div class="sub" style="margin-bottom:4px" data-n="1" data-np="r">已安装的工具包</div>
    <table class="tbl"><tr><th>版本</th><th>来源</th><th>大小</th><th>状态</th><th></th></tr>
        <tr class="sel"><td class="mono">2026.11.0</td><td>随软件内置</td><td>1.2 GB</td><td><span class="pill"><span class="dot ok"></span>完整</span></td><td></td></tr>
        <tr><td class="mono">2026.10.24</td><td>从文件安装</td><td>1.1 GB</td><td><span class="pill"><span class="dot ok"></span>完整</span></td><td style="text-align:right"><span class="link">检查</span></td></tr></table></div>
    </div>`, `<span class="btn l" data-n="2">从文件安装或修复…</span><span class="btn">完整检查</span><span class="btn pri">关闭</span>`, 'width:640px')}</div>`);

// 19 Keil 工程导入：三步
const wz = n => `<div class="wz">${['选择工程', '查看报告', '导入'].map((t, i) => (i + 1 === n ? `<b>${i + 1} ${t}</b>` : `<span>${i + 1} ${t}</span>`)).join(I('chevron-right'))}</div>`;
const step = (n, body, footer) => dlg('导入 Keil 工程', `<div class="dlg-b" style="height:300px">${wz(n)}${body}</div>`, footer, 'width:420px');
fig('19-keil-import', 'Keil 工程导入：三步向导', `<div class="sheet" style="gap:20px">
    ${step(1, fld('Keil 工程文件', pathPick('D:\\work\\classroom\\MDK-ARM\\classroom.uvprojx')) + fld('构建目标', sel('classroom（STM32F103C8）'))
        + `<div class="hrow muted" style="font-size:12px">源码根目录　<span class="mono">D:\\work\\classroom</span><span class="link">更改</span></div>`,
        `<span class="btn">取消</span><span class="btn pri">下一步</span>`)}
    ${step(2, `<div class="hrow" style="gap:16px;font-size:12px"><span>源文件 <b>42</b></span><span>宏 <b>6</b></span><span>包含路径 <b>9</b></span></div>`
        + okLine('check', 'c-ok', '芯片 STM32F103C8T6 受支持') + okLine('check', 'c-ok', '启动文件与链接脚本可以转换')
        + okLine('warning', 'c-warn', '2 个文件用了 Keil 专用写法，导入后需要修改　<span class="link">查看</span>')
        + `<div class="hrow muted" style="font-size:12px;margin-top:auto">${I('chevron-right')}源码、宏和包含路径</div>`,
        `<span class="btn l">上一步</span><span class="btn">取消</span><span class="btn pri">下一步</span>`)}
    ${step(3, fld('新工程保存位置', pathPick('D:\\work\\classroom-nodu')) + chk(true, '导入后打开新工程')
        + `<div class="hrow" style="margin-top:auto"><span class="dot busy"></span>正在编译 18/42</div><div style="height:3px;border-radius:2px;background:var(--raised)"><div style="width:43%;height:3px;border-radius:2px;background:var(--busy)"></div></div>`,
        `<span class="btn l dis">上一步</span><span class="btn">停止</span><span class="btn pri dis">编译并导入</span>`)}
    </div>`);

// 20 外设组件页
const li = (name, detail, on = false, warn = false) => `<div class="li ${on ? 'on' : ''}"><span class="hrow">${name}${warn ? I('warning', 'c-warn') : ''}</span><small>${detail}</small></div>`;
const pin = (p, use, from, state) => `<tr><td class="mono">${p}</td><td>${use}</td><td class="muted">${from}</td><td>${state}</td></tr>`;
const pinOk = '<span class="pill"><span class="dot ok"></span>可用</span>';
fig('20-peripherals', '外设组件：左列表、右表单', win({
    right: proToolbar('idle'),
    left: activityBar('files') + explorer(),
    main: tabs({ name: 'main.c' }, { name: '外设组件', icon: 'circuit-board', on: true })
        + `<div class="page"><div class="col" style="width:240px"><div class="col-h">已添加<span class="cnt muted" style="font-weight:400">3</span><span class="grow"></span><span class="btn sm" data-n="1">${I('add')}添加${I('chevron-down')}</span></div>
            <div class="lst">${li('OLED 显示屏', 'SSD1306 · PB6 / PB7')}${li('温湿度', 'DHT11 · PA1', true)}${li('蜂鸣器', '无源 · PB8', false, true)}</div></div>
        <div class="col grow"><div class="col-h">DHT11 温湿度<span class="muted" style="font-weight:400">1.0.0</span><span class="grow"></span><span class="acts-s">${I('trash')}</span></div>
            <div class="col-b" style="gap:16px"><div style="display:grid;grid-template-columns:1.3fr 1fr 1fr;gap:12px" data-n="2" data-np="r">${fld('名称', inp('dht11_1', 'mono'))}${fld('数据引脚', sel('PA1'))}${fld('模块电源', sel('3.3V'))}</div>
            <div><div class="sub" style="margin-bottom:4px" data-n="3" data-np="r">引脚占用</div><table class="tbl"><tr><th>引脚</th><th>用途</th><th>来自</th><th>状态</th></tr>
                ${pin('PA1', 'DHT11 数据', '温湿度', pinOk)}${pin('PA9 / PA10', 'USART1', '工程已有', pinOk)}${pin('PB6 / PB7', '软件 I²C', 'OLED 显示屏', pinOk)}
                ${pin('PB8', '蜂鸣器 PWM', '蜂鸣器', '<span class="pill c-warn"><span class="dot warn"></span>与 TIM4_CH3 冲突</span>')}${pin('PC13', 'LED', '工程已有', pinOk)}</table></div></div></div></div>
        <div class="page-f"><span class="pill c-warn"><span class="dot warn"></span>1 处引脚冲突</span><span class="grow"></span><span class="btn">创建单模块测试工程</span><span class="btn pri dis" data-n="4">预览变更</span></div>`,
    status: statusbar('', { pos: false }),
}));

// 21 外设组件 · 变更预览
const dl = (n, text, cls = '') => `<div class="dl ${cls}"><span class="no">${n}</span><span>${text === '' ? ' ' : hl(text)}</span></div>`;
fig('21-peripherals-diff', '外设组件：用差异编辑器预览变更', win({
    right: proToolbar('idle'),
    left: activityBar('files') + explorer(),
    main: tabs({ name: 'main.c' }, { name: '外设组件', icon: 'circuit-board' }, { name: '变更预览', icon: 'diff', on: true })
        + `<div class="page-h" style="height:40px"><span class="tagc sel">Core/Src/main.c　修改</span><span class="tagc">Core/Inc/dht11.h　新增</span><span class="tagc">Core/Src/dht11.c　新增</span><span class="grow"></span><span class="btn sm">取消</span><span class="btn sm pri" data-n="1">应用变更</span></div>
        <div class="diff"><div>${dl(19, '#include "main.h"')}${dl(20, '#include "usart.h"')}${dl('', '', 'gap')}${dl(21, '')}${dl(22, '/* USER CODE BEGIN PV */')}${dl('…', '')}${dl(38, '    MX_GPIO_Init();')}${dl(39, '    MX_USART1_UART_Init();')}${dl('', '', 'gap')}${dl(40, '')}${dl(41, '    while (1) {')}</div>
        <div>${dl(19, '#include "main.h"')}${dl(20, '#include "usart.h"')}${dl(21, '#include "dht11.h"', 'add')}${dl(22, '')}${dl(23, '/* USER CODE BEGIN PV */')}${dl('…', '')}${dl(39, '    MX_GPIO_Init();')}${dl(40, '    MX_USART1_UART_Init();')}${dl(41, '    DHT11_Init(&dht11_1);', 'add')}${dl(42, '')}${dl(43, '    while (1) {')}</div></div>`,
    status: statusbar('', { pos: false }),
}).replace('class="win pro"', 'class="win pro" style="height:420px"'));

// 22 生成交付包
const inc = text => `<div class="hrow">${I('check', 'c-ok')}${text}</div>`;
fig('22-delivery', '生成交付包：选择位置，完成后给出结果', `<div class="sheet" style="gap:24px">
    ${cell('填写', '', dlg('生成交付包', `<div class="dlg-b">${fld('保存位置', pathPick('~/Desktop/f103-uart-demo-交付'))}
        <div class="fld"><label>包含</label>${inc('源码与 Nodu 工程')}${inc('Keil 工程（MDK-ARM）')}${inc('固件（.hex、.bin）')}${inc('交付说明与验收报告')}</div></div>`,
        `<span class="btn">取消</span><span class="btn pri">生成</span>`, 'width:440px'))}
    ${cell('完成', '过程写在「构建与下载」', dlg('生成交付包', `<div class="dlg-b"><div class="hrow"><span class="dot ok"></span><b style="font-weight:600">独立编译验收通过</b></div>
        <div class="mono muted" style="font-size:12px">~/Desktop/f103-uart-demo-交付</div>
        <div class="hrow" style="margin-top:6px"><span class="btn sm">查看交付说明</span><span class="btn sm">查看验收报告</span><span class="btn sm">打开文件夹</span></div></div>`,
        `<span class="btn pri">关闭</span>`, 'width:440px'))}
    </div>`);

// 23 OneNET / MQTT 联调页
const prop = (name, type, value, age, op) => `<tr><td>${name}</td><td class="muted">${type}</td><td class="mono">${value}</td><td class="muted">${age}</td><td>${op}</td></tr>`;
const logl = (t, text) => `<div class="logl"><span class="tm">${t}</span>${text}</div>`;
fig('23-cloud', 'OneNET / MQTT 联调：三栏页面', win({
    right: proToolbar('idle'),
    left: activityBar('files'),
    main: tabs({ name: 'main.c' }, { name: 'OneNET / MQTT', icon: 'cloud', on: true })
        + `<div class="page-h"><span class="ttl">OneNET / MQTT 联调</span><span class="pill"><span class="dot ok"></span>已连接 · classroom-01</span><span class="grow"></span>${act('', I('settings-gear'), ' data-n="1" data-np="b"')}</div>
        <div class="page"><div class="col grow"><div class="col-h">设备属性<span class="grow"></span><span class="btn sm">读取最新上报</span></div>
            <div class="col-b"><table class="tbl" data-n="2" data-np="r"><tr><th>属性</th><th>类型</th><th>上报值</th><th>距今</th><th>下发</th></tr>
                ${prop('温度 temp', 'int32', '26', '3 秒', '<span class="muted">只读</span>')}${prop('湿度 humi', 'int32', '58', '3 秒', '<span class="muted">只读</span>')}
                ${prop('指示灯 led', 'bool', '开', '3 秒', '<span class="sw on"><i></i></span>')}
                ${prop('上报间隔 interval', 'int32 · 1–60', '5', '3 秒', `<span class="hrow"><span class="inp sm mono" style="width:56px">10</span><span class="btn sm">下发</span></span>`)}</table>
                <div class="hrow"><span class="dot ok"></span>指示灯已下发：平台已接收，设备已回执，回读一致</div></div></div>
        <div class="col" style="width:290px"><div class="col-h">MQTT 测试<span class="grow"></span><span class="btn sm">断开</span></div>
            <div class="col-b"><div class="hrow"><span class="dot ok"></span>测试设备 classroom-test 已连接</div>
                <div class="grid2" data-n="3" data-np="r">${fld('温度 temp', inp('26', 'mono'))}${fld('湿度 humi', inp('58', 'mono'))}</div>
                <span class="btn" style="align-self:flex-start">从测试设备上报</span>
                <div class="hrow muted" style="font-size:12px">消息 1024 · 平台已确认</div></div></div>
        <div class="col" style="width:300px"><div class="col-h">日志<span class="grow"></span><span class="acts-s">${I('clear-all')}</span></div>
            <div class="col-b" style="gap:0">${logl('10:42:07', '读取最新上报 4 项')}${logl('10:42:15', '下发 led=true')}${logl('10:42:15', '平台已接收 id=88213')}${logl('10:42:16', '设备回执 code=200')}${logl('10:42:17', '回读 led=true 一致')}${logl('10:43:02', '测试设备上报 id=1024')}${logl('10:43:02', '平台已确认 id=1024')}</div></div></div>`,
    status: statusbar('', { pos: false }),
}).replace('class="win pro"', 'class="win pro" style="height:480px"'));

// 24 云联调 · 连接配置
fig('24-cloud-config', 'OneNET / MQTT 联调：点击齿轮后的连接配置', `<div class="sheet"><div class="menu" style="width:340px;padding:14px;display:flex;flex-direction:column;gap:10px">
    <div class="grid2">${fld('产品 ID', inp('a1B2c3D4', 'mono'))}${fld('设备名称', inp('classroom-01', 'mono'))}</div>
    ${fld('产品密钥', inp('••••••••••••••••'))}${fld('TLS 接入地址', sel('产品智能接入域名'))}
    ${fld('CA 证书（可选）', `<div class="hrow"><span class="inp ro grow"><span class="ph">未选择</span></span><span class="btn">浏览…</span></div>`)}
    ${fld('物模型', `<div class="hrow"><span class="inp ro grow">classroom.json · 4 个属性</span><span class="btn">导入…</span></div>`)}
    <div class="hrow" style="justify-content:flex-end"><span class="btn pri">保存</span></div></div></div>`);
