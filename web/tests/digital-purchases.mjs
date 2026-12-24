import { stopProcess } from './support/runtime.mjs';
// Actual browser setup, purchased-file intake and listening against an isolated server.
import { chromium, expect, chooseFolder } from './support/browser.mjs';
import { spawn, spawnSync, waitForServer, fixturePort } from './support/runtime.mjs';
import { mkdtemp, mkdir, writeFile, copyFile, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import assert from 'node:assert/strict';
import { settingsSection, openEntry, entryTab, openExpert } from './shell.mjs';
import { randomBytes, createHash, X509Certificate } from 'node:crypto';
import { clickAction } from './actions.mjs';
import { showAlbumFiles } from './support/check-step.mjs';
const root = path.resolve(import.meta.dirname, '../..');
const scratch = await mkdtemp(path.join(tmpdir(), 'collector-purchases-'));
const config = path.join(scratch, 'collector.toml');
const ffmpeg =
  process.env.COLLECTOR_TEST_FFMPEG ||
  spawnSync('which', ['ffmpeg'], { encoding: 'utf8' }).stdout.trim();
assert.equal(
  spawnSync(ffmpeg, ['-version']).status,
  0,
  'WAV acceptance requires COLLECTOR_TEST_FFMPEG or a real ffmpeg executable',
);
const metaflac =
  process.env.COLLECTOR_METAFLAC ||
  spawnSync('which', ['metaflac'], { encoding: 'utf8' }).stdout.trim();
assert.equal(
  spawnSync(metaflac, ['--version']).status,
  0,
  'WAV acceptance requires COLLECTOR_METAFLAC or metaflac on PATH',
);
const password = randomBytes(24).toString('hex');
const publicPort = await fixturePort(),
  privatePort = await fixturePort(),
  lanPort = await fixturePort();
const origin = `https://localhost:${lanPort}`;
const fixture = path.join(scratch, 'Digital purchase');
await mkdir(fixture);
for (const file of ['01.flac', '02.mp3'])
  await copyFile(
    path.join(root, 'crates/collector-store/tests/fixtures/digital-audio', file),
    path.join(fixture, file),
  );
await writeFile(path.join(fixture, 'receipt.txt'), 'PRIVATE ORDER REFERENCE 482');
await writeFile(path.join(fixture, 'booklet.txt'), 'Shared booklet');
await writeFile(
  path.join(fixture, 'cover.png'),
  Buffer.from(
    'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=',
    'base64',
  ),
);
await writeFile(
  config,
  `archive = "${scratch}/archive"\nstate = "${scratch}/state"\npublic_bind = "127.0.0.1:${publicPort}"\nprivate_bind = "127.0.0.1:${privatePort}"\nlan_bind = "127.0.0.1:${lanPort}"\nlocal_playback_bind = "127.0.0.1:0"\nauthentication_origin = "${origin}"\nallowed_origins = ["${origin}"]\ntls_names = ["localhost", "127.0.0.1"]\nendpoints = ["${origin}"]\n[exposure]\npublic_curation = true\npublic_administration = true\n[inboxes]\npurchases = "${scratch}"\n[encoders]\nffmpeg = "${ffmpeg}"\n`,
);
const binary =
  process.env.COLLECTOR_SERVER_BINARY || path.join(root, 'target/debug/collector-server');
const setup = spawnSync(binary, ['--config', config, 'setup', '--username', 'owner'], {
  input: password,
  encoding: 'utf8',
});
assert.equal(setup.status, 0, setup.stderr);
let logs = '';
const server = spawn(binary, ['--config', config, 'serve'], { stdio: ['ignore', 'pipe', 'pipe'] });
server.stdout.on('data', (b) => (logs += b));
server.stderr.on('data', (b) => (logs += b));
async function openFileTree(row) {
  await showAlbumFiles(row);
  await row.locator('.import-file-tree').waitFor();
  for (;;) {
    const closed = row.locator('.import-file-tree button[aria-expanded="false"]');
    if (!(await closed.count())) break;
    await closed.first().click();
  }
}
// Restored import review choices live in IndexedDB; read them as saved state.
async function intakeDrafts() {
  return page.evaluate(
    () =>
      new Promise((resolve, reject) => {
        const request = indexedDB.open('collector-intake-drafts', 1);
        request.onerror = () => reject(request.error);
        request.onsuccess = () => {
          const values = [];
          const cursor = request.result
            .transaction('drafts', 'readonly')
            .objectStore('drafts')
            .openCursor();
          cursor.onerror = () => reject(cursor.error);
          cursor.onsuccess = () => {
            const next = cursor.result;
            if (next) {
              values.push(next.value);
              next.continue();
            } else resolve(values);
          };
        };
      }),
  );
}
async function expectQueue(player, count) {
  await player.locator('.queue-toggle').click();
  await expect(
    page.getByRole('region', { name: 'Currently playing list' }).locator('ol > li'),
  ).toHaveCount(count);
  await player.locator('.queue-toggle').click();
}
let browser, page;
try {
  await waitForServer(`http://127.0.0.1:${publicPort}/healthz`, server, { logs: () => logs });
  // Trust only this disposable fixture's SPKI, including its service-worker fetch.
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
  await admin.getByLabel('Collection name').fill('Digital shelf');
  await admin.getByRole('combobox', { name: /Collection type/ }).selectOption('org.junk.music');
  await admin.getByRole('button', { name: 'Create collection', exact: true }).click();
  await expect
    .poll(() =>
      page.evaluate(
        async () =>
          (
            await readCatalog('/api/v1/collection-search?limit=50', { busyAsNull: true })
          )?.items.map((c) => c.name) ?? [],
      ),
    )
    .toContain('Digital shelf');
  await expect(admin.getByRole('alert')).toHaveCount(0);
  await page.getByRole('button', { name: 'Library', exact: true }).click();
  await settingsSection(page, 'Collections');
  await admin.getByLabel('Collection name').fill('Game Purchases');
  await admin.getByRole('combobox', { name: /Collection type/ }).selectOption('org.junk.games');
  await admin.getByRole('button', { name: 'Create collection', exact: true }).click();
  await expect
    .poll(() =>
      page.evaluate(
        async () =>
          (
            await readCatalog('/api/v1/collection-search?limit=50', { busyAsNull: true })
          )?.items.map((c) => c.name) ?? [],
      ),
    )
    .toContain('Game Purchases');
  await expect(admin.getByRole('alert')).toHaveCount(0);
  await page.getByRole('button', { name: 'Library', exact: true }).click();
  const collection = await page.evaluate(async () => {
    const response = await fetch('/api/v1/collection-search?limit=50');
    const data = await response.json();
    return data.items.find((c) => c.name === 'Digital shelf').id;
  });
  await page.goto(`${origin}/imports?collection=${collection}`);
  const imports = page.getByRole('region', { name: 'Add', exact: true });
  await imports
    .getByLabel('Choose files', { exact: true })
    .setInputFiles(
      ['01.flac', '02.mp3', 'receipt.txt', 'booklet.txt', 'cover.png'].map((file) =>
        path.join(fixture, file),
      ),
    );
  await expect(imports.getByRole('button', { name: 'Start import', exact: true })).toBeVisible();
  await imports.getByRole('button', { name: 'Add purchase details to all', exact: true }).click();
  await imports.getByLabel('Store', { exact: true }).fill('Private store');
  await imports.getByLabel('Purchase date').fill('2026-10-19');
  await imports.getByLabel('Order reference').fill('Private order 482');
  await imports.getByLabel('Currency', { exact: true }).fill('JPY');
  await imports.getByLabel('Price', { exact: true }).fill('1500');
  await openFileTree(imports);
  await imports.getByLabel('Use folder for album playback: All files', { exact: true }).check();
  await expect(imports.getByLabel(/Curators only: receipt.txt/)).toBeChecked();
  await expect(imports.getByLabel(/Curators only: booklet.txt/)).toBeChecked();
  await imports.getByLabel(/Curators only: booklet.txt/).uncheck();
  let releaseUpload;
  const held = new Promise((resolve) => {
    releaseUpload = resolve;
  });
  await page.route(
    '**/api/v1/imports/*/files/*',
    async (route) => {
      await held;
      await route.abort('aborted').catch(() => {});
    },
    { times: 1 },
  );
  await imports.getByRole('button', { name: 'Start import', exact: true }).click();
  await page.waitForURL((url) => url.searchParams.has('item'));
  const intake = new URL(page.url()).searchParams.get('item');
  assert.ok(intake);
  await imports.getByRole('progressbar', { name: 'Uploading files', exact: true }).waitFor();
  releaseUpload();
  await page.reload({ waitUntil: 'domcontentloaded' });
  await imports
    .getByLabel('Reselect files to resume upload', { exact: true })
    .setInputFiles(
      ['01.flac', '02.mp3', 'receipt.txt', 'booklet.txt', 'cover.png'].map((file) =>
        path.join(fixture, file),
      ),
    );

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
  const stored = await page.evaluate(async (id) => await readCatalog(`/api/v1/items/${id}`), item);
  assert.equal(stored.title, 'Purchased album');
  assert.equal(stored.specimens.length, 0);
  assert.equal(stored.captures[0].purchase.store, 'Private store');
  assert.equal(stored.captures[0].purchase.cost.minor_units, 1500);
  assert.ok(stored.primary_artwork);
  await page.goto(`${origin}/entry/${item}`);
  const tracks = page.getByRole('region', { name: 'Album tracks' });
  await expect(
    tracks.locator('.music-track[data-track-position="1"] .track-title strong'),
  ).toHaveAttribute('title', 'FLAC original');
  await expect(
    tracks.locator('.music-track[data-track-position="2"] .track-title strong'),
  ).toHaveAttribute('title', 'MP3 original');
  assert.equal(await tracks.getByRole('button', { name: 'Inspect CD structure' }).count(), 0);
  const player = page.getByRole('region', { name: 'Music player' });
  await page.locator('.entry-actions').getByRole('button', { name: 'Play', exact: true }).click();
  await page.waitForFunction(() => {
    const audio = document.querySelector('.music-player audio');
    if (audio) {
      audio.loop = true;
      return !audio.paused && audio.currentTime > 0.02;
    }
    return false;
  });
  await expectQueue(player, 2);
  await player.getByRole('button', { name: 'Next track', exact: true }).click();
  await page.waitForFunction(() => {
    const audio = document.querySelector('.music-player audio');
    return audio && !audio.paused && audio.currentSrc.endsWith('/1');
  });
  await player.getByRole('button', { name: 'Pause', exact: true }).click();
  await player.locator('audio').evaluate((audio) => (audio.loop = false));
  await tracks
    .locator('.music-track')
    .last()
    .getByRole('button', { name: /^Play track / })
    .click();
  await page.waitForFunction(() => {
    const audio = document.querySelector('.music-player audio');
    if (audio) {
      audio.loop = true;
      return !audio.paused && audio.currentTime > 0.02 && audio.currentSrc.endsWith('/1');
    }
    return false;
  });
  await expectQueue(player, 1);
  await expect(player.getByRole('button', { name: 'Next track', exact: true })).toBeDisabled();
  await player.getByRole('button', { name: 'Pause', exact: true }).click();
  await player.locator('audio').evaluate((audio) => (audio.loop = false));
  await page.goto(`${origin}/entry/${item}`);
  await openEntry(page, null, 'overview');
  // Track titles are edited on the Overview tab; an import's purchase details are on the Copies tab.
  const editor = page.locator('.entry-page');
  const trackForm = editor.getByRole('form', { name: 'Edit tracks' });
  await editor.getByRole('switch', { name: 'Edit tracks' }).click();
  await trackForm
    .locator('.track-edit-row[data-track-position="1"]')
    .first()
    .getByLabel(/^Title of /)
    .fill('My retained title');
  await trackForm.getByRole('button', { name: 'Save tracks', exact: true }).click();
  await expect(trackForm).toHaveCount(0);
  await expect(
    editor.locator('.music-track[data-track-position="1"] .track-title strong'),
  ).toHaveAttribute('title', 'My retained title');
  await entryTab(page, 'copies');
  await editor
    .getByRole('region', { name: 'Bought as files' })
    .getByRole('button', { name: 'Edit', exact: true })
    .click();
  await editor.getByLabel('Store', { exact: true }).fill('Corrected private store');
  await editor.getByRole('button', { name: 'Save purchase details', exact: true }).click();
  await editor
    .getByRole('region', { name: 'Bought as files' })
    .getByText(/Corrected private store/)
    .waitFor();
  await entryTab(page, 'overview');
  await page.reload();
  await expect(
    tracks.locator('.music-track[data-track-position="1"] .track-title strong'),
  ).toHaveAttribute('title', 'My retained title');
  await page.setViewportSize({ width: 390, height: 844 });
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
  await page.setViewportSize({ width: 1440, height: 1000 });
  // Mixed files in the same inbox directory, first reviewed under the wrong collection.
  await copyFile(path.join(fixture, '01.flac'), path.join(fixture, '02.FLAC'));
  await copyFile(path.join(fixture, '02.mp3'), path.join(fixture, '01.mp3'));
  const gameCollection = await page.evaluate(async () => {
    const response = await fetch('/api/v1/collection-search?limit=50');
    return (await response.json()).items.find((c) => c.name === 'Game Purchases').id;
  });
  async function reviewInboxPurchase() {
    await imports.getByRole('radio', { name: 'Server folder' }).check();
    await imports
      .getByRole('region', { name: 'Folders in the server folder' })
      .getByLabel('Digital purchase', { exact: true })
      .check();
    await imports.getByRole('button', { name: 'Check folders', exact: true }).click();
  }
  await page.goto(`${origin}/imports?collection=${gameCollection}`);
  await reviewInboxPurchase();
  const destinationHint = imports.getByRole('region', { name: 'Audio import destination' });
  await expect(destinationHint).toContainText('Game Purchases');
  // The music collections come from the shared collection search.
  await destinationHint.getByRole('button', { name: /^Digital shelf/ }).click();
  await page.waitForURL((url) => url.searchParams.get('collection') === collection);
  await reviewInboxPurchase();
  await openFileTree(imports);
  const playbackBox = (name) =>
    imports.getByRole('checkbox', { name: `Use for album playback: ${name}`, exact: true });
  const playbackRows = imports.getByRole('checkbox', { name: /^Use for album playback:/ });
  assert.deepEqual(
    await playbackRows.evaluateAll((inputs) =>
      inputs.map((input) => input.getAttribute('aria-label')),
    ),
    ['01.flac', '02.FLAC', '01.mp3', '02.mp3'].map((name) => `Use for album playback: ${name}`),
    'Audio formats must stay together in a loose mixed directory',
  );
  await expect(playbackBox('01.flac')).toBeChecked();
  await expect(playbackBox('02.FLAC')).toBeChecked();
  await expect(playbackBox('01.mp3')).not.toBeChecked();
  // Same-format copies still require a choice after tag analysis.
  await copyFile(path.join(fixture, '01.flac'), path.join(fixture, 'alternate.flac'));
  await imports.getByRole('radio', { name: 'This computer' }).check();
  await imports
    .getByLabel('Choose files', { exact: true })
    .setInputFiles(['01.flac', 'alternate.flac'].map((name) => path.join(fixture, name)));
  await imports.getByRole('button', { name: 'Start import', exact: true }).click();
  await page.waitForURL((url) => url.searchParams.has('item'));
  const alternateIntake = new URL(page.url()).searchParams.get('item');
  let alternate;
  await expect
    .poll(
      async () => {
        const members = await page.evaluate(
          async (id) =>
            (await readCatalog(`/api/v1/intakes/${id}/members?limit=32`, { busyAsNull: true }))
              ?.items ?? [],
          alternateIntake,
        );
        alternate = members[0]?.import?.target_item_id;
        return members[0]?.import?.outcome;
      },
      { timeout: 60000 },
    )
    .toBe('succeeded');
  await page.goto(`${origin}/entry/${alternate}`);
  // The problem says so once, in the problem strip, in the server's words.
  const playbackSentence = await page.evaluate(
    async (id) => (await readCatalog('/api/v1/items/' + id)).album_playback?.sentence,
    alternate,
  );
  const strip = page.getByRole('region', { name: 'Needs you' });
  await expect(strip.getByText(playbackSentence, { exact: true })).toHaveCount(1);
  await expect(page.getByText(playbackSentence)).toHaveCount(1);
  await expect(tracks.locator('.music-track')).not.toHaveCount(0);
  assert.equal(
    await page.evaluate(
      async (id) => (await readCatalog('/api/v1/items/' + id)).album_playback?.status,
      alternate,
    ),
    'needs_attention',
    'ambiguous purchase does not report album playback',
  );

  const beforeAmbiguous = await page.evaluate(() =>
    Object.entries(localStorage).filter(([key]) => key.startsWith('collector.music-queue.v1.')),
  );
  // The server refuses album playback until a version of each track is chosen,
  // and the header says so in the server's words without touching the queue.
  assert.equal(
    await page.evaluate(
      async (id) => (await fetch(`/api/v1/items/${id}/client-playback`)).ok,
      alternate,
    ),
    false,
    'ambiguous album playback was accepted',
  );
  await page.locator('.entry-actions').getByRole('button', { name: 'Play', exact: true }).click();
  await expect(page.locator('.entry-actions [role=alert]')).toBeVisible();
  assert.deepEqual(
    await page.evaluate(() =>
      Object.entries(localStorage).filter(([key]) => key.startsWith('collector.music-queue.v1.')),
    ),
    beforeAmbiguous,
  );
  await tracks
    .locator('.music-track')
    .last()
    .getByRole('button', { name: /^Play track / })
    .click();
  await page.waitForFunction(() => {
    const audio = document.querySelector('.music-player audio');
    if (audio) {
      audio.loop = true;
      return !audio.paused && audio.currentTime > 0.02 && audio.currentSrc.endsWith('/1');
    }
    return false;
  });
  await player.getByRole('button', { name: 'Pause', exact: true }).click();
  await player.locator('audio').evaluate((audio) => (audio.loop = false));
  // Which version plays is chosen in Edit tracks on the Overview tab; one Save writes both choices.
  await openEntry(page, null, 'overview');
  await editor.getByRole('switch', { name: 'Edit tracks' }).click();
  const versions = trackForm.getByRole('combobox', { name: /^In the album: / });
  await expect(versions).toHaveCount(2);
  await versions.nth(0).selectOption('include');
  await versions.nth(1).selectOption('exclude');
  await trackForm.getByRole('button', { name: 'Save tracks', exact: true }).click();
  await expect(trackForm).toHaveCount(0);
  // The entry page's problem strip no longer reports album playback.
  await expect(strip.getByText(playbackSentence, { exact: true })).toHaveCount(0);
  assert.equal(
    await page.evaluate(
      async (id) => (await readCatalog('/api/v1/items/' + id)).album_playback?.status,
      alternate,
    ),
    'ready',
    'repaired purchase still reports album playback',
  );
  await page.reload();
  await page.locator('.entry-actions').getByRole('button', { name: 'Play', exact: true }).click();
  await page.waitForFunction(() => {
    const audio = document.querySelector('.music-player audio');
    if (audio) {
      audio.loop = true;
      return !audio.paused && audio.currentTime > 0.02 && audio.currentSrc.endsWith('/0');
    }
    return false;
  });
  await expectQueue(player, 1);
  await player.getByRole('button', { name: 'Pause', exact: true }).click();
  await player.locator('audio').evaluate((audio) => (audio.loop = false));
  const wavFile = path.join(root, 'crates/collector-store/tests/fixtures/digital-audio/03.wav');
  // Trailing INFO/ID3 supplies real metadata/artwork; downloads are portable tagged FLACs.
  const taggedFile = path.join(
    root,
    'crates/collector-store/tests/fixtures/digital-audio/03-tagged.wav',
  );
  await page.goto(`${origin}/imports?collection=${collection}`);
  await imports.getByLabel('Choose files', { exact: true }).setInputFiles(taggedFile);
  await imports.getByRole('button', { name: 'Start import', exact: true }).click();
  await page.waitForURL((url) => url.searchParams.has('item'));
  const taggedIntake = new URL(page.url()).searchParams.get('item');
  await expect
    .poll(
      () =>
        page.evaluate(
          async (id) => (await readCatalog(`/api/v1/intakes/${id}`, { busyAsNull: true }))?.state,
          taggedIntake,
        ),
      { timeout: 60000 },
    )
    .toBe('completed');
  const taggedItem = await page.evaluate(
    async (id) =>
      (await readCatalog(`/api/v1/intakes/${id}/members?limit=32`)).items[0].import.target_item_id,
    taggedIntake,
  );
  await page.goto(`${origin}/entry/${taggedItem}`);
  await expect(tracks.locator('.music-track .track-title strong[title="WAV title"]')).toBeVisible();
  assert.deepEqual(
    (
      await page.evaluate(
        async (id) => (await readCatalog(`/api/v1/items/${id}/client-playback`)).tracks,
        taggedItem,
      )
    ).map((track) => [track.display_position, track.disc_position]),
    [[7, 2]],
  );
  await expect(page.locator('.entry-page').getByRole('img').first()).toBeVisible();
  const downloadEvent = page.waitForEvent('download');
  await tracks.locator('a.track-format.ready[href*="/music-exports/"]').first().click();
  const download = await downloadEvent;
  assert.ok(download.suggestedFilename().includes('Tagged WAV album'));
  assert.ok(download.suggestedFilename().endsWith('.flac'));
  const exportPath = path.join(scratch, 'tagged-export.flac');
  await download.saveAs(exportPath);
  const metadataTool = metaflac;
  const exportedTags = spawnSync(metadataTool, ['--export-tags-to=-', exportPath], {
    encoding: 'utf8',
  });
  assert.equal(exportedTags.status, 0, exportedTags.stderr);
  assert.match(exportedTags.stdout, /TITLE=WAV title/);
  assert.match(exportedTags.stdout, /ALBUM=Tagged WAV album/);
  assert.match(exportedTags.stdout, /ARTIST=Tagged WAV artist/);
  assert.match(exportedTags.stdout, /TRACKNUMBER=7/);
  assert.match(exportedTags.stdout, /DISCNUMBER=2/);
  const picturePath = path.join(scratch, 'export-cover.png');
  assert.equal(
    spawnSync(metadataTool, [`--export-picture-to=${picturePath}`, exportPath]).status,
    0,
  );
  assert.ok((await readFile(picturePath)).length > 0);
  // Refresh the existing retained source without another upload or replacing the capture.
  const beforeAnalysis = await page.evaluate(
    async (id) => await readCatalog(`/api/v1/items/${id}`),
    taggedItem,
  );
  await openEntry(page, null);
  const analysis = await openExpert(page);
  const run = analysis.getByRole('button', { name: 'Analyze audio', exact: true }).first();
  await expect(run).toBeEnabled();
  const analysisPost = page
    .waitForResponse(
      (response) =>
        response.url().endsWith('/operations') && response.request().method() === 'POST',
    )
    .then(async (response) => ({ ok: response.ok(), body: await response.json() }))
    .catch((error) => ({ ok: false, error: String(error) }));
  await run.click();
  const analysisResponse = await analysisPost;
  assert.ok(analysisResponse.ok, JSON.stringify(analysisResponse));
  const analysisReceipt = analysisResponse.body;
  assert.ok(analysisReceipt.job_id);
  await expect
    .poll(
      () =>
        page.evaluate(
          async (id) => (await readCatalog(`/api/v1/jobs/${id}`, { busyAsNull: true }))?.state,
          analysisReceipt.job_id,
        ),
      { timeout: 45000 },
    )
    .toBe('completed');
  const afterAnalysis = await page.evaluate(
    async (id) => await readCatalog(`/api/v1/items/${id}`),
    taggedItem,
  );
  assert.deepEqual(afterAnalysis.captures, beforeAnalysis.captures);
  assert.equal(afterAnalysis.primary_artwork, beforeAnalysis.primary_artwork);
  // Keep this independent import journey on a fresh page in the same signed-in
  // context. Hosted Chrome can stop delivering directory input events on the
  // previous long-lived export/playback page, including for a plain file input.
  await page.close();
  page = await context.newPage();
  page.on('pageerror', (e) => errors.push(e.message));
  const steamImports = page.getByRole('region', { name: 'Add', exact: true });
  // Folder review uses names only and bounds rendered children even for large inventories.
  const large = path.join(scratch, 'Large review');
  await mkdir(large);
  for (let i = 0; i < 1001; i++)
    await writeFile(
      path.join(large, `${String(i).padStart(4, '0')}.flac`),
      'review inventory only',
    );
  await page.goto(`${origin}/imports?collection=${collection}`);
  await chooseFolder(page, steamImports.getByLabel('Choose folders', { exact: true }), large);
  await showAlbumFiles(steamImports);
  assert.equal(await steamImports.locator('.import-tree-file').count(), 0);
  await steamImports.getByRole('button', { name: '▸ Large review', exact: true }).click();
  const fileLabels = () =>
    steamImports
      .locator('.import-tree-file input[aria-label^="Use for album playback:"]')
      .evaluateAll((inputs) => inputs.map((input) => input.getAttribute('aria-label')));
  const firstPage = await fileLabels();
  assert.equal(firstPage.length, 50);
  const largeDisc = (name) =>
    steamImports.getByLabel(`Disc for Large review/${name}.flac`, { exact: true });
  await largeDisc('0048').selectOption('1');
  await largeDisc('0049').selectOption({ label: 'New disc (2)' });
  await expect(
    steamImports.getByLabel('Track number for Large review/0049.flac', { exact: true }),
  ).toHaveAttribute('placeholder', '1');
  await steamImports
    .getByRole('button', {
      name: 'Apply to below: Disc 2 from Large review/0049.flac',
      exact: true,
    })
    .click();
  await expect(largeDisc('0048')).toHaveValue('1');
  await steamImports.getByRole('button', { name: 'Next entries', exact: true }).click();
  const secondPage = await fileLabels();
  assert.equal(secondPage.length, 50);
  assert.equal(new Set([...firstPage, ...secondPage]).size, 100);
  await expect(largeDisc('0050')).toHaveValue('2');
  await largeDisc('0051').selectOption({ label: 'New disc (3)' });
  await steamImports
    .getByRole('button', {
      name: 'Apply to below: Disc 3 from Large review/0051.flac',
      exact: true,
    })
    .click();
  await expect(largeDisc('0050')).toHaveValue('2');
  await expect(largeDisc('0099')).toHaveValue('3');
  // Steam-style format wrappers: real folder discovery, review and publication.
  const steam = path.join(scratch, 'Steam soundtracks');
  for (const folder of [
    'Game Name OST/FLAC/Disc 1',
    'Game Name OST/MP3/Disc 1',
    'Game Name OST/WAV/Disc 1',
    'Game Name OST/Booklet',
    'Other Album/FLAC/Disc 2',
    'Other Album/Bonus/Disc 2',
    'Wild Album/All FLAC',
    'Wild Album/DLC MP3',
  ])
    await mkdir(path.join(steam, folder), { recursive: true });
  await copyFile(
    path.join(fixture, '01.flac'),
    path.join(steam, 'Game Name OST/FLAC/Disc 1/01.flac'),
  );
  await copyFile(path.join(fixture, '02.mp3'), path.join(steam, 'Game Name OST/MP3/Disc 1/01.mp3'));
  const untaggedFlac = path.join(steam, 'Other Album/FLAC/01.flac');
  const encoded = spawnSync(
    ffmpeg,
    [
      '-y',
      '-v',
      'error',
      '-i',
      path.join(root, 'crates/collector-store/tests/fixtures/digital-audio/03.wav'),
      '-map_metadata',
      '-1',
      '-c:a',
      'flac',
      untaggedFlac,
    ],
    { encoding: 'utf8' },
  );
  assert.equal(encoded.status, 0, encoded.stderr);
  for (let track = 2; track <= 10; track++) {
    await copyFile(
      untaggedFlac,
      path.join(steam, 'Other Album/FLAC', `${String(track).padStart(2, '0')}.flac`),
    );
  }
  // This file has an embedded track number of 1. The folder move puts it last.
  await copyFile(path.join(fixture, '01.flac'), path.join(steam, 'Other Album/Bonus/11.flac'));
  await copyFile(
    path.join(fixture, '01.flac'),
    path.join(steam, 'Other Album/Bonus/Disc 2/02.flac'),
  );
  await copyFile(untaggedFlac, path.join(steam, 'Other Album/FLAC/Disc 2/01.flac'));
  await copyFile(wavFile, path.join(steam, 'Game Name OST/WAV/Disc 1/01.wav'));
  for (const name of ['01.flac', '02.flac'])
    await copyFile(untaggedFlac, path.join(steam, 'Wild Album/All FLAC', name));
  await copyFile(path.join(fixture, '02.mp3'), path.join(steam, 'Wild Album/DLC MP3/01.mp3'));
  await copyFile(path.join(fixture, 'cover.png'), path.join(steam, 'Game Name OST/cover.png'));
  await writeFile(path.join(steam, 'Game Name OST/Booklet/booklet.txt'), 'PRIVATE STEAM BOOKLET');
  await page.goto(`${origin}/imports?collection=${collection}`);
  // The large review is still saved and waits for its files; set it aside.
  await steamImports
    .getByRole('button', { name: 'Start a new check instead', exact: true })
    .click();
  await chooseFolder(page, steamImports.getByLabel('Choose folders', { exact: true }), steam);
  await expect(
    steamImports.getByRole('button', { name: 'Start import', exact: true }),
  ).toBeVisible();
  // Each folder is listed once its check finishes, so the three can take a
  // few seconds to arrive.
  const packageRows = steamImports.locator('.check-folder');
  await expect(packageRows).toHaveCount(3, { timeout: 30000 });
  const flacRow = packageRows.filter({ has: page.getByText('Game Name OST', { exact: true }) });
  const wildRow = packageRows.filter({ has: page.getByText('Wild Album', { exact: true }) });
  const otherRow = packageRows.filter({ has: page.getByText('Other Album', { exact: true }) });
  await expect(flacRow).toHaveCount(1);
  await expect(wildRow).toHaveCount(1);
  await expect(otherRow).toHaveCount(1);
  await expect(
    steamImports.getByRole('button', { name: 'Start import', exact: true }),
  ).toBeDisabled();
  await expect(wildRow.locator('.check-folder-reason')).toBeVisible();
  await openFileTree(wildRow);
  await wildRow.getByRole('button', { name: 'Select FLAC', exact: true }).click();
  await wildRow.getByLabel(/Use for album playback: .*All FLAC\/01.flac$/).uncheck();
  await wildRow.getByLabel('Number of discs', { exact: true }).fill('2');
  await wildRow.getByRole('button', { name: 'Apply disc count' }).click();
  await wildRow.getByLabel(/Disc for .*All FLAC\/02.flac$/).selectOption('2');
  await expect(wildRow.getByLabel(/Track number for .*All FLAC\/02.flac$/)).toHaveAttribute(
    'placeholder',
    '1',
  );
  await openFileTree(otherRow);
  const otherTrack = (name) =>
    otherRow.getByRole('spinbutton', {
      name: new RegExp(`^Track number for .*/Other Album/${name}\\.flac$`),
    });
  const moveBonusDown = otherRow.getByRole('button', {
    name: /^Move folder .*Other Album\/Bonus down$/,
  });
  const moveBonusUp = otherRow.getByRole('button', {
    name: /^Move folder .*Other Album\/Bonus up$/,
  });
  await moveBonusDown.click();
  await expect(moveBonusUp).toBeFocused();
  await expect(otherTrack('FLAC/01')).toHaveAttribute('placeholder', '1');
  await expect(otherTrack('Bonus/11')).toHaveAttribute('placeholder', '11');
  await otherTrack('FLAC/01').fill('10');
  await otherTrack('FLAC/01').press('Enter');
  await expect(otherTrack('FLAC/01')).toBeFocused();
  await expect(otherTrack('FLAC/02')).toHaveAttribute('placeholder', '1');
  await expect(otherTrack('FLAC/10')).toHaveAttribute('placeholder', '9');
  await expect(otherTrack('Bonus/11')).toHaveAttribute('placeholder', '11');
  // A saved draft restores choices independently of the browser's file handles.
  await expect
    .poll(async () =>
      (await intakeDrafts()).some((draft) => {
        const tracks = (draft.packages || []).flatMap((entry) => entry.package.album_tracks || []);
        return (
          tracks.some(
            (track) => track.file_name.endsWith('All FLAC/02.flac') && track.disc_position === 2,
          ) &&
          tracks.some(
            (track) =>
              track.file_name.endsWith('Other Album/FLAC/01.flac') && track.display_position === 10,
          )
        );
      }),
    )
    .toBe(true);
  await page.reload();
  await expect(packageRows).toHaveCount(3);
  await openFileTree(wildRow);
  await expect(
    wildRow.getByLabel(/Use for album playback: .*All FLAC\/01.flac$/),
  ).not.toBeChecked();
  await expect(wildRow.getByLabel(/Disc for .*All FLAC\/02.flac$/)).toHaveValue('2');
  await openFileTree(otherRow);
  await expect(moveBonusDown).toBeDisabled();
  await expect(otherTrack('FLAC/01')).toHaveValue('10');
  await expect(otherTrack('FLAC/02')).toHaveAttribute('placeholder', '1');
  await chooseFolder(
    page,
    steamImports.getByLabel('Choose the same folder again', { exact: true }),
    steam,
  );
  await openFileTree(flacRow);
  await expect(flacRow.getByLabel(/Curators only: .*Booklet\/booklet.txt/)).toBeChecked();
  await expect(flacRow.getByLabel(/Curators only: .*cover.png/)).not.toBeChecked();
  await page.setViewportSize({ width: 390, height: 844 });
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
  await page.setViewportSize({ width: 1440, height: 1000 });
  await steamImports.getByRole('button', { name: 'Start import', exact: true }).click();
  await page.waitForURL((url) => url.searchParams.has('item'));
  const steamIntake = new URL(page.url()).searchParams.get('item');
  let steamMembers;
  await expect
    .poll(
      async () => {
        steamMembers = await page.evaluate(
          async (id) =>
            (await readCatalog(`/api/v1/intakes/${id}/members?limit=32`, { busyAsNull: true }))
              ?.items ?? [],
          steamIntake,
        );
        return steamMembers.filter((m) => m.import?.outcome === 'succeeded').length;
      },
      { timeout: 45000 },
    )
    .toBe(3);
  assert.equal(new Set(steamMembers.map((m) => m.import.target_item_id)).size, 3);
  const flacMember = steamMembers.find((m) => m.plan.default_title === 'Game Name OST');
  let steamAlbum;
  await expect
    .poll(
      async () => {
        steamAlbum = await page.evaluate(
          async (id) => await readCatalog(`/api/v1/items/${id}`, { busyAsNull: true }),
          flacMember.import.target_item_id,
        );
        return !!steamAlbum?.primary_artwork;
      },
      { timeout: 45000 },
    )
    .toBe(true);
  assert.equal(steamAlbum.captures.length, 1);
  assert.equal(steamAlbum.specimens.length, 0);
  const steamFiles = steamAlbum.captures[0].representations[0].files;
  assert.equal(steamFiles.length, 5);
  const selectedSteam = await page.evaluate(
    async (id) => (await readCatalog(`/api/v1/items/${id}/client-playback`)).tracks,
    flacMember.import.target_item_id,
  );
  assert.equal(selectedSteam.length, 1);
  assert.equal(selectedSteam[0].audio_format.codec, 'flac');
  // The album lists only the copy it plays; the MP3 and WAV copies of the same
  // track are kept, collapsed, rather than shown as extra album tracks.
  const importsUrl = page.url();
  await page.goto(`${origin}/entry/${flacMember.import.target_item_id}`);
  const albumTracks = page.getByRole('region', { name: 'Album tracks' });
  const otherCopies = albumTracks.locator('details.other-tracks');
  await expect(albumTracks.locator('.music-track')).toHaveCount(3);
  await expect(otherCopies.locator('.music-track')).toHaveCount(2);
  await expect(otherCopies.locator('.music-track').first()).toBeHidden();
  await otherCopies.locator(':scope > summary').click();
  await expect(otherCopies.locator('.music-track')).toHaveCount(2);
  await expect(otherCopies.getByRole('button', { name: /^Play track / }).first()).toBeEnabled();
  await expect(otherCopies.getByRole('button', { name: 'Play original', exact: true })).toHaveCount(
    0,
  );
  // One choice switches every track to another copy, and Automatic restores the
  // best-quality pick. Playback follows the saved choice.
  const playedCodecs = () =>
    page.evaluate(
      async (id) =>
        (await readCatalog(`/api/v1/items/${id}/client-playback`)).tracks
          .map((track) => track.audio_format.codec)
          .join(),
      flacMember.import.target_item_id,
    );
  // The choice is part of Edit tracks: Cancel drops it, Save writes it with
  // the rest, and the listening list comes back after saving.
  const albumEdit = albumTracks.getByRole('switch', { name: 'Edit tracks' });
  await albumEdit.click();
  const albumUses = albumTracks.getByRole('combobox', { name: 'Album uses' }); // Saving closes the form; wait for that, so the next switch click opens it again.
  const saveAlbumTracks = async () => {
    await albumTracks.getByRole('button', { name: 'Save tracks', exact: true }).click();
    await expect(albumTracks.getByRole('form', { name: 'Edit tracks' })).toHaveCount(0);
  };
  await expect(albumUses).toHaveValue('flac');
  await albumUses.selectOption('mp3');
  await saveAlbumTracks();
  await expect.poll(playedCodecs).toBe('mp3');
  await expect(albumTracks.locator('.music-track')).toHaveCount(3);
  await expect(otherCopies.locator('.music-track')).toHaveCount(2);
  await page.goto(importsUrl);
  const wildMember = steamMembers.find((m) => m.plan.default_title === 'Wild Album');
  const selectedWild = await page.evaluate(
    async (id) => (await readCatalog(`/api/v1/items/${id}/client-playback`)).tracks,
    wildMember.import.target_item_id,
  );
  assert.equal(selectedWild.length, 1);
  assert.equal(selectedWild[0].disc_position, 2);
  assert.equal(selectedWild[0].display_position, 1);
  const otherMember = steamMembers.find((m) => m.plan.default_title === 'Other Album');
  const selectedOther = await page.evaluate(
    async (id) => (await readCatalog(`/api/v1/items/${id}/client-playback`)).tracks,
    otherMember.import.target_item_id,
  );
  const otherAlbum = await page.evaluate(
    async (id) => await readCatalog(`/api/v1/items/${id}`),
    otherMember.import.target_item_id,
  );
  const otherFiles = otherAlbum.captures[0].representations[0].files;
  const otherDiscOne = selectedOther.filter((track) => (track.disc_position ?? 1) === 1);
  const otherDiscTwo = selectedOther.filter((track) => track.disc_position === 2);
  assert.deepEqual(
    selectedOther.map((track) => track.disc_position),
    [...Array(11).fill(1), 2, 2],
  );
  assert.deepEqual(
    otherDiscOne.map((track) => track.display_position),
    [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
  );
  assert.deepEqual(
    otherDiscOne.map((track) =>
      otherFiles[track.state.file_index].name.split('/').slice(-2).join('/'),
    ),
    [
      'FLAC/02.flac',
      'FLAC/03.flac',
      'FLAC/04.flac',
      'FLAC/05.flac',
      'FLAC/06.flac',
      'FLAC/07.flac',
      'FLAC/08.flac',
      'FLAC/09.flac',
      'FLAC/10.flac',
      'FLAC/01.flac',
      'Bonus/11.flac',
    ],
  );
  assert.deepEqual(
    otherDiscTwo.map((track) => [
      track.display_position,
      otherFiles[track.state.file_index].name.split('/').slice(-3).join('/'),
    ]),
    [
      [1, 'FLAC/Disc 2/01.flac'],
      [2, 'Bonus/Disc 2/02.flac'],
    ],
  );
  assert.ok(
    steamFiles.some(
      (file) => file.name.endsWith('/Booklet/booklet.txt') && file.visibility === 'curators',
    ),
  );
  assert.ok(
    steamFiles.some(
      (file) => file.name.endsWith('/cover.png') && (file.visibility ?? 'shared') === 'shared',
    ),
  );
  assert.ok(steamAlbum.primary_artwork, 'cover enrichment completes for the imported package');
  // Use real cursor responses with small pages to exercise selection beyond the
  // rendered rows without importing dozens of extra audio packages.
  let releasePage;
  const heldPage = new Promise((resolve) => {
    releasePage = resolve;
  });
  let continuationRequests = 0;
  const shortMembers = async (route) => {
    const url = new URL(route.request().url());
    url.searchParams.set('limit', '1');
    if (url.searchParams.get('cursor') === '0' && continuationRequests++ === 0) await heldPage;
    await route.fulfill({ response: await route.fetch({ url: url.href }) });
  };
  await page.route(`**/api/v1/intakes/${steamIntake}/members?*`, shortMembers);
  await page.reload();
  const published = steamImports.locator('.intake-members .care-row');
  const morePackages = steamImports.getByRole('button', { name: 'More folders', exact: true });
  await expect(published).toHaveCount(1);
  await morePackages.click();
  try {
    const loading = steamImports.getByRole('button', { name: 'Loading folders…', exact: true });
    await expect(loading).toBeDisabled();
    await expect.poll(() => continuationRequests).toBe(1);
  } finally {
    releasePage();
  }
  await expect(published).toHaveCount(2);

  const readMetadata = (id) =>
    page.evaluate(async (id) => {
      const response = await fetch(`/api/v1/items/${id}/metadata`);
      if (!response.ok) throw Error(await response.text());
      return response.json();
    }, id);
  const initial = await Promise.all(
    steamMembers.map((member) => readMetadata(member.import.target_item_id)),
  );
  const remaining = steamMembers[2].import.target_item_id;
  const putPath = `**/api/v1/items/${remaining}/metadata`;
  const rejectOnce = async (route) => {
    if (route.request().method() !== 'PUT') return route.fallback();
    await page.unroute(putPath, rejectOnce);
    await route.fulfill({
      status: 409,
      json: { error: { code: 'revision_conflict', message: 'Album changed while saving' } },
    });
  };
  await page.route(putPath, rejectOnce);
  await page.setViewportSize({ width: 390, height: 844 });
  await steamImports.getByRole('checkbox', { name: 'Select all imported albums' }).check();
  await published.first().getByRole('checkbox').uncheck();
  const editSelected = steamImports.getByRole('button', { name: 'Edit selected', exact: true });
  await editSelected.click();
  const albumEditor = page.getByRole('dialog', { name: 'Edit selected albums' });
  const saveAlbums = albumEditor.getByRole('button', { name: 'Save album changes' });
  const metadataWrites = [];
  page.on('request', (request) => {
    if (
      request.method() === 'PUT' &&
      /\/api\/v1\/items\/[^/]+\/metadata$/.test(new URL(request.url()).pathname)
    )
      metadataWrites.push(new URL(request.url()).pathname.split('/')[4]);
  });
  await expect(saveAlbums).toBeDisabled();
  await albumEditor.getByRole('checkbox', { name: 'Overwrite digital source' }).check();
  await albumEditor.getByRole('textbox', { name: 'Digital source' }).fill('Steam');
  await albumEditor.getByRole('checkbox', { name: 'Overwrite album artist' }).check();
  await albumEditor.getByRole('textbox', { name: 'Album artist' }).fill('Steam soundtrack artists');
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 390);

  await saveAlbums.click();
  await expect(albumEditor.getByRole('alert')).toBeVisible();
  assert.deepEqual(
    [...metadataWrites].sort(),
    [steamMembers[1].import.target_item_id, remaining].sort(),
    'save must write exactly the two selected albums',
  );
  await expect(albumEditor.getByRole('button', { name: 'Retry remaining albums' })).toBeVisible();
  const updated = await readMetadata(steamMembers[1].import.target_item_id);
  assert.equal(updated.display.domain_fields.digital_source.value, 'Steam');
  assert.equal(updated.display.subtitle.value, 'Steam soundtrack artists');
  assert.equal((await readMetadata(remaining)).revision, initial[2].revision);
  const retryWrite = page.waitForResponse(
    (response) =>
      response.request().method() === 'PUT' &&
      new URL(response.url()).pathname === `/api/v1/items/${remaining}/metadata`,
  );
  await albumEditor.getByRole('button', { name: 'Retry remaining albums' }).click();
  assert.ok((await retryWrite).ok(), 'retry write failed');
  await expect(albumEditor.getByRole('button', { name: 'Retry remaining albums' })).toHaveCount(0);
  await expect(albumEditor.getByRole('button', { name: 'Done', exact: true })).toBeEnabled();
  await expect(albumEditor.getByRole('alert')).toHaveCount(0);
  assert.deepEqual(metadataWrites.slice(2), [remaining], 'retry must write only the failed album');
  await albumEditor.getByRole('button', { name: 'Done', exact: true }).click();
  await expect(editSelected).toBeFocused();
  const final = await Promise.all(
    steamMembers.map((member) => readMetadata(member.import.target_item_id)),
  );
  assert.equal(final[0].revision, initial[0].revision, 'Excluded album was changed');
  assert.equal(final[1].revision, updated.revision, 'Retry reapplied a saved album');
  assert.equal(
    final[2].display.domain_fields.digital_source.value,
    'Steam',
    'Selection missed an unloaded page',
  );
  for (let index = 1; index < 3; index++) {
    assert.equal(
      final[index].display.title.value,
      initial[index].display.title.value,
      'Unchecked title was changed',
    );
    assert.equal(final[index].display.artwork, initial[index].display.artwork, 'Artwork changed');
  }
  await page.unroute(`**/api/v1/intakes/${steamIntake}/members?*`, shortMembers);
  await page.setViewportSize({ width: 1440, height: 1000 });
  // Combining two entries that both hold disc 1 gives an album with two copies.
  // Choosing one makes album playback use only it; the other stays listed apart.
  const combined = await page.evaluate(
    async (ids) => {
      const post = async (path, body) => {
        const response = await fetch(path, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json', 'Idempotency-Key': crypto.randomUUID() },
          body: JSON.stringify(body),
        });
        if (!response.ok) throw Error(await response.text());
        return response.json();
      };
      const entries = await Promise.all(
        ids.map(async (id) => {
          const item = await readCatalog(`/api/v1/items/${id}`);
          return { item_id: id, expected_revision: item.revision };
        }),
      );
      const preview = {
        destination: ids[0],
        entries,
        choices: { title_from: ids[0], subtitle_from: ids[0], assemblies: [], disc_positions: [] },
      };
      const reviewed = await post('/api/v1/album-groups/preview', preview);
      if (!reviewed.can_confirm) throw Error(JSON.stringify(reviewed.conflicts));
      return (await post('/api/v1/album-groups', { preview, token: reviewed.token })).destination;
    },
    [otherMember.import.target_item_id, flacMember.import.target_item_id],
  );
  await page.goto(`${origin}/entry/${combined}`);
  const combinedTracks = page.getByRole('region', { name: 'Album tracks' });
  const combinedEdit = combinedTracks.getByRole('switch', { name: 'Edit tracks' });
  await combinedEdit.click();
  const playsFrom = combinedTracks.getByRole('combobox', { name: 'Plays from' });
  await expect(playsFrom).toHaveValue('');
  await expect(playsFrom.locator('option')).toHaveCount(3);
  const sources = () =>
    page.evaluate(async (id) => {
      const response = await fetch(`/api/v1/items/${id}/client-playback`);
      return response.ok
        ? [
            ...new Set(
              (await response.json()).tracks.map((track) => track.source_representation_id),
            ),
          ]
        : [];
    }, combined);
  const chosen = await playsFrom.locator('option').nth(1).getAttribute('value');
  const saveCombined = () =>
    combinedTracks.getByRole('button', { name: 'Save tracks', exact: true }).click();
  await playsFrom.selectOption(chosen);
  await expect(playsFrom).not.toHaveValue('');
  await saveCombined();
  await expect.poll(async () => (await sources()).length).toBe(1);
  // One copy chosen, the album is no longer reported as needing attention.
  await expect(page.locator('.entry-page').getByText('Album playback needs attention')).toBeHidden({
    timeout: 15000,
  });
  await expect(combinedTracks.locator('details.other-tracks')).toBeVisible();
  // One copy of the combined album is deleted from its import's menu on the Files tab; the album keeps the other.
  const beforeCaptures = await page.evaluate(
    async (id) => (await readCatalog(`/api/v1/items/${id}`)).captures.map((capture) => capture.id),
    combined,
  );
  assert.equal(beforeCaptures.length, 2);
  const combinedFiles = await openEntry(page, null, 'files');
  await combinedFiles
    .getByRole('button', { name: /^Imported .* actions$/ })
    .first()
    .click();
  await page.getByRole('button', { name: 'Delete these files…', exact: true }).click();
  const filesDialog = page.getByRole('dialog', { name: /^Delete / });
  await expect(filesDialog).toBeVisible();
  await page.screenshot({ path: path.join(scratch, 'delete-files-desktop.png') });
  await filesDialog.getByRole('button', { name: 'Delete files permanently', exact: true }).click();
  await expect(filesDialog).toHaveCount(0, { timeout: 30000 });
  await expect(combinedFiles.getByRole('status')).toBeVisible();
  await expect
    .poll(
      async () =>
        await page.evaluate(
          async (id) =>
            (await readCatalog(`/api/v1/items/${id}`, { busyAsNull: true }))?.captures.length,
          combined,
        ),
    )
    .toBe(1);
  await entryTab(page, 'overview');
  await combinedTracks.getByRole('switch', { name: 'Edit tracks' }).click();
  await expect(page.getByRole('form', { name: 'Edit tracks' })).toBeVisible();
  await expect(page.getByRole('combobox', { name: 'Plays from' })).toHaveCount(0);
  await combinedTracks.getByRole('switch', { name: 'Edit tracks' }).click();
  // Choosing "Delete everything" removes the entry and deletes its files and data for good.
  const doomed = wildMember.import.target_item_id;
  await page.goto(`${origin}/entry/${doomed}`);
  await clickAction(page, 'Remove or delete…');
  const removeDialog = page.getByRole('dialog', { name: /^Remove / });
  await expect(
    removeDialog.getByRole('button', { name: 'Remove entry', exact: true }),
  ).toBeVisible();
  await removeDialog.getByRole('radio', { name: /Delete everything/ }).check();
  await page.screenshot({ path: path.join(scratch, 'remove-entry-desktop.png') });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.screenshot({ path: path.join(scratch, 'remove-entry-mobile.png') });
  await page.setViewportSize({ width: 1440, height: 1000 });
  await removeDialog
    .getByRole('button', { name: 'Remove and delete permanently', exact: true })
    .click();
  await expect(removeDialog).toHaveCount(0, { timeout: 30000 });
  await expect(page.getByText(/permanently and freed/)).toBeVisible();
  assert.equal(
    await page.evaluate(async (id) => (await fetch(`/api/v1/items/${id}`)).status, doomed),
    404,
  );
  assert.deepEqual(errors, []);
  console.log(
    `Digital purchase browser acceptance passed (Chrome ${await browser.version()}): real setup, reviewed sharing/purchase, interrupted upload/resume, wrong-collection destination hint, publication, artwork, direct album/track FLAC+MP3 Play, alternate-encoding review, manual title/purchase edits, tagged WAV to FLAC intake and portable FLAC metadata/artwork export, in-place source analysis, Steam format-folder discovery, paged bulk album metadata and failure recovery, combined-copy selection/deletion, permanent entry deletion and mobile layout. Artifacts: ${scratch}`,
  );
} catch (error) {
  console.error(error);
  console.error(logs);
  console.error(
    'Browser state:',
    page?.url(),
    await page
      ?.locator('body')
      .innerText({ timeout: 2000 })
      .catch(() => ''),
  );
  await page
    ?.screenshot({ path: path.join(scratch, 'failure.png'), fullPage: true })
    .catch(() => {});
  throw error;
} finally {
  try {
    await browser?.close();
  } finally {
    await stopProcess(server);
  }
}
