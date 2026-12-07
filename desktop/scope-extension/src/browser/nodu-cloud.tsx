// SPDX-License-Identifier: MIT
import * as React from 'react';
import type { WorkbenchPaneProps } from '../common/nodu-workbench';
import type { CloudCommand, CloudStatus } from '../common/nodu-cloud';

const evidence = { accepted: '已确认', rejected: '已拒绝', unknown: '未知', matched: '新鲜值匹配', pending: '等待新上报', mismatch: '新值不匹配', unavailable: '回读不可用' };
function complete(command: CloudCommand): boolean { return command.platform === 'accepted' && command.device === 'accepted' && command.readback === 'matched'; }

export function CloudPane(props: WorkbenchPaneProps): React.ReactElement {
    const [status, setStatus] = React.useState<CloudStatus>();
    const [httpProduct, setHttpProduct] = React.useState(''), [httpDevice, setHttpDevice] = React.useState(''), [productKey, setProductKey] = React.useState('');
    const [mqttProduct, setMqttProduct] = React.useState(''), [mqttDevice, setMqttDevice] = React.useState(''), [deviceKey, setDeviceKey] = React.useState('');
    const [endpoint, setEndpoint] = React.useState<'legacy' | 'product'>('legacy'), [independent, setIndependent] = React.useState(false);
    const [certificateFile, setCertificateFile] = React.useState(''), [maxAge, setMaxAge] = React.useState('15');
    const [modelFile, setModelFile] = React.useState(''), [modelJson, setModelJson] = React.useState('');
    const [params, setParams] = React.useState('{}'), [postParams, setPostParams] = React.useState('{}');
    const [busy, setBusy] = React.useState(''), [error, setError] = React.useState('');
    const mounted = React.useRef(true), call = React.useRef(props.call); call.current = props.call;
    const load = React.useCallback(async (initialize = false): Promise<void> => {
        const next = await call.current<CloudStatus>('cloud.status');
        if (!mounted.current) return;
        setStatus(next);
        if (initialize) {
            setHttpProduct(next.config.http.productId); setHttpDevice(next.config.http.deviceName);
            setMqttProduct(next.config.mqtt.productId); setMqttDevice(next.config.mqtt.deviceName); setEndpoint(next.config.mqtt.endpoint);
            setIndependent(next.config.mqtt.independent); setMaxAge(String(next.config.maxAgeSeconds));
        }
    }, []);
    React.useEffect(() => {
        mounted.current = true;
        void load(true).catch(failure => { if (mounted.current) setError(failure instanceof Error ? failure.message : String(failure)); });
        const interval = window.setInterval(() => { void load().catch(() => undefined); }, 2500);
        return () => { mounted.current = false; window.clearInterval(interval); };
    }, [load]);
    const run = async (action: string, args: Record<string, unknown> = {}): Promise<boolean> => {
        setBusy(action); setError('');
        try { await call.current(action, args); await load(); return true; }
        catch (failure) { if (mounted.current) setError(failure instanceof Error ? failure.message : String(failure)); return false; }
        finally { if (mounted.current) setBusy(''); }
    };
    const jsonAction = async (action: string, text: string): Promise<void> => {
        try { const value: unknown = JSON.parse(text); await run(action, { params: value }); }
        catch (failure) { setError(failure instanceof Error ? failure.message : String(failure)); }
    };
    const save = async (): Promise<void> => {
        const saved = await run('cloud.save', { config: {
            http: { productId: httpProduct, deviceName: httpDevice, ...(productKey ? { productKey } : {}) },
            mqtt: { productId: mqttProduct, deviceName: mqttDevice, ...(deviceKey ? { deviceKey } : {}), endpoint, independent, ...(certificateFile ? { certificateFile } : {}) }, maxAgeSeconds: Number(maxAge)
        } });
        if (saved) { setProductKey(''); setDeviceKey(''); }
    };
    const mqttStatus = status?.mqtt.status;
    return <section className="nodu-workbench-pane nodu-cloud-pane" aria-label="OneNET 与 MQTT 联调">
        <h3>OneNET / MQTT 联调</h3>
        <p>HTTP 面板观察已部署的设备。MQTT 面板使用单独注册的测试设备，连接和消息来源分开显示。</p>
        <details open={!status?.config.http.productId}><summary>本机连接配置</summary><div className="nodu-project-form">
            <h4>HTTP 设备观察</h4>
            <label className="nodu-project-field">产品 ID<input value={httpProduct} disabled={!!busy} onChange={event => setHttpProduct(event.currentTarget.value)} /></label>
            <label className="nodu-project-field">实板设备名称<input value={httpDevice} disabled={!!busy} onChange={event => setHttpDevice(event.currentTarget.value)} /></label>
            <label className="nodu-project-field">产品密钥 product_key<input type="password" autoComplete="new-password" value={productKey} disabled={!!busy} placeholder={status?.config.http.hasProductKey ? '已保存，留空沿用' : 'Base64 产品密钥'} onChange={event => setProductKey(event.currentTarget.value)} /></label>
            <label className="nodu-project-field">数据时效阈值（秒）<input type="number" min="1" max="3600" value={maxAge} disabled={!!busy} onChange={event => setMaxAge(event.currentTarget.value)} /></label>
            <h4>MQTT 独立测试设备</h4>
            <label className="nodu-project-field">测试产品 ID<input value={mqttProduct} disabled={!!busy} onChange={event => setMqttProduct(event.currentTarget.value)} /></label>
            <label className="nodu-project-field">测试设备名称<input value={mqttDevice} disabled={!!busy} onChange={event => setMqttDevice(event.currentTarget.value)} /></label>
            <label className="nodu-project-field">测试设备密钥 device_key<input type="password" autoComplete="new-password" value={deviceKey} disabled={!!busy} placeholder={status?.config.mqtt.hasDeviceKey ? '已保存，留空沿用' : 'Base64 设备密钥'} onChange={event => setDeviceKey(event.currentTarget.value)} /></label>
            <label className="nodu-project-field">TLS 接入地址<select value={endpoint} disabled={!!busy} onChange={event => setEndpoint(event.currentTarget.value as 'legacy' | 'product')}><option value="legacy">mqttstls.heclouds.com</option><option value="product">产品智能接入域名</option></select></label>
            <label className="nodu-project-field">CA 证书路径（可选）<input value={certificateFile} disabled={!!busy} placeholder={status?.config.mqtt.hasCertificate ? '已保存自定义 CA，留空沿用' : '使用系统信任库，或填写官方 CA PEM 路径'} onChange={event => setCertificateFile(event.currentTarget.value)} /></label>
            <label className="nodu-project-check"><input type="checkbox" checked={independent} disabled={!!busy} onChange={event => setIndependent(event.currentTarget.checked)} />我已为此面板单独注册测试设备，身份与实板不同</label>
            <p>密钥保存在本机私有配置中，保存后输入框清空。</p>
            <div className="nodu-project-actions"><button type="button" className="theia-button" disabled={!!busy} onClick={() => void save()}>保存本机配置</button></div>
        </div></details>
        <details open={!status?.model}><summary>物模型{status?.model ? ` · ${status.model.properties.length} 个属性` : ''}</summary>
            <label className="nodu-project-field">JSON 文件路径<input value={modelFile} disabled={!!busy} placeholder="OneNET 导出的物模型 JSON" onChange={event => setModelFile(event.currentTarget.value)} /></label>
            <label className="nodu-project-field">或粘贴物模型<textarea rows={6} value={modelJson} disabled={!!busy} spellCheck={false} onChange={event => setModelJson(event.currentTarget.value)} /></label>
            <button type="button" className="theia-button secondary" disabled={!!busy || !modelFile.trim() && !modelJson.trim()} onClick={() => void run('cloud.model', modelFile.trim() ? { file: modelFile.trim() } : { json: modelJson })}>校验并导入物模型</button>
            {status?.model && <table><thead><tr><th>属性</th><th>类型</th><th>权限</th><th>约束</th></tr></thead><tbody>{status.model.properties.map(property => <tr key={property.identifier}><td>{property.name}<br /><code>{property.identifier}</code></td><td>{property.dataType.type}</td><td>{property.accessMode}</td><td><code>{JSON.stringify(property.dataType.specs)}</code></td></tr>)}</tbody></table>}
        </details>
        <h4>HTTP 实板属性</h4>
        <p>{status?.config.http.productId || '未配置产品'} / {status?.config.http.deviceName || '未配置设备'}</p>
        <button type="button" className="theia-button secondary" disabled={!!busy || !status?.config.http.hasProductKey} onClick={() => void run('cloud.query')}>读取最新上报</button>
        {status?.query && <table><thead><tr><th>属性</th><th>上报值</th><th>距今</th><th>校验</th></tr></thead><tbody>{status.query.values.map(row => <tr key={row.identifier}><td><code>{row.identifier}</code></td><td><code>{JSON.stringify(row.value)}</code></td><td>{row.ageSeconds === null ? '无时间' : `${row.ageSeconds.toFixed(1)} 秒`}</td><td>{row.error ?? (row.fresh ? '类型与时效通过' : '过期或未来时间')}</td></tr>)}</tbody></table>}
        <label className="nodu-project-field">待下发属性 JSON<textarea rows={4} value={params} disabled={!!busy} spellCheck={false} onChange={event => setParams(event.currentTarget.value)} /></label>
        <button type="button" className="theia-button main" disabled={!!busy || !status?.model || !status.config.http.hasProductKey} onClick={() => void jsonAction('cloud.set', params)}>下发属性并核对</button>
        {!!status?.commands.length && <table><thead><tr><th>请求</th><th>平台</th><th>设备回执</th><th>状态回读</th></tr></thead><tbody>{status.commands.slice().reverse().map(command => <tr key={command.id}>
            <td><code>{JSON.stringify(command.params)}</code><br />{complete(command) ? '协议闭环通过，实物输出待现场验收' : command.message || '请分别核对三阶段结果'}</td>
            <td>{evidence[command.platform]}</td><td>{evidence[command.device]}{command.deviceCode !== undefined && ` (${command.deviceCode})`}<br />{command.deviceRequestId}</td>
            <td>{evidence[command.readback]} <button type="button" className="scope-text-button" disabled={!!busy} onClick={() => void run('cloud.verify', { id: command.id })}>重新回读</button></td>
        </tr>)}</tbody></table>}
        <h4>MQTT 测试会话</h4>
        <p>{status?.mqtt.identity ?? '尚未连接'} · {mqttStatus === 'ready' ? '已连接并确认订阅' : mqttStatus === 'connecting' ? '连接中' : mqttStatus === 'error' ? '连接失败' : '已断开'}</p>
        <div className="nodu-project-actions"><button type="button" className="theia-button secondary" disabled={!!busy || mqttStatus === 'ready' || mqttStatus === 'connecting' || !status?.config.mqtt.hasDeviceKey} onClick={() => void run('cloud.mqtt.connect')}>连接独立测试设备</button>
            <button type="button" className="theia-button secondary" onClick={() => void run('cloud.mqtt.disconnect')}>断开测试连接</button></div>
        {status?.mqtt.subscriptions.map(topic => <p key={topic}><code>{topic}</code></p>)}
        <label className="nodu-project-field">测试设备上报 JSON<textarea rows={4} value={postParams} disabled={!!busy} spellCheck={false} onChange={event => setPostParams(event.currentTarget.value)} /></label>
        <button type="button" className="theia-button secondary" disabled={!!busy || mqttStatus !== 'ready' || !status?.model} onClick={() => void jsonAction('cloud.mqtt.post', postParams)}>从测试设备上报</button>
        {!!status?.mqtt.posts.length && <table><thead><tr><th>消息 ID</th><th>PUBACK</th><th>平台物模型回执</th></tr></thead><tbody>{status.mqtt.posts.slice().reverse().map(post => <tr key={post.id}><td><code>{post.id}</code></td><td>{post.transport === 'acknowledged' ? '已确认' : post.transport === 'pending' ? '等待' : '未知'}</td><td>{post.platform === 'accepted' ? '接受' : post.platform === 'rejected' ? '拒绝' : post.platform === 'pending' ? '等待' : '未知'}{post.code !== undefined && ` (${post.code})`}</td></tr>)}</tbody></table>}
        {!!status?.mqtt.commands.length && <div><h4>测试端收到的设置命令</h4>{status.mqtt.commands.map(command => <div key={command.id}><code>{command.id}　{JSON.stringify(command.params)}</code><p>{command.error ?? (command.applied ? '已应用到本机测试状态' : '等待测试端应用')}</p><button type="button" className="theia-button secondary" disabled={!!busy || !command.valid || command.applied || mqttStatus !== 'ready'} onClick={() => void run('cloud.mqtt.apply', { id: command.id })}>测试端应用并回执</button></div>)}</div>}
        {!!status?.logs.length && <details><summary>联调消息记录</summary><pre tabIndex={0} aria-label="联调日志">{status.logs.slice(-60).map(log => `${new Date(log.at).toLocaleTimeString()} ${log.kind} ${log.message}${log.topic ? ` ${log.topic}` : ''}${log.payload === undefined ? '' : `\n${JSON.stringify(log.payload)}`}`).join('\n')}</pre></details>}
        {busy && <p role="status">{busy === 'cloud.set' ? '已开始下发与回读验证，请等待结果。' : '正在处理…'}</p>}
        {error && <p role="alert" className="nodu-c-error-text">{error}</p>}
    </section>;
}
