// Offline provider fixtures; real audio, application jobs, storage and browser UI.
import { chromium, expect } from './support/browser.mjs';
import { spawn, spawnSync, stopProcess } from './support/runtime.mjs';
import { createServer } from 'node:http';
import { mkdtemp, mkdir, writeFile, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import assert from 'node:assert/strict';
import { randomBytes, createHash, X509Certificate } from 'node:crypto';
import { fixturePorts } from './support/runtime.mjs';
const ports = await fixturePorts(3);
import { showAlbumFiles } from './support/check-step.mjs';
async function includeAllAlbumFiles(imports) {
  await showAlbumFiles(imports);
  await imports.getByLabel('Use folder for album playback: All files', { exact: true }).check();
}
// The cover-from-another-release field sits behind a disclosure on the Identity tab.
async function otherReleaseCover() {
  const disclosure = page.locator('details.identity-other-release');
  if (!(await disclosure.evaluate((element) => element.open)))
    await disclosure.locator('summary').click();
  return page.getByLabel('MusicBrainz release ID', { exact: true });
}
const root = path.resolve(import.meta.dirname, '../..');
const scratch = await mkdtemp(path.join(tmpdir(), 'collector-digital-matching-'));
const origin = `https://localhost:${ports[2]}`;
const password = randomBytes(24).toString('hex');
const release = '00000000-0000-4000-8000-000000000090';
const id = (n) => `00000000-0000-4000-8000-${String(n).padStart(12, '0')}`;
const partial = true;
const fingerprints = new Map();
const requests = [];
const png = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=',
  'base64',
);
// AcoustID lookups run one at a time, and each track's lookup starts when its
// fingerprint is ready, so either track can go first. The second one is held.
let releaseRecognition;
const recognitionGate = new Promise((resolve) => (releaseRecognition = resolve));
const lookupOrder = [];
let releaseArtwork;
let artworkStarted = false;
const artworkGate = new Promise((resolve) => (releaseArtwork = resolve));
const provider = createServer(async (req, res) => {
  try {
    let body = '';
    for await (const b of req) body += b;
    requests.push(`${req.method} ${req.url} ${body}`);
    const url = new URL(req.url, 'http://fixture');
    let result;
    if (url.pathname === '/v2/lookup') {
      const form = new URLSearchParams(body);
      assert.equal(form.get('client'), 'fixture-key');
      const fp = form.get('fingerprint');
      const known = {
        '67aa4ec8404218920890087a3b40dd3dc7d878c9665614801bc77f2ef87d48df': 1,
        ea75c59f8406db544ce308fdb1d25089af8352429ad5b6c483d1d9325c2172e8: 2,
      };
      const recording = known[createHash('sha256').update(fp).digest('hex')];
      assert.ok(recording, 'unknown fingerprint');
      fingerprints.set(fp, recording);
      if (!lookupOrder.includes(recording)) lookupOrder.push(recording);
      if (recording === lookupOrder[1]) await recognitionGate;
      result = {
        status: 'ok',
        results:
          partial && fingerprints.get(fp) === 2
            ? []
            : [
                {
                  score: 0.99,
                  recordings: [
                    { id: id(fingerprints.get(fp)) },
                    ...(recording === 1 ? [{ id: id(31) }, { id: id(32) }] : []),
                  ],
                },
              ],
      };
    } else if (url.pathname === '/v2/submit') {
      assert.equal(req.method, 'POST');
      const form = new URLSearchParams(body);
      assert.deepEqual([...form.keys()].sort(), [
        'client',
        'duration.0',
        'fingerprint.0',
        'format',
        'mbid.0',
        'user',
      ]);
      assert.equal(form.get('client'), 'fixture-key');
      assert.equal(form.get('user'), 'fixture-user-key');
      assert.equal(
        form.get('mbid.0'),
        id(2),
        'submit the reviewed recording ID, not the release or another track',
      );
      assert.equal(form.get('duration.0'), '12');
      assert.equal(
        createHash('sha256').update(form.get('fingerprint.0')).digest('hex'),
        'ea75c59f8406db544ce308fdb1d25089af8352429ad5b6c483d1d9325c2172e8',
      );
      result = { status: 'ok', submissions: [{ index: '0', id: 4321, status: 'pending' }] };
    } else if (url.pathname.startsWith('/ws/2/release')) {
      if (url.searchParams.has('recording'))
        result = {
          'release-count': 1,
          'release-offset': 0,
          releases: [{ id: release, title: 'Matched album' }],
        };
      else
        result = {
          id: release,
          title: 'Matched album',
          disambiguation: 'Steam',
          date: '2020-09-15',
          country: 'XW',
          'artist-credit': [
            { name: 'Matched artist', artist: { id: id(99), name: 'Matched artist' } },
          ],
          media: [
            {
              id: id(98),
              position: 1,
              format: 'Digital Media',
              'track-count': 2,
              tracks: [
                {
                  id: id(97),
                  position: 1,
                  number: '1',
                  title: 'Matched first',
                  length: 12000,
                  recording: { id: id(1), title: 'Matched first', length: 12000 },
                },
                {
                  id: id(96),
                  position: 2,
                  number: '2',
                  title: 'Matched second',
                  length: 12000,
                  recording: { id: id(2), title: 'Matched second', length: 12000 },
                },
              ],
            },
          ],
        };
    } else if (url.pathname === `/release/${id(93)}`)
      result = { release: `https://musicbrainz.org/release/${id(93)}`, images: [] };
    else if ([`/release/${release}`, `/release/${id(92)}`].includes(url.pathname)) {
      const artRelease = url.pathname.split('/').pop();
      if (artRelease === id(92)) {
        artworkStarted = true;
        await artworkGate;
      }
      result = {
        release: `https://musicbrainz.org/release/${artRelease}`,
        images: [
          {
            id: 1,
            front: true,
            back: false,
            approved: true,
            types: ['Front'],
            comment: 'Generated fixture',
            image: `https://coverartarchive.org/release/${artRelease}/1`,
          },
        ],
      };
    } else {
      res.writeHead(200, { 'Content-Type': 'image/png', 'Content-Length': png.length });
      res.end(req.method === 'HEAD' ? undefined : png);
      return;
    }
    const bytes = Buffer.from(JSON.stringify(result));
    res.writeHead(200, { 'Content-Type': 'application/json', 'Content-Length': bytes.length });
    res.end(bytes);
  } catch (e) {
    res.writeHead(500);
    res.end(String(e));
  }
});
await new Promise((r) => provider.listen(0, '127.0.0.1', r));
const providerOrigin = `http://127.0.0.1:${provider.address().port}`;
const wav = path.join(scratch, '01.wav');
const decoded = spawnSync(
  process.env.COLLECTOR_TEST_FLAC && process.env.COLLECTOR_TEST_FLAC !== '1'
    ? process.env.COLLECTOR_TEST_FLAC
    : 'flac',
  [
    '--decode',
    '--stdout',
    '--silent',
    path.join(root, 'crates/collector-store/tests/fixtures/digital-matching/01.flac'),
  ],
  { maxBuffer: 8 * 1024 * 1024 },
);
assert.equal(decoded.status, 0, 'Matching WAV fixture requires the independent FLAC decoder');
await writeFile(wav, decoded.stdout);
const config = path.join(scratch, 'collector.toml');
await writeFile(
  config,
  `archive = "${scratch}/archive"\nstate = "${scratch}/state"\npublic_bind = "127.0.0.1:${ports[0]}"\nprivate_bind = "127.0.0.1:${ports[1]}"\nlan_bind = "127.0.0.1:${ports[2]}"\nlocal_playback_bind = "127.0.0.1:0"\nauthentication_origin = "${origin}"\nallowed_origins = ["${origin}"]\ntls_names = ["localhost", "127.0.0.1"]\nendpoints = ["${origin}"]\n[exposure]\npublic_curation = true\npublic_administration = true\n[providers]\nmusicbrainz_user_agent = "MatchingTests/1 (test@example.invalid)"\nacoustid_api_key = "fixture-key"\n`,
);
const binary =
  process.env.COLLECTOR_SERVER_BINARY || path.join(root, 'target/debug/collector-server');
