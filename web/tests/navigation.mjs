import { waitForServer } from './support/runtime.mjs';
import { stopProcess } from './support/runtime.mjs';
// Real-server acceptance for destination navigation and collection scope.
import { chromium, expect } from './support/browser.mjs';
import { spawn, spawnSync } from './support/runtime.mjs';
import { mkdtemp, writeFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { randomBytes } from 'node:crypto';
import assert from 'node:assert/strict';
import { fixturePorts } from './support/runtime.mjs';
const ports = await fixturePorts(3);
import { openActivity } from './shell.mjs';
const root = path.resolve(import.meta.dirname, '../..');
const scratch = await mkdtemp(path.join(tmpdir(), 'collector-navigation-'));
const config = path.join(scratch, 'collector.toml');
const password = randomBytes(24).toString('hex');
const origin = `http://localhost:${ports[1]}`;
const binary =
  process.env.COLLECTOR_SERVER_BINARY || path.join(root, 'target/debug/collector-server');
await writeFile(
  config,
  `archive = "${scratch}/archive"\nstate = "${scratch}/state"\npublic_bind = "127.0.0.1:${ports[0]}"\nprivate_bind = "127.0.0.1:${ports[1]}"\nlan_bind = "127.0.0.1:${ports[2]}"\nlocal_playback_bind = "127.0.0.1:0"\nallowed_origins = ["${origin}", "http://localhost:${ports[0]}"]\n[exposure]\npublic_curation = false\npublic_administration = false\n`,
);
const setup = spawnSync(binary, ['--config', config, 'setup'], {
  input: password + '\n',
  encoding: 'utf8',
});
assert.equal(setup.status, 0, setup.stderr);
let server, browser;
let logs = '';
try {
  server = spawn(binary, ['--config', config, 'serve']);
  server.stdout.on('data', (value) => (logs += value));
  server.stderr.on('data', (value) => (logs += value));
  await waitForServer(origin + '/healthz', server, { logs: () => logs });
  browser = await chromium.launch({ headless: true });
  const page = await browser.newPage({ viewport: { width: 1360, height: 980 } });
  page.setDefaultTimeout(15000);
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));
  await page.goto(origin);
  await page.getByLabel('Username', { exact: true }).fill('owner');
  await page.getByLabel('Password', { exact: true }).fill(password);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await page.getByRole('heading', { name: 'Library', exact: true }).waitFor();
  const seed = await page.evaluate(async () => {
    async function request(url, data, method = 'POST') {
      const response = await fetch('/api/v1' + url, {
        method,
        headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
        body: JSON.stringify(data),
      });
      if (!response.ok) throw new Error(await response.text());
      return response.json();
    }
    const collections = [];
    for (const name of ['CD collection', 'Cartridge shelf', 'Concert recordings', 'Soundtracks'])
      collections.push(await request('/admin/collections', { name, module: 'org.junk.music' }));
    for (const [title, artist, subtitle] of [
      ['Blue Train', 'John Coltrane', '1957 · CD edition'],
      ['Kind of Blue', 'Miles Davis', '1959 · CD edition'],
      ['Head Hunters', 'Herbie Hancock', '1973 · CD edition'],
      ['Time Out', 'The Dave Brubeck Quartet', '1959 · CD edition'],
      ['Maiden Voyage', 'Herbie Hancock', '1965 · CD edition'],
    ])
      await request(
        '/items/' + crypto.randomUUID(),
        {
          expected_revision: 0,
          edit: {
            collection_id: collections[0].id,
            title,
            subtitle,
            identity_link: { kind: 'none' },
            domain_edit: { module: 'org.junk.music', fields: { artist } },
            identity: 'unidentified',
            translations: [],
            identifiers: [],
            wishlist: false,
          },
        },
        'PUT',
      );
    return collections;
  });
  await page.reload();
  await expect(page.locator('.collection-row')).toHaveCount(5);
  const nav = page.getByRole('navigation', { name: 'Places' });
  await nav.getByRole('button', { name: 'Settings', exact: true }).waitFor();
  // Exactly five places; Activity and the old dialogs are not in the sidebar.
  await nav.getByRole('button', { name: 'Review', exact: true }).waitFor();
  assert.deepEqual(await nav.getByRole('button').allTextContents(), [
    'Library',
    'Lists',
    'Add',
    'Review',
    'Settings',
  ]);
  assert.equal(await page.getByRole('button', { name: 'Work & history', exact: true }).count(), 0);
  assert.equal(
    await page.getByRole('button', { name: 'Manage collections', exact: true }).count(),
    0,
  );
  await expect(nav.locator('[aria-current="page"]')).toHaveCount(1);
  await expect(page.getByRole('main').locator('.collection-scope')).toHaveCount(0);
  const scope = page
    .getByRole('complementary', { name: 'App sidebar' })
    .locator('.collection-scope');
  const summary = scope.locator('summary');
  await summary.focus();
  await page.keyboard.press('Enter');
  await page.getByRole('button', { name: 'CD collection', exact: true }).click();
  await expect(summary).toContainText('CD collection');
  await expect(summary).toBeFocused();
  assert.equal(await scope.getAttribute('open'), null);
  await page.getByRole('searchbox', { name: 'Search collection' }).fill('Coltrane');
  await expect(page.locator('.collection-row')).toHaveCount(1);
  await nav.getByRole('button', { name: 'Add', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Add', exact: true })).toBeVisible();
  assert.equal(await page.getByRole('searchbox', { name: 'Search collection' }).count(), 0);
  assert.equal(new URL(page.url()).searchParams.has('search'), false);
  await nav.getByRole('button', { name: 'Review', exact: true }).click();
  await expect(page.getByRole('searchbox', { name: 'Search collection' })).toHaveValue('');
  await nav.getByRole('button', { name: 'Library', exact: true }).click();
  await expect(page.getByRole('searchbox', { name: 'Search collection' })).toHaveValue('Coltrane');
  await page.getByRole('searchbox', { name: 'Search collection' }).fill('');
  await expect(page.locator('.collection-row')).toHaveCount(5);
  // An entry opens as its own page with its tab in the address, and Back returns to the Library.
  await page.getByRole('button', { name: 'Open Blue Train', exact: true }).click();
  await page.getByRole('heading', { level: 1, name: 'Blue Train' }).waitFor();
  await page
    .getByRole('navigation', { name: 'Blue Train sections' })
    .getByRole('button', { name: 'Copies', exact: true })
    .click();
  assert.match(new URL(page.url()).pathname, /^\/entry\/[^/]+\/copies$/);
  await page.reload();
  await expect(
    page
      .getByRole('navigation', { name: 'Blue Train sections' })
      .getByRole('button', { name: 'Copies', exact: true }),
  ).toHaveAttribute('aria-current', 'page');
  await page.goBack();
  await expect(page.getByRole('heading', { name: 'Library', exact: true })).toBeVisible();
  // "‹ Library" goes back to the Library it came from instead of stacking a new copy.
  const libraryAddress = page.url();
  const libraryIndex = await page.evaluate(() => history.state.index);
  await page.getByRole('button', { name: 'Open Blue Train', exact: true }).click();
  await page.getByRole('heading', { level: 1, name: 'Blue Train' }).waitFor();
  await page.getByRole('button', { name: '‹ Library', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Library', exact: true })).toBeVisible();
  assert.equal(page.url(), libraryAddress);
  assert.equal(
    await page.evaluate(() => history.state.index),
    libraryIndex,
    'went back rather than adding an entry',
  );
  // Opening another entry from an entry starts fresh: its own tab, not the last one's.
  await page.getByRole('button', { name: 'Open Blue Train', exact: true }).click();
  await page
    .getByRole('navigation', { name: 'Blue Train sections' })
    .getByRole('button', { name: 'Copies', exact: true })
    .click();
  const otherEntry = await page.evaluate(async () =>
    (await readCatalog('/api/v1/library?limit=50')).items.find((row) => row.title !== 'Blue Train'),
  );
  await page.evaluate(
    (detail) => window.dispatchEvent(new CustomEvent('collector-open-entry', { detail })),
    { item: otherEntry.id, collection: otherEntry.collection_id },
  );
  await page.getByRole('heading', { level: 1, name: otherEntry.title }).waitFor();
  assert.equal(new URL(page.url()).pathname, `/entry/${otherEntry.id}`);
  await expect(
    page
      .getByRole('navigation', { name: `${otherEntry.title} sections` })
      .getByRole('button', { name: 'Overview', exact: true }),
  ).toHaveAttribute('aria-current', 'page');
  await page.goBack();
  await page.getByRole('heading', { level: 1, name: 'Blue Train' }).waitFor();
  await page.goBack();
  await expect(page.getByRole('heading', { name: 'Library', exact: true })).toBeVisible();
  // Malformed escapes and trailing slashes open the app and are corrected.
  await page.goto(origin + '/entry/%E0%A4%A');
  await expect(page.getByRole('alert')).toBeVisible();
  await page.goto(origin + '/review/');
  await expect(page.getByRole('heading', { name: 'Review', exact: true })).toBeVisible();
  assert.equal(new URL(page.url()).pathname, '/review');
  // A malformed entry address says so plainly.
  await page.goto(origin + '/entry/not-an-entry');
  await expect(page.getByRole('alert')).toContainText('This address does not point to an entry.');
  // An entry opened by address selects its own collection; choosing another collection from the entry shows that collection's Library.
  const blueTrain = await page.evaluate(
    async () => (await readCatalog('/api/v1/items?search=Blue%20Train&limit=5')).items[0].id,
  );
  await page.goto(`${origin}/entry/${blueTrain}?collection=${seed[1].id}`);
  await page.getByRole('heading', { level: 1, name: 'Blue Train' }).waitFor();
  await expect(summary).toContainText('CD collection');
  await expect(nav.getByRole('button', { name: 'Library', exact: true })).toHaveAttribute(
    'aria-current',
    'page',
  );
  await summary.click();
  await page.getByRole('button', { name: 'Cartridge shelf', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Library', exact: true })).toBeVisible();
  assert.equal(new URL(page.url()).pathname, '/');
  // A tab the person cannot see is corrected in the address.
  await page.goto(`${origin}/entry/${blueTrain}/no-such-tab`);
  await page.getByRole('heading', { level: 1, name: 'Blue Train' }).waitFor();
  await expect.poll(() => new URL(page.url()).pathname).toBe(`/entry/${blueTrain}`);
  // Leaving with a half-typed name asks; declining Back keeps the page and the draft, and Forward history is not rewritten.
  await page.goto(`${origin}/entry/${blueTrain}/identity`);
  const draftTitle = page
    .getByRole('region', { name: 'Name', exact: true })
    .getByLabel('Title', { exact: true });
  await draftTitle.fill('Half-typed title');
  const refused = page.waitForEvent('dialog').then((dialog) => dialog.dismiss());
  await nav.getByRole('button', { name: 'Lists', exact: true }).click();
  await refused;
  await expect(draftTitle).toHaveValue('Half-typed title');
  const keptOnBack = page.waitForEvent('dialog').then((dialog) => dialog.dismiss());
  await page.evaluate(() => history.back());
  await keptOnBack;
  await expect.poll(() => new URL(page.url()).pathname).toBe(`/entry/${blueTrain}/identity`);
  await expect(draftTitle).toHaveValue('Half-typed title');
  // Closing or reloading the tab asks too.
  const unload = page.waitForEvent('dialog');
  void page.evaluate(() => location.reload()).catch(() => {});
  const unloadDialog = await unload;
  assert.equal(unloadDialog.type(), 'beforeunload');
  await unloadDialog.dismiss();
  await expect(draftTitle).toHaveValue('Half-typed title');
  const left = page.waitForEvent('dialog').then((dialog) => dialog.accept());
  await nav.getByRole('button', { name: 'Library', exact: true }).click();
  await left;
  await expect(page.getByRole('heading', { name: 'Library', exact: true })).toBeVisible();
  await page.locator('.collection-scope summary').click();
  await page.getByRole('button', { name: 'CD collection', exact: true }).click();
  await nav.getByRole('button', { name: 'Lists', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Lists', exact: true })).toBeVisible();
  assert.equal(new URL(page.url()).searchParams.get('collection'), seed[0].id);
  await expect(nav.getByRole('button', { name: 'Lists', exact: true })).toHaveAttribute(
    'aria-current',
    'page',
  );
  await page.goBack();
  await expect(page.getByRole('heading', { name: 'Library', exact: true })).toBeVisible();
  await expect(summary).toContainText('CD collection');
  // Keep the real metadata rows while modeling a projection that stays pending
  // through one unchanged poll and then receives a new title.
  const metadataApi = '**/api/v1/library-care/metadata?*';
  let metadataReads = 0;
  let releasePoll;
  const holdPoll = new Promise((resolve) => {
    releasePoll = resolve;
  });
  await page.route(metadataApi, async (route) => {
    // Only the list with nice-to-haves is modelled; other reads pass through.
    if (new URL(route.request().url()).searchParams.get('include_polish') !== 'true')
      return route.continue();
    const read = ++metadataReads;
    const response = await route.fetch();
    const result = await response.json();
    if (result.items.length) {
      result.items[0].summary_state = 'pending';
      if (read >= 3) result.items[0].title = 'Updated metadata title';
    }
    if (read === 2) await holdPoll;
    await route.fulfill({ response, json: result });
  });
  await page.setViewportSize({ width: 1360, height: 425 });
  await nav.getByRole('button', { name: 'Review', exact: true }).click();
  const metadata = page.getByRole('region', { name: 'Review', exact: true });
  await metadata.getByRole('switch', { name: /Also show nice-to-haves/ }).check();
  const row = metadata.locator('[data-item-id]').last();
  await expect(row).toBeVisible();
  await row.scrollIntoViewIfNeeded();
  await row.evaluate((node) => node.focus({ preventScroll: true }));
  const scroll = await page.evaluate(() => window.scrollY);
  assert.ok(scroll > 0, 'the metadata results must be scrolled before polling');
  try {
    await expect.poll(() => metadataReads).toBeGreaterThanOrEqual(2);
    // A background poll must not put the loaded list back into a loading state.
    await expect(metadata.locator('[aria-busy="true"]')).toHaveCount(0);
    await expect(row).toBeVisible();
  } finally {
    releasePoll();
  }
  await expect.poll(() => metadataReads).toBeGreaterThanOrEqual(3);
  await expect.poll(() => page.evaluate(() => window.scrollY)).toBe(scroll);
  await expect(row).toBeFocused();
  await expect(metadata.getByText('Updated metadata title', { exact: true })).toBeVisible();
  await expect.poll(() => page.evaluate(() => window.scrollY)).toBe(scroll);
  // The grouping and bulk lookup screens show in place of the list. Their
  // own way back returns to it as the browser's Back does: the same scroll,
  // with the row last ticked focused. Clicks go through the element so the
  // test does not scroll the page itself.
  const rows = metadata.locator('.review-row');
  await rows
    .nth(-2)
    .getByRole('checkbox')
    .evaluate((box) => box.click());
  await rows
    .last()
    .getByRole('checkbox')
    .evaluate((box) => box.click());
  const selected = metadata.getByRole('region', { name: 'Selected entries' });
  await expect(selected).toContainText('2 selected');
  for (const [open, screen] of [
    ['Group as one album', 'Combine entries into one album'],
    ['Look up again', 'Name and cover lookup'],
  ]) {
    const before = await page.evaluate(() => window.scrollY);
    await selected
      .getByRole('button', { name: open, exact: true })
      .evaluate((button) => button.click());
    await metadata.getByRole('heading', { name: new RegExp('^' + screen) }).waitFor();
    await metadata.getByRole('button', { name: 'Back to the list', exact: true }).first().click();
    await expect(row).toBeFocused();
    await expect.poll(() => page.evaluate(() => window.scrollY)).toBe(before);
    await expect(selected).toContainText('2 selected');
  }
  await nav.getByRole('button', { name: 'Library', exact: true }).click();
  await page.unroute(metadataApi);
  await page.setViewportSize({ width: 1360, height: 980 });
  // Force smaller real pages to exercise continuation and changing-query fences.
  await page.route('**/api/v1/collection-search?*', (route) => {
    const url = new URL(route.request().url());
    url.searchParams.set('limit', '2');
    return route.continue({ url: url.toString() });
  });
  await summary.click();
  await page.getByRole('searchbox', { name: 'Find a collection' }).fill('C');
  await page.getByRole('button', { name: 'More collections', exact: true }).waitFor();
  await page.getByRole('button', { name: 'More collections', exact: true }).click();
  await page.getByRole('button', { name: 'Concert recordings', exact: true }).waitFor();
  await page.getByRole('searchbox', { name: 'Find a collection' }).fill('Soundtracks');
  await page.getByRole('button', { name: 'Soundtracks', exact: true }).waitFor();
  assert.equal(
    await page.getByRole('button', { name: 'More collections', exact: true }).count(),
    0,
  );
  await page.keyboard.press('Escape');
  await expect(summary).toBeFocused();
  assert.equal(await scope.getAttribute('open'), null);
  await page.unroute('**/api/v1/collection-search?*');
  // Work opened inside Activity returns to the Activity list, including after reload.
  const workImport = await page.evaluate(async (collection) => {
    const response = await fetch('/api/v1/imports', {
      method: 'POST',
      headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
      body: JSON.stringify({
        collection_id: collection,
        package_name: 'Activity navigation original',
        files: [{ name: 'original.bin', bytes: 4, sha256: null }],
      }),
    });
    if (!response.ok) throw Error(await response.text());
    return (await response.json()).id;
  }, seed[0].id);
  // Activity's "Open Review" opens Review's list, not an entry.
  await (await openActivity(page))
    .getByRole('button', { name: 'Open Review', exact: true })
    .click();
  await page
    .getByRole('region', { name: 'Review', exact: true })
    .getByRole('region', { name: 'Needs you' })
    .waitFor();
  assert.equal(new URL(page.url()).pathname, '/review');
  const activity = await openActivity(page);
  const historyView = activity.locator('.work-history');
  await historyView.getByLabel('Search work', { exact: true }).fill('Activity navigation original');
  const openWork = historyView.locator(`[data-work-open="import:${workImport}"]`);
  await openWork.waitFor();
  await historyView.getByLabel('Select Activity navigation original', { exact: true }).check();
  await expect(
    historyView.getByRole('button', { name: 'Dismiss history', exact: true }),
  ).toBeVisible();
  await historyView.getByRole('button', { name: 'Clear selection', exact: true }).click();
  await expect(
    historyView.getByRole('button', { name: 'Select loaded work', exact: true }),
  ).toBeFocused();
  await openWork.click();
  await historyView.getByRole('region', { name: 'Selected work' }).waitFor();
  assert.equal(await page.getByRole('dialog', { name: 'Work & history' }).count(), 0);
  await historyView.getByRole('button', { name: 'Back to activity', exact: true }).click();
  await openWork.waitFor();
  await expect(historyView.getByLabel('Search work', { exact: true })).toHaveValue(
    'Activity navigation original',
  );
  assert.equal(new URL(page.url()).searchParams.has('work'), false);
  await openWork.click();
  await historyView.getByRole('region', { name: 'Selected work' }).waitFor();
  await page.goBack();
  await openWork.waitFor();
  await page.goForward();
  await historyView.getByRole('region', { name: 'Selected work' }).waitFor();
  await page.reload();
  await historyView.getByRole('region', { name: 'Selected work' }).waitFor();
  assert.equal(await page.getByRole('dialog', { name: 'Work & history' }).count(), 0);
  await historyView.getByRole('button', { name: 'Back to activity', exact: true }).click();
  await historyView.getByLabel('Search work', { exact: true }).waitFor();
  await page.setViewportSize({ width: 390, height: 844 });
  await historyView.scrollIntoViewIfNeeded();
  await expect(historyView.getByLabel('Search work', { exact: true })).toBeVisible();
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
  const filters = historyView
    .locator('details')
    .filter({ has: page.getByLabel('From', { exact: true }) })
    .locator(':scope > summary');
  await filters.click();
  await expect(historyView.getByLabel('From', { exact: true })).toBeVisible();
  await filters.click();
  await expect(historyView.getByLabel('From', { exact: true })).toBeHidden();
  await page.setViewportSize({ width: 1360, height: 900 });
  await nav.getByRole('button', { name: 'Library', exact: true }).click();
  await page.setViewportSize({ width: 390, height: 844 });
  const toggle = page.locator('.menu-toggle');
  await expect(toggle).toBeVisible();
  await expect(nav).toBeHidden();
  await expect(summary).toBeVisible();
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
  await toggle.focus();
  await page.keyboard.press('Enter');
  await expect(nav).toBeVisible();
  await expect(toggle).toHaveAttribute('aria-expanded', 'true');
  assert.equal(await nav.evaluate((node) => node.scrollWidth > node.clientWidth), false);
  await page.getByRole('button', { name: 'Sign out', exact: true }).scrollIntoViewIfNeeded();
  await expect(page.getByRole('button', { name: 'Sign out', exact: true })).toBeInViewport();
  await nav.getByRole('button', { name: 'Review', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Review', exact: true })).toBeVisible();
  await expect(nav).toBeHidden();
  await expect(page.getByRole('button', { name: 'Menu', exact: true })).toBeFocused();
  await expect(summary).toContainText('CD collection');
  await page.getByRole('button', { name: 'Menu', exact: true }).click();
  await page.keyboard.press('Escape');
  await expect(nav).toBeHidden();
  await expect(page.getByRole('button', { name: 'Menu', exact: true })).toBeFocused();
  // On a phone Settings is a list of sections; one opens with a way back.
  await page.getByRole('button', { name: 'Menu', exact: true }).click();
  await nav.getByRole('button', { name: 'Settings', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Menu', exact: true })).toBeFocused();
  await expect(nav).toBeHidden();
  await expect(page.getByRole('region', { name: 'Profile', exact: true })).toBeHidden();
  await page
    .getByRole('navigation', { name: 'Settings sections' })
    .getByRole('button', { name: 'Profile', exact: true })
    .click();
  await expect(page.getByRole('region', { name: 'Profile', exact: true })).toBeInViewport();
  await page.getByRole('button', { name: '‹ Settings', exact: true }).click();
  await expect(page.getByRole('navigation', { name: 'Settings sections' })).toBeVisible();
  // Phone Back from a section returns to the list, and Back from the list leaves Settings.
  const beforeSettings = (await page.evaluate(() => history.state.index)) - 1;
  await page
    .getByRole('navigation', { name: 'Settings sections' })
    .getByRole('button', { name: 'Appearance', exact: true })
    .click();
  await expect(page.getByRole('region', { name: 'Appearance', exact: true })).toBeInViewport();
  // A button disabled while it saves loses focus; the next Tab goes on to the
  // control after it, and "Skip to content" stays hidden.
  await page.locator('#workspace').evaluate((main) => {
    const box = document.createElement('div');
    box.id = 'focus-probe';
    for (const name of ['Before', 'Save', 'After']) {
      const button = document.createElement('button');
      button.type = 'button';
      button.textContent = name;
      box.append(button);
    }
    main.append(box);
    const save = box.children[1];
    save.focus();
    save.disabled = true;
  });
  await page.keyboard.press('Tab');
  await expect(
    page.locator('#focus-probe').getByRole('button', { name: 'After', exact: true }),
  ).toBeFocused();
  await expect(page.locator('.skip-link')).not.toBeInViewport();
  await page.locator('#focus-probe').evaluate((box) => box.remove());
  await page.goBack();
  await expect(page.getByRole('navigation', { name: 'Settings sections' })).toBeVisible();
  assert.equal(new URL(page.url()).pathname, '/settings');
  await page.goBack();
  await expect.poll(() => new URL(page.url()).pathname).not.toMatch(/^\/settings/);
  assert.equal(await page.evaluate(() => history.state.index), beforeSettings);
  await page.goForward();
  await page.getByRole('navigation', { name: 'Settings sections' }).waitFor();
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
  await page.setViewportSize({ width: 1360, height: 600 });
  await page.getByRole('button', { name: 'Sign out', exact: true }).scrollIntoViewIfNeeded();
  await expect(page.getByRole('button', { name: 'Sign out', exact: true })).toBeInViewport();
  const client = await browser.newPage();
  await client.goto(`http://localhost:${ports[0]}`);
  await client.getByLabel('Username', { exact: true }).fill('owner');
  await client.getByLabel('Password', { exact: true }).fill(password);
  await client.getByRole('button', { name: 'Sign in', exact: true }).click();
  await client.getByRole('heading', { name: 'Library', exact: true }).waitFor();
  assert.equal(await client.getByRole('button', { name: 'Add', exact: true }).count(), 0);
  assert.equal(await client.getByRole('button', { name: 'Review', exact: true }).count(), 0);
  await expect(client.getByRole('button', { name: 'Lists', exact: true })).toBeVisible();
  assert.deepEqual(errors, []);
  console.log(
    'Navigation acceptance passed: destination/scope separation, populated desktop/mobile screenshots, scope preservation, browser back, search/pagination, keyboard disclosures and focus, mobile/short viewport access, listener exposure.',
  );
} finally {
  await browser?.close();
  await stopProcess(server);
  await rm(scratch, { recursive: true, force: true });
}
