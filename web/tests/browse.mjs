import { waitForServer } from './support/runtime.mjs';
import { stopProcess } from './support/runtime.mjs';
import { clickAction } from './actions.mjs';
// FX-01 real-server navigation regression. All archive/state roots are temporary.
import { chromium, expect, readEntry } from './support/browser.mjs';
import { spawn, spawnSync } from './support/runtime.mjs';
import { mkdtemp, writeFile, readFile, rm, mkdir } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { randomBytes, randomUUID } from 'node:crypto';
import assert from 'node:assert/strict';
import { fixturePorts } from './support/runtime.mjs';
const ports = await fixturePorts(3);
import { openEntry, openExpert, createCollection } from './shell.mjs';
const root = path.resolve(import.meta.dirname, '../..');
const scratch = await mkdtemp(path.join(tmpdir(), 'collector-browse-'));
const config = path.join(scratch, 'collector.toml');
const binary =
  process.env.COLLECTOR_SERVER_BINARY || path.join(root, 'target/debug/collector-server');
const password = randomBytes(24).toString('hex');
const origin = `http://localhost:${ports[1]}`;
let server,
  browser,
  page,
  logs = '';
// The server bounds a Library page by row count and by encoded size, so the
// first page holds whatever its first read returns. Returns that row count for
// the page's current scope and the given filter.
async function libraryFirstPage(filter) {
  return page.evaluate(async (filter) => {
    const here = new URL(location.href).searchParams;
    const query = new URLSearchParams({ sort: here.get('sort') || 'title', filter, limit: '50' });
    if (here.get('collection')) query.set('collection_id', here.get('collection'));
    const body = await readCatalog('/api/v1/library?' + query);
    if (!body.next_cursor) throw Error('Library fixture fits on one page');
    return body.items.length;
  }, filter);
}
try {
  await writeFile(
    config,
    `archive = "${scratch}/archive"\nstate = "${scratch}/state"\npublic_bind = "127.0.0.1:${ports[0]}"\nprivate_bind = "127.0.0.1:${ports[1]}"\nlan_bind = "127.0.0.1:${ports[2]}"\nlocal_playback_bind = "127.0.0.1:0"\nallowed_origins = []\n`,
  );
  const init = spawnSync(binary, ['--config', config, 'setup', '--username', 'owner'], {
    input: password,
    encoding: 'utf8',
  });
  assert.equal(init.status, 0, init.stderr);
  server = spawn(binary, ['--config', config, 'serve'], { stdio: ['ignore', 'pipe', 'pipe'] });
  server.stderr.on('data', (v) => (logs += v));
  server.stdout.on('data', (v) => (logs += v));
  await waitForServer(origin + '/healthz', server, { logs: () => logs });
  browser = await chromium.launch({ headless: true });
  const context = await browser.newContext({ viewport: { width: 1440, height: 1000 } });
  page = await context.newPage();
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.setDefaultTimeout(15000);
  await page.goto(origin);
  for (const name of ['app.js', 'app.css', 'curation.js'])
    assert.equal(
      await page.evaluate(async (name) => await (await fetch('/' + name)).text(), name),
      await readFile(path.join(root, 'web/dist', name), 'utf8'),
      'server contains stale ' + name,
    );
  await page.getByLabel('Username', { exact: true }).fill('owner');
  await page.getByLabel('Password', { exact: true }).fill(password);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  // Answer the one-time recovery codes question, as a returning owner has.
  await page
    .getByRole('region', { name: 'Recovery codes reminder' })
    .getByRole('button', { name: 'Not now', exact: true })
    .click();
  await expect(page.getByRole('region', { name: 'Recovery codes reminder' })).toHaveCount(0);
  await page.getByRole('button', { name: 'Create collection', exact: true }).click();
  await page.getByRole('region', { name: 'Collections' }).waitFor();
  await createCollection(page, 'Browse music', 'org.junk.music');
  await createCollection(page, 'Empty games', 'org.junk.games');
  // Creating a collection opens it; go back to all collections.
  await page.locator('.collection-scope summary').click();
  await page.getByRole('button', { name: 'All collections', exact: true }).click();
  await page.getByRole('button', { name: 'Library', exact: true }).click();
  await page.locator('.collection-scope summary').click();
  await page.getByRole('button', { name: 'Browse music', exact: true }).waitFor();
  const seed = await page.evaluate(async () => {
    const collections = (await readCatalog('/api/v1/collection-search?limit=100')).items;
    const music = collections.find((c) => c.name === 'Browse music');
    const ids = [];
    for (let n = 0; n < 62; n++) {
      const id = crypto.randomUUID();
      const response = await fetch('/api/v1/items/' + id, {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json', 'Idempotency-Key': crypto.randomUUID() },
        body: JSON.stringify({
          expected_revision: 0,
          edit: {
            collection_id: music.id,
            title: 'Album ' + String(n).padStart(3, '0'),
            subtitle: 'Browser fixture',
            identity_link: { kind: 'none' },
            domain_edit: {
              module: 'org.junk.music',
              fields: { artist: n % 2 ? 'Zebra' : 'Alpha' },
            },
            identity: 'unidentified',
            translations: [],
            identifiers: [],
            wishlist: n % 2 === 0,
          },
        }),
      });
      if (!response.ok) throw new Error(await response.text());
      ids.push(id);
    }
    const response = await fetch('/api/v1/imports', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'Idempotency-Key': crypto.randomUUID() },
      body: JSON.stringify({
        collection_id: music.id,
        package_name: 'Browse return work',
        files: [{ name: 'disc.bin', bytes: 4, sha256: null }],
      }),
    });
    if (!response.ok) throw new Error(await response.text());
    return { music: music.id, ids, importId: (await response.json()).id };
  });
  // Three albums get real audio through the ingest API, so their rows have
  // tracks to show: 000 and 055 one track each, 001 two copies of the same
  // track, so it can't play as a whole until one is chosen. The others are
  // hand-entered and have nothing to play.
  const flac = (
    await readFile(path.join(root, 'crates/collector-store/tests/fixtures/digital-audio/01.flac'))
  ).toString('base64');
  await page.evaluate(
    async ({ collection, albums, flac }) => {
      const call = async (url, body) => {
        const response = await fetch('/api/v1' + url, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', 'Idempotency-Key': crypto.randomUUID() },
          body: JSON.stringify(body),
        });
        if (!response.ok) throw new Error(await response.text());
        return response.json();
      };
      const bytes = Uint8Array.from(atob(flac), (c) => c.charCodeAt(0));
      for (const [item, names] of albums) {
        const current = await readEntry(item);
        const plan = await call('/ingests/plan', {
          collection_id: collection,
          packages: [
            {
              source: { kind: 'browser', label: null, package_name: 'Fixture audio' },
              files: names.map((name) => ({ name, bytes: bytes.length, sha256: null })),
              anchor_file_index: null,
              purchase: null,
            },
          ],
        });
        const accepted = await call('/ingests', {
          plan,
          analysis: 'automatic',
          enrichment: 'none',
          prepare_music: false,
          purchase: null,
          clean_reimport: null,
          destination: { item_id: item, expected_revision: current.revision },
        });
        const id = accepted.imports[0].import_id;
        for (const index of names.keys()) {
          const response = await fetch(`/api/v1/imports/${id}/files/${index}?offset=0`, {
            method: 'PUT',
            headers: { 'Content-Type': 'application/octet-stream' },
            body: bytes,
          });
          if (!response.ok) throw new Error(await response.text());
        }
        for (let wait = 0; ; wait++) {
          const phase = (await readCatalog('/api/v1/ingests/' + id)).import.phase;
          if (phase === 'published') break;
          if (wait > 300) throw new Error('fixture audio import stayed ' + phase);
          await new Promise((resolve) => setTimeout(resolve, 100));
        }
      }
    },
    {
      collection: seed.music,
      albums: [
        [seed.ids[0], ['01.flac']],
        [seed.ids[1], ['01.flac', 'alternate.flac']],
        [seed.ids[55], ['01.flac']],
      ],
      flac,
    },
  );
  // Changes prepare summaries before any Library read for these new entries.
  // Inspect only the disposable fixture's derived index, without calling Library.
  const prepared = spawnSync(
    'python3',
    [
      '-c',
      `import sqlite3,time,sys
c=sqlite3.connect('file:'+sys.argv[1]+'?mode=ro',uri=True,timeout=1)
end=time.monotonic()+15
while True:
 count=c.execute('SELECT COUNT(*) FROM library_entries c JOIN library_entry_versions v ON v.item_id=c.item_id AND v.token=c.token JOIN items i ON i.id=c.item_id WHERE i.collection_id=?',(sys.argv[2],)).fetchone()[0]
 if count==62: print(count);break
 if time.monotonic()>end: raise RuntimeError('Background Library projection did not settle: '+str(count))
 time.sleep(.05)
`,
      path.join(scratch, 'state/catalog.sqlite'),
      seed.music,
    ],
    { encoding: 'utf8', timeout: 18000 },
  );
  assert.equal(prepared.status, 0, prepared.stderr);
  assert.equal(prepared.stdout.trim(), '62');
  // A pending response must render basic rows immediately and poll to readiness.
  let holdSummary = true;
  let refreshedRows = false;
  const pendingSummaryRoute = async (route) => {
    if (new URL(route.request().url()).searchParams.has('row_ids')) refreshedRows = true;
    const response = await route.fetch();
    if (!holdSummary) {
      await route.fulfill({ response });
      return;
    }
    const body = await response.json();
    await route.fulfill({
      response,
      json: {
        ...body,
        summary_state: 'pending',
        items: body.items.map((item) => ({
          ...item,
          summary_state: 'pending',
          artwork: null,
          accuraterip: null,
          album_playback: null,
          can_edit: false,
        })),
      },
    });
  };
  await page.route('**/api/v1/library?*', pendingSummaryRoute);
  // Hold the count until an independently fetched first page renders.
  let releaseCount;
  const countGate = new Promise((resolve) => {
    releaseCount = resolve;
  });
  await page.route(
    '**/api/v1/library/summary?*',
    async (route) => {
      await countGate;
      await route.continue();
    },
    { times: 1 },
  );
  try {
    await page.reload();
    await page.locator('.collection-row').first().waitFor();
  } finally {
    releaseCount();
  }
  await expect(page.getByRole('status').first()).toBeVisible();
  await expect(page.getByRole('alert')).toHaveCount(0);
  await expect(page.locator('.collection-row').first().getByLabel('Cover updating')).toBeVisible();
  if (process.env.BROWSE_SCREENSHOTS) {
    await mkdir(process.env.BROWSE_SCREENSHOTS, { recursive: true });
    await page.screenshot({
      path: path.join(process.env.BROWSE_SCREENSHOTS, 'desktop-summary-pending.png'),
    });
    await page.setViewportSize({ width: 390, height: 844 });
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 390);
    await page.screenshot({
      path: path.join(process.env.BROWSE_SCREENSHOTS, 'mobile-summary-pending.png'),
    });
    await page.setViewportSize({ width: 1440, height: 1000 });
  }
  holdSummary = false;
  await expect(page.locator('.collection-row').first()).toContainText('Alpha');
  await expect(page.getByRole('img', { name: 'Cover updating' })).toHaveCount(0);
  assert.ok(refreshedRows, 'pending summaries did not refresh through the visible-row read path');
  await page.unroute('**/api/v1/library?*', pendingSummaryRoute);
  // The server bounds a page by row count and by encoded size, so the first
  // page is whatever its first read returns; the fixture needs more than one.
  const firstPageSize = await libraryFirstPage('all');
  assert.ok(firstPageSize > 0 && firstPageSize < 62);
  await page.waitForFunction(
    (size) => document.querySelectorAll('.collection-row').length === size,
    firstPageSize,
  );
  assert.equal(await page.locator('.collection-row').count(), firstPageSize);
  assert.match(await page.locator('.collection-row').first().innerText(), /Album 000/);
  const nextPageRequests = [];
  page.on('request', (request) => {
    if (new URL(request.url()).pathname === '/api/v1/library') nextPageRequests.push(request.url());
  });
  let releaseNextPage;
  const heldNextPage = new Promise((resolve) => {
    releaseNextPage = resolve;
  });
  await page.route('**/api/v1/library?*', async (route) => {
    if (new URL(route.request().url()).searchParams.has('cursor')) await heldNextPage;
    await route.continue();
  });
  await page.getByRole('button', { name: 'Load more', exact: true }).click();
  try {
    await expect(page.locator('.load-more')).toBeDisabled();
    await expect(page.locator('.entry-list')).toHaveAttribute('aria-busy', 'true');
  } finally {
    releaseNextPage();
  }
  await page.locator(`[data-item-id="${seed.ids[61]}"]`).waitFor();
  assert.equal(await page.locator('.collection-row').count(), 62);
  assert.equal(nextPageRequests.length, 1, 'loading another page refetched earlier pages');
  assert.ok(new URL(nextPageRequests[0]).searchParams.has('cursor'));
  await page.unroute('**/api/v1/library?*');
  const row = page.locator(`[data-item-id="${seed.ids[55]}"]`);
  const entry55 = page.locator('.collection-entry').filter({ has: row });
  const toggle55 = entry55.locator('button.collection-row');
  await toggle55.scrollIntoViewIfNeeded();
  const scroll = await page.evaluate(() => scrollY);
  await toggle55.click();
  await page.getByRole('region', { name: 'Tracks of Album 055', exact: true }).waitFor();
  assert.ok(page.url().includes(seed.ids[55]));
  const bounds = await entry55.boundingBox();
  assert.ok(bounds.y >= 0 && bounds.y < 1000, 'the expanded row left the screen');
  assert.ok(
    Math.abs((await page.evaluate(() => scrollY)) - scroll) < 8,
    'expanding a row moved the page',
  );
  await toggle55.click();
  await page.waitForFunction(() => !new URL(location.href).searchParams.has('item'));
  assert.equal(await page.locator('.collection-row').count(), 62);
  await page.waitForFunction((y) => Math.abs(scrollY - y) < 8, scroll);
  assert.ok(
    await toggle55.evaluate((element) => element === document.activeElement),
    'closing the row lost the focus',
  );
  await toggle55.click();
  await page.getByRole('region', { name: 'Tracks of Album 055', exact: true }).waitFor();
  await page.reload();
  await page.getByRole('region', { name: 'Tracks of Album 055', exact: true }).waitFor();
  await expect(toggle55).toHaveAttribute('aria-expanded', 'true');
  await page.evaluate((y) => window.scrollTo(0, y), scroll);
  // Nested work navigation must not change the explicit Library return target.
  // Work history for an entry opens on the Activity page, filtered to that entry.
  async function openWork() {
    await page
      .locator('.collection-entry.expanded')
      .getByRole('button', { name: /^Open / })
      .click();
    await page.locator('h1#entry-title').waitFor();
    await clickAction(page.locator('.entry-actions'), 'Activity for this album');
    const work = page
      .getByRole('region', { name: 'Activity', exact: true })
      .locator('.work-history');
    await work.waitFor();
    await work.getByRole('button', { name: 'Show work for all entries', exact: true }).click();
    await work.getByLabel('Search work', { exact: true }).fill('Browse return work');
    await work.locator(`[data-work-open="import:${seed.importId}"]`).click();
    await work.getByRole('region', { name: 'Selected work' }).waitFor();
    return work;
  }
  const libraryTiming = await page.evaluate(async (collection) => {
    const runs = [];
    for (let run = 0; run < 2; run++) {
      const start = performance.now();
      const items = [];
      let bytes = 0;
      let cursor;
      do {
        const params = new URLSearchParams({ collection_id: collection, limit: '200' });
        if (cursor) params.set('cursor', cursor);
        const response = await fetch('/api/v1/library?' + params, { cache: 'no-store' });
        if (!response.ok) throw new Error('Library summary request failed: ' + response.status);
        const text = await response.text();
        const body = JSON.parse(text);
        bytes += new TextEncoder().encode(text).length;
        items.push(...body.items);
        cursor = body.next_cursor;
      } while (cursor);
      if (
        items.length !== 62 ||
        items.some((item) => 'captures' in item || 'domain' in item || 'effective_metadata' in item)
      )
        throw new Error('Library leaked full item graphs or lost rows');
      runs.push({ ms: Math.round(performance.now() - start), bytes, count: items.length });
    }
    return runs;
  }, seed.music);
  console.log('Compact Library repeat loads:', JSON.stringify(libraryTiming));
  const work = await openWork();
  await page.goBack();
  await work.getByRole('button', { name: 'Refresh work', exact: true }).waitFor();
  assert.equal(new URL(page.url()).searchParams.has('work'), false);
  await page.goForward();
  await work
    .getByRole('region', { name: 'Selected work' })
    .getByRole('heading', { name: 'Browse return work', exact: true })
    .waitFor();
  assert.equal(new URL(page.url()).searchParams.get('work'), `import:${seed.importId}`);
  // Leaving the document and intentionally going Back must restore the work detail.
  await page.goto(origin + '/entry/' + seed.ids[54]);
  await page.getByRole('heading', { level: 1, name: 'Album 054' }).waitFor();
  await page.goBack();
  await work
    .getByRole('region', { name: 'Selected work' })
    .getByRole('heading', { name: 'Browse return work', exact: true })
    .waitFor();
  // Back through Activity returns to the Library entry and then to the same place in the results.
  await page.goBack();
  await work.getByRole('button', { name: 'Refresh work', exact: true }).waitFor();
  await page.goBack();
  await page.getByRole('heading', { level: 1, name: 'Album 055' }).waitFor();
  await page.goBack();
  await page.getByRole('region', { name: 'Tracks of Album 055', exact: true }).waitFor();
  await toggle55.click();
  await page.waitForFunction(
    () =>
      !new URL(location.href).searchParams.has('item') &&
      !new URL(location.href).searchParams.has('work'),
  );
  assert.equal(await work.count(), 0, 'closing the row kept Activity');
  await expect(page.locator('.collection-row')).toHaveCount(62);
  await page.waitForFunction((y) => Math.abs(scrollY - y) < 8, scroll);
  assert.ok(
    await toggle55.evaluate((element) => element === document.activeElement),
    'closing the row lost the focus',
  );
  await toggle55.click();
  await page.getByRole('region', { name: 'Tracks of Album 055', exact: true }).waitFor();
  await openEntry(page, null, 'identity');
  let editor = page.getByRole('region', { name: 'Name', exact: true });
  await editor.getByLabel('Title', { exact: true }).fill('Edited album 055');
  await editor.getByRole('button', { name: 'Save name', exact: true }).click();
  await expect(page.getByRole('status').filter({ hasText: 'Name saved.' })).toBeVisible();
  await expect(
    page.getByRole('region', { name: 'Name, match and cover' }).getByRole('alert'),
  ).toHaveCount(0);
  await expect
    .poll(() =>
      page.evaluate(async (id) => (await readEntry(id, { busyAsNull: true }))?.title, seed.ids[55]),
    )
    .toBe('Edited album 055');
  await page
    .getByRole('navigation', { name: 'Edited album 055 sections' })
    .getByRole('button', { name: 'Identity', exact: true })
    .click();
  editor = page.getByRole('form', { name: 'Upload a cover' });
  await page.route('**/assets/*/thumbnail*', (route) =>
    route.fulfill({ status: 503, body: 'Temporary image failure' }),
  );
  await editor.getByLabel('Cover image').setInputFiles({
    name: 'cover.png',
    mimeType: 'image/png',
    buffer: Buffer.from(
      'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=',
      'base64',
    ),
  });
  await editor.getByRole('button', { name: 'Upload cover', exact: true }).click();
  await expect
    .poll(() =>
      page.evaluate(
        async (id) => (await readEntry(id, { busyAsNull: true }))?.assets.length,
        seed.ids[55],
      ),
    )
    .toBe(1);
  await expect(editor.getByRole('alert')).toHaveCount(0);
  await expect(
    page.getByRole('status').filter({ hasText: 'Cover uploaded and in use.' }),
  ).toBeVisible();
  await page.getByRole('button', { name: 'Retry cover', exact: true }).waitFor();
  assert.equal(await page.locator('.entry-page .artwork').getByLabel('No cover').count(), 0);
  await page.unroute('**/assets/*/thumbnail*');
  await page.getByRole('button', { name: 'Retry cover', exact: true }).click();
  await page.locator('.entry-page .artwork img').waitFor();
  await page.getByRole('heading', { level: 1, name: 'Edited album 055' }).waitFor();
  await clickAction(page.locator('.entry-actions'), 'Remove or delete…');
  await page
    .getByRole('dialog', { name: /^Remove / })
    .getByRole('button', { name: 'Remove entry', exact: true })
    .click();
  await row.waitFor();
  assert.equal(await page.getByLabel('Show', { exact: true }).inputValue(), 'removed');
  assert.equal(
    await entry55.locator('button.collection-row').count(),
    0,
    'a removed entry offers its tracks',
  );
  await page.locator('.collection-row').first().waitFor();
  assert.equal(await page.locator('.collection-row').count(), 1);
  await page.reload();
  await row.waitFor();
  await row.click();
  await page.getByRole('heading', { level: 1, name: 'Edited album 055' }).waitFor();
  await clickAction(page.locator('.entry-actions'), 'Restore');
  await page
    .getByRole('button', { name: 'Remove or delete…', exact: true, includeHidden: true })
    .waitFor({ state: 'attached' });
  // Back reaches the removed list, which no longer holds the restored entry: the address quietly forgets it, with no notice.
  await page.goBack();
  await expect(page.getByLabel('Show', { exact: true })).toHaveValue('removed');
  await page.waitForFunction(() => !new URL(location.href).searchParams.has('item'));
  await expect(page.locator('.collection-row')).toHaveCount(0);
  await expect(page.locator('.notice').filter({ hasText: /among the rows/ })).toHaveCount(0);
  await page.goForward();
  await page.getByRole('heading', { level: 1, name: 'Edited album 055' }).waitFor();
  await page.locator('.entry-tabs').getByRole('button', { name: 'Files', exact: true }).click();
  await page.waitForURL(/\/files/);
  // "‹ Library" after a restore (and a tab change) goes to all entries, with the restored one named, rather than back to the removed list.
  await page.getByRole('button', { name: '‹ Library', exact: true }).click();
  await expect(page.getByLabel('Show', { exact: true })).toHaveValue('all');
  await page.waitForFunction(
    (id) => new URL(location.href).searchParams.get('item') === id,
    seed.ids[55],
  );
  await page.getByRole('button', { name: 'Load more', exact: true }).click();
  await row.waitFor();
  assert.match(await entry55.innerText(), /Edited album 055/);
  await expect(toggle55).toHaveAttribute('aria-expanded', 'true');
  await page.getByLabel('Show', { exact: true }).selectOption('wishlist');
  await page.waitForFunction(() => document.querySelectorAll('.collection-row').length === 31);
  await page.reload();
  await page.locator('.collection-row').first().waitFor();
  assert.equal(await page.getByLabel('Show', { exact: true }).inputValue(), 'wishlist');
  // Show is about what you own and what plays; what needs fixing is Review's.
  assert.deepEqual(
    await page
      .getByLabel('Show', { exact: true })
      .locator('option')
      .evaluateAll((options) => options.map((option) => option.value)),
    ['all', 'wishlist', 'files_attached', 'playable', 'removed'],
  );
  // An old address naming a filter that moved to Review falls back to all entries.
  await page.goto(origin + '/?collection=' + seed.music + '&filter=needs_attention');
  await expect(page.getByLabel('Show', { exact: true })).toHaveValue('all');
  await page.locator('.collection-row').first().waitFor();
  // Only a row Review lists under Needs you carries a mark, naming the reason; it opens the entry, whose problem strip has the fix.
  const reviewed = await page.evaluate(
    async (collection) =>
      (
        await readCatalog(
          `/api/v1/library-care/metadata?collection_id=${collection}&needs_attention=true&limit=200`,
        )
      ).items,
    seed.music,
  );
  const listedIds = new Set(reviewed.map((entry) => entry.id));
  const shownRows = await page.locator('.collection-entry').evaluateAll((rows) =>
    rows.map((row) => ({
      id: row.querySelector('[data-item-id]').dataset.itemId,
      mark: row.querySelector('.row-mark')?.getAttribute('aria-label') || null,
    })),
  );
  for (const row of shownRows)
    assert.equal(!!row.mark, listedIds.has(row.id), `mark on ${row.id} disagrees with Review`);
  const twoCopies = page
    .locator('.collection-entry')
    .filter({ has: page.locator(`[data-item-id="${seed.ids[1]}"]`) });
  const reason = reviewed
    .find((entry) => entry.id === seed.ids[1])
    .reasons.find((reason) => ['blocked', 'decision'].includes(reason.level));
  const mark = twoCopies.getByRole('button', { name: /^Needs you: / });
  await expect(mark).toHaveAccessibleName(
    new RegExp('^Needs you: ' + reason.sentence.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')),
  );
  // An album that can't play as a whole refuses from the row and opens its track list.
  await twoCopies.getByRole('button', { name: /^Play album: / }).click();
  await expect(twoCopies.locator('.row-message[role=alert]')).toBeVisible();
  await expect(twoCopies.locator('button.collection-row')).toHaveAttribute('aria-expanded', 'true');
  await twoCopies.locator('button.collection-row').click();
  await mark.click();
  await page.getByRole('heading', { level: 1, name: 'Album 001' }).waitFor();
  await expect(page.getByRole('region', { name: 'Needs you' })).toContainText(reason.sentence);
  await page.goBack();
  await page.locator('.collection-row').first().waitFor();
  await page.getByLabel('Show', { exact: true }).selectOption('wishlist');
  await page.waitForFunction(
    () => new URL(location.href).searchParams.get('filter') === 'wishlist',
  );
  await page.getByRole('button', { name: 'Clear filters', exact: true }).click();
  await page.getByLabel('Sort by').selectOption('recently_added');
  await page.waitForFunction(() =>
    document.querySelector('.collection-row')?.textContent.includes('Album 061'),
  );
  await page.getByLabel('Sort by').selectOption('artist');
  await page.waitForFunction(() =>
    document.querySelector('.collection-row')?.textContent.includes('Alpha'),
  );
  await page.getByLabel('Sort by').selectOption('title');
  await page.getByRole('searchbox', { name: 'Search collection' }).fill('Album 001');
  await page.waitForFunction(() => document.querySelectorAll('.collection-row').length === 1);
  await page.locator('.collection-row').click();
  await page.getByRole('region', { name: 'Tracks of Album 001', exact: true }).waitFor();
  await page.locator('.collection-scope summary').click();
  await page.getByRole('button', { name: 'Empty games', exact: true }).click();
  await page.waitForFunction(() => !document.querySelector('.collection-entry.expanded'));
  assert.ok(!new URL(page.url()).searchParams.has('item'));
  await page.getByRole('searchbox', { name: 'Search collection' }).fill('');
  await page.locator('.collection-scope summary').click();
  await page.getByRole('button', { name: 'Browse music', exact: true }).click();
  await page.locator('.collection-row').first().waitFor();
  await page.setViewportSize({ width: 390, height: 844 });
  const first = page.locator('.collection-entry').first();
  const firstToggle = first.locator('button.collection-row');
  await firstToggle.click();
  const tracks000 = page.getByRole('region', { name: 'Tracks of Album 000', exact: true });
  await tracks000.waitFor();
  assert.equal(await page.locator('.entry-list').isVisible(), true);
  const box = await first.boundingBox();
  assert.ok(box.x >= 0 && box.x + box.width <= 390, 'the expanded row is wider than the phone');
  for (const name of [/^Play album: /, /^Add album to queue: /, /^Open /])
    assert.ok(await first.getByRole('button', { name }).isVisible());
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 390);
  await tracks000.getByRole('button').first().focus();
  await page.keyboard.press('Escape');
  await expect(firstToggle).toHaveAttribute('aria-expanded', 'false');
  await page.waitForFunction(() => document.activeElement?.matches('button.collection-row'), null, {
    timeout: 1000,
  });
  assert.ok(
    await firstToggle.evaluate((element) => element === document.activeElement),
    'Escape did not return to the row',
  );
  await page.keyboard.press('Enter');
  await tracks000.waitFor();
  if (process.env.BROWSE_SCREENSHOTS) {
    await mkdir(process.env.BROWSE_SCREENSHOTS, { recursive: true });
    await page.screenshot({ path: path.join(process.env.BROWSE_SCREENSHOTS, 'mobile-detail.png') });
  }
  await firstToggle.click();
  await page.setViewportSize({ width: 1440, height: 1000 });
  // Late evidence, explicit read failure, and retry use the real UI with controlled transport faults.
  let slowStarted;
  const started = new Promise((r) => (slowStarted = r));
  await page.route('**/api/v1/items/*/evidence', async (route) => {
    const first = route.request().url().includes(seed.ids[0]);
    if (first) {
      slowStarted();
      await new Promise((r) => setTimeout(r, 1000));
    }
    await route
      .fulfill({
        json: [
          {
            id: first ? 'old' : 'new',
            kind: 'integrity_verification',
            outcome: first ? 'OLD EVIDENCE' : 'CURRENT EVIDENCE',
          },
        ],
      })
      .catch(() => {});
  });
  await openEntry(page, seed.ids[0], 'files');
  await openExpert(page);
  await started;
  await page.evaluate(
    (detail) => window.dispatchEvent(new CustomEvent('collector-open-entry', { detail })),
    { item: seed.ids[1], collection: seed.music },
  );
  await page.getByRole('heading', { level: 1, name: 'Album 001' }).waitFor();
  await openExpert(page);
  await page.getByText('CURRENT EVIDENCE', { exact: true }).waitFor();
  await page.waitForTimeout(1200);
  assert.equal(await page.getByText('OLD EVIDENCE', { exact: true }).count(), 0);
  await page.unroute('**/api/v1/items/*/evidence');
  const recorded = page.getByRole('region', { name: 'Recorded checks on this entry', exact: true });
  await page.route('**/api/v1/items/*/evidence', (route) =>
    route.fulfill({
      status: 503,
      json: { error: { code: 'unavailable', message: 'Temporary evidence failure' } },
    }),
  );
  await openEntry(page, seed.ids[0], 'files');
  await openExpert(page);
  await recorded.getByRole('button', { name: 'Retry checks' }).waitFor();
  assert.equal(await recorded.locator('.evidence').count(), 0);
  await page.unroute('**/api/v1/items/*/evidence');
  await recorded.getByRole('button', { name: 'Retry checks' }).click();
  await expect(recorded.getByRole('button', { name: 'Retry checks' })).toHaveCount(0);
  await expect(recorded.locator('[role=status]')).toHaveCount(0);
  await expect(recorded.locator('[role=alert]')).toHaveCount(0);
  await expect(recorded.locator('.evidence').first()).toBeVisible();
  if (process.env.BROWSE_SCREENSHOTS)
    await page.screenshot({
      path: path.join(process.env.BROWSE_SCREENSHOTS, 'desktop-detail.png'),
    });
  await page.goto(origin + '/?item=' + randomUUID());
  await page.getByRole('button', { name: 'Open it', exact: true }).waitFor();
  assert.equal(await page.locator('.collection-entry.expanded').count(), 0);
  await page.goto(origin + '/entry/' + randomUUID());
  await page.getByRole('alert').getByRole('button', { name: 'Retry', exact: true }).waitFor();
  assert.equal(await page.locator('h1#entry-title').count(), 0);
  // A transient detail read recovers without leaving the user on a Retry screen.
  await page.route(
    '**/api/v1/items/' + seed.ids[0],
    (route) =>
      route.fulfill({
        status: 503,
        json: { error: { code: 'catalog_busy', message: 'Catalog busy' } },
      }),
    { times: 1 },
  );
  await page.goto(origin + '/entry/' + seed.ids[0]);
  await page.getByRole('heading', { level: 1, name: 'Album 000' }).waitFor();
  assert.equal(
    await page.getByRole('alert').getByRole('button', { name: 'Retry', exact: true }).count(),
    0,
  );
  await page.route('**/api/v1/items/' + seed.ids[0], (route) =>
    route.fulfill({
      status: 403,
      json: { error: { code: 'forbidden', message: 'Access revoked' } },
    }),
  );
  await page.goto(origin + '/entry/' + seed.ids[0]);
  await page.getByRole('alert').getByRole('button', { name: 'Retry', exact: true }).waitFor();
  assert.equal(await page.locator('h1#entry-title').count(), 0);
  await page.unroute('**/api/v1/items/' + seed.ids[0]);
  await page.getByRole('alert').getByRole('button', { name: 'Retry', exact: true }).click();
  await page.getByRole('heading', { level: 1, name: 'Album 000' }).waitFor();
  // A directly opened detail has no earlier results entry to traverse back to.
  await page.goto(origin + '/?collection=' + seed.music + '&item=' + seed.ids[0]);
  const tracksDirect = page.getByRole('region', { name: 'Tracks of Album 000', exact: true });
  await tracksDirect.waitFor();
  await openWork();
  await page.goBack();
  await page.goBack();
  await page.getByRole('heading', { level: 1, name: 'Album 000' }).waitFor();
  await page.goBack();
  await tracksDirect.waitFor();
  await page.locator('.collection-entry.expanded button.collection-row').click();
  await page.waitForFunction(
    () =>
      !new URL(location.href).searchParams.has('item') &&
      !new URL(location.href).searchParams.has('work'),
  );
  assert.equal(new URL(page.url()).searchParams.get('collection'), seed.music);
  assert.equal(await work.count(), 0);
  await page.goto(origin + '/?collection=' + seed.music);
  await page.locator('.collection-row').first().waitFor();
  // A denied online scope must not keep rendering earlier authorized rows.
  await page.route('**/api/v1/library?*', (route) =>
    route.fulfill({
      status: 403,
      json: { error: { code: 'forbidden', message: 'Library access revoked' } },
    }),
  );
  await page.getByLabel('Show', { exact: true }).selectOption('wishlist');
  await page.getByRole('button', { name: 'Retry loading entries' }).waitFor();
  assert.equal(await page.locator('.collection-row').count(), 0, 'revoked scope retained old rows');
  await page.unroute('**/api/v1/library?*');
  await page.route('**/api/v1/library?*', (route) =>
    route.fulfill({
      status: 503,
      json: { error: { code: 'unavailable', message: 'Temporary list failure' } },
    }),
  );
  await page.getByLabel('Show', { exact: true }).selectOption('files_attached');
  await page.getByRole('button', { name: 'Retry loading entries' }).waitFor();
  await expect(page.getByRole('alert')).toContainText('Temporary list failure');
  await expect(page.getByRole('alert')).toHaveCount(1);
  assert.equal(
    await page.locator('.entry-list .empty').count(),
    1,
    'failed load should show only the retry state',
  );
  await page.unroute('**/api/v1/library?*');
  await page.getByRole('button', { name: 'Retry loading entries' }).click();
  await expect(page.getByRole('button', { name: 'Retry loading entries' })).toHaveCount(0);
  await expect(page.locator('.collection-row')).toHaveCount(3);
  await expect(page.getByRole('alert')).toHaveCount(0);
  // Real unfinished uploads take precedence over playback attention. The list
  // must refresh after cancellation/completion without a manual reload.
  const beginImport = () =>
    page.evaluate(
      async ({ collection, item }) => {
        async function request(url, body) {
          const response = await fetch('/api/v1' + url, {
            method: body ? 'POST' : 'GET',
            headers: { 'Content-Type': 'application/json', 'Idempotency-Key': crypto.randomUUID() },
            body: body ? JSON.stringify(body) : undefined,
          });
          if (!response.ok) throw Error(await response.text());
          return response.json();
        }
        const current = await request('/items/' + item);
        const plan = await request('/ingests/plan', {
          collection_id: collection,
          packages: [
            {
              source: { kind: 'browser', label: null, package_name: 'Library progress' },
              files: [{ name: 'original.bin', bytes: 4, sha256: null }],
              anchor_file_index: null,
            },
          ],
        });
        const accepted = await request('/ingests', {
          plan,
          analysis: 'preserve_only',
          enrichment: 'none',
          prepare_music: false,
          destination: { item_id: item, expected_revision: current.revision },
        });
        return accepted.imports[0].import_id;
      },
      { collection: seed.music, item: seed.ids[2] },
    );
  const progressImport = await beginImport();
  const concurrentImport = await beginImport();
  await page.goto(origin + '/?collection=' + seed.music);
  const progressEntry = page
    .locator('.collection-entry')
    .filter({ has: page.locator(`[data-item-id="${seed.ids[2]}"]`) });
  const progressRow = progressEntry.locator('.collection-row');
  await expect(progressRow.locator('.album-import-status')).toBeVisible();
  await expect(progressEntry.locator('.row-mark')).toHaveCount(0);
  if (process.env.BROWSE_SCREENSHOTS)
    await page.screenshot({
      path: path.join(process.env.BROWSE_SCREENSHOTS, 'desktop-import-progress.png'),
    });
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(progressRow.locator('.album-import-status')).toBeVisible();
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 390);
  if (process.env.BROWSE_SCREENSHOTS)
    await page.screenshot({
      path: path.join(process.env.BROWSE_SCREENSHOTS, 'mobile-import-progress.png'),
    });
  const cancelImport = (id) =>
    page.evaluate(async (id) => {
      const detail = await readCatalog('/api/v1/ingests/' + id);
      const response = await fetch(`/api/v1/ingests/${id}/cancel`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'Idempotency-Key': crypto.randomUUID() },
        body: JSON.stringify({ expected_revision: detail.import.revision }),
      });
      if (!response.ok) throw Error(await response.text());
    }, id);
  await cancelImport(progressImport);
  assert.equal(
    (await readEntry(page, seed.ids[2])).import_in_progress,
    true,
    'Another unfinished import must retain progress',
  );
  await expect(progressRow.locator('.album-import-status')).toBeVisible();
  await cancelImport(concurrentImport);
  await expect(progressRow.locator('.album-import-status')).toHaveCount(0);
  const completedImport = await beginImport();
  await page.reload();
  await expect(progressRow.locator('.album-import-status')).toBeVisible();
  await page.evaluate(async (id) => {
    const response = await fetch(`/api/v1/imports/${id}/files/0?offset=0`, {
      method: 'PUT',
      headers: { 'Content-Type': 'application/octet-stream' },
      body: new Uint8Array([1, 2, 3, 4]),
    });
    if (!response.ok) throw Error(await response.text());
  }, completedImport);
  // The finished import leaves only a file with nothing to play, so the album
  // has no playback to check: the row drops its progress without a reload.
  // What Review now lists for it (an unreadable disc image) shows as the
  // row's one mark.
  await expect(progressRow.locator('.album-import-status')).toHaveCount(0, { timeout: 30000 });
  const finished = await readEntry(page, seed.ids[2]);
  assert.equal(finished.import_in_progress, false);
  assert.equal(finished.album_playback, null);
  await expect(progressEntry.getByRole('button', { name: /^Needs you: / })).toHaveCount(1);
  assert.deepEqual(errors, []);
  console.log(
    `FX-01 browser journey passed (${await browser.version()}): pagination/history/edit, nested work return and intentional browser Back/Forward, sorting/filtering, responsive keyboard navigation, delayed evidence, read recovery and live import progress.`,
  );
} catch (error) {
  if (page) {
    console.error(
      await page
        .locator('body')
        .ariaSnapshot({ timeout: 2000 })
        .catch(() => '[browser diagnostic unavailable]'),
    );
    await page
      .screenshot({ path: '/tmp/fx01-browser-failure.png', fullPage: true, timeout: 2000 })
      .catch(() => {});
  }
  throw error;
} finally {
  if (browser) await browser.close();
  await stopProcess(server);
  await rm(scratch, { recursive: true, force: true });
}
