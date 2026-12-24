// Real UI + HTTP + durable jobs, with only the remote AccurateRip database fixture replaced.
import { chromium, expect } from './support/browser.mjs';
import {
  closeHttpFixture,
  fixturePort,
  spawn,
  spawnSync,
  serverBinary,
  stopProcess,
  waitForServer,
} from './support/runtime.mjs';
import { mkdtemp, writeFile, rm } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { randomBytes } from 'node:crypto';
import assert from 'node:assert/strict';
import { settingsSection } from './shell.mjs';
const scratch = await mkdtemp(path.join(tmpdir(), 'collector-cd-library-')),
  password = randomBytes(24).toString('hex');
let server,
  browser,
  page,
  logs = '',
  providerRequests = 0;
const frames = 451 * 588,
  pcm = Buffer.alloc(frames * 4);
for (let i = 0; i < frames; i++) pcm.writeInt16LE(1, i * 4);
const checksum = Number((BigInt(2940 + frames - 2940) * BigInt(frames - 5879)) / 2n) & 0xffffffff;
const dbar = Buffer.alloc(22);
dbar[0] = 1;
dbar.writeUInt32LE(451, 1);
dbar.writeUInt32LE(903, 5);
dbar.writeUInt32LE(0x02000601, 9);
dbar[13] = 17;
dbar.writeUInt32LE(checksum >>> 0, 14);
const provider = createServer((req, res) => {
  providerRequests++;
  res.setHeader('content-type', 'application/octet-stream');
  res.end(dbar);
});
await new Promise((r) => provider.listen(0, '127.0.0.1', r));
try {
  const publicPort = await fixturePort(),
    privatePort = await fixturePort(),
    lanPort = await fixturePort(),
    origin = `http://localhost:${privatePort}`,
    config = path.join(scratch, 'collector.toml');
  await writeFile(
    config,
    `archive = "${scratch}/archive"\nstate = "${scratch}/state"\npublic_bind = "127.0.0.1:${publicPort}"\nprivate_bind = "127.0.0.1:${privatePort}"\nlan_bind = "127.0.0.1:${lanPort}"\nlocal_playback_enabled = false\nallowed_origins = ["${origin}"]\n`,
  );
  const setup = spawnSync(serverBinary, ['--config', config, 'setup', '--username', 'owner'], {
    input: password,
    encoding: 'utf8',
  });
  assert.equal(setup.status, 0, setup.stderr);
  server = spawn(serverBinary, ['--config', config, 'serve'], {
    stdio: ['ignore', 'pipe', 'pipe'],
    env: {
      ...process.env,
      JUNK_COLLECTOR_TEST_ACCURATERIP_ORIGIN: `http://127.0.0.1:${provider.address().port}/`,
    },
  });
  server.stdout.on('data', (v) => (logs += v));
  server.stderr.on('data', (v) => (logs += v));
  await waitForServer(origin + '/healthz', server, { logs: () => logs });
  browser = await chromium.launch();
  page = await browser.newPage({ viewport: { width: 1440, height: 1000 } });
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  await page.goto(origin);
  await page.getByLabel('Username', { exact: true }).fill('owner');
  await page.getByLabel('Password', { exact: true }).fill(password);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await page.getByRole('button', { name: 'Create collection', exact: true }).click();
  const admin = page.locator('.settings-content');
  await admin.getByLabel('Collection name').fill('CD workflow fixture');
  await admin.getByLabel('Collection type').selectOption('org.junk.music');
  await admin.getByRole('button', { name: 'Create collection', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Library', exact: true })).toBeVisible();
  await settingsSection(page, 'Import defaults');
  const defaults = admin.getByRole('region', { name: 'Import defaults', exact: true });
  await defaults.getByLabel('Check CD rips with AccurateRip on import').uncheck();
  await defaults.getByLabel('Maximum offset (stereo sample frames)').fill('0');
  const savedDefaults = page.waitForResponse(
    (r) =>
      /\/api\/v1\/collections\/[^/]+\/cd-settings$/.test(new URL(r.url()).pathname) &&
      r.request().method() === 'PUT',
  );
  await defaults.getByRole('button', { name: 'Save import defaults', exact: true }).click();
  const saved = await savedDefaults;
  assert.equal(saved.status(), 200);
  const savedSettings = await saved.json();
  assert.equal(savedSettings.check_accuraterip_on_ingest, false);
  assert.equal(savedSettings.maximum_offset, 0);
  await expect(defaults.getByRole('status')).toBeVisible();
  await expect(defaults.getByRole('alert')).toHaveCount(0);
  // Save an older uninspected original through the real ingest API.
  const imported = await page.evaluate(
    async ({ bytes }) => {
      const call = async (url, body, method = 'POST') => {
        const r = await fetch('/api/v1' + url, {
          method,
          headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
          body: JSON.stringify(body),
        });
        if (!r.ok) throw Error(await r.text());
        return r.json();
      };
      const collection = (await readCatalog('/api/v1/collection-search?limit=100')).items.find(
        (c) => c.name === 'CD workflow fixture',
      );
      const cue = 'FILE "disc.bin" BINARY\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n';
      const plan = await call('/ingests/plan', {
        collection_id: collection.id,
        packages: [
          {
            source: { kind: 'browser', label: null, package_name: 'Older CD' },
            files: [
              { name: 'disc.cue', bytes: cue.length, sha256: null },
              { name: 'disc.bin', bytes, sha256: null },
            ],
            anchor_file_index: null,
            purchase: null,
          },
        ],
      });
      const accepted = await call('/ingests', {
        plan,
        analysis: 'preserve_only',
        enrichment: 'none',
        purchase: null,
        clean_reimport: null,
        destination: null,
      });
      const id = accepted.imports[0].import_id;
      for (const [index, body] of [
        [0, new TextEncoder().encode(cue)],
        [
          1,
          (() => {
            const b = new Uint8Array(bytes);
            for (let i = 0; i < bytes; i += 4) b[i] = 1;
            return b;
          })(),
        ],
      ]) {
        const r = await fetch(`/api/v1/imports/${id}/files/${index}?offset=0`, {
          method: 'PUT',
          headers: { 'content-type': 'application/octet-stream' },
          body,
        });
        if (!r.ok) throw Error(await r.text());
      }
      return accepted.imports[0];
    },
    { bytes: pcm.length },
  );
  await expect
    .poll(() =>
      page.evaluate(
        async (id) =>
          (await readCatalog('/api/v1/ingests/' + id, { busyAsNull: true }))?.import.phase,
        imported.import_id,
      ),
    )
    .toBe('published');
  assert.equal(providerRequests, 0);
  // More than two pages of non-CD entries must not crowd the actual check results.
  await page.evaluate(
    async (collection) => {
      for (let index = 0; index < 104; index++) {
        const response = await fetch('/api/v1/items/' + crypto.randomUUID(), {
          method: 'PUT',
          headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
          body: JSON.stringify({
            expected_revision: 0,
            edit: {
              collection_id: collection,
              title: `Excluded entry ${String(index).padStart(3, '0')}`,
              subtitle: '',
              domain_edit: { module: 'org.junk.music', fields: {} },
              identity: 'unidentified',
              translations: [],
              identifiers: [],
              wishlist: false,
            },
          }),
        });
        if (!response.ok) throw Error(await response.text());
      }
    },
    imported.collection_id ??
      (await page.evaluate(
        async () =>
          (
            await readCatalog('/api/v1/collection-search?limit=100')
          ).items.find((c) => c.name === 'CD workflow fixture').id,
      )),
  );
  const previewBatch = () =>
    page
      .waitForResponse(
        (r) =>
          new URL(r.url()).pathname === '/api/v1/bulk-library/preview' &&
          r.request().method() === 'POST',
      )
      .then((r) => r.json())
      .then((summary) => summary.id);
  const batchCounts = (id) =>
    page.evaluate(async (id) => {
      const s = await readCatalog('/api/v1/bulk-library/' + id);
      return {
        selected: s.selected,
        excluded: s.excluded,
        succeeded: s.succeeded,
        failed: s.failed,
      };
    }, id);
  let batchId = previewBatch();
  await defaults.getByRole('button', { name: 'Check unconfirmed rips', exact: true }).click();
  batchId = await batchId;
  const batch = defaults.getByRole('region', { name: 'Work on several albums', exact: true });
  await expect(batch).toBeVisible();
  await expect
    .poll(() => batchCounts(batchId), { timeout: 30000 })
    .toEqual({ selected: 105, excluded: 104, succeeded: 1, failed: 0 });
  assert.equal(providerRequests, 1);
  await expect(batch.locator('.care-rows .care-row')).toHaveCount(1);
  await expect(batch.locator('.care-rows')).toContainText('Older CD');
  await expect(batch.locator('.care-rows')).not.toContainText('Excluded entry');
  await expect(batch.getByRole('button', { name: 'More album results', exact: true })).toHaveCount(
    0,
  );
  // A later check has only exclusions, including the newly confirmed CD.
  batchId = previewBatch();
  await defaults.getByRole('button', { name: 'Check unconfirmed rips', exact: true }).click();
  batchId = await batchId;
  await expect
    .poll(() => batchCounts(batchId))
    .toEqual({ selected: 105, excluded: 105, succeeded: 0, failed: 0 });
  await expect(batch.locator('.care-rows .care-row')).toHaveCount(0);
  await expect(batch.getByRole('button', { name: 'More album results', exact: true })).toHaveCount(
    0,
  );
  assert.equal(providerRequests, 1, 'excluded confirmed audio was checked again');
  await page.getByRole('button', { name: 'Library', exact: true }).click();
  await page.reload();
  await page.getByRole('searchbox', { name: 'Search collection' }).fill('Older CD');
  await expect(page.locator(`[data-item-id="${imported.target_item_id}"]`)).toBeVisible();
  assert.deepEqual(
    await page.evaluate(
      async (id) =>
        (await readCatalog('/api/v1/items/' + id)).accuraterip?.map((check) => check.status),
      imported.target_item_id,
    ),
    ['verified'],
  );
  // The account setting is reachable at phone width, and the desktop dock
  // reflects it. This track has no saved derivative.
  await page.setViewportSize({ width: 390, height: 844 });
  const account = await settingsSection(page, 'Playback');
  const formats = account.getByRole('group', { name: 'Playback format' });
  await expect(formats.getByRole('radio', { name: /^High Bandwidth/ })).toBeChecked();
  await formats.getByRole('radio', { name: /^Low Bandwidth/ }).check();
  await expect(account.getByLabel('Opus bitrate (kbps)')).toHaveValue('128');
  await account.getByLabel('Opus bitrate (kbps)').fill('113');
  await account.getByRole('button', { name: 'Apply bitrate', exact: true }).click();
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
  // Back steps out of the section to the Settings list, then to the Library.
  await page.goBack();
  await page.getByRole('navigation', { name: 'Settings sections' }).waitFor();
  await page.goBack();
  await page.getByRole('searchbox', { name: 'Search collection' }).waitFor();
  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.reload();
  const album = page
    .locator('.collection-entry')
    .filter({ has: page.locator(`[data-item-id="${imported.target_item_id}"]`) });
  await album.locator('button.collection-row').click();
  await album
    .getByRole('region', { name: /^Tracks of / })
    .locator('.row-track')
    .first()
    .waitFor();
  const player = page.getByRole('region', { name: 'Music player' });
  await page.setViewportSize({ width: 1440, height: 1000 });
  const liveResponse = page.waitForResponse(
    (r) =>
      r.request().method() === 'GET' &&
      r.url().includes('/music-stream/') &&
      r.url().includes('bitrate=113'),
  );
  await page
    .locator('.collection-entry.expanded')
    .getByRole('button', { name: /^Play album: / })
    .click();
  const live = await liveResponse;
  assert.equal(live.status(), 200);
  assert.match(live.headers()['content-type'], /audio\/ogg/);
  const audio = player.locator('audio');
  await expect.poll(() => audio.evaluate((a) => !a.paused && a.currentTime > 0.1)).toBe(true);
  // The player bar appears once playback starts; check its settings now.
  await expect(player.getByLabel('Playback format')).toHaveValue('low_bandwidth');
  await page.setViewportSize({ width: 320, height: 640 });
  await expect(player.getByLabel('Playback format')).toBeVisible();
  const bitrateSettings = player.getByLabel('Opus bitrate settings');
  await bitrateSettings.focus();
  await page.keyboard.press('Enter');
  await expect(player.getByLabel('Opus bitrate (kbps)')).toHaveValue('113');
  await expect(player.getByLabel('Opus bitrate (kbps)')).toBeVisible();
  assert.equal(
    await player.evaluate((dock) => dock.scrollWidth > dock.clientWidth),
    false,
    'player settings overflow on a narrow screen',
  );
  await player.getByLabel('Opus bitrate (kbps)').press('Escape');
  await expect(bitrateSettings).toBeFocused();
  await expect(player.getByLabel('Opus bitrate (kbps)')).toBeHidden();
  await page.setViewportSize({ width: 1440, height: 1000 });
  const seek = player.getByRole('slider', { name: /Seek in / });
  await seek.evaluate((slider) => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(slider, '2.5');
    slider.dispatchEvent(new Event('input', { bubbles: true }));
  });
  await expect
    .poll(async () => {
      const playing = await audio.evaluate((a) => !a.paused);
      return playing ? Number(await seek.inputValue()) : 0;
    })
    .toBeGreaterThan(2.55);
  await player.getByRole('button', { name: 'Pause', exact: true }).click();
  await expect.poll(() => audio.evaluate((a) => a.paused)).toBe(true);
  const cacheBeforeFlac = (await page.evaluate(() => readCatalog('/api/v1/admin/audio-cache')))
    .file_count;
  await player.getByLabel('Playback format').selectOption('high_bandwidth');
  const flac = page.waitForResponse(
    (r) =>
      r.request().method() === 'GET' &&
      r.url().includes('/music-stream/') &&
      r.url().includes('mode=high_bandwidth'),
  );
  await player.getByRole('button', { name: 'Play', exact: true }).click();
  assert.equal((await flac).headers()['content-type'], 'audio/flac');
  await expect.poll(() => audio.evaluate((a) => !a.paused && a.currentTime > 0.1)).toBe(true);
  await player.getByRole('button', { name: 'Pause', exact: true }).click();
  // Wait for FLAC cache promotion (file_count increases beyond the earlier Opus entry) and confirm repeat playback serves byte ranges.
  await expect
    .poll(async () => {
      const stats = await page.evaluate(() => readCatalog('/api/v1/admin/audio-cache'));
      return stats.file_count;
    })
    .toBeGreaterThan(cacheBeforeFlac);
  const cachedFlac = page.waitForResponse(
    (r) =>
      r.request().method() === 'HEAD' &&
      r.url().includes('/music-stream/') &&
      r.url().includes('mode=high_bandwidth'),
  );
  await player.getByRole('button', { name: 'Play', exact: true }).click();
  const cachedFlacHead = await cachedFlac;
  assert.equal(cachedFlacHead.headers()['accept-ranges'], 'bytes');
  assert.ok(Number(cachedFlacHead.headers()['content-length']) > 0);
  await player.getByRole('button', { name: 'Pause', exact: true }).click();
  // Settings → Server → Performance shows live conversion cache stats, updates policy, and empties the cache.
  const perf = await settingsSection(page, 'Performance');
  const cacheSection = perf.getByRole('region', { name: 'Conversion cache' });
  await expect(cacheSection).toBeVisible();
  await cacheSection.getByLabel('Tracks ahead').fill('3');
  await cacheSection.getByRole('button', { name: 'Save cache settings', exact: true }).click();
  await expect
    .poll(
      async () =>
        (await page.evaluate(() => readCatalog('/api/v1/admin/audio-cache'))).tracks_ahead,
    )
    .toBe(3);
  await cacheSection.getByRole('button', { name: 'Empty cache', exact: true }).click();
  await cacheSection.getByRole('button', { name: 'Confirm empty cache', exact: true }).click();
  await expect
    .poll(
      async () => (await page.evaluate(() => readCatalog('/api/v1/admin/audio-cache'))).file_count,
    )
    .toBe(0);
  await page
    .getByRole('navigation', { name: 'Places' })
    .getByRole('button', { name: 'Library', exact: true })
    .click();
  if ((await album.locator('button.collection-row').getAttribute('aria-expanded')) !== 'true') {
    await album.locator('button.collection-row').click();
  }
  await player.getByLabel('Playback format').selectOption('original');
  const original = page.waitForResponse(
    (r) =>
      r.request().method() === 'GET' &&
      r.url().includes('/music-stream/') &&
      r.url().includes('mode=original'),
  );
  await player.getByRole('button', { name: 'Play', exact: true }).click();
  const wav = await original;
  assert.equal(wav.headers()['content-type'], 'audio/wav');
  assert.equal(wav.headers()['accept-ranges'], 'bytes');
  await expect.poll(() => audio.evaluate((a) => !a.paused && a.currentTime > 0.1)).toBe(true);
  // Active track in the expanded Music library view can pause and resume playback.
  const pauseTrackButton = album
    .getByRole('region', { name: /^Tracks of / })
    .locator('.row-track')
    .first()
    .locator('.row-track-play');
  await expect(pauseTrackButton).toHaveAttribute('aria-label', /^Pause /);
  await pauseTrackButton.click();
  await expect.poll(() => audio.evaluate((a) => a.paused)).toBe(true);
  await expect(pauseTrackButton).toHaveAttribute('aria-label', /^Play /);
  await pauseTrackButton.click();
  await expect.poll(() => audio.evaluate((a) => !a.paused)).toBe(true);
  assert.deepEqual(errors, []);
  console.log(
    'CD library UI passed: saved collection defaults, preserved uninspected original without acquisition, one-click library batch, automatic structure/response/audio confirmation, the CD verified and its row found after a reload, no excluded rows or empty result pages across 104 skipped entries, mobile format settings, and real Original WAV, Opus and FLAC playback from the raw CD, and live seek.',
  );
} catch (e) {
  console.error(logs);
  if (page)
    console.error(
      await page
        .locator('body')
        .innerText({ timeout: 2000 })
        .catch(() => ''),
    );
  throw e;
} finally {
  await browser?.close();
  await stopProcess(server);
  await closeHttpFixture(provider, 'CD provider fixture');
  await rm(scratch, { recursive: true, force: true });
}
