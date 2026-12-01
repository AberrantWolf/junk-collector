import { stopProcess } from './support/runtime.mjs';
// Real stopped-server backup receipts and administrator UI, in disposable storage.
import { chromium, expect } from './support/browser.mjs';
import { spawn, spawnSync } from './support/runtime.mjs';
import { mkdtemp, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import assert from 'node:assert/strict';
import { settingsSection } from './shell.mjs';
import { randomBytes } from 'node:crypto';
import { fixturePorts } from './support/runtime.mjs';
const ports = await fixturePorts(3);
const root = path.resolve(import.meta.dirname, '../..'),
  scratch = await mkdtemp(path.join(tmpdir(), 'collector-backup-reminder-')),
  config = path.join(scratch, 'collector.toml'),
  binary = process.env.COLLECTOR_SERVER_BINARY || path.join(root, 'target/debug/collector-server'),
  password = randomBytes(24).toString('hex'),
  origin = `http://localhost:${ports[1]}`;
const base = `archive = "${scratch}/archive"\nstate = "${scratch}/state"\npublic_bind = "127.0.0.1:${ports[0]}"\nprivate_bind = "127.0.0.1:${ports[1]}"\nlan_bind = "127.0.0.1:${ports[2]}"\nlocal_playback_bind = "127.0.0.1:0"\nauthentication_origin = "https://localhost:${ports[2]}"\nallowed_origins = ["${origin}"]\n[backup_reminder]\nafter_days = 30\n`;
await writeFile(config, base);
const cli = (args, input) =>
  spawnSync(binary, ['--config', config, ...args], { input, encoding: 'utf8', timeout: 60000 });
const setup = cli(['setup', '--username', 'owner'], password);
assert.equal(setup.status, 0, setup.stderr);
let server,
  browser,
  page,
  logs = '';
async function start() {
  server = spawn(binary, ['--config', config, 'serve'], { stdio: ['ignore', 'pipe', 'pipe'] });
  server.stdout.on('data', (v) => (logs += v));
  server.stderr.on('data', (v) => (logs += v));
  for (let i = 0; i < 300; i++) {
    if (server.exitCode !== null) throw Error(logs);
    try {
      if ((await fetch(`http://127.0.0.1:${ports[0]}/healthz`)).ok) return;
    } catch {}
    await new Promise((r) => setTimeout(r, 100));
  }
  throw Error('Server readiness timeout: ' + logs);
}
async function stop() {
  await stopProcess(server);
}
const reminderState = () =>
  page.evaluate(async () => (await readCatalog('/api/v1/admin/settings')).backup_reminder);
const shown = new Map();
async function expectReminder(reminder, status, completed) {
  await expect.poll(async () => (await reminderState()).status).toBe(status);
  const message = reminder.getByRole('status');
  await expect(message).toBeVisible();
  shown.set(status, (await message.innerText()).trim());
  if (completed) await expect(reminder.locator('time')).toHaveAttribute('datetime', completed);
  else await expect(reminder.locator('time')).toHaveCount(0);
}
async function panel() {
  await page.goto(origin);
  await page.getByRole('button', { name: 'Create collection', exact: true }).waitFor();
  const admin = await settingsSection(page, 'Backups');
  return admin.getByRole('region', { name: 'Backup reminder', exact: true });
}
try {
  await start();
  browser = await chromium.launch({ headless: true });
  page = await browser.newPage({ viewport: { width: 1200, height: 1000 } });
  page.setDefaultTimeout(15000);
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  await page.goto(origin);
  await page.getByLabel('Username', { exact: true }).fill('owner');
  await page.getByLabel('Password', { exact: true }).fill(password);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await page.getByRole('button', { name: 'Create collection', exact: true }).waitFor();
  let reminder = await panel();
  await expectReminder(reminder, 'unknown', null);
  await stop();
  const destination = path.join(scratch, 'backup');
  const backup = cli(['backup', '--destination', destination]);
  assert.equal(backup.status, 0, backup.stderr);
  const validation = cli(['validate-backup', '--backup', destination]);
  assert.equal(validation.status, 0, validation.stderr);
  await start();
  reminder = await panel();
  const first = await reminderState();
  assert.equal(first.status, 'recent');
  assert.equal(first.externally_managed, false);
  assert.ok(first.last_completed_at);
  await expectReminder(reminder, 'recent', first.last_completed_at);
  await stop();
  const failed = cli(['backup', '--destination', destination]);
  assert.notEqual(failed.status, 0);
  const doctor = cli(['doctor']);
  assert.equal(doctor.status, 0, doctor.stderr);
  assert.ok(doctor.stdout.includes('"status":"failed"'));
  await start();
  reminder = await panel();
  const after = await reminderState();
  assert.equal(after.last_completed_at, first.last_completed_at);
  await expectReminder(reminder, 'failed', first.last_completed_at);
  await stop();
  await writeFile(
    config,
    base + 'externally_managed = true\nexternal_completed_at = "2020-01-01T00:00:00Z"\n',
  );
  await start();
  reminder = await panel();
  const external = await reminderState();
  assert.equal(external.externally_managed, true);
  await expectReminder(reminder, 'due', '2020-01-01T00:00:00Z');
  // Each reminder state is presented distinctly.
  assert.equal(
    new Set(shown.values()).size,
    shown.size,
    'backup reminder states must be distinguishable',
  );
  await page.setViewportSize({ width: 390, height: 844 });
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
  await page.screenshot({ path: path.join(scratch, 'backup-reminder-mobile.png'), fullPage: true });
  assert.deepEqual(errors, []);
  console.log(
    `Backup reminder browser acceptance passed: unknown, real full backup and validation, recent receipt, real failed retry without losing completion, doctor, external overdue report and mobile. Artifacts: ${scratch}`,
  );
} catch (error) {
  console.error(logs);
  console.error(
    await page
      ?.locator('body')
      .innerText({ timeout: 2000 })
      .catch(() => ''),
  );
  throw error;
} finally {
  await browser?.close();
  try {
    await stop();
  } catch {
    server?.kill('SIGKILL');
  }
}
