// SPDX-License-Identifier: MIT
import * as React from '@theia/core/shared/react';
import { NoduArduinoModel } from './nodu-arduino-model';
import { ARDUINO_COMMANDS } from '../common/nodu-arduino-protocol';
import { espRuntime } from '../common/nodu-serial-samples';
import { NoduSelect } from './nodu-select';
import { FrameworkMark } from './nodu-project-icon';
import { ARDUINO_SIMULATION_PROFILES, arduinoSimulationConfigurationError } from '../common/nodu-arduino-simulation-profiles';
import '../../style/arduino.css';

/** Arduino uses the same device popover and compact rows as the other targets. */
export function NoduArduinoDevicePanel({ model, open, exec, storage }: {
    model: NoduArduinoModel; open: boolean; exec(id: string): void; storage(anchor: HTMLElement): void;
}): React.ReactElement {
    const path = model.path, project = model.project;
    React.useEffect(() => {
        if (!open || !path) { return; }
        const refresh = (): void => { if (!document.hidden && !model.embedded.flashing) { void model.refreshPorts().catch(cause => { model.error = cause instanceof Error ? cause.message : String(cause); model.fire(); }); } };
        refresh(); const timer = setInterval(refresh, 2000); return () => clearInterval(timer);
    }, [open, path, model]);
    const locked = model.busy || model.loading || model.embedded.monitorBusy;
    const simulation = ARDUINO_SIMULATION_PROFILES[project?.chip as keyof typeof ARDUINO_SIMULATION_PROFILES];
    const fqbn = project?.fqbn.split(':').slice(0, 3).join(':') ?? '';
    const boards = model.boards.map(board => ({ value: board.fqbn, label: board.name }));
    if (fqbn && !boards.some(board => board.value === fqbn)) { boards.unshift({ value: fqbn, label: project?.boardName || fqbn }); }
    const selected = model.ports.find(p => p.path === model.selectedPort);
    const native = selected?.vid === 0x303a;
    const options = Object.fromEntries(model.options.map(o => [o.id, o.value]));
    const c3 = project?.chip === 'esp32c3', op = model.lastOperation;
    const build = model.embedded.lastBuild?.receipt;
    const runtime = build?.buildId && build.elfSha256 && op?.buildId === build.buildId && op.writeOutcome === 'toolSucceeded' &&
        model.embedded.monitor.open && model.embedded.monitor.state === 'open' && model.embedded.monitor.port === (op.port || op.uploadPort)
        ? espRuntime(model.embedded.monitorLines, op.createdAt, build.elfSha256) : undefined;
    const ports = model.ports.map(port => ({ value: port.path, label: port.path.replace(/^\/dev\//, ''), detail: port.label }));
    if (model.selectedPort && !ports.some(port => port.value === model.selectedPort)) { ports.unshift({ value: model.selectedPort, label: `${model.selectedPort.replace(/^\/dev\//, '')}（未连接）`, detail: '' }); }
    return <div className="nodu-c-device-compact nodu-arduino-device">
        <div className="nodu-c-compact-heading"><strong className="nodu-arduino-framework"><FrameworkMark framework="arduino"/>Arduino</strong><button className="scope-action scope-toolbar-icon" aria-label="刷新开发板与串口" title="刷新" disabled={locked} onClick={() => void model.refresh()}><i className={`codicon codicon-${model.loading ? 'loading codicon-modifier-spin' : 'refresh'}`} aria-hidden="true"/></button></div>
        {project && !project.ready && !model.loading && <div className="nodu-arduino-setup" role="status">
            {project.missingPack ? <>
                <span>请在 Arduino 存储中下载或导入 <code>{project.missingPack}</code></span>
                <button className="theia-button secondary" disabled={locked} onClick={event => storage(event.currentTarget)}>打开 Arduino 存储</button>
            </> : <button className="theia-button secondary" disabled={locked} onClick={() => exec(ARDUINO_COMMANDS.prepare)}>
                准备 {c3 ? 'ESP32-C3' : 'ESP32-S3'} 工具链</button>}
        </div>}
        <div className="nodu-c-compact-row"><label htmlFor="nodu-arduino-board">开发板</label><NoduSelect id="nodu-arduino-board" aria-label="开发板" value={fqbn} options={boards} disabled={locked || !project} onChange={value => void model.configure({ fqbn: value })}/></div>
        <div className="nodu-c-compact-row"><label htmlFor="nodu-arduino-port">串口</label><NoduSelect id="nodu-arduino-port" aria-label="烧录串口" value={model.selectedPort} options={[{ value: '', label: '选择串口' }, ...ports]} disabled={locked} onChange={value => void model.configure({ port: value })}/></div>
        {project && <div className="nodu-c-compact-row"><label htmlFor="nodu-log-port">日志串口</label>
            <NoduSelect id="nodu-log-port" aria-label="日志串口" disabled={locked} value={project.monitor.port || ''}
                options={[{ value: '', label: '跟随烧录口' }, ...ports]} onChange={port => void model.configure({ monitor: { port } })}/></div>}
        {project && <div className="nodu-esp-guide">
            <strong>{selected ? native ? '原生 USB 候选' : '串口桥或其他串口' : '请选择实际连接的端口'}</strong>
            <span>{options.CDCOnBoot === 'cdc' ? 'Serial 输出到 USB CDC' : 'Serial 默认输出到 UART0'} · {project.monitor.baud} 波特</span>
            {!c3 && <span>Flash {options.FlashSize || '由板型决定'} · PSRAM {options.PSRAM || '由板型决定'} · {options.PartitionScheme || '默认分区'}</span>}
            {options.CDCOnBoot && <div className="nodu-esp-presets">
                <button className="theia-button secondary" disabled={locked} onClick={() => void model.configure({ options: { CDCOnBoot: 'default', ...(options.UploadMode ? { UploadMode: 'default' } : {}) } })}>串口桥 UART0</button>
                <button className="theia-button secondary" disabled={locked} onClick={() => void model.configure({ options: { CDCOnBoot: 'cdc', ...(options.USBMode ? { USBMode: 'hwcdc' } : {}), ...(options.UploadMode ? { UploadMode: 'default' } : {}) } })}>原生 USB CDC</button>
            </div>}
            <details><summary>看不到输出或端口消失</summary>
                {c3 ? '原生 USB 使用 GPIO18/19。睡眠或引脚复用会使端口消失。' : '请分清板上 UART 与 USB 接口。原生 USB 使用 GPIO19/20。TinyUSB 与硬件 CDC 不同，上传请使用 UART0 或硬件 CDC。按模块确认 Flash、OPI / QSPI PSRAM 和分区。'}
                按住 BOOT，按下并松开 RESET，再松开 BOOT。刷新后重选正确端口，核对日志口与波特率。
            </details>
            {model.embedded.lastBuild?.capacity && Object.entries(model.embedded.lastBuild.capacity).map(([key, v]) =>
                <span key={key}>{key === 'FLASH' ? '应用分区' : '静态 RAM'}　{v.used.toLocaleString()} / {v.size.toLocaleString()} B · {v.percent}% · 剩余 {(v.size - v.used).toLocaleString()} B</span>)}
            {build?.buildId && <span title={build.elfSha256}>本次构建 {build.buildId.slice(0, 8)}
                {build.configuration?.split(':')[2] && ' · ' + build.configuration.split(':')[2]}</span>}
            {runtime && <strong>{runtime.matches ? '串口固件标记与本次构建一致' : '串口固件标记不符，请核对端口和目标板'}</strong>}
            {runtime?.matches && runtime.memory && <span>运行时 Flash {runtime.memory.flash.toLocaleString()} B · PSRAM {runtime.memory.psram.toLocaleString()} B · 空闲堆 {runtime.memory.heap.toLocaleString()} B</span>}
            <button className="theia-button secondary" disabled={locked} onClick={() => void model.refreshOperation()}>查询最近烧录</button>
            {op && <span title={op.operationId}>构建 {op.buildId.slice(0, 8)} · {({ toolSucceeded:'工具成功', unknown:'结果未知，请核对设备', failed:'写入失败', notStarted:'未开始' })[op.writeOutcome]} · {op.verification === 'toolVerified' ? '工具已校验' : '校验未确认'} · {({notRequested:'未请求恢复', restored:'串口已恢复', unavailable:'串口未恢复', cancelled:'取消恢复'})[op.monitor]}</span>}
        </div>}
        {project && <div className="nodu-arduino-core"><span>Arduino-ESP32</span><span>{project.coreVersion}</span></div>}
        {project && simulation && <div className="nodu-c-compact-row"><label htmlFor="nodu-arduino-simulation">仿真配置</label><NoduSelect id="nodu-arduino-simulation" aria-label="仿真配置" disabled={locked}
            value={arduinoSimulationConfigurationError(project) ? '' : project.chip}
            options={[{ value: '', label: '保留当前开发板参数' }, { value: project.chip, label: simulation.name, detail: simulation.detail }]}
            onChange={value => { if (value) { void model.configure({ fqbn: simulation.fqbn, options: { ...simulation.options } }); } }}/></div>}
        {!!model.options.length && <details className="nodu-arduino-advanced"><summary>高级参数</summary><div>{model.options.map(option => <div key={option.id} className="nodu-c-compact-row"><label htmlFor={`nodu-arduino-option-${option.id}`}>{option.label}</label><NoduSelect id={`nodu-arduino-option-${option.id}`} aria-label={option.label} value={option.value} options={option.values} disabled={locked} onChange={value => void model.configure({ options: { [option.id]: value } })}/></div>)}</div></details>}
        {model.error && <div className="nodu-arduino-error" role="alert"><span>{model.error}</span><button aria-label="关闭错误" onClick={() => { model.error = ''; model.fire(); }}><i className="codicon codicon-close" aria-hidden="true"/></button></div>}
    </div>;
}
