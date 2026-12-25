// SPDX-License-Identifier: MIT
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs/promises');
const path = require('node:path');
const os = require('node:os');
const net = require('node:net');
const { EventEmitter, once } = require('node:events');
const mqtt = require('mqtt');
const mqttPacket = require('mqtt-packet');
const { CloudController, cloudToken, cloudPropertyRows } = require('../lib/node/nodu-cloud');
const { parseCloudModel, validateCloudParams } = require('../lib/common/nodu-cloud');
const productKey = Buffer.from('synthetic-http-product-key').toString('base64');
const deviceKey = Buffer.from('synthetic-mqtt-device-key').toString('base64');
const model = {
    properties: [
        { identifier: 'temperature', name: '温度', accessMode: 'r', dataType: { type: 'float', specs: { min: '-20', max: '60', step: '0.1' } } },
        { identifier: 'light', name: '灯', accessMode: 'rw', dataType: { type: 'bool' } },
        { identifier: 'level', name: '等级', accessMode: 'rw', dataType: { type: 'int32', specs: { min: '0', max: '100', step: '5' } } },
        { identifier: 'scene', name: '场景', accessMode: 'rw', dataType: { type: 'enum', specs: { 0: '手动', 1: '自动' } } },
        { identifier: 'threshold', name: '阈值', accessMode: 'rw', dataType: { type: 'struct', specs: [
            { identifier: 'trigger', dataType: { type: 'float', specs: { min: '0', max: '65.535', step: '0.01' } } },
            { identifier: 'enabled', dataType: { type: 'bool' } }
        ] } }
    ]
};
const config = { http: { productId: 'product123', deviceName: 'physical-board', productKey },
    mqtt: { productId: 'product123', deviceName: 'nodu-test', deviceKey, independent: true, endpoint: 'legacy' }, maxAgeSeconds: 15 };
const response = data => new Response(JSON.stringify(data), { status: 200, headers: { 'content-type': 'application/json' } });

async function fixture(t, dependencies = {}) {
    const root = await fs.mkdtemp(path.join(os.tmpdir(), 'nodu-cloud-'));
    const events = [], host = { project: { path: path.join(root, 'project') }, dataDir: path.join(root, 'private'), emit: (...args) => events.push(args) };
    await fs.mkdir(host.project.path);
    const controller = new CloudController({ sleep: async () => undefined, ...dependencies });
    t.after(async () => { await controller.dispose(); await fs.rm(root, { recursive: true, force: true }); });
    const call = (action, args = {}) => controller.handle(action, args, host);
    await call('cloud.save', { config }); await call('cloud.model', { json: JSON.stringify(model) });
    return { root, host, controller, call, events };
}

test('OneNET token matches an independent Python HMAC vector and encodes resource once', () => {
    const key = 'bm9kdS1zeW50aGV0aWMta2V5LTMyLWJ5dGVzLTAwMDAx';
    const token = cloudToken(key, 'products/demo123/devices/nodu-test', '2018-10-31', 1800000000);
    assert.equal(token, 'version=2018-10-31&res=products%2Fdemo123%2Fdevices%2Fnodu-test&et=1800000000&method=sha256&sign=wVZufJGXC5JRqI%2FeN%2BftE2m0XQb9lCROSQXP7hB6xDU%3D');
    assert.throws(() => cloudToken('not-base64', 'products/x', '2022-05-01', 1800000000));
});

test('model validates permissions, exact decimal steps, enums and complete structures', () => {
    const parsed = parseCloudModel(model);
    assert.deepEqual(validateCloudParams(parsed, { threshold: { trigger: 0.3, enabled: true } }, 'set'), { threshold: { trigger: 0.3, enabled: true } });
    assert.throws(() => validateCloudParams(parsed, { temperature: 20 }, 'set'), /只读/);
    assert.throws(() => validateCloudParams(parsed, { light: 1 }, 'set'), /true/);
    assert.throws(() => validateCloudParams(parsed, { level: 7 }, 'set'), /步进/);
    assert.throws(() => validateCloudParams(parsed, { scene: 9 }, 'set'), /枚举/);
    assert.throws(() => validateCloudParams(parsed, { threshold: { trigger: 65.535, enabled: true } }, 'set'), /步进/);
    assert.throws(() => validateCloudParams(parsed, { threshold: { trigger: 30 } }, 'set'), /完整结构体/);
    assert.throws(() => parseCloudModel({ properties: [...model.properties, model.properties[0]] }), /重复/);
    assert.throws(() => parseCloudModel({ properties: [{ identifier: '__proto__', accessMode: 'rw', dataType: { type: 'bool' } }] }));
});