const setup = spawnSync(binary, ['--config', config, 'setup', '--username', 'owner'], {
  input: password,
  encoding: 'utf8',
});
assert.equal(setup.status, 0, setup.stderr);
let logs = '';
const server = spawn(binary, ['--config', config, 'serve'], {
  env: {
    ...process.env,
    JUNK_COLLECTOR_TEST_MUSICBRAINZ_ORIGIN: providerOrigin,
    JUNK_COLLECTOR_TEST_ACOUSTID_ORIGIN: providerOrigin,
    JUNK_COLLECTOR_TEST_COVER_ART_ORIGIN: providerOrigin,
  },
  stdio: ['ignore', 'pipe', 'pipe'],
});
server.stdout.on('data', (b) => (logs += b));
server.stderr.on('data', (b) => (logs += b));
let browser, page, releaseDiscoveryResponse;
async function matchingJobs(item) {
  return page.evaluate(
    async (id) =>
      readCatalog(`/api/v1/items/${id}/digital-album-matches`, { busyAsNull: true }).then(
        (value) => (value === null ? null : value.jobs),
      ),
    item,
  );
}

async function metadataReview(item) {
  let review;
  await expect
    .poll(
      async () => {
        review = await page.evaluate(
          async (id) => readCatalog(`/api/v1/items/${id}/metadata`, { busyAsNull: true }),
          item,
        );
        return review !== null;
      },
      { timeout: 15000 },
    )
    .toBe(true);
  return review;
}

