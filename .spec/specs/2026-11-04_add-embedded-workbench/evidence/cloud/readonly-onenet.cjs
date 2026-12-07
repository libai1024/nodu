// OneNET read-only acceptance. Credentials stay in process memory and a removed private temporary directory.
const fs = require('node:fs/promises');
const path = require('node:path');
const os = require('node:os');
const { CloudController } = require('../../../../../desktop/scope-extension/lib/node/nodu-cloud');
const source = path.join(os.homedir(), '.config/classroom-onenet/connection.json');
const project = '/Users/wangwei/Project/BYSJ/2026/202713005N-智慧教室环境舒适度与能耗分析系统设计与实现 /onenet';
const resultFile = path.join(__dirname, 'readonly-onenet-result.json');
(async () => {
  let temporary, controller;
  const report = { readOnly: true, checkedAt: new Date().toISOString(), httpStatus: null, platformCode: null, queryParsed: false, fieldCount: 0, reportAgeSeconds: null, needsFreshPhysicalDataVerification: true, temporaryPrivateConfigRemoved: false };
  try {
    const stat = await fs.lstat(source).catch(() => null);
    if (!stat?.isFile()) { report.missing = ['existing_http_configuration_file']; return; }
    if ((stat.mode & 0o077) !== 0) { report.missing = ['private_configuration_permissions_0600']; return; }
    const stored = JSON.parse(await fs.readFile(source, 'utf8'));
    const productId = stored.product_id, deviceName = stored.device_name;
    const productKey = stored.product_key || (stored.api_resource === `products/${productId}` ? stored.api_key : undefined);
    const missing = [];
    if (typeof productId !== 'string' || !productId) missing.push('product_id');
    if (typeof deviceName !== 'string' || !deviceName) missing.push('device_name');
    if (typeof productKey !== 'string' || !productKey) missing.push('product_key_or_matching_product_scoped_api_key');
    if (missing.length) { report.missing = missing; return; }
    temporary = await fs.mkdtemp(path.join(os.tmpdir(), 'nodu-onenet-readonly-'));
    controller = new CloudController({ fetch: async (url, options) => {
      const endpoint = new URL(url);
      if (options.method !== 'GET' || endpoint.origin !== 'https://iot-api.heclouds.com' || endpoint.pathname !== '/thingmodel/query-device-property') throw new Error('readonly_endpoint_guard');
      const response = await fetch(url, options); report.httpStatus = response.status;
      const clone = response.clone(), reader = clone.body?.getReader();
      if (reader) {
        const chunks = []; let size = 0;
        for (;;) {
          const next = await reader.read(); if (next.done) break;
          size += next.value.byteLength;
          if (size > 2 * 1024 * 1024) { await reader.cancel(); break; }
          chunks.push(next.value);
        }
        if (size <= 2 * 1024 * 1024) {
          try { const body = JSON.parse(Buffer.concat(chunks).toString('utf8')); if (typeof body.code === 'number') report.platformCode = body.code; } catch { /* Response details are deliberately excluded. */ }
        }
      }
      return response;
    }});
    const host = { project: { path: project }, dataDir: temporary, emit() {} };
    await controller.handle('cloud.save', { config: { http: { productId, deviceName, productKey }, maxAgeSeconds: 15 } }, host);
    await controller.handle('cloud.model', { file: path.join(project, 'thingmodel-classroom.json') }, host);
    const query = await controller.handle('cloud.query', {}, host);
    report.queryParsed = true; report.fieldCount = query.values.length;
    const ages = query.values.map(value => value.ageSeconds).filter(age => Number.isFinite(age));
    report.reportAgeSeconds = ages.length ? { newest: Math.min(...ages), oldest: Math.max(...ages) } : null;
    report.freshFieldCount = query.values.filter(value => value.fresh).length;
    report.schemaValidFieldCount = query.values.filter(value => value.valid).length;
    report.needsFreshPhysicalDataVerification = true;
  } catch (error) { report.failure = typeof error?.code === 'string' && /^[A-Za-z0-9_-]+$/.test(error.code) ? error.code : 'read_only_validation_failed'; }
  finally {
    if (controller) await controller.dispose().catch(() => undefined);
    if (temporary) await fs.rm(temporary, { recursive: true, force: true });
    report.temporaryPrivateConfigRemoved = temporary ? !await fs.access(temporary).then(() => true, () => false) : true;
    await fs.writeFile(resultFile, JSON.stringify(report, null, 2) + '\n');
    console.log(JSON.stringify(report, null, 2));
  }
})().catch(() => { console.error('read_only_validation_failed'); process.exitCode = 1; });
