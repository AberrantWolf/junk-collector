import { waitForServer } from './support/runtime.mjs';
import { stopProcess } from './support/runtime.mjs';
import { chromium, expect } from './support/browser.mjs';
import { spawn, spawnSync } from './support/runtime.mjs';
import { mkdtemp, writeFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { randomBytes } from 'node:crypto';
import assert from 'node:assert/strict';
import { fixturePorts } from './support/runtime.mjs';
const ports = await fixturePorts(3);
const root = path.resolve(import.meta.dirname, '../..');
const scratch = await mkdtemp(path.join(tmpdir(), 'collector-pair-'));
const config = path.join(scratch, 'collector.toml');
const password = randomBytes(24).toString('hex');
const multiUser = process.env.COLLECTOR_MULTI_USER === '1';
const base = `http://localhost:${ports[1]}`;
const binary =
  process.env.COLLECTOR_SERVER_BINARY || path.join(root, 'target/debug/collector-server');
await writeFile(
  config,
  `multi_user = ${multiUser}\narchive = "${scratch}/archive"\nstate = "${scratch}/state"\npublic_bind = "127.0.0.1:${ports[0]}"\nprivate_bind = "127.0.0.1:${ports[1]}"\nlan_bind = "127.0.0.1:${ports[2]}"\nlocal_playback_bind = "127.0.0.1:0"\nallowed_origins = ["${base}"]\n`,
);
const setup = spawnSync(binary, ['--config', config, 'setup'], {
  input: password + '\n',
  encoding: 'utf8',
});
assert.equal(setup.status, 0, setup.stderr);
let browser;
let server;
let logs = '';
try {
  server = spawn(binary, ['--config', config, 'serve']);
  server.stdout.on('data', (value) => (logs += value));
  server.stderr.on('data', (value) => (logs += value));
  await waitForServer(base + '/healthz', server, { logs: () => logs });
  browser = await chromium.launch({ headless: true });
  const context = await browser.newContext();
  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', (value) => errors.push(value.message));
  const started = await context.request.post(base + '/api/v1/enrollments/start', {
    data: { device_name: 'Trash Amp pairing test' },
  });
  assert.equal(started.status(), 200);
  const enrollment = await started.json();
  await page.goto(
    base + enrollment.verification_url + '?code=' + encodeURIComponent(enrollment.user_code),
  );
  if (multiUser) await page.getByLabel('Username', { exact: true }).fill('owner');
  await page.getByLabel('Password', { exact: true }).fill(password);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await expect(page.getByLabel('Approval code', { exact: true })).toHaveValue(enrollment.user_code);
  await expect(page.getByText('Trash Amp pairing test', { exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Approve this app', exact: true })).toBeVisible();
  await expect(page.getByRole('main').getByText('owner', { exact: true })).toBeVisible();
  await page.getByLabel('Approval code', { exact: true }).fill('WRONG-CODE');
  await page.getByRole('button', { name: 'Check code', exact: true }).click();
  await page.getByRole('alert').waitFor();
  if (multiUser) {
    const created = await context.request.post(base + '/api/v1/admin/users', {
      headers: { origin: base, 'idempotency-key': randomBytes(16).toString('hex') },
      data: { username: 'second', password, administrator: false },
    });
    assert.equal(created.status(), 200);
  }
  await page.getByRole('button', { name: 'Sign in as another account', exact: true }).click();
  if (multiUser) await page.getByLabel('Username', { exact: true }).fill('second');
  await page.getByLabel('Password', { exact: true }).fill(password);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await page.getByLabel('Approval code', { exact: true }).waitFor();
  if (multiUser)
    await expect(page.getByRole('main').getByText('second', { exact: true })).toBeVisible();
  await expect(page.getByText('Trash Amp pairing test', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Approve this app', exact: true }).click();
  await expect(page.getByRole('status')).toBeVisible();
  await expect(page.getByLabel('Approval code', { exact: true })).toHaveCount(0);
  await expect(page.getByRole('alert')).toHaveCount(0);
  await page.screenshot({ path: '/tmp/collector-pair-device.png', fullPage: true });
  const completed = await context.request.post(
    `${base}/api/v1/enrollments/${enrollment.id}/complete`,
    { data: { completion_secret: enrollment.completion_secret } },
  );
  assert.equal(completed.status(), 200);
  const credential = await completed.json();
  assert.equal(credential.username, multiUser ? 'second' : 'owner');
  const native = await fetch(base + '/api/v1/me', {
    headers: { authorization: 'Bearer ' + credential.credential },
  });
  assert.equal(native.status, 200);
  const replay = await context.request.post(
    `${base}/api/v1/enrollments/${enrollment.id}/complete`,
    { data: { completion_secret: enrollment.completion_secret } },
  );
  assert.notEqual(replay.status(), 200);
  assert.deepEqual(errors, []);
  console.log(
    'Pairing browser journey passed: signed-out destination, account display, invalid code retry, sign-out destination, approval, native credential and one-time completion.',
  );
} finally {
  await browser?.close();
  await stopProcess(server);
  await rm(scratch, { recursive: true, force: true });
}