test('private credentials remain outside the project with mode 0600 and never enter status or logs', async t => {
    const f = await fixture(t), status = await f.call('cloud.status');
    assert(status.config.http.hasProductKey && status.config.mqtt.hasDeviceKey);
    assert(!JSON.stringify(status).includes(productKey)); assert(!JSON.stringify(status).includes(deviceKey));
    assert.deepEqual(await fs.readdir(f.host.project.path), []);
    const folder = path.join(f.host.dataDir, 'cloud'), files = await fs.readdir(folder);
    const stored = path.join(folder, files[0]);
    if (process.platform !== 'win32') assert.equal((await fs.stat(stored)).mode & 0o777, 0o600);
    assert.equal(JSON.parse(await fs.readFile(stored)).http.productKey, productKey);
    await f.call('cloud.save', { config: { http: { productKey: '' }, mqtt: { deviceKey: '' } } });
    assert((await f.call('cloud.status')).config.http.hasProductKey);
    assert(!JSON.stringify(f.events).includes(productKey));
});

test('corrupt private JSON and invalid private model never leak parser excerpts', async t => {
    const f = await fixture(t), folder = path.join(f.host.dataDir, 'cloud'), file = path.join(folder, (await fs.readdir(folder))[0]);
    const synthetic = 'SYNTHETIC_SECRET_VALUE_123456';
    await fs.writeFile(file, synthetic, { mode: 0o600 });
    await assert.rejects(f.call('cloud.status'), error => error.code === 'cloudStorage' && !error.message.includes('SYNTHETIC'));
    await fs.writeFile(file, JSON.stringify({ schema: 1, ...config, maxAgeSeconds: 15, model: { properties: [{ identifier: 'light', accessMode: 'rw', dataType: { type: synthetic } }] } }), { mode: 0o600 });
    await assert.rejects(f.call('cloud.status'), error => error.code === 'cloudStorage' && !error.message.includes('SYNTHETIC'));
    assert(!JSON.stringify(f.events).includes(synthetic));
});

test('HTTP uses official HTTPS host, product credentials and blocked redirects', async t => {
    let received;
    const f = await fixture(t, { fetch: async (url, options) => { received = { url: String(url), options }; return response({ code: 0, data: [] }); } });
    await f.call('cloud.query');
    assert(received.url.startsWith('https://iot-api.heclouds.com/thingmodel/query-device-property?'));
    assert.equal(received.options.redirect, 'error');
    assert(received.options.headers.authorization.startsWith('version=2022-05-01&res=products%2Fproduct123&'));
    assert.equal(received.options.method, 'GET');
    f.controller.dependencies.fetch = async () => Response.redirect('https://example.invalid/credential-sink', 302);
    await assert.rejects(f.call('cloud.query'), /HTTP 302/);
});

test('property parsing rejects stale, future, missing and malformed values independently', () => {
    const now = 1700000000000;
    const rows = cloudPropertyRows([
        { identifier: 'temperature', value: '20.3', data_type: 'float', time: now - 1000 },
        { identifier: 'light', value: 'true', data_type: 'bool', time: now - 20000 },
        { identifier: 'level', value: '5', data_type: 'int32', time: now + 1000 },
        { identifier: 'scene', value: '9', data_type: 'enum', time: now },
        { identifier: 'threshold', value: null, data_type: 'struct', time: null }
    ], parseCloudModel(model), now, 15);
    assert(rows[0].valid && rows[0].fresh); assert(!rows[1].fresh); assert(!rows[2].fresh); assert(!rows[3].valid); assert(!rows[4].valid);
    assert.throws(() => cloudPropertyRows([{ identifier: 'light' }, { identifier: 'light' }], undefined, now, 15), /重复/);
});

test('HTTP control requires platform acceptance, correlated device acknowledgement and fresh matching readback', async t => {
    let now = 1700000000000, sent = false, postCount = 0;
    const f = await fixture(t, { now: () => now, fetch: async (url, options) => {
        if (options.method === 'POST') {
            postCount++; sent = true; now += 1000;
            assert.deepEqual(JSON.parse(options.body).params, { light: true });
            return response({ code: 0, data: { id: 'device-command-1', code: 200 } });
        }
        return response({ code: 0, data: [{ identifier: 'light', value: sent ? 'true' : 'false', data_type: 'bool', time: sent ? now : now - 1000 }] });
    } });
    const result = await f.call('cloud.set', { params: { light: true } });
    assert.equal(result.platform, 'accepted'); assert.equal(result.device, 'accepted'); assert.equal(result.readback, 'matched'); assert.equal(postCount, 1);
    now += 20000;
    assert.equal((await f.call('cloud.status')).query.values[0].fresh, false);
    await f.call('cloud.verify', { id: result.id }); assert.equal(postCount, 1);
});

