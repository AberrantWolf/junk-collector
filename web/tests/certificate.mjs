import { waitForServer } from './support/runtime.mjs';
import { stopProcess } from './support/runtime.mjs';
// Real-server public-certificate download and explicitly trusted HTTPS enrollment.
import { chromium, expect } from './support/browser.mjs';
import { spawn, spawnSync } from './support/runtime.mjs';
import { mkdtemp, writeFile, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import https from 'node:https';
import { createHash, randomBytes } from 'node:crypto';
import assert from 'node:assert/strict';
import { fixturePorts } from './support/runtime.mjs';
const ports = await fixturePorts(3);
import { settingsSection } from './shell.mjs';
const root = path.resolve(import.meta.dirname, '../..');
const scratch = await mkdtemp(path.join(tmpdir(), 'collector-certificate-'));
const config = path.join(scratch, 'collector.toml');
const password = randomBytes(24).toString('hex');
const origin = `http://localhost:${ports[1]}`;
const tlsOrigin = `https://localhost:${ports[2]}`;
const binary =
  process.env.COLLECTOR_SERVER_BINARY || path.join(root, 'target/debug/collector-server');
await writeFile(
  config,
  `archive = "${scratch}/archive"\nstate = "${scratch}/state"\npublic_bind = "127.0.0.1:${ports[0]}"\nprivate_bind = "127.0.0.1:${ports[1]}"\nlan_bind = "127.0.0.1:${ports[2]}"\nlocal_playback_bind = "127.0.0.1:0"\nallowed_origins = ["${origin}"]\n`,
);
const setup = spawnSync(binary, ['--config', config, 'setup'], {
  input: password + '\n',
  encoding: 'utf8',
});
assert.equal(setup.status, 0, setup.stderr);
assert.ok(setup.stdout.includes(`https://localhost:${ports[2]}`));
let server, browser;
let logs = '';
async function trustedRequest(certificate, route, body) {
  return new Promise((resolve, reject) => {
    const content = body ? JSON.stringify(body) : undefined;
    const request = https.request(
      tlsOrigin + route,
      {
        ca: certificate,
        method: content ? 'POST' : 'GET',
        headers: content ? { 'content-type': 'application/json' } : {},
      },
      (response) => {
        let bytes = '';
        response.on('data', (value) => (bytes += value));
        response.on('end', () => {
          try {
            resolve({ status: response.statusCode, body: JSON.parse(bytes) });
          } catch (error) {
            reject(error);
          }
        });
      },
    );
    request.setTimeout(5000, () => request.destroy(new Error('HTTPS fixture request timed out')));
    request.on('error', reject);
    request.end(content);
  });
}
try {
  server = spawn(binary, ['--config', config, 'serve']);
  server.stdout.on('data', (value) => (logs += value));
  server.stderr.on('data', (value) => (logs += value));
  await waitForServer(origin + '/healthz', server, { logs: () => logs });
  assert.equal((await fetch(origin + '/api/v1/pairing')).status, 401);
  browser = await chromium.launch({ headless: true });
  const page = await browser.newPage({
    viewport: { width: 1200, height: 900 },
    acceptDownloads: true,
  });
  page.setDefaultTimeout(15000);
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));
  await page.goto(origin);
  await page.getByLabel('Username', { exact: true }).fill('owner');
  await page.getByLabel('Password', { exact: true }).fill(password);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click(); // Server → Network only points to the one certificate panel, in You → Devices and apps.
  const network = await settingsSection(page, 'Network and certificate');
  await expect(network.getByRole('link', { name: 'Download the certificate' })).toHaveCount(0);
  await network.getByRole('button', { name: 'You → Devices and apps', exact: true }).click();
  await expect(
    page
      .getByRole('navigation', { name: 'Settings sections', exact: true })
      .getByRole('button', { name: 'Devices and apps', exact: true }),
  ).toHaveAttribute('aria-current', 'page');
  const panel = page.getByRole('region', { name: 'Server certificate', exact: true });
  await panel.getByRole('link', { name: 'Download the certificate', exact: true }).waitFor();
  const downloadPromise = page.waitForEvent('download');
  await panel.getByRole('link', { name: 'Download the certificate', exact: true }).click();
  const download = await downloadPromise;
  assert.equal(download.suggestedFilename(), 'junk-collector-certificate.pem');
  const downloaded = path.join(scratch, 'downloaded-cert.pem');
  await download.saveAs(downloaded);
  const bytes = await readFile(downloaded);
  const certificate = bytes.toString('utf8');
  assert.equal(certificate, await readFile(path.join(scratch, 'state/tls/cert.pem'), 'utf8'));
  assert.ok(!certificate.includes('PRIVATE KEY'));
  const fingerprint = createHash('sha256').update(bytes).digest('hex');
  await expect(panel.locator('.you-fingerprint')).toHaveText(fingerprint);
  assert.ok(setup.stdout.includes(fingerprint));
  const help = panel.locator('details');
  assert.ok((await help.count()) > 0, 'certificate trust help is missing');
  for (const section of await help.all()) {
    await section.locator('summary').click();
    assert.equal(await section.evaluate((node) => node.open), true);
  }
  await page.setViewportSize({ width: 390, height: 844 });
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
  await page.screenshot({ path: '/tmp/collector-certificate-help.png', fullPage: true });
  // No rejectUnauthorized:false: the downloaded public PEM must actually validate TLS.
  assert.equal((await trustedRequest(certificate, '/api/v1/identity')).status, 200);
  const start = await trustedRequest(certificate, '/api/v1/enrollments/start', {
    device_name: 'Certificate download acceptance',
  });
  assert.equal(start.status, 200);
  const enrollment = start.body;
  // Explicit certificate trust in Trash Amp does not establish browser trust: use local management approval.
  await page.goto(origin + '/pair?code=' + encodeURIComponent(enrollment.user_code));
  await expect(page.getByText('Certificate download acceptance', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Approve this app', exact: true }).click();
  await expect(page.getByRole('status')).toBeVisible();
  await expect(page.getByLabel('Approval code', { exact: true })).toHaveCount(0);
  const complete = await trustedRequest(
    certificate,
    `/api/v1/enrollments/${enrollment.id}/complete`,
    { completion_secret: enrollment.completion_secret },
  );
  assert.equal(complete.status, 200);
  assert.equal(complete.body.username, 'owner');
  // A failed certificate read stays visible and retryable on a new panel.
  await page.goto(origin);
  await page.route('**/api/v1/pairing', (route) =>
    route.fulfill({
      status: 503,
      json: { error: { code: 'unavailable', message: 'Temporary certificate read failure' } },
    }),
  );
  await settingsSection(page, 'Devices and apps');
  await panel.getByRole('button', { name: 'Try again', exact: true }).waitFor();
  await page.unroute('**/api/v1/pairing');
  await panel.getByRole('button', { name: 'Try again', exact: true }).click();
  await panel.getByRole('link', { name: 'Download the certificate', exact: true }).waitFor();
  assert.deepEqual(errors, []);
  console.log(
    'Certificate acceptance passed: authenticated browser PEM download, exact startup/file fingerprint, no private key, mobile help and retry, explicitly validated HTTPS, local browser approval and one-time issuance.',
  );
} finally {
  await browser?.close();
  await stopProcess(server);
  await rm(scratch, { recursive: true, force: true });
}
