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
import { settingsSection } from './shell.mjs';

const root = path.resolve(import.meta.dirname, '../..');
const scratch = await mkdtemp(path.join(tmpdir(), 'collector-account-sessions-'));
const binary =
  process.env.COLLECTOR_SERVER_BINARY || path.join(root, 'target/debug/collector-server');
const config = path.join(scratch, 'collector.toml');
const origin = `http://localhost:${ports[1]}`;
const password = randomBytes(24).toString('hex');
const replacement = randomBytes(24).toString('hex');
let server,
  browser,
  page,
  logs = '';
try {
  await writeFile(
    config,
    `archive = "${scratch}/archive"\nstate = "${scratch}/state"\npublic_bind = "127.0.0.1:${ports[0]}"\nprivate_bind = "127.0.0.1:${ports[1]}"\nlan_bind = "127.0.0.1:${ports[2]}"\nlocal_playback_bind = "127.0.0.1:0"\nallowed_origins = []\n`,
  );
  const setup = spawnSync(binary, ['--config', config, 'setup', '--username', 'owner'], {
    input: password,
    encoding: 'utf8',
  });
  assert.equal(setup.status, 0, setup.stderr);
  server = spawn(binary, ['--config', config, 'serve'], { stdio: ['ignore', 'pipe', 'pipe'] });
  server.stderr.on('data', (value) => (logs += value));
  server.stdout.on('data', (value) => (logs += value));
  await waitForServer(origin + '/healthz', server, { logs: () => logs });
  browser = await chromium.launch({ headless: true });
  page = await browser.newPage();
  page.setDefaultTimeout(20000);
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));
  await page.goto(origin);
  await page.getByLabel('Username', { exact: true }).fill('owner');
  await page.getByLabel('Password', { exact: true }).fill(password);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await page.getByRole('button', { name: 'Create collection' }).click();
  const admin = page.locator('.settings-content');
  await admin.getByLabel('Collection name').fill('Empty collection');
  await admin.getByLabel('Collection type').selectOption('org.junk.music');
  await admin.getByRole('button', { name: 'Create collection' }).click();
  await expect(page.getByRole('heading', { name: 'Library', exact: true })).toBeVisible();
  await expect
    .poll(() =>
      page.evaluate(
        async (name) =>
          (
            await readCatalog('/api/v1/collection-search?limit=100', { busyAsNull: true })
          )?.items.some((c) => c.name === name),
        'Empty collection',
      ),
    )
    .toBe(true);
  await page.getByRole('button', { name: 'Library', exact: true }).click();
  await settingsSection(page, 'Collections');
  await admin.getByLabel('Collection name').fill('Second collection');
  await admin.getByLabel('Collection type').selectOption('org.junk.music');
  await admin.getByRole('button', { name: 'Create collection' }).click();
  await expect(page.getByRole('heading', { name: 'Library', exact: true })).toBeVisible();
  await expect
    .poll(() =>
      page.evaluate(
        async (name) =>
          (
            await readCatalog('/api/v1/collection-search?limit=100', { busyAsNull: true })
          )?.items.some((c) => c.name === name),
        'Second collection',
      ),
    )
    .toBe(true);
  await page.getByRole('button', { name: 'Library', exact: true }).click();
  for (const username of ['account-a', 'account-b', 'account-c']) {
    await page.evaluate(
      async ({ username, password }) => {
        const response = await fetch('/api/v1/admin/users', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', 'Idempotency-Key': crypto.randomUUID() },
          body: JSON.stringify({ username, password, administrator: false }),
        });
        if (!response.ok) throw new Error(`account ${username}: ${response.status}`);
      },
      { username, password },
    );
  }
  const accountPages = await page.evaluate(async () => {
    const first = await readCatalog('/api/v1/admin/users?limit=2');
    const second = await readCatalog(
      '/api/v1/admin/users?limit=2&cursor=' + encodeURIComponent(first.next_cursor),
    );
    const invalid = await fetch('/api/v1/admin/users?limit=0');
    return {
      first: first.items.map((value) => value.username),
      second: second.items.map((value) => value.username),
      invalid: invalid.status,
    };
  });
  assert.deepEqual(accountPages, {
    first: ['account-a', 'account-b'],
    second: ['account-c', 'owner'],
    invalid: 400,
  });
  await page.route('**/api/v1/admin/users?*', (route) => {
    const url = new URL(route.request().url());
    url.searchParams.set('limit', '2');
    return route.continue({ url: url.toString() });
  });
  const accountRow = (name) =>
    admin.locator('.account-row').filter({ has: page.getByText(name, { exact: true }) });
  await settingsSection(page, 'Accounts');
  await admin.getByRole('button', { name: 'More accounts' }).waitFor();
  await expect(accountRow('account-a')).toHaveCount(1);
  await expect(accountRow('account-c')).toHaveCount(0);
  await admin.getByRole('button', { name: 'More accounts' }).click();
  await expect(accountRow('account-c')).toHaveCount(1);
  await admin.getByLabel('Find an account').fill('account-c');
  await expect(accountRow('account-c')).toHaveCount(1);
  await expect(admin.getByRole('status').filter({ hasText: 'Loading accounts' })).toHaveCount(0);
  assert.equal(await accountRow('account-a').count(), 0, 'search kept non-matching accounts');
  await page.getByRole('button', { name: 'Library', exact: true }).click();
  await page.unroute('**/api/v1/admin/users?*');
  // People belongs to the collection chosen in the sidebar.
  const chooseCollection = async (name) => {
    await page.locator('.collection-scope summary').click();
    await page
      .getByRole('navigation', { name: 'Collections' })
      .getByRole('button', { name, exact: true })
      .click();
  };
  await chooseCollection('Empty collection');
  const access = await settingsSection(page, 'People');
  const collectionIds = await page.evaluate(async () =>
    Object.fromEntries(
      (await readCatalog('/api/v1/collection-search?limit=100')).items.map((value) => [
        value.name,
        value.id,
      ]),
    ),
  );
  const firstCollection = collectionIds['Empty collection'];
  const secondCollection = collectionIds['Second collection'];
  await expect(access.getByRole('combobox', { name: 'Role for owner', exact: true })).toBeVisible();
  let releaseGrants;
  const grantsGate = new Promise((resolve) => (releaseGrants = resolve));
  await page.route(`**/api/v1/collections/${secondCollection}/grants?*`, async (route) => {
    await grantsGate;
    await route.continue();
  });
  await chooseCollection('Second collection');
  await expect(access.locator('.people-list')).toHaveCount(0);
  assert.equal(
    await access.getByRole('combobox', { name: /^Role for / }).count(),
    0,
    'old collection grants remained actionable',
  );
  assert.equal(
    await access.getByRole('button', { name: /^Remove / }).count(),
    0,
    'old collection grants remained actionable',
  );
  releaseGrants();
  await expect(access.getByRole('combobox', { name: 'Role for owner', exact: true })).toBeVisible();
  await page.unroute(`**/api/v1/collections/${secondCollection}/grants?*`);
  await chooseCollection('Empty collection');
  await expect(access.getByRole('combobox', { name: 'Role for owner', exact: true })).toBeVisible();
  await access.getByLabel('Username', { exact: true }).fill('owner');
  await access.getByRole('combobox', { name: 'Role', exact: true }).selectOption('owner');
  let intercepted = 0,
    grantWrites = 0;
  await page.route('**/api/v1/collections/*/grants/owner', async (route) => {
    if (intercepted++ < 3) {
      await route.fulfill({
        status: 403,
        json: { error: { code: 'recent_authentication_required', message: 'Reauthenticate' } },
      });
    } else {
      if (route.request().method() === 'PUT') grantWrites++;
      await route.continue();
    }
  });
  await access.getByRole('button', { name: 'Give access', exact: true }).click();
  const reauth = page.getByRole('dialog', { name: 'Confirm it is you' });
  await reauth.getByRole('button', { name: 'Cancel and keep draft' }).click();
  assert.equal(await access.getByLabel('Username', { exact: true }).inputValue(), 'owner');
  await expect(access.getByRole('alert')).toBeVisible();
  await expect(reauth).toHaveCount(0);
  assert.equal(grantWrites, 0);
  let releaseLogin, loginStarted;
  const loginGate = new Promise((resolve) => (releaseLogin = resolve));
  const started = new Promise((resolve) => (loginStarted = resolve));
  const delayedLogin = async (route) => {
    loginStarted();
    await loginGate;
    try {
      await route.fulfill({ status: 200, json: { principal: {} } });
    } catch {}
  };
  await page.route('**/api/v1/auth/login', delayedLogin);
  await access.getByRole('button', { name: 'Give access', exact: true }).click();
  await reauth.getByLabel('Password').fill(password);
  await reauth.getByRole('button', { name: 'Continue' }).click();
  await started;
  await page.keyboard.press('Escape');
  await expect(reauth).toHaveCount(0);
  await expect(access.getByRole('alert')).toBeVisible();
  assert.equal(grantWrites, 0);
  assert.equal(await access.getByLabel('Username', { exact: true }).inputValue(), 'owner');
  await access.getByRole('button', { name: 'Give access', exact: true }).click();
  await reauth.waitFor();
  releaseLogin();
  await page.unroute('**/api/v1/auth/login', delayedLogin);
  await page.waitForTimeout(250);
  assert.equal(await reauth.count(), 1, 'old authentication completed a newer prompt');
  assert.equal(await access.getByLabel('Username', { exact: true }).inputValue(), 'owner');
  const retry = page.getByRole('dialog', { name: 'Confirm it is you' });
  await retry.getByLabel('Password').fill(password);
  await retry.getByRole('button', { name: 'Continue' }).click();
  await expect(access.getByLabel('Username', { exact: true })).toHaveValue('');
  await expect(access.locator('p.notice[role=status]')).toBeVisible();
  await expect(access.getByRole('alert')).toHaveCount(0);
  assert.equal(grantWrites, 1);
  await page.route('**/api/v1/security/sessions?*', (route) => {
    const url = new URL(route.request().url());
    url.searchParams.set('limit', '1');
    return route.continue({ url: url.toString() });
  });
  const security = await settingsSection(page, 'Devices and apps');
  await security.getByRole('button', { name: 'More browsers' }).waitFor();
  await security.getByRole('button', { name: 'More browsers' }).click();
  await page.waitForFunction(
    () => document.querySelectorAll('.settings-content .stored-file').length >= 2,
  );
  await page.unroute('**/api/v1/security/sessions?*');
  const signIn = await settingsSection(page, 'Sign-in');
  await signIn.getByRole('button', { name: 'Make recovery codes' }).click();
  await signIn
    .getByRole('list', { name: 'Recovery codes' })
    .getByRole('listitem')
    .first()
    .waitFor();
  const codes = await signIn
    .getByRole('list', { name: 'Recovery codes' })
    .getByRole('listitem')
    .allTextContents();
  assert.equal(codes.length, 10);
  // Codes on screen count as unsaved: leaving for another section asks.
  // Declining keeps the codes; agreeing leaves.
  const sections = page.getByRole('navigation', { name: 'Settings sections' });
  const declined = page.waitForEvent('dialog').then((dialog) => dialog.dismiss());
  await sections.getByRole('button', { name: 'Devices and apps', exact: true }).click();
  await declined;
  await expect(
    signIn.getByRole('list', { name: 'Recovery codes' }).getByRole('listitem'),
  ).toHaveCount(10);
  await expect(page.locator('#settings-section-title')).toHaveText('Sign-in');
  const accepted = page.waitForEvent('dialog').then((dialog) => dialog.accept());
  await sections.getByRole('button', { name: 'Devices and apps', exact: true }).click();
  await accepted;
  await expect(page.locator('#settings-section-title')).toHaveText('Devices and apps');
  const sessionRows = security
    .getByRole('region', { name: 'Browsers', exact: true })
    .locator('.stored-file');
  const currentSessionRow = async () => {
    const flags = await page.evaluate(async () =>
      (await readCatalog('/api/v1/security/sessions?limit=50')).items.map(
        (session) => session.current,
      ),
    );
    assert.equal(flags.filter(Boolean).length, 1);
    await expect(sessionRows).toHaveCount(flags.length);
    return sessionRows.nth(flags.indexOf(true));
  };
  const currentSession = await currentSessionRow();
  await page.route(
    '**/api/v1/devices/*',
    async (route) => {
      await route.fulfill({
        status: 403,
        json: { error: { code: 'recent_authentication_required', message: 'Reauthenticate' } },
      });
    },
    { times: 1 },
  );
  await currentSession.getByRole('button', { name: 'Sign out this browser', exact: true }).click();
  await reauth.getByLabel('Password').fill(password);
  await reauth.getByRole('button', { name: 'Continue' }).click();
  await expect(security.locator('p.notice[role=status]')).toBeVisible();
  await expect(security.getByRole('alert')).toHaveCount(0);
  await expect(reauth).toHaveCount(0);
  await expect(currentSession).toBeVisible();
  await (await currentSessionRow())
    .getByRole('button', { name: 'Sign out this browser', exact: true })
    .click();
  await page.getByRole('button', { name: 'Sign in', exact: true }).waitFor();
  assert.equal(
    await page.evaluate(async () => (await fetch('/api/v1/me')).status),
    401,
    'replacement session survived Revoke Current',
  );
  await page.reload();
  await page.getByLabel('Username', { exact: true }).fill('owner');
  await page.getByLabel('Password', { exact: true }).fill(password);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await page
    .getByRole('navigation', { name: 'Places' })
    .getByRole('button', { name: 'Settings', exact: true })
    .waitFor();
  await page.evaluate(async () => {
    for (let index = 0; index < 55; index++) {
      const response = await fetch('/api/v1/admin/collections', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'Idempotency-Key': crypto.randomUUID() },
        body: JSON.stringify({
          name: `Paging ${String(index).padStart(2, '0')}`,
          module: 'org.junk.music',
        }),
      });
      if (!response.ok) throw new Error(`collection ${index}: ${response.status}`);
    }
  });
  const collectionPages = await page.evaluate(async () => {
    const first = await readCatalog('/api/v1/collection-search?search=Paging&limit=50');
    const second = await readCatalog(
      '/api/v1/collection-search?search=Paging&limit=50&cursor=' +
        encodeURIComponent(first.next_cursor),
    );
    const invalid = await fetch('/api/v1/collection-search?limit=0');
    return {
      first: first.items.length,
      second: second.items.length,
      later: second.items[0],
      invalid: invalid.status,
    };
  });
  assert.equal(collectionPages.first, 50);
  assert.equal(collectionPages.second, 5);
  assert.equal(collectionPages.invalid, 400);
  await page.locator('.collection-scope summary').click();
  await page.getByRole('searchbox', { name: 'Find a collection' }).fill('Paging');
  await page.getByRole('button', { name: 'More collections' }).waitFor();
  await page.getByRole('searchbox', { name: 'Find a collection' }).fill('Paging 0');
  assert.equal(
    await page.getByRole('button', { name: 'More collections' }).count(),
    0,
    'sidebar exposed the previous query cursor during debounce',
  );
  await page.getByRole('button', { name: 'Paging 09', exact: true }).waitFor();
  await page.getByRole('searchbox', { name: 'Find a collection' }).fill('Paging');
  await page.getByRole('button', { name: 'More collections' }).click();
  await page.getByRole('button', { name: collectionPages.later.name, exact: true }).click();
  await expect(page.locator('.collection-scope summary')).toContainText(collectionPages.later.name);
  const oldContext = await browser.newContext();
  const oldPage = await oldContext.newPage();
  await oldPage.goto(origin);
  await oldPage.getByLabel('Username', { exact: true }).fill('owner');
  await oldPage.getByLabel('Password', { exact: true }).fill(password);
  await oldPage.getByRole('button', { name: 'Sign in', exact: true }).click();
  await oldPage
    .getByRole('navigation', { name: 'Places' })
    .getByRole('button', { name: 'Settings', exact: true })
    .waitFor();
  await page.getByRole('button', { name: 'Sign out', exact: true }).click();
  await page.getByRole('button', { name: 'Use a recovery code' }).click();
  await page.getByLabel('Username', { exact: true }).fill('owner');
  await page.getByLabel('Recovery code').fill('invalid-code');
  await page.getByLabel('New password').fill(replacement);
  await page.getByRole('button', { name: 'Use recovery code' }).click();
  await page.getByRole('alert').waitFor();
  await page.getByLabel('Recovery code').fill(codes[0]);
  await page.getByRole('button', { name: 'Use recovery code' }).click();
  await page
    .getByRole('navigation', { name: 'Places' })
    .getByRole('button', { name: 'Settings', exact: true })
    .waitFor();
  assert.equal(
    await oldPage.evaluate(async () => (await fetch('/api/v1/me')).status),
    401,
    'password recovery did not revoke the old browser session',
  );
  await oldContext.close();
  await page.getByRole('button', { name: 'Sign out', exact: true }).click();
  await page.getByRole('button', { name: 'Use a recovery code' }).click();
  await page.getByLabel('Username', { exact: true }).fill('owner');
  await page.getByLabel('Recovery code').fill(codes[0]);
  await page.getByLabel('New password').fill(randomBytes(24).toString('hex'));
  await page.getByRole('button', { name: 'Use recovery code' }).click();
  await page.getByRole('alert').waitFor();
  assert.equal(await page.getByRole('button', { name: 'Account & security' }).count(), 0);
  // An account with no collection role reaches none of the curator or
  // server pages, by address or by sidebar.
  const viewerContext = await browser.newContext();
  const viewer = await viewerContext.newPage();
  await viewer.goto(origin);
  await viewer.getByLabel('Username', { exact: true }).fill('account-a');
  await viewer.getByLabel('Password', { exact: true }).fill(password);
  await viewer.getByRole('button', { name: 'Sign in', exact: true }).click();
  const places = viewer.getByRole('navigation', { name: 'Places' });
  await places.getByRole('button', { name: 'Settings', exact: true }).waitFor();
  assert.equal(
    await places.getByRole('button', { name: 'Add', exact: true }).count(),
    0,
    'a viewer is not offered Add',
  );
  assert.equal(
    await places.getByRole('button', { name: 'Review', exact: true }).count(),
    0,
    'a viewer is not offered Review',
  );
  for (const address of ['/review', '/imports', '/activity']) {
    await viewer.goto(origin + address);
    const refusal = viewer
      .getByRole('note')
      .filter({ hasText: 'Your account can browse and play.' });
    await expect(refusal).toBeVisible();
    await expect(viewer.getByRole('region', { name: 'Activity', exact: true })).toHaveCount(0);
    await refusal.getByRole('button', { name: 'Go to Library', exact: true }).click();
    await expect(viewer.getByRole('heading', { name: 'Library', exact: true })).toBeVisible();
  }
  for (const section of ['accounts', 'collections', 'people', 'email']) {
    await viewer.goto(`${origin}/settings/${section}`);
    await viewer.getByRole('navigation', { name: 'Settings sections' }).waitFor();
    await expect.poll(() => new URL(viewer.url()).pathname).toBe('/settings');
    assert.equal(
      await viewer.getByRole('heading', { name: 'Server', exact: true }).count(),
      0,
      'no Server group',
    );
    assert.equal(
      await viewer.getByRole('heading', { name: 'This collection', exact: true }).count(),
      0,
      'no collection group',
    );
  }
  await viewerContext.close();
  assert.deepEqual(errors, []);
  console.log(
    'Account sessions browser passed: paged account search, 55-collection navigation and browser sessions, collection scope isolation, cancelled/in-flight/successful recent-auth, current-session revocation after reauth, invalid and consumed code denial, recovery session, old-session revocation.',
  );
} catch (error) {
  if (page) {
    console.error(
      await page
        .locator('body')
        .ariaSnapshot({ timeout: 2000 })
        .catch(() => '[browser diagnostic unavailable]'),
    );
    console.error(logs.slice(-3000));
  }
  throw error;
} finally {
  if (browser) await browser.close();
  await stopProcess(server);
  await rm(scratch, { recursive: true, force: true });
}