test('HTTP acceptance without device id or unchanged cached value remains unverified', async t => {
    const now = 1700000000000; let posts = 0;
    const f = await fixture(t, { now: () => now, fetch: async (_url, options) => {
        if (options.method === 'POST') { posts++; return response({ code: 0, data: { code: 200 } }); }
        return response({ code: 0, data: [{ identifier: 'light', value: 'true', data_type: 'bool', time: now - 1000 }] });
    } });
    const result = await f.call('cloud.set', { params: { light: true } });
    assert.equal(result.platform, 'accepted'); assert.equal(result.device, 'unknown'); assert.equal(result.readback, 'pending'); assert.equal(posts, 1);
});

test('HTTP timeout or unexpected reply never retries a write or reports device success', async t => {
    let posts = 0, now = 1700000000000;
    const f = await fixture(t, { now: () => now, fetch: async (_url, options) => {
        if (options.method === 'POST') { posts++; now += 1000; throw new Error(`test transport failed ${productKey}`); }
        return response({ code: 0, data: [{ identifier: 'light', value: 'true', data_type: 'bool', time: now }] });
    } });
    const result = await f.call('cloud.set', { params: { light: true } });
    assert.equal(result.platform, 'unknown'); assert.equal(result.device, 'unknown'); assert.equal(posts, 1);
    assert(!JSON.stringify(await f.call('cloud.status')).includes(productKey));
});

test('HTTP response bounds and timeouts prevent unbounded operations', async t => {
    const f = await fixture(t, { requestTimeoutMs: 20, fetch: async () => new Response('x', { headers: { 'content-length': '3000000' } }) });
    await assert.rejects(f.call('cloud.query'), /2 MB/);
    f.controller.dependencies.fetch = async (_url, options) => new Promise((_resolve, reject) => options.signal.addEventListener('abort', () => reject(new Error('aborted')), { once: true }));
    await assert.rejects(f.call('cloud.query'), /超时/);
});

test('global workbench cancellation aborts HTTP and disposal waits for in-flight work', async t => {
    let started;
    const ready = new Promise(done => { started = done; });
    const f = await fixture(t, { fetch: async (_url, options) => { started(); return new Promise((_resolve, reject) => options.signal.addEventListener('abort', () => reject(new Error(`aborted ${productKey}`)), { once: true })); } });
    const abort = new AbortController(); f.host.signal = abort.signal;
    const pending = f.call('cloud.query');
    const rejected = assert.rejects(pending, error => /取消/.test(error.message) && !error.message.includes(productKey));
    await ready; abort.abort(); await rejected;
    await f.controller.dispose();
    await assert.rejects(f.call('cloud.status'), /关闭/);
});

class FakeMqtt extends EventEmitter {
    connected = false; sent = []; grants;
    constructor(grants) { super(); this.grants = grants; setImmediate(() => { this.connected = true; this.emit('connect'); }); }
    async subscribeAsync(topics) { return topics.map(topic => ({ topic, qos: this.grants ?? 1 })); }
    async publishAsync(topic, text) { this.sent.push({ topic, payload: JSON.parse(text) }); return { cmd: 'puback', messageId: 1 }; }
    async endAsync() { this.connected = false; this.emit('close'); }
}

test('MQTT prevents physical identity reuse and only becomes ready after all SUBACK grants', async t => {
    let created = 0;
    const f = await fixture(t, { createMqtt: () => { created++; return new FakeMqtt(128); } });
    await f.call('cloud.save', { config: { mqtt: { deviceName: 'physical-board' } } });
    await assert.rejects(f.call('cloud.mqtt.connect'), /实板相同/); assert.equal(created, 0);
    await f.call('cloud.save', { config: { mqtt: { deviceName: 'nodu-test' } } });
    await assert.rejects(f.call('cloud.mqtt.connect'), /订阅/);
    assert.notEqual((await f.call('cloud.status')).mqtt.status, 'ready');
});

test('MQTT PUBACK is distinct from matching application response and logs redact credentials', async t => {
    let client;
    const f = await fixture(t, { createMqtt: (url, options) => {
        assert.equal(url, 'mqtts://mqttstls.heclouds.com:8883'); assert.equal(options.rejectUnauthorized, true);
        assert.equal(options.protocolVersion, 4); assert.equal(options.username, config.mqtt.productId);
        assert(options.password.startsWith('version=2018-10-31&res=products%2Fproduct123%2Fdevices%2Fnodu-test'));
        return client = new FakeMqtt();
    } });
    await f.call('cloud.mqtt.connect');
    const result = await f.call('cloud.mqtt.post', { params: { temperature: 20.3 } });
    assert.equal(result.transport, 'acknowledged'); assert.equal(result.platform, 'pending');
    const topic = '$sys/product123/nodu-test/thing/property/post/reply';
    client.emit('message', topic, Buffer.from(JSON.stringify({ id: 'wrong-id', code: 200, password: deviceKey })));
    assert.equal((await f.call('cloud.status')).mqtt.posts[0].platform, 'pending');
    client.emit('message', topic, Buffer.from(JSON.stringify({ id: result.id, code: 200 })));
    assert.equal((await f.call('cloud.status')).mqtt.posts[0].platform, 'accepted');
    assert(!JSON.stringify(await f.call('cloud.status')).includes(deviceKey));
    client.emit('message', '$sys/product123/nodu-test/thing/property/set', Buffer.from(JSON.stringify({ id: 'set-1', params: { light: true } })));
    await f.call('cloud.mqtt.apply', { id: 'set-1' });
    assert.equal((await f.call('cloud.status')).mqtt.testValues.light, true);
    await assert.rejects(f.call('cloud.mqtt.apply', { id: 'set-1' }), /已经应用/);
    assert(client.sent.some(message => message.topic.endsWith('set_reply') && message.payload.id === 'set-1' && message.payload.code === 200));
});

