import { waitForServer } from './support/runtime.mjs';
import { stopProcess } from './support/runtime.mjs';
// Offline real-server journey for the October 9 game import/catalog TODOs.
import { chromium, expect, readCatalog } from './support/browser.mjs';
import { spawn, spawnSync } from './support/runtime.mjs';
import { mkdtemp, writeFile, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { randomBytes, createHash } from 'node:crypto';
import assert from 'node:assert/strict';
import { fixturePorts } from './support/runtime.mjs';
const ports = await fixturePorts(3);
import { settingsSection } from './shell.mjs';
const root = path.resolve(import.meta.dirname, '../..');
const scratch = await mkdtemp(path.join(tmpdir(), 'collector-game-catalog-'));
const config = path.join(scratch, 'collector.toml'),
  password = randomBytes(24).toString('hex');
const origin = `http://localhost:${ports[1]}`,
  binary = process.env.COLLECTOR_SERVER_BINARY || path.join(root, 'target/debug/collector-server');
await writeFile(
  config,
  `archive = "${scratch}/archive"\nstate = "${scratch}/state"\npublic_bind = "127.0.0.1:${ports[0]}"\nprivate_bind = "127.0.0.1:${ports[1]}"\nlan_bind = "127.0.0.1:${ports[2]}"\nlocal_playback_bind = "127.0.0.1:0"\nallowed_origins = ["${origin}"]\n[exposure]\npublic_curation = false\npublic_administration = false\n`,
);
const setup = spawnSync(binary, ['--config', config, 'setup'], {
  input: password + '\n',
  encoding: 'utf8',
});
assert.equal(setup.status, 0, setup.stderr);
let server,
  browser,
  page,
  logs = '';
const cue = Buffer.from(
  'FILE "one.bin" BINARY\n TRACK 01 AUDIO\n INDEX 01 00:00:00\nFILE "two.bin" BINARY\n TRACK 02 AUDIO\n INDEX 01 00:00:00\n',
);
const one = Buffer.alloc(2352 * 5),
  two = Buffer.alloc(2352 * 5, 0x33);
const xmlText = (value) =>
  String(value)
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
    .replaceAll("'", '&apos;');
const dat = (system, family, version, title, rows) =>
  Buffer.from(
    `<datafile><header><name>${xmlText(system)}</name><author>${xmlText(family)}</author><version>${xmlText(version)}</version></header><game name="${xmlText(title)}">${rows.map(([name, bytes]) => `<rom name="${xmlText(name)}" size="${bytes.length}" sha1="${createHash('sha1').update(bytes).digest('hex')}"/>`).join('')}</game></datafile>`,
  );
const playstation = (version) =>
  dat('PSX', 'Redump', version + ' & fixture', 'Final Fantasy & Tactics (USA)', [
    ['Final Fantasy & Tactics (USA) (Track 1).bin', one],
    ['Final Fantasy & Tactics (USA) (Track 2).bin', two],
  ]);
const gb = dat('Game Boy', 'No-Intro', '20261010', 'GB fixture', [['game.gb', Buffer.from('abc')]]);
try {
  server = spawn(binary, ['--config', config, 'serve']);
  server.stdout.on('data', (v) => (logs += v));
  server.stderr.on('data', (v) => (logs += v));
  await waitForServer(origin + '/healthz', server, { logs: () => logs });
  browser = await chromium.launch({ headless: true });
  page = await browser.newPage({ viewport: { width: 1360, height: 980 } });
  page.setDefaultTimeout(15000);
  page.on('dialog', (dialog) => dialog.accept());
  const errors = [],
    external = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('response', async (r) => {
    if (r.status() === 422) console.error('Rejected request:', await r.text());
  });
  await page.route('**/*', (route) => {
    const url = new URL(route.request().url());
    if (!['localhost', '127.0.0.1'].includes(url.hostname)) {
      external.push(url.toString());
      return route.abort();
    }
    return route.continue();
  });
  await page.goto(origin);
  await page.getByLabel('Username', { exact: true }).fill('owner');
  await page.getByLabel('Password', { exact: true }).fill(password);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await page.getByRole('heading', { name: 'Library', exact: true }).waitFor();
  const collection = await page.evaluate(async () => {
    const r = await fetch('/api/v1/admin/collections', {
      method: 'POST',
      headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
      body: JSON.stringify({ name: 'Game fixtures', module: 'org.junk.games' }),
    });
    if (!r.ok) throw Error(await r.text());
    return r.json();
  });
  const read = (url) => readCatalog(page, '/api/v1' + url);
  async function importGame() {
    const previous = (await read(`/items?collection_id=${collection.id}&limit=50`)).items.filter(
      (i) => i.captures?.length,
    ).length;
    // The Library's Add button opens the Add page.
    await page.goto(`${origin}/?collection=${collection.id}`);
    await page.getByRole('main').getByRole('button', { name: 'Add', exact: true }).click();
    const imports = page.getByRole('region', { name: 'Add', exact: true });
    await imports.getByLabel('Choose files', { exact: true }).setInputFiles([
      { name: 'disc.cue', mimeType: 'text/plain', buffer: cue },
      { name: 'one.bin', mimeType: 'application/octet-stream', buffer: one },
      { name: 'two.bin', mimeType: 'application/octet-stream', buffer: two },
    ]);
    await imports.locator('.check-folder').first().waitFor();
    await expect(imports.getByRole('button', { name: 'Start import', exact: true })).toBeEnabled();
    await imports.getByRole('button', { name: 'Start import', exact: true }).click();
    await expect
      .poll(
        async () => {
          const items = (await read(`/items?collection_id=${collection.id}&limit=50`)).items;
          return items.filter((i) => i.captures?.length).length;
        },
        { timeout: 45000 },
      )
      .toBe(previous + 1);
    return (await read(`/items?collection_id=${collection.id}&limit=50`)).items.filter(
      (i) => i.captures?.length,
    );
  }
  const items = await importGame();
  assert.equal(items.length, 1);
  const item = items[0];
  assert.equal(item.title, 'disc');
  assert.equal(item.effective_metadata.title.source.source, 'provisional');
  // Game catalogs belong to the selected games collection: Settings → This collection.
  const admin = await settingsSection(page, 'Game catalogs');
  async function upload(files) {
    await admin.getByLabel('DAT or ZIP files', { exact: true }).setInputFiles(files);
    await admin.getByRole('button', { name: 'Detect catalogs', exact: true }).click();
  }
  await upload({ name: 'broken.zip', mimeType: 'application/zip', buffer: Buffer.from('PKbad') });
  await expect(admin.getByRole('alert')).toBeVisible();
  await upload({
    name: 'broken.dat',
    mimeType: 'application/octet-stream',
    buffer: Buffer.from('<datafile><game'),
  });
  await expect(admin.getByRole('region', { name: 'Detected catalogs' })).toBeVisible();
  await expect(admin.getByRole('button', { name: 'Import recognized catalogs' })).toBeDisabled();
  const zipPath = path.join(scratch, 'catalogs.zip'),
    datPath = path.join(scratch, 'playstation.dat');
  await writeFile(datPath, playstation('20261010'));
  const zipped = spawnSync('python3', [
    '-c',
    'import sys,zipfile; z=zipfile.ZipFile(sys.argv[2],"w",zipfile.ZIP_DEFLATED); z.write(sys.argv[1],"misleading.txt"); z.close()',
    datPath,
    zipPath,
  ]);
  assert.equal(zipped.status, 0);
  await upload([
    { name: 'catalogs.zip', mimeType: 'application/zip', buffer: await readFile(zipPath) },
    { name: 'gameboy.dat', mimeType: 'application/octet-stream', buffer: gb },
  ]);
  const detected = admin.getByRole('region', { name: 'Detected catalogs' });
  await expect(detected).toContainText('Sony - PlayStation');
  await expect(detected).toContainText('Nintendo - Game Boy');
  await expect(detected).toContainText('20261010 & fixture');
  assert.equal(await admin.getByLabel('Catalog platform').count(), 0);
  await admin.getByRole('button', { name: 'Import recognized catalogs', exact: true }).click();
  await expect(admin.getByRole('button', { name: 'Activate', exact: true })).toHaveCount(2, {
    timeout: 45000,
  });
  await admin
    .locator('.catalog-snapshot')
    .filter({ hasText: 'Sony - PlayStation' })
    .filter({ has: page.getByRole('button', { name: 'Activate', exact: true }) })
    .getByRole('button', { name: 'Activate', exact: true })
    .click();
  await expect
    .poll(async () => (await read(`/items/${item.id}`)).title, { timeout: 45000 })
    .toBe('Final Fantasy & Tactics (USA)');
  await admin
    .locator('.catalog-snapshot')
    .filter({ hasText: 'Nintendo - Game Boy' })
    .filter({ has: page.getByRole('button', { name: 'Activate', exact: true }) })
    .getByRole('button', { name: 'Activate', exact: true })
    .click();
  await expect(admin.getByRole('button', { name: 'Active', exact: true })).toHaveCount(2);
  await expect
    .poll(async () => {
      const rows = (await read(`/admin/collections/${collection.id}/catalog-snapshots?limit=50`))
        .items;
      return rows.filter((r) => r.active).length;
    })
    .toBe(2);
  // A pagination response from an earlier visit cannot append to the reopened collection.
  await page.evaluate(async () => {
    const response = await fetch('/api/v1/admin/collections', {
      method: 'POST',
      headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
      body: JSON.stringify({ name: 'Other games', module: 'org.junk.games' }),
    });
    if (!response.ok) throw Error(await response.text());
  });
  const catalogPath = `/api/v1/admin/collections/${collection.id}/catalog-snapshots`;
  const savedCatalogs = await read(
    `/admin/collections/${collection.id}/catalog-snapshots?limit=50`,
  );
  const delayedCatalog = structuredClone(savedCatalogs.items[0]);
  delayedCatalog.snapshot.id = crypto.randomUUID();
  let notifyPage, finishPage, allowPage;
  const pageRequested = new Promise((resolve) => (notifyPage = resolve));
  const pageFinished = new Promise((resolve) => (finishPage = resolve));
  const pageGate = new Promise((resolve) => (allowPage = resolve));
  let includeCursor = true;
  const catalogRoute = (url) => url.pathname === catalogPath;
  await page.route(catalogRoute, async (route) => {
    if (!new URL(route.request().url()).searchParams.has('cursor')) {
      await route.fulfill({
        json: { ...savedCatalogs, next_cursor: includeCursor ? 'delayed-page' : null },
      });
      return;
    }
    notifyPage();
    await pageGate;
    try {
      await route.fulfill({ json: { items: [delayedCatalog], next_cursor: null } });
    } finally {
      finishPage();
    }
  });
  try {
    await admin.getByRole('button', { name: 'Refresh catalogs' }).click();
    await admin.getByRole('button', { name: 'More catalog versions' }).click();
    await pageRequested;
    // Game catalogs follow the collection chosen in the sidebar.
    const choose = async (name) => {
      await page.locator('.collection-scope summary').click();
      await page.getByRole('searchbox', { name: 'Find a collection' }).fill(name);
      await page
        .getByRole('navigation', { name: 'Collections' })
        .getByRole('button', { name, exact: true })
        .click();
    };
    await choose('Other games');
    await expect(admin.locator('.catalog-snapshot')).toHaveCount(0);
    includeCursor = false;
    await choose('Game fixtures');
    // Count catalog versions, not the detected-upload rows that the section keeps as a draft.
    await expect
      .poll(
        async () =>
          (await admin.locator('.catalog-snapshot').count()) -
          (await admin
            .locator('section[aria-label="Detected catalogs"] .catalog-snapshot')
            .count()),
      )
      .toBe(savedCatalogs.items.length);
    await expect(admin.getByRole('button', { name: 'Refresh catalogs' })).toBeEnabled();
    const delayedResponse = page.waitForResponse(
      (response) =>
        catalogRoute(new URL(response.url())) && new URL(response.url()).searchParams.has('cursor'),
    );
    allowPage();
    await pageFinished;
    await (await delayedResponse).finished();
    await page.evaluate(
      () => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))),
    );
    assert.equal(
      await page.evaluate(
        (id) => document.body.textContent.includes(id),
        delayedCatalog.snapshot.id,
      ),
      false,
      'the delayed catalog must not appear after switching away and back',
    );
  } finally {
    allowPage();
    await page.unroute(catalogRoute);
  }
  await page.setViewportSize({ width: 390, height: 844 });
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
  await page.setViewportSize({ width: 1360, height: 980 });
  await page.getByRole('button', { name: 'Library', exact: true }).click();
  await page.goto(`${origin}/entry/${item.id}/identity?collection=${collection.id}`);
  const review = page.getByRole('region', { name: 'Name, match and cover', exact: true });
  const title = review
    .getByRole('region', { name: 'Name', exact: true })
    .getByLabel('Title', { exact: true });
  await title.waitFor();
  await expect(title).toHaveValue('Final Fantasy & Tactics (USA)');
  await expect(review.getByRole('region', { name: 'Name', exact: true })).toContainText(
    'From the match',
  );
  await expect(review.getByRole('button', { name: 'Identify game', exact: true })).toBeVisible();
  // A game entry offers game identification, not music release, Discogs, or track controls.
  assert.equal(
    await review.getByRole('button', { name: 'Use this album release', exact: true }).count(),
    0,
  );
  assert.equal(await page.getByRole('region', { name: 'Album tracks' }).count(), 0);
  assert.equal(await page.getByText('Supplemental Discogs credits').count(), 0);
  // Only MetadataReview renders a System combobox on Identity (no duplicate from DetailsForm).
  assert.equal(await page.getByRole('combobox', { name: 'System', exact: true }).count(), 1);
  await title.fill('My manual edition');
  await review.getByRole('button', { name: 'Save name', exact: true }).click();
  await expect.poll(async () => (await read(`/items/${item.id}`)).title).toBe('My manual edition');
  await review.getByRole('button', { name: 'Identify game', exact: true }).click();
  await expect(review.getByRole('button', { name: 'Identify game', exact: true })).toBeEnabled({
    timeout: 45000,
  });
  assert.equal((await read(`/items/${item.id}`)).title, 'My manual edition');
  await review.getByRole('button', { name: 'Use the match’s name', exact: true }).click();
  await expect
    .poll(async () => (await read(`/items/${item.id}`)).title)
    .toBe('Final Fantasy & Tactics (USA)');
  const system = review.getByRole('region', { name: 'System', exact: true });
  await system.getByRole('combobox').selectOption('Sega - Saturn');
  await system.getByRole('button', { name: 'Save system', exact: true }).click();
  await expect
    .poll(
      async () => (await read(`/items/${item.id}`)).effective_metadata.domain_fields.platform.value,
    )
    .toBe('Sega - Saturn');
  await system.getByRole('combobox').selectOption({ index: 0 });
  await system.getByRole('button', { name: 'Save system', exact: true }).click();
  await expect
    .poll(
      async () => (await read(`/items/${item.id}`)).effective_metadata.domain_fields.platform.value,
    )
    .toBe('Sony - PlayStation');
  await expect
    .poll(async () => (await read(`/items/${item.id}`)).effective_metadata.resolution)
    .toBe('automatic');

  // Maintenance on a games collection must not show MusicBrainz/Discogs music controls.
  await page.goto(`${origin}/settings/maintenance?collection=${collection.id}`);
  await expect(page.getByRole('heading', { name: 'Maintenance' })).toBeVisible();
  assert.equal(await page.getByRole('region', { name: 'MusicBrainz coverage' }).count(), 0);
  assert.equal(await page.getByText('Matched on MusicBrainz').count(), 0);
  assert.equal(await page.getByRole('button', { name: 'Refresh MusicBrainz metadata' }).count(), 0);
  assert.equal(await page.getByRole('button', { name: 'Fetch Discogs credits' }).count(), 0);

  await page.goto(`${origin}/?collection=${collection.id}&search=Final%20Fantasy`);
  await expect(
    page.locator('.collection-row').filter({ hasText: 'Final Fantasy & Tactics (USA)' }).first(),
  ).toBeVisible();
  const future = await importGame();
  // The post-import read can briefly race catalog projection. Exercise only its
  // typed transient response; all other API failures still abort the journey.
  const collectionItems = '**/api/v1/items?collection_id=' + collection.id + '&limit=50';
  let injectedReadContention = false;
  await page.route(
    collectionItems,
    (route) => {
      injectedReadContention = true;
      return route.fulfill({
        status: 503,
        json: { error: { code: 'catalog_busy', message: 'catalog is busy; retry shortly' } },
      });
    },
    { times: 1 },
  );
  await expect
    .poll(
      async () => {
        const rows = (await read(`/items?collection_id=${collection.id}&limit=50`)).items;
        return rows.filter((i) => i.captures?.length && i.title === 'Final Fantasy & Tactics (USA)')
          .length;
      },
      { timeout: 45000 },
    )
    .toBe(2);
  assert.equal(injectedReadContention, true, 'post-import read must exercise catalog contention');
  assert.equal(future.length, 2);
  assert.deepEqual(errors, []);
  assert.deepEqual(external, []);
  console.log(
    'Automatic game journey passed: provisional disc, mixed DAT/ZIP content detection, two active systems, activation scan, immediate title/system/search refresh, deliberate overrides and use-detected controls, future automatic imports, malformed upload rejection; offline.',
  );
} catch (error) {
  if (page) {
    console.error(
      (
        await page
          .locator('body')
          .innerText({ timeout: 2000 })
          .catch(() => '[browser diagnostic unavailable]')
      ).slice(-14000),
    );
    await page
      .screenshot({ path: '/tmp/collector-game-failure.png', fullPage: true })
      .catch(() => {});
  }
  throw error;
} finally {
  await browser?.close();
  await stopProcess(server);
  await rm(scratch, { recursive: true, force: true });
}
