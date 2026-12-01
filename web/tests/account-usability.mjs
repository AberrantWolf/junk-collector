import { waitForServer } from './support/runtime.mjs';
import { stopProcess } from './support/runtime.mjs';
import { chromium, expect } from './support/browser.mjs';
import { spawn, spawnSync } from './support/runtime.mjs';
import { mkdtemp, readFile, writeFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { randomBytes } from 'node:crypto';
import assert from 'node:assert/strict';
import { fixturePorts } from './support/runtime.mjs';
const ports = await fixturePorts(3);
import { settingsSection } from './shell.mjs';
const root = path.resolve(import.meta.dirname, '../..');
const scratch = await mkdtemp(path.join(tmpdir(), 'collector-account-'));
const config = path.join(scratch, 'collector.toml');
const password = randomBytes(24).toString('hex');
const base = `http://localhost:${ports[1]}`;
const binary =
  process.env.COLLECTOR_SERVER_BINARY || path.join(root, 'target/debug/collector-server');
await writeFile(
  config,
  `archive = "${scratch}/archive"\nstate = "${scratch}/state"\npublic_bind = "127.0.0.1:${ports[0]}"\nprivate_bind = "127.0.0.1:${ports[1]}"\nlan_bind = "127.0.0.1:${ports[2]}"\nlocal_playback_bind = "127.0.0.1:0"\nallowed_origins = ["${base}"]\n`,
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
  page.setDefaultTimeout(15000);
  const errors = [];
  page.on('pageerror', (value) => errors.push(value.message));
  page.on('dialog', (dialog) => dialog.accept());
  const started = await context.request.post(base + '/api/v1/enrollments/start', {
    data: { device_name: 'Trash Amp pairing test' },
  });
  assert.equal(started.status(), 200);
  const enrollment = await started.json();
  await page.goto(
    base + enrollment.verification_url + '?code=' + encodeURIComponent(enrollment.user_code),
  );
  const features = await (await context.request.get(base + '/api/v1/features')).json();
  assert.equal(features.multi_user, true);
  assert.equal(features.default_username, null);
  await expect(page.getByLabel('Username', { exact: true })).toHaveValue('');
  await page.getByLabel('Username', { exact: true }).fill('owner');
  await page.getByLabel('Password', { exact: true }).fill(password);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await expect(page.getByLabel('Approval code', { exact: true })).toHaveValue(enrollment.user_code);
  await expect(page.getByText('owner', { exact: true })).toBeVisible();
  await page.getByLabel('Approval code', { exact: true }).fill('WRONG-CODE');
  await page.getByRole('button', { name: 'Check code', exact: true }).click();
  await page.getByRole('alert').waitFor();
  await page.getByRole('button', { name: 'Sign in as another account', exact: true }).click();
  await page.getByLabel('Username', { exact: true }).fill('owner');
  await page.getByLabel('Password', { exact: true }).fill(password);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await page.getByLabel('Approval code', { exact: true }).waitFor();
  await page.getByLabel('Approval code', { exact: true }).fill(enrollment.user_code);
  await page.getByRole('button', { name: 'Check code', exact: true }).click();
  await expect(page.getByText('Trash Amp pairing test', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Approve this app', exact: true }).click();
  await page.getByRole('status').waitFor();
  await expect(page.getByRole('link', { name: 'Open library', exact: true })).toBeVisible();
  await expect(page.getByLabel('Approval code', { exact: true })).toHaveCount(0);

  const nativeStatus = async (credential) =>
    (await fetch(base + '/api/v1/me', { headers: { authorization: 'Bearer ' + credential } }))
      .status;
  const completed = await context.request.post(
    `${base}/api/v1/enrollments/${enrollment.id}/complete`,
    { data: { completion_secret: enrollment.completion_secret } },
  );
  assert.equal(completed.status(), 200);
  const credential = await completed.json();
  await page.getByRole('link', { name: 'Open library', exact: true }).click();
  let security = await settingsSection(page, 'Profile');
  await expect(
    security
      .getByRole('region', { name: 'Your account', exact: true })
      .getByText('owner', { exact: true }),
  ).toBeVisible();
  const accountNav = page.getByRole('navigation', { name: 'Your account' });
  const displayName = security.getByLabel('Display name', { exact: true });
  await expect(
    accountNav.getByText(await displayName.inputValue(), { exact: true }),
  ).toBeAttached();
  await displayName.fill('Owner on the sidebar');
  await security.getByRole('button', { name: 'Save profile', exact: true }).click();
  await expect(accountNav.getByText('Owner on the sidebar', { exact: true })).toBeAttached();
  security = await settingsSection(page, 'Sign-in');
  await security.getByLabel('New password', { exact: true }).fill(password + '-changed');
  await security.getByLabel('Confirm new password', { exact: true }).fill('mismatched password');
  await expect(security.getByRole('alert')).toBeVisible();
  await security.getByLabel('Confirm new password', { exact: true }).fill(password + '-changed');
  await security.getByRole('button', { name: 'Change password', exact: true }).click();
  await security.getByRole('status').waitFor();
  assert.equal(await nativeStatus(credential.credential), 200);
  await security.getByRole('button', { name: 'Make recovery codes', exact: true }).click();
  await security
    .getByRole('list', { name: 'Recovery codes' })
    .getByRole('listitem')
    .first()
    .waitFor();
  const codes = await security
    .getByRole('list', { name: 'Recovery codes' })
    .getByRole('listitem')
    .allTextContents();
  assert.equal(codes.length, 10);
  // Codes on screen count as unsaved; leaving asks, and this page accepts every prompt.
  const collectionResponse = await context.request.post(base + '/api/v1/admin/collections', {
    headers: { origin: base, 'idempotency-key': randomBytes(16).toString('hex') },
    data: { name: 'Usability music', module: 'org.junk.music' },
  });
  assert.equal(collectionResponse.status(), 200);
  const collection = await collectionResponse.json();
  const secondPassword = randomBytes(24).toString('hex');
  const admin = await settingsSection(page, 'Accounts');
  await admin.getByLabel('Username', { exact: true }).fill('second');
  await admin.getByLabel('Initial password', { exact: true }).fill(secondPassword);
  await admin.getByRole('button', { name: 'Create account', exact: true }).click();
  await admin.getByRole('region', { name: 'Account collection access' }).waitFor();
  await expect(admin.getByLabel('Username', { exact: true })).toHaveValue('');
  await expect(admin.getByRole('alert')).toHaveCount(0);
  const account = await context.request.get(base + '/api/v1/admin/users?search=second&limit=10');
  const second = (await account.json()).items[0];
  assert.ok(second);
  const grantCard = admin.getByRole('region', { name: 'Account collection access' });
  await grantCard.getByRole('button', { name: /Usability music/ }).click();
  const grantUrl = `**/api/v1/collections/${collection.id}/grants/second`;
  await page.route(grantUrl, async (route) => {
    if (route.request().method() === 'PUT')
      await route.fulfill({
        status: 503,
        contentType: 'application/json',
        body: JSON.stringify({
          error: { code: 'unavailable', message: 'Temporary grant failure' },
        }),
      });
    else await route.continue();
  });
  await grantCard.getByRole('button', { name: 'Give access', exact: true }).click();
  await admin.getByRole('alert').waitFor();
  await expect(grantCard).toBeVisible();
  await expect(admin.getByText('second', { exact: true }).first()).toBeVisible();
  await page.unroute(grantUrl);
  await grantCard.getByRole('button', { name: 'Give access', exact: true }).click();
  await expect(admin.getByRole('alert')).toHaveCount(0);
  await expect
    .poll(async () => {
      const response = await context.request.get(
        `${base}/api/v1/collections/${collection.id}/grants/second`,
      );
      return response.ok() ? ((await response.json())?.role ?? null) : response.status();
    })
    .toBe('viewer');
  await grantCard.getByRole('button', { name: 'Done', exact: true }).click();
  const adminSettings = async () =>
    (await context.request.get(base + '/api/v1/admin/settings')).json();
  const ownerId = (await adminSettings()).current_user_id;
  assert.notEqual(ownerId, second.id);
  const change = async (row, label) => {
    await row.getByRole('button', { name: /^Change / }).click();
    await page.getByRole('button', { name: label, exact: true }).click();
  };
  const secondRow = admin.locator('.account-row').filter({ hasText: 'second' });
  await change(secondRow, 'Make default account…');
  await secondRow.getByRole('button', { name: 'Make default account', exact: true }).click();
  await expect.poll(async () => (await adminSettings()).default_user_id).toBe(second.id);
  await expect(secondRow).toContainText('Default account');
  assert.equal(
    (await (await context.request.get(base + '/api/v1/features')).json()).default_username,
    null,
  );
  const ownerRow = admin.locator('.account-row').filter({ hasText: 'owner' });
  assert.equal((await adminSettings()).current_user_id, ownerId);
  await change(ownerRow, 'Make default account…');
  await ownerRow.getByRole('button', { name: 'Make default account', exact: true }).click();
  await expect.poll(async () => (await adminSettings()).default_user_id).toBe(ownerId);
  await expect(ownerRow).toContainText('Default account');
  await change(ownerRow, 'Disable…');
  await expect(ownerRow.getByRole('note')).toBeVisible();
  await expect(ownerRow.getByRole('button', { name: 'Disable account', exact: true })).toHaveCount(
    0,
  );
  await ownerRow.getByRole('button', { name: 'Close', exact: true }).click();
  await change(ownerRow, 'Remove administrator…');
  await expect(ownerRow.getByRole('note')).toBeVisible();
  await expect(
    ownerRow.getByRole('button', { name: 'Remove administrator', exact: true }),
  ).toHaveCount(0);
  await ownerRow.getByRole('button', { name: 'Close', exact: true }).click();
  await page.getByRole('button', { name: 'Library', exact: true }).click();
  // A separate signed-in browser approves the account-less request as the second account.
  const other = await browser.newContext();
  const otherPage = await other.newPage();
  await otherPage.goto(base);
  await expect(otherPage.getByLabel('Username', { exact: true })).toHaveValue('');
  await otherPage.getByLabel('Username', { exact: true }).fill('second');
  await otherPage.getByLabel('Password', { exact: true }).fill(secondPassword);
  await otherPage.getByRole('button', { name: 'Sign in', exact: true }).click();
  await otherPage
    .getByRole('navigation', { name: 'Places' })
    .getByRole('button', { name: 'Settings', exact: true })
    .waitFor();
  const secondStart = await other.request.post(base + '/api/v1/enrollments/start', {
    data: { device_name: 'Second Trash Amp account' },
  });
  assert.equal(secondStart.status(), 200);
  const secondEnrollment = await secondStart.json();
  assert.equal(
    (
      await other.request.post(base + '/api/v1/enrollments/approve', {
        headers: { origin: base },
        data: { user_code: secondEnrollment.user_code },
      })
    ).status(),
    200,
  );
  const secondIssue = await other.request.post(
    `${base}/api/v1/enrollments/${secondEnrollment.id}/complete`,
    { data: { completion_secret: secondEnrollment.completion_secret } },
  );
  assert.equal(secondIssue.status(), 200);
  const secondCredential = await secondIssue.json();
  assert.equal(secondCredential.user_id, second.id);
  assert.notEqual(secondCredential.user_id, credential.user_id);
  security = await settingsSection(page, 'Devices and apps');
  await security.getByRole('button', { name: 'Sign out everywhere else', exact: true }).click();
  await security.locator('p.notice[role=status]').waitFor();
  await expect(security.getByRole('alert')).toHaveCount(0);
  assert.equal(
    (await context.request.get(base + '/api/v1/me')).status(),
    200,
    'revoking other access signed out this browser',
  );
  assert.notEqual(await nativeStatus(credential.credential), 200);
  assert.equal(await nativeStatus(secondCredential.credential), 200);
  const accounts = await settingsSection(page, 'Accounts');
  const resetRow = accounts.locator('.account-row').filter({ hasText: 'second' });
  await resetRow.getByRole('button', { name: /^Change / }).click();
  await page.getByRole('button', { name: 'Reset password…', exact: true }).click();
  await expect(
    resetRow.getByRole('button', { name: 'Set new password', exact: true }),
  ).toBeDisabled();
  await resetRow.getByLabel('New password', { exact: true }).fill(secondPassword + '-reset');
  await resetRow
    .getByLabel('Confirm new password', { exact: true })
    .fill(secondPassword + '-reset');
  await resetRow.getByRole('button', { name: 'Set new password', exact: true }).click();
  await accounts.getByRole('status').filter({ hasText: 'New password set' }).waitFor();
  assert.notEqual(
    await nativeStatus(secondCredential.credential),
    200,
    'reset password left the app signed in',
  );
  assert.equal(
    (await other.request.get(base + '/api/v1/me')).status(),
    401,
    'reset password left the browser signed in',
  );
  assert.equal(
    (await context.request.get(base + '/api/v1/me')).status(),
    200,
    'resetting someone else signed out the administrator',
  );
  await page.getByRole('button', { name: 'Sign out', exact: true }).click();
  await page.getByRole('button', { name: 'Use a recovery code', exact: true }).click();
  await page.getByLabel('Username', { exact: true }).fill('owner');
  await page.getByLabel('Recovery code', { exact: true }).fill(codes[0]);
  await page.getByLabel('New password', { exact: true }).fill(password + '-recovered');
  await page.getByRole('button', { name: 'Use recovery code', exact: true }).click();
  await page
    .getByRole('navigation', { name: 'Places' })
    .getByRole('button', { name: 'Settings', exact: true })
    .waitFor();
  await expect(
    page.getByRole('button', { name: 'Save new recovery codes', exact: true }),
  ).toBeVisible();
  await page.getByRole('button', { name: 'Save new recovery codes', exact: true }).click();
  await page
    .getByRole('region', { name: 'Sign-in', exact: true })
    .getByRole('button', { name: 'Make recovery codes', exact: true })
    .waitFor();
  await page.setViewportSize({ width: 390, height: 844 });
  await page.getByRole('button', { name: '‹ Settings', exact: true }).click();
  const tasks = page.getByRole('navigation', { name: 'Settings sections', exact: true });
  for (const name of ['Profile', 'Sign-in', 'Devices and apps', 'Playback', 'Appearance'])
    await expect(tasks.getByRole('button', { name, exact: true })).toBeVisible();
  assert.ok(
    await tasks.evaluate((node) => node.scrollWidth <= node.clientWidth + 1),
    'settings sections require hidden horizontal navigation',
  );
  await tasks.getByRole('button', { name: 'Profile', exact: true }).focus();
  await page.keyboard.press('Tab');
  await expect(tasks.getByRole('button', { name: 'Sign-in', exact: true })).toBeFocused();
  await page.screenshot({ path: '/tmp/collector-account-security.png', fullPage: true });
  await other.close();
  // Explicit single-user mode keeps its sign-in shortcut and denies new accounts at the API.
  await stopProcess(server);
  await writeFile(
    config,
    (await readFile(config, 'utf8')).replace(/^multi_user = true$/m, 'multi_user = false'),
  );
  server = spawn(binary, ['--config', config, 'serve']);
  server.stdout.on('data', (value) => (logs += value));
  server.stderr.on('data', (value) => (logs += value));
  await waitForServer(base + '/healthz', server, { logs: () => logs });
  const single = await browser.newContext({ viewport: { width: 390, height: 844 } });
  const singlePage = await single.newPage();
  await singlePage.goto(base);
  const singleFeatures = await (await single.request.get(base + '/api/v1/features')).json();
  assert.equal(singleFeatures.multi_user, false);
  assert.equal(singleFeatures.default_username, 'owner');
  await expect(singlePage.getByLabel('Username', { exact: true })).toHaveCount(0);
  await singlePage.getByLabel('Password', { exact: true }).fill(password + '-recovered');
  await singlePage.getByRole('button', { name: 'Sign in', exact: true }).click();
  const singleAdmin = await settingsSection(singlePage, 'Accounts');
  await expect(singleAdmin.locator('p.notice')).toBeVisible();
  await expect(
    singleAdmin.getByRole('button', { name: 'Create account', exact: true }),
  ).toHaveCount(0);
  await expect(singleAdmin.locator('.account-row').filter({ hasText: 'second' })).toBeVisible();
  assert.equal(
    (await (await single.request.get(base + '/api/v1/admin/users?search=second&limit=10')).json())
      .items[0].enabled,
    true,
  );
  assert.equal(
    await singleAdmin.evaluate((node) => node.scrollWidth > node.clientWidth),
    false,
    'single-user notice causes horizontal overflow',
  );
  const blocked = await single.request.post(base + '/api/v1/admin/users', {
    headers: { origin: base, 'idempotency-key': randomBytes(16).toString('hex') },
    data: { username: 'blocked', password, administrator: false },
  });
  assert.equal(blocked.status(), 400);
  const lookup = await single.request.get(base + '/api/v1/admin/users?search=blocked');
  assert.equal(lookup.status(), 200);
  assert.deepEqual((await lookup.json()).items, []);
  await single.close();
  assert.deepEqual(errors, []);
  console.log(
    'Account browser journey passed: password retains app access, created account survives failed grant, grant retry, current/default labels refresh, two-account approval, scoped app revocation, code recovery, blank username sign-in and single-user creation denial.',
  );
} finally {
  await browser?.close();
  await stopProcess(server);
  await rm(scratch, { recursive: true, force: true });
}