try {
  for (let i = 0; i < 300; i++) {
    try {
      if ((await fetch(`http://127.0.0.1:${ports[0]}/healthz`)).ok) break;
    } catch {}
    if (server.exitCode !== null) throw Error(logs);
    await new Promise((r) => setTimeout(r, 100));
  }
  const spki = createHash('sha256')
    .update(
      new X509Certificate(
        await readFile(path.join(scratch, 'state/tls/cert.pem')),
      ).publicKey.export({ type: 'spki', format: 'der' }),
    )
    .digest('base64');
  browser = await chromium.launch({
    mode: process.env.COLLECTOR_TEST_BROWSER || 'chrome',
    headless: true,
    args: [`--ignore-certificate-errors-spki-list=${spki}`],
  });
  const context = await browser.newContext({
    ignoreHTTPSErrors: true,
    viewport: { width: 1440, height: 1000 },
  });
  context.setDefaultTimeout(30000);
  page = await context.newPage();
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  await page.goto(origin);
  await page.getByLabel('Username', { exact: true }).fill('owner');
  await page.getByLabel('Password', { exact: true }).fill(password);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await page.getByRole('button', { name: 'Create collection', exact: true }).click();
  const admin = page.locator('.settings-content');
  await admin.getByLabel('Collection name').fill('Matching shelf');
  await admin.getByRole('combobox', { name: /Collection type/ }).selectOption('org.junk.music');
  await admin.getByRole('button', { name: 'Create collection', exact: true }).click();
  await expect
    .poll(() =>
      page.evaluate(async () =>
        (await readCatalog('/api/v1/collection-search?limit=50', { busyAsNull: true }))?.items.some(
          (c) => c.name === 'Matching shelf',
        ),
      ),
    )
    .toBe(true);
  await expect(admin.getByRole('alert')).toHaveCount(0);
  await page.getByRole('button', { name: 'Library', exact: true }).click();
  const collection = await page.evaluate(async () => {
    const result = await readCatalog('/api/v1/collection-search?limit=50');
    return result.items.find((c) => c.name === 'Matching shelf').id;
  });
  await page.goto(`${origin}/imports?collection=${collection}`);
  const imports = page.getByRole('region', { name: 'Add', exact: true });
  await imports
    .getByLabel('Choose files', { exact: true })
    .setInputFiles([
      wav,
      path.join(root, 'crates/collector-store/tests/fixtures/digital-matching/02.mp3'),
    ]);
  await expect(imports.getByRole('button', { name: 'Start import', exact: true })).toBeVisible();
  await includeAllAlbumFiles(imports);
  await imports.getByRole('button', { name: 'Add purchase details to all', exact: true }).click();
  await imports.getByLabel('Store', { exact: true }).fill('Private matching store');
  await imports.getByLabel('Order reference').fill('PRIVATE-MATCHING-ORDER');
  await imports.getByRole('button', { name: 'Start import', exact: true }).click();
  await page.waitForURL((url) => url.searchParams.has('item'));
  const intake = new URL(page.url()).searchParams.get('item');
  let item;
  await expect
    .poll(
      async () => {
        const members = await page.evaluate(
          async (id) =>
            (await readCatalog(`/api/v1/intakes/${id}/members?limit=32`, { busyAsNull: true }))
              ?.items ?? [],
          intake,
        );
        item = members[0]?.import?.target_item_id;
        return members[0]?.import?.outcome;
      },
      { timeout: 45000 },
    )
    .toBe('succeeded');
  await page.route(
    '**/api/v1/items/' + item,
    (route) =>
      route.fulfill({
        status: 503,
        json: { error: { code: 'catalog_busy', message: 'Metadata changed during read' } },
      }),
    { times: 1 },
  );
  await page.route(
    '**/api/v1/library-care/metadata?*',
    (route) =>
      route.fulfill({
        status: 409,
        json: { error: { code: 'revision_conflict', message: 'Catalog changed' } },
      }),
    { times: 1 },
  );
  await page.goto(`${origin}/entry/${item}/identity?collection=${collection}`);
  const matching = page.getByRole('region', { name: 'Digital album matching' });
  await expect(
    matching.getByRole('button', { name: 'Find matching albums', exact: true }),
  ).toBeEnabled(); // Hold an accepted response while inventory refresh supersedes its request scope.
  let acceptPost, releasePost;
  let refreshed = false;
  const accepted = new Promise((resolve) => (acceptPost = resolve));
  const postGate = new Promise((resolve) => {
    releasePost = resolve;
    releaseDiscoveryResponse = resolve;
  });
  const matchUrl = `**/api/v1/items/${item}/digital-album-matches`;
  await page.route(matchUrl, async (route) => {
    if (route.request().method() !== 'POST') {
      await route.continue();
      return;
    }
    const response = await route.fetch();
    acceptPost();
    await postGate;
    await route.fulfill({ response }).catch(() => {});
  });
  await matching.evaluate((region) => {
    window.matchingAlerts = [];
    new MutationObserver(() => {
      for (const alert of region.querySelectorAll('[role=alert]'))
        window.matchingAlerts.push(alert.textContent);
    }).observe(region, { subtree: true, childList: true, characterData: true });
  });
  await matching.getByRole('button', { name: 'Find matching albums', exact: true }).click();
  await accepted;
  let pendingDiscovery;
  await expect
    .poll(
      async () => {
        const jobs = await matchingJobs(item);
        pendingDiscovery = jobs?.[0];
        return pendingDiscovery?.progress?.lookups;
      },
      { timeout: 60000 },
    )
    .toBe(1);
  // The held lookup is the remaining recognition; wait until it reaches the stand-in.
  await expect.poll(() => lookupOrder.length).toBe(2);
  // Only recording 1 is recognized (the fixture returns nothing for 2), so it
  // alone finds a release, without expanding its alternatives yet.
  if (lookupOrder[0] === 1) {
    await expect
      .poll(async () => {
        pendingDiscovery = (await matchingJobs(item))?.[0];
        return pendingDiscovery?.progress?.releases;
      })
      .toBe(1);
    assert.equal(pendingDiscovery.progress.lookups, 1, 'remaining recognition must still be gated');
    assert.equal(
      pendingDiscovery.progress.recordings_total,
      1,
      'do not expand first-track alternatives before assessing the seed',
    );
  } else
    assert.equal(
      pendingDiscovery.progress.releases,
      0,
      'an unrecognized track must not find a release',
    );
  releaseRecognition();
  const itemUrl = `**/api/v1/items/${item}`;
  // The page may cancel a superseded read while it is held here.
  await page.route(itemUrl, async (route) => {
    const response = await route.fetch().catch(() => null);
    if (!response) return;
    const data = await response.json();
    data.revision += 1;
    refreshed = true;
    await route.fulfill({ json: data }).catch(() => {});
  });
  await page.getByRole('button', { name: 'Reload', exact: true }).click();
  await expect.poll(() => refreshed, { timeout: 15000 }).toBe(true);
  await expect(
    matching.getByRole('button', { name: 'Use this album and track mapping' }),
  ).toBeVisible({ timeout: 90000 });
  await expect(
    matching.getByRole('button', { name: 'Use this album and track mapping' }),
  ).toBeDisabled();
  await page.setViewportSize({ width: 390, height: 844 });
  assert.equal(
    await page.evaluate(() => document.documentElement.scrollWidth > innerWidth),
    false,
    'stale matching notice overflows mobile',
  );
  await page.setViewportSize({ width: 1440, height: 1000 });
  assert.deepEqual(
    await page.evaluate(() => window.matchingAlerts),
    [],
    'obsolete discovery request surfaced an error after refresh',
  );
  releasePost();
  await page.unroute(matchUrl);
  await page.unroute(itemUrl);

  // Reopening recovers the server-owned workflow without a second submission.
  const lostReceipt = `collector.digital-match.${await page.evaluate(async () => (await readCatalog('/api/v1/me')).user_id)}.${item}`;
  await expect
    .poll(() => page.evaluate((key) => localStorage.getItem(key), lostReceipt))
    .toBeNull();
  await page.goto(`${origin}/`);
  await page.goto(`${origin}/entry/${item}/identity?collection=${collection}`);
  await expect(matching.getByRole('button', { name: 'Edit track mapping' })).toBeEnabled({
    timeout: 90000,
  });
  await expect(
    matching.getByRole('button', { name: 'Use this album and track mapping' }),
  ).toBeDisabled();
  await expect
    .poll(
      async () => {
        const jobs = (await matchingJobs(item))?.filter((job) => job.result) || [];
        return (
          jobs.length > 0 &&
          jobs.every(
            (job) =>
              job.result.matches[0]?.mappings.length === 1 &&
              job.result.matches[0]?.local_tracks === 2,
          )
        );
      },
      { timeout: 15000 },
    )
    .toBe(true);
  await expect(matching.getByRole('img', { name: 'Cover of Matched album' })).toBeVisible();
  await expect(matching.locator('.digital-match-edition-badge')).toHaveText([
    'Digital-only',
    'Steam',
  ]);
  await expect(matching.locator('.digital-match-region')).toBeVisible();
  assert.equal(
    (await matchingJobs(item)).find((job) => job.result)?.result.matches[0].release.country,
    'XW',
  );
  // Full local coverage cannot hide an incomplete release or an extra declared track.
  const countRoute = `**/api/v1/items/${item}/digital-album-matches**`;
  let countFixture = true;
  await page.route(countRoute, async (route) => {
    if (route.request().method() !== 'GET') {
      await route.continue();
      return;
    }
    const response = await route.fetch({ url: route.request().url().split('?')[0] });
    const data = await response.json();
    for (const work of data.jobs) {
      if (!work.result) continue;
      work.result_revision = countFixture ? 'count-diagnostic' : 'large-mapping-render';
      const candidate = work.result.matches[0];
      if (countFixture) {
        candidate.release_tracks = 3;
        candidate.complete_tracklist = false;
        candidate.release.media[0].track_count = 3;
      } else {
        const source = work.result.tracks[0];
        work.result.tracks = Array.from({ length: 28 }, (_, i) => ({
          ...source,
          file: id(200 + i),
          name: `${String(i + 1).padStart(2, '0')} A longer soundtrack title for mapping review.flac`,
        }));
        candidate.local_tracks = 28;
        candidate.release_tracks = 28;
        candidate.complete_tracklist = true;
        candidate.ambiguous_mapping = false;
        candidate.duration_conflicts = 0;
        candidate.unmatched = [];
        candidate.mappings = work.result.tracks.map((file, i) => ({
          key: `${file.source}:${file.file}`,
          medium: 1,
          position: i + 1,
          recording_id: id(i + 1),
          score: i === 27 ? 0.96 : 1,
          duration_delta_ms: 800,
        }));
        candidate.release.media = [
          {
            position: 1,
            format: 'Digital Media',
            track_count: 28,
            tracks: work.result.tracks.map((_, i) => ({
              position: i + 1,
              title: `A longer soundtrack title ${i + 1}`,
              duration_ms: 12000,
              recording_id: id(i + 1),
            })),
          },
        ];
      }
    }
    await route.fulfill({ json: data });
  });
  await page.reload();
  await expect(matching.locator('.digital-track-counts li')).toHaveCount(1);
  await expect(
    matching.getByRole('button', { name: 'Use this album and track mapping' }),
  ).toBeDisabled();
  matching.locator('details:has(table) > summary').click();
  await expect(matching.getByRole('table')).toBeVisible();
  await page.setViewportSize({ width: 390, height: 844 });
  await matching.scrollIntoViewIfNeeded();
  assert.equal(
    await page.evaluate(() => document.documentElement.scrollWidth > innerWidth),
    false,
    'mapping diagnostics overflow mobile',
  );

  await page.setViewportSize({ width: 1440, height: 1000 });
  // Explicit presentation fixture: a complete 28-for-28 layout is actionable and readable.
  countFixture = false;
  await page.reload();
  await expect(
    matching.getByRole('button', { name: 'Use this album and track mapping' }),
  ).toBeEnabled();
  matching.locator('details:has(table) > summary').click();
  const largeTable = matching.getByRole('table');
  await expect(largeTable.getByRole('row')).toHaveCount(29);
  assert.equal(
    await largeTable.evaluate((table) => table.scrollWidth > table.parentElement.clientWidth),
    false,
    'desktop mapping columns require sideways scrolling',
  );
  await largeTable.evaluate((table) => table.scrollIntoView({ block: 'start' }));
  await page.setViewportSize({ width: 390, height: 844 });
  await largeTable.evaluate((table) => table.scrollIntoView({ block: 'start' }));
  assert.equal(
    await page.evaluate(() => document.documentElement.scrollWidth > innerWidth),
    false,
    '28-track mapping overflows mobile',
  );
  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.unroute(countRoute);
  await page.reload();
  await expect(matching.getByRole('button', { name: 'Edit track mapping' })).toBeEnabled({
    timeout: 60000,
  });
  // A release card can open its artwork without adopting its album or tracks.
  const beforeListing = await metadataReview(item);
  await matching.getByRole('button', { name: 'Choose the cover only', exact: true }).click();
  await expect(
    page.locator('.artwork-options').getByRole('button', { name: 'Front cover', exact: false }),
  ).toBeEnabled({ timeout: 60000 });
  const afterListing = await metadataReview(item);
  assert.deepEqual(afterListing.authority, beforeListing.authority);
  matching.locator('details:has(table) > summary').click();
  await expect(matching.getByRole('row').filter({ hasText: '01.wav' })).toContainText(
    'Matched first',
  );
  const before = await page.evaluate(async (id) => await readCatalog(`/api/v1/items/${id}`), item);
  assert.notEqual(before.title, 'Matched album');
  assert.equal(fingerprints.size, 2);
  assert.ok(
    requests.every(
      (r) => !r.includes('PRIVATE-MATCHING-ORDER') && !r.includes('Private matching store'),
    ),
  );
  await page.setViewportSize({ width: 390, height: 844 });
  await matching.scrollIntoViewIfNeeded();
  assert.equal(
    await page.evaluate(() => document.documentElement.scrollWidth > innerWidth),
    false,
    'matching results overflow mobile',
  );
  await matching.getByRole('button', { name: 'Edit track mapping' }).click();
  const editor = matching.getByRole('group', { name: 'Map every file to a release track' });
  await expect(editor.getByRole('combobox')).toHaveCount(2);
  await expect(editor.getByRole('combobox', { name: 'Release track for 01.wav' })).toHaveValue(
    '1:1',
  );
  await expect(editor.getByRole('combobox', { name: 'Release track for 02.mp3' })).toHaveValue(
    '1:2',
  );
  await expect(editor.locator('.digital-review-tentative')).toBeVisible();
  await expect(
    matching.getByRole('button', { name: 'Use this album and track mapping' }),
  ).toBeDisabled();
  await editor.getByRole('checkbox').check();
  // Duplicate assignments invalidate confirmation; correcting them requires fresh review.
  await editor.getByRole('combobox').nth(1).selectOption('1:1');
  await expect(editor.getByRole('checkbox')).not.toBeChecked();
  await expect(editor.getByRole('checkbox')).toBeDisabled();
  await expect(
    matching.getByRole('button', { name: 'Use this album and track mapping' }),
  ).toBeDisabled();
  await editor.getByRole('combobox').nth(1).selectOption('1:2');
  await editor
    .locator('details')
    .filter({ has: page.getByLabel('AcoustID user API key') })
    .locator('summary')
    .click();
  await editor.getByLabel('AcoustID user API key').fill('fixture-user-key');
  const contribute = editor.getByRole('button', { name: 'Submit 1 fingerprint to AcoustID' });
  await expect(contribute).toBeDisabled();
  await editor.getByRole('checkbox').check();
  const contributionRequest = page.waitForRequest(
    (r) => r.method() === 'POST' && r.url().endsWith('/acoustid-submissions'),
  );
  await contribute.click();
  const firstContribution = await contributionRequest;
  await expect(editor.getByRole('status').filter({ hasText: '4321' })).toBeVisible();
  const sentBody = firstContribution.postDataJSON();
  const sentKey = firstContribution.headers()['idempotency-key'];
  const replay = await page.evaluate(
    async ({ item, sentBody, sentKey }) => {
      const response = await fetch(`/api/v1/items/${item}/acoustid-submissions`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'Idempotency-Key': sentKey },
        body: JSON.stringify(sentBody),
      });
      return { status: response.status, result: await response.json() };
    },
    { item, sentBody, sentKey },
  );
  assert.deepEqual(replay, { status: 200, result: { status: 'accepted', submission_ids: [4321] } });
  assert.equal(
    requests.filter((r) => r.startsWith('POST /v2/submit ')).length,
    1,
    'a contribution retry must not send another provider request',
  );
  assert.deepEqual(
    (await metadataReview(item)).authority,
    beforeListing.authority,
    'contributing fingerprints must not apply album metadata',
  );
  await expect(
    matching.getByRole('button', { name: 'Use this album and track mapping' }),
  ).toBeEnabled();
  assert.equal(
    await page.evaluate(() => document.documentElement.scrollWidth > innerWidth),
    false,
    'manual mapping overflows mobile',
  );

  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.setViewportSize({ width: 390, height: 844 });
  const submission = page.waitForRequest(
    (r) => r.method() === 'POST' && r.url().endsWith(`/items/${item}/metadata/resolutions`),
  );
  const adoptionResponse = page.waitForResponse(
    (r) =>
      r.request().method() === 'POST' && r.url().endsWith(`/items/${item}/metadata/resolutions`),
  );
  await matching.getByRole('button', { name: 'Use this album and track mapping' }).click();
  const adoptionJob = (await (await adoptionResponse).json()).job_id;
  const submitted = (await submission).postDataJSON();
  assert.equal(submitted.lookup.assignments.length, 2);

  await expect
    .poll(
      async () =>
        page.evaluate(
          async (id) => (await readCatalog(`/api/v1/items/${id}`, { busyAsNull: true }))?.title,
          item,
        ),
      { timeout: 60000 },
    )
    .toBe('Matched album');
  const staleContribution = await page.evaluate(
    async ({ item, sentBody }) =>
      (
        await fetch(`/api/v1/items/${item}/acoustid-submissions`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', 'Idempotency-Key': crypto.randomUUID() },
          body: JSON.stringify(sentBody),
        })
      ).status,
    { item, sentBody },
  );
  assert.equal(
    staleContribution,
    409,
    'a mapping from before an item edit must not admit another contribution',
  );
  assert.equal(requests.filter((r) => r.startsWith('POST /v2/submit ')).length, 1);
  // A visible preview must become saved, effective artwork in the same adoption workflow.
  await expect
    .poll(async () => (await metadataReview(item)).display.artwork, { timeout: 60000 })
    .not.toBeNull();
  const adopted = await metadataReview(item);
  assert.equal(adopted.authority.selected_candidate.provider_record_id, release);
  assert.equal(adopted.authority.artwork_choice, null, 'provider artwork must remain automatic');
  assert.equal(adopted.review_reasons.includes('missing_artwork'), false);
  const coverResponse = await page.request.get(
    `${origin}/api/v1/collections/${collection}/assets/${adopted.display.artwork}/thumbnail`,
  );
  assert.equal(coverResponse.status(), 200);
  // The artwork publication can be visible before the durable outcome commits.
  await expect
    .poll(
      () =>
        page.evaluate(
          async ({ item, job }) => {
            const body = await readCatalog(`/api/v1/items/${item}/metadata/resolutions`, {
              busyAsNull: true,
            });
            if (body === null) return null;
            const result = body.find((value) => value.job.id === job)?.result;
            return result ? [result.outcome, result.artwork_error] : null;
          },
          { item, job: adoptionJob },
        ),
      { timeout: 15000 },
    )
    .toEqual(['candidates', null]);
  await expect(
    matching.getByRole('button', { name: 'Use this album and track mapping' }),
  ).toBeDisabled({ timeout: 15000 });
  // The lookup card closes once the panel has reloaded the adopted review.
  await expect(page.locator('.metadata-job')).toHaveCount(0, { timeout: 15000 });
  // Source-only edits preserve selected release, track mappings and automatic artwork.
  const sourceEditor = page.getByRole('region', { name: 'Digital source', exact: true });
  const overridesBefore = adopted.authority.domain_overrides.payload;
  await sourceEditor.getByLabel('Source', { exact: true }).fill('Steam');
  await sourceEditor.getByRole('button', { name: 'Save source', exact: true }).click();
  await expect(sourceEditor.getByText('Steam', { exact: true })).toBeVisible();
  const sourceAfter = await metadataReview(item);
  assert.deepEqual(sourceAfter.authority.domain_overrides.payload, {
    ...overridesBefore,
    digital_source: 'Steam',
  });
  assert.deepEqual(sourceAfter.display.candidate, adopted.display.candidate);
  assert.equal(sourceAfter.display.artwork, adopted.display.artwork);
  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.setViewportSize({ width: 390, height: 844 });
  await sourceEditor.scrollIntoViewIfNeeded();
  assert.equal(
    await page.evaluate(() => document.documentElement.scrollWidth > innerWidth),
    false,
    'digital source overflows mobile',
  );

  await page.getByRole('button', { name: 'Reload', exact: true }).click();
  await expect(sourceEditor.getByLabel('Source', { exact: true })).toHaveValue('Steam');
  await sourceEditor.getByRole('button', { name: 'Clear source', exact: true }).click();
  await expect(sourceEditor.getByLabel('Source', { exact: true })).toHaveValue('');
  await sourceEditor.getByLabel('Source', { exact: true }).fill('Steam');
  await sourceEditor.getByRole('button', { name: 'Save source', exact: true }).click();
  await expect(sourceEditor.getByText('Steam', { exact: true })).toBeVisible();
  // A different release supplies artwork without being adopted as album metadata.
  await (await otherReleaseCover()).fill(id(92));
  await page.getByRole('button', { name: 'Find covers for that release', exact: true }).click();
  await expect.poll(() => artworkStarted, { timeout: 60000 }).toBe(true);
  const pendingArt = await page.evaluate(
    async (item) =>
      (await readCatalog(`/api/v1/items/${item}/metadata/resolutions`)).find(
        (value) => value.stage === 'artwork_listing',
      ),
    item,
  );
  assert.ok(['queued', 'running'].includes(pendingArt.job.state));
  await page.reload();
  await expect(page.getByRole('region', { name: 'Name, match and cover' })).toBeVisible();
  await expect(page.locator('.artwork-options')).toHaveCount(0);
  releaseArtwork();
  await expect(
    page.locator('.artwork-options').getByRole('button', { name: 'Front cover', exact: false }),
  ).toBeEnabled({ timeout: 60000 });
  const completedArt = await page.evaluate(
    async ({ item, job }) =>
      (await readCatalog(`/api/v1/items/${item}/metadata/resolutions`)).find(
        (value) => value.job.id === job,
      ),
    { item, job: pendingArt.job.id },
  );
  await expect(page.locator('.artwork-options img')).toHaveAttribute(
    'src',
    new RegExp(completedArt.result.artwork_options[0].snapshot_id),
  );
  await page
    .locator('.artwork-options')
    .getByRole('button', { name: 'Front cover', exact: false })
    .click();
  await expect
    .poll(async () => (await metadataReview(item)).authority.artwork_choice, { timeout: 60000 })
    .not.toBeNull();
  const artOnly = await metadataReview(item);
  assert.deepEqual(artOnly.authority.selected_candidate, sourceAfter.authority.selected_candidate);
  assert.deepEqual(artOnly.authority.domain_overrides, sourceAfter.authority.domain_overrides);
  assert.equal(artOnly.display.title.value, sourceAfter.display.title.value);
  const artItem = await page.evaluate(
    async (item) => await readCatalog(`/api/v1/items/${item}`),
    item,
  );
  assert.ok(
    artItem.assets
      .find((asset) => asset.id === artOnly.authority.artwork_choice)
      .alt_text.includes(id(92)),
  );
  await (await otherReleaseCover()).fill(id(93));
  await page.getByRole('button', { name: 'Find covers for that release', exact: true }).click();
  await expect
    .poll(
      () =>
        page.evaluate(
          async ({ item, previous }) => {
            const response = await fetch(`/api/v1/items/${item}/metadata/resolutions`);
            if (!response.ok) return null;
            const job = (await response.json()).find(
              (value) => value.stage === 'artwork_listing' && value.job.id !== previous,
            );
            return job ? [job.job.state, job.result?.artwork_options.length] : null;
          },
          { item, previous: pendingArt.job.id },
        ),
      { timeout: 60000 },
    )
    .toEqual(['completed', 0]);
  await expect(page.locator('.artwork-options')).toHaveCount(0);
  const reopenedArtHistory = page.waitForResponse(
    (response) =>
      response.ok() &&
      response.request().method() === 'GET' &&
      new URL(response.url()).pathname === `/api/v1/items/${item}/metadata/resolutions`,
  );
  await page.reload();
  await (await reopenedArtHistory).finished();
  await expect(sourceEditor.getByLabel('Source', { exact: true })).toHaveValue('Steam');
  await expect(await otherReleaseCover()).toBeEnabled();

  await expect(page.locator('.artwork-options')).toHaveCount(0);
  await expect(
    matching.getByRole('button', { name: 'Choose the cover only', exact: true }),
  ).toBeEnabled();
  // A fresh search after acknowledgement admits exactly one new Job.
  await matching.getByRole('button', { name: 'Find matching albums', exact: true }).click();
  await expect
    .poll(async () => matchingJobs(item).then((jobs) => jobs?.length), { timeout: 15000 })
    .toBe(2);
  await expect(matching.getByRole('button', { name: 'Edit track mapping' })).toBeEnabled({
    timeout: 60000,
  });
  await expect
    .poll(
      async () => {
        const jobs = (await matchingJobs(item))?.filter((job) => job.result) || [];
        return (
          jobs.length > 0 &&
          jobs.every(
            (job) =>
              job.result.matches[0]?.mappings.length === 1 &&
              job.result.matches[0]?.local_tracks === 2,
          )
        );
      },
      { timeout: 15000 },
    )
    .toBe(true);
  await expect(sourceEditor.getByLabel('Source', { exact: true })).toHaveValue('Steam');
  await matching.getByRole('button', { name: 'Edit track mapping' }).click();
  await editor.getByRole('button', { name: 'Assign in file order' }).click();
  await editor.getByRole('checkbox').check();
  const nextAdoptionResponse = page.waitForResponse(
    (r) =>
      r.request().method() === 'POST' && r.url().endsWith(`/items/${item}/metadata/resolutions`),
  );
  await matching.getByRole('button', { name: 'Use this album and track mapping' }).click();
  const nextAdoptionJob = (await (await nextAdoptionResponse).json()).job_id;
  await expect
    .poll(
      async () =>
        page.evaluate(
          async (id) => (await readCatalog(`/api/v1/jobs/${id}`, { busyAsNull: true }))?.state,
          nextAdoptionJob,
        ),
      { timeout: 60000 },
    )
    .toBe('completed');
  await page.getByRole('button', { name: 'Reload', exact: true }).click();
  await expect(sourceEditor.getByLabel('Source', { exact: true })).toHaveValue('Steam');
  const refreshedChoices = await metadataReview(item);
  assert.equal(
    refreshedChoices.authority.artwork_choice,
    artOnly.authority.artwork_choice,
    'release adoption must retain the manually chosen alternate cover',
  );
  assert.equal(await page.evaluate((key) => localStorage.getItem(key), lostReceipt), null);
  await page.goto(`${origin}/entry/${item}?collection=${collection}`);
  const albumTracks = page.getByRole('region', { name: 'Album tracks' });
  await expect(
    albumTracks.locator('.music-track[data-track-position="1"] .track-title strong'),
  ).toHaveAttribute('title', 'Matched first');
  await expect(
    albumTracks.locator('.music-track[data-track-position="2"] .track-title strong'),
  ).toHaveAttribute('title', 'Matched second');
  // Admit three albums through their real panels while the first POST is still unconfirmed.
  const newItems = [];
  for (let n = 0; n < 2; n++) {
    await page.goto(`${origin}/imports?collection=${collection}`);
    const intakeForm = page.getByRole('region', { name: 'Add', exact: true });
    await intakeForm
      .getByLabel('Choose files', { exact: true })
      .setInputFiles([
        wav,
        path.join(root, 'crates/collector-store/tests/fixtures/digital-matching/02.mp3'),
      ]);
    await expect(
      intakeForm.getByRole('button', { name: 'Start import', exact: true }),
    ).toBeVisible();
    await includeAllAlbumFiles(intakeForm);
    await intakeForm.getByRole('button', { name: 'Start import', exact: true }).click();
    await page.waitForURL((url) => url.searchParams.has('item'));
    const intakeId = new URL(page.url()).searchParams.get('item');
    let nextItem;
    await expect
      .poll(
        async () => {
          const members = await page.evaluate(
            async (id) =>
              (await readCatalog(`/api/v1/intakes/${id}/members?limit=32`, { busyAsNull: true }))
                ?.items ?? [],
            intakeId,
          );
          nextItem = members[0]?.import?.target_item_id;
          return members[0]?.import?.outcome;
        },
        { timeout: 45000 },
      )
      .toBe('succeeded');
    newItems.push(nextItem);
  }
  assert.equal(new Set([item, ...newItems]).size, 3);
  const queuedMatches = new Map();
  const queueTimes = [];
  page.on('requestfinished', (request) => {
    if (new URL(request.url()).pathname === '/api/v1/library-care/metadata')
      queueTimes.push(request.timing().responseEnd);
  });
  // Album matching is on the entry page's Identity tab. The other albums
  // are opened from their Review rows while this one's request is held,
  // moving within the page (no reload).
  const openFromReview = async (id) => {
    const places = page
      .getByRole('navigation', { name: 'Places' })
      .getByRole('button', { name: 'Review', exact: true });
    if (!(await places.isVisible()))
      await page.getByRole('button', { name: 'Menu', exact: true }).click();
    await places.click();
    const nice = page
      .getByRole('region', { name: 'Review', exact: true })
      .getByRole('switch', { name: /Also show nice-to-haves/ });
    if (!(await nice.isChecked())) await nice.check();
    await page
      .locator(`[data-item-id="${id}"]`)
      .locator('..')
      .getByRole('button', { name: /^Open the entry page/ })
      .click();
    await page.waitForURL((url) => url.pathname.startsWith(`/entry/${id}`));
    const identityTab = page
      .locator('nav.entry-tabs')
      .getByRole('button', { name: 'Identity', exact: true });
    if ((await identityTab.getAttribute('aria-current')) !== 'page') await identityTab.click();
  };
  await page.goto(`${origin}/entry/${item}/identity?collection=${collection}`);
  await expect(
    matching.getByRole('button', { name: 'Find matching albums', exact: true }),
  ).toBeEnabled();
  let releaseAdmission, admissionSent;
  const heldAdmission = new Promise((resolve) => (releaseAdmission = resolve));
  const admissionSeen = new Promise((resolve) => (admissionSent = resolve));
  releaseDiscoveryResponse = releaseAdmission;
  await page.route(matchUrl, async (route) => {
    if (route.request().method() !== 'POST') {
      await route.continue();
      return;
    }
    admissionSent();
    await heldAdmission;
    await route.continue();
  });
  await matching.getByRole('button', { name: 'Find matching albums', exact: true }).click();
  await admissionSeen;
  for (const nextItem of newItems) {
    await page.route(
      '**/api/v1/items/' + nextItem,
      (route) =>
        route.fulfill({
          status: 503,
          json: { error: { code: 'catalog_busy', message: 'Metadata changed during read' } },
        }),
      { times: 1 },
    );
    await openFromReview(nextItem);
    await expect(
      matching.getByRole('button', { name: 'Find matching albums', exact: true }),
    ).toBeEnabled();
    const queuedResponse = page.waitForResponse(
      (response) =>
        response.request().method() === 'POST' &&
        response.url().endsWith(`/items/${nextItem}/digital-album-matches`),
    );
    await matching.getByRole('button', { name: 'Find matching albums', exact: true }).click();
    queuedMatches.set(nextItem, (await (await queuedResponse).json()).job_id);
    await expect.poll(async () => matchingJobs(nextItem).then((jobs) => jobs?.length)).toBe(1);
  }
  const admissionAck = page.waitForResponse(
    (response) =>
      response.request().method() === 'POST' &&
      response.url().endsWith(`/items/${item}/digital-album-matches`),
  );
  releaseAdmission();
  queuedMatches.set(item, (await (await admissionAck).json()).job_id);
  await page.unroute(matchUrl);
  for (const [index, nextItem] of [item, ...newItems].entries()) {
    await expect
      .poll(
        async () => {
          const work = (await matchingJobs(nextItem))?.find(
            (value) => value.job.id === queuedMatches.get(nextItem),
          );
          if (work?.job.state === 'failed')
            throw Error(JSON.stringify({ item: nextItem, job: work.job, stale: work.stale }));
          return work?.job.state;
        },
        { timeout: 60000 },
      )
      .toBe('completed');
    await expect
      .poll(async () => matchingJobs(nextItem).then((jobs) => jobs?.length), {
        message: 'each click admits exactly one durable album request',
      })
      .toBe(index === 0 ? 3 : 1);
  }
  const compact = await page.evaluate(
    async (id) =>
      await readCatalog(`/api/v1/library-care/metadata?collection_id=${id}&needs_attention=false`),
    collection,
  );
  assert.ok(compact.items.length >= 3);
  assert.ok(
    compact.items.every((row) => !('captures' in row) && !('assets' in row)),
    'Metadata rows must not hydrate item graphs',
  );
  assert.ok(queueTimes.length);
  console.log(
    `Metadata page requests during multi-album admission: ${queueTimes.map((n) => Math.round(n)).join(', ')} ms`,
  );
  await expect(matching.getByRole('button', { name: 'Edit track mapping' })).toBeEnabled({
    timeout: 15000,
  });
  await expect(matching.getByRole('button', { name: 'Cancel album matching' })).toHaveCount(0);
  await page.setViewportSize({ width: 390, height: 844 });
  assert.equal(
    await page.evaluate(() => document.documentElement.scrollWidth > innerWidth),
    false,
    'multi-album queue status overflows mobile',
  );
  // Corrupt durable receipts stay visible and cannot create a fresh queue command.
  let unexpectedAdmissions = 0;
  const observeAdmission = (request) => {
    if (request.method() === 'POST' && request.url().endsWith('/digital-album-matches'))
      unexpectedAdmissions++;
  };
  page.on('request', observeAdmission);
  for (const damaged of [
    '{invalid',
    JSON.stringify({ key: 12, expected_revision: 0, extended: 'false' }),
  ]) {
    await page.evaluate(
      async ({ item, damaged }) => {
        const actor = await readCatalog('/api/v1/me');
        localStorage.setItem(`collector.digital-match.${actor.user_id}.${item}`, damaged);
      },
      { item: newItems[0], damaged },
    );
    await page.reload();
    const unreadable = page
      .getByRole('alert')
      .filter({ has: page.getByRole('button', { name: 'Discard unreadable receipt' }) });
    await expect(unreadable).toBeVisible();
    await expect(unreadable.getByRole('button', { name: 'Retry match search' })).toBeDisabled();
    assert.equal(
      await page.evaluate(() => document.documentElement.scrollWidth > innerWidth),
      false,
      'unreadable receipt notice overflows mobile',
    );
    await unreadable.getByRole('button', { name: 'Discard unreadable receipt' }).click();
    await expect(unreadable).toHaveCount(0);
  }
  assert.equal(unexpectedAdmissions, 0, 'unreadable receipt triggered an admission');
  page.off('request', observeAdmission);
  assert.deepEqual(errors, []);
  console.log(
    'digital album matching: original WAV PCM and MP3 without configured encoders → provider discovery → reopened review → partial recognition → complete manual mapping → applied all tracks passed',
  );
} catch (error) {
  if (page)
    await page
      .screenshot({ path: '/tmp/collector-digital-matching-failure.png', fullPage: true })
      .catch(() => {});
  console.error(logs);
  throw error;
} finally {
  releaseRecognition();
  releaseArtwork();
  releaseDiscoveryResponse?.();
  if (browser) await browser.close();
  await stopProcess(server);
  provider.closeAllConnections();
  await new Promise((r) => provider.close(r));
  await rm(scratch, { recursive: true, force: true });
}