test('unexpected MQTT close releases identity ownership and allows an explicit reconnect', async t => {
    let client;
    const f = await fixture(t, { createMqtt: () => client = new FakeMqtt() });
    await f.call('cloud.mqtt.connect'); client.connected = false; client.emit('close');
    assert.equal((await f.call('cloud.status')).mqtt.status, 'disconnected');
    await f.call('cloud.mqtt.connect');
    assert.equal((await f.call('cloud.status')).mqtt.status, 'ready');
});

test('late PUBACK after disconnect cannot update test state', async t => {
    let client, acknowledge, published;
    const started = new Promise(done => { published = done; });
    const f = await fixture(t, { createMqtt: () => {
        client = new FakeMqtt();
        client.publishAsync = () => { published(); return new Promise(done => { acknowledge = done; }); };
        return client;
    } });
    await f.call('cloud.mqtt.connect');
    const post = f.call('cloud.mqtt.post', { params: { temperature: 22.2 } });
    await started; await f.call('cloud.mqtt.disconnect'); acknowledge({ cmd: 'puback', messageId: 1 });
    assert.equal((await post).transport, 'unknown');
    assert.deepEqual((await f.call('cloud.status')).mqtt.testValues, {});
    await f.call('cloud.mqtt.connect');
    assert.deepEqual((await f.call('cloud.status')).mqtt.testValues, {});
});

test('host abort cancels MQTT connection before CONNACK', async t => {
    let started;
    const ready = new Promise(done => { started = done; });
    const f = await fixture(t, { createMqtt: () => {
        const client = new EventEmitter(); client.connected = false;
        client.endAsync = async () => client.emit('close');
        started(); return client;
    } });
    const abort = new AbortController(); f.host.signal = abort.signal;
    const pending = f.call('cloud.mqtt.connect');
    const rejected = assert.rejects(pending, /取消/);
    await ready; abort.abort(); await rejected;
    assert.notEqual((await f.call('cloud.status')).mqtt.status, 'ready');
});

test('MQTT.js runs a real local CONNECT/SUBSCRIBE/QoS1 exchange without contacting cloud', async t => {
    const packets = [], sockets = new Set();
    const broker = net.createServer(socket => {
        sockets.add(socket); socket.once('close', () => sockets.delete(socket));
        const parser = mqttPacket.parser({ protocolVersion: 4 }); socket.on('data', data => parser.parse(data));
        parser.on('packet', packet => {
            packets.push(packet.cmd);
            const send = response => socket.write(mqttPacket.generate(response, { protocolVersion: 4 }));
            if (packet.cmd === 'connect') send({ cmd: 'connack', returnCode: 0, sessionPresent: false });
            else if (packet.cmd === 'subscribe') send({ cmd: 'suback', messageId: packet.messageId, granted: packet.subscriptions.map(() => 1) });
            else if (packet.cmd === 'publish') {
                const data = JSON.parse(packet.payload.toString());
                // Application response intentionally arrives before PUBACK.
                send({ cmd: 'publish', qos: 0, retain: false, dup: false, topic: packet.topic + '/reply', payload: JSON.stringify({ id: data.id, code: 200 }) });
                send({ cmd: 'puback', messageId: packet.messageId });
            } else if (packet.cmd === 'disconnect') socket.end();
        });
    });
    broker.listen(0, '127.0.0.1'); await once(broker, 'listening');
    t.after(async () => { for (const socket of sockets) socket.destroy(); await new Promise(done => broker.close(done)); });
    const f = await fixture(t, { createMqtt: (_url, options) => mqtt.connect(`mqtt://127.0.0.1:${broker.address().port}`, options) });
    await f.call('cloud.mqtt.connect'); const post = await f.call('cloud.mqtt.post', { params: { temperature: 21.2 } });
    assert.equal(post.transport, 'acknowledged'); assert.equal(post.platform, 'accepted');
    assert(packets.includes('connect') && packets.includes('subscribe') && packets.includes('publish'));
    await f.call('cloud.mqtt.disconnect');
});
