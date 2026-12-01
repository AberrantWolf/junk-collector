import { waitForServer } from './support/runtime.mjs';
import { stopProcess } from './support/runtime.mjs';
import { clickAction } from './actions.mjs';
// Audio reimport lifecycle acceptance against a temporary real server and browser profile.
import { chromium, expect } from './support/browser.mjs';
import { spawn, spawnSync } from './support/runtime.mjs';
import { mkdtemp, writeFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { randomBytes } from 'node:crypto';
import assert from 'node:assert/strict';
import { fixturePorts } from './support/runtime.mjs';
const ports = await fixturePorts(3);
import { openEntry } from './shell.mjs';

const root = path.resolve(import.meta.dirname, '../..');
const scratch = await mkdtemp(path.join(tmpdir(), 'collector-audio-reimport-'));
const config = path.join(scratch, 'collector.toml');
const binary =
  process.env.COLLECTOR_SERVER_BINARY || path.join(root, 'target/debug/collector-server');
const origin = `http://localhost:${ports[1]}`;
const password = randomBytes(24).toString('hex');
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
  browser = await chromium.launch({
    mode: process.env.COLLECTOR_TEST_BROWSER || 'chrome',
    headless: true,
  });
  page = await browser.newPage();
  page.setDefaultTimeout(30000);
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));
  await page.goto(origin);
  await page.getByLabel('Username', { exact: true }).fill('owner');
  await page.getByLabel('Password', { exact: true }).fill(password);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await page.getByRole('button', { name: 'Create collection' }).click();
  const admin = page.locator('.settings-content');
  await admin.getByLabel('Collection name').fill('Review music');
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
        'Review music',
      ),
    )
    .toBe(true);
  await page.getByRole('button', { name: 'Library', exact: true }).click();
  const seeded = await page.evaluate(async () => {
    const request = async (path, init = {}) => {
      const response = await fetch('/api/v1' + path, {
        ...init,
        headers: {
          'content-type': 'application/json',
          'idempotency-key': crypto.randomUUID(),
          ...init.headers,
        },
      });
      if (!response.ok) throw new Error(path + ': ' + (await response.text()));
      return response.json();
    };
    const collection = (await request('/collection-search?limit=100')).items.find(
      (value) => value.name === 'Review music',
    );
    const id = crypto.randomUUID();
    const item = await request('/items/' + id, {
      method: 'PUT',
      body: JSON.stringify({
        expected_revision: 0,
        edit: {
          collection_id: collection.id,
          title: 'Existing album',
          subtitle: 'First edition',
          identity_link: { kind: 'none' },
          domain_edit: { module: 'org.junk.music', fields: { artist: 'Existing artist' } },
          identity: 'unidentified',
          translations: [],
          identifiers: [],
          wishlist: true,
        },
      }),
    });
    return { id: item.id, collectionId: collection.id };
  });
  // Add is the one import path.
  await page
    .getByRole('navigation', { name: 'Places' })
    .getByRole('button', { name: 'Add', exact: true })
    .click();
  const imports = page.getByRole('region', { name: 'Add', exact: true });

  // Long enough to keep playing while reimport and availability polling complete.
  const pcm = Buffer.alloc(44100 * 4 * 90);
  const wav = Buffer.alloc(44 + pcm.length);
  wav.write('RIFF');
  wav.writeUInt32LE(wav.length - 8, 4);
  wav.write('WAVEfmt ', 8);
  wav.writeUInt32LE(16, 16);
  wav.writeUInt16LE(1, 20);
  wav.writeUInt16LE(2, 22);
  wav.writeUInt32LE(44100, 24);
  wav.writeUInt32LE(44100 * 4, 28);
  wav.writeUInt16LE(4, 32);
  wav.writeUInt16LE(16, 34);
  wav.write('data', 36);
  wav.writeUInt32LE(pcm.length, 40);
  const packageFiles = [{ name: 'original.wav', mimeType: 'audio/wav', buffer: wav }];
  await imports.getByLabel('Choose files', { exact: true }).setInputFiles(packageFiles);
  await imports.locator('.check-folder').first().waitFor();
  const folderRow = imports.locator('.check-folder').first();
  await folderRow.getByRole('button', { name: /^More for / }).click();
  await folderRow.getByRole('button', { name: /^Add to an existing (album|entry)/ }).click();
  await imports.getByRole('searchbox', { name: 'Search existing entries' }).fill('Existing album');
  await imports
    .locator('.destination-chooser .destination-results button')
    .filter({ hasText: 'Existing album' })
    .click();
  await imports.getByRole('checkbox', { name: /Save originals only/ }).check();
  await imports.getByRole('button', { name: 'Start import', exact: true }).click();
  const readItem = () =>
    page.evaluate(async (id) => await readCatalog('/api/v1/items/' + id), seeded.id);
  const waitItem = async (predicate) => {
    for (let attempt = 0; attempt < 150; attempt++) {
      const value = await readItem();
      if (value.captures && predicate(value)) return value;
      await page.waitForTimeout(200);
    }
    throw new Error('Item did not reach expected state: ' + JSON.stringify(await readItem()));
  };
  await waitItem((item) => item.captures.length === 1);
  await expect(imports.getByRole('alert')).toHaveCount(0);
  const first = await readItem();
  assert.equal(first.captures.length, 1);
  // Global Add/import does not promise an active detail after attachment. Open
  // the known entry explicitly before testing playback across replacement.
  // Saved only, its tracks are not read yet; the Files tab queues the original file.
  await page.goto(`${origin}/?collection=${seeded.collectionId}&item=${seeded.id}`);
  await page
    .locator('.collection-entry.expanded')
    .getByRole('region', { name: /^Tracks of / })
    .waitFor();
  await openEntry(page, null, 'files');
  await page.locator('details.entry-import-files > summary').first().click();
  await page
    .getByRole('button', { name: /^Add file to queue: / })
    .first()
    .click();
  const player = page.getByRole('region', { name: 'Music player' });
  await page.getByRole('button', { name: /^Resume queue/ }).click();
  await page.waitForFunction(() => {
    const audio = document.querySelector('.music-player audio');
    return audio && !audio.paused && audio.currentTime > 0.1;
  });
  // Replacing files happens on the entry page's Files tab.
  await openEntry(page, null, 'files');
  // Each import's menu offers running it again from the saved originals or
  // replacing it with new files.
  const importAction = async (name) => {
    await page
      .getByRole('button', { name: /^Imported .* actions$/ })
      .first()
      .click();
    await page.getByRole('button', { name, exact: true }).click();
    return page.getByRole('region', { name, exact: true });
  };
  let clean = await importAction('Run this import again');
  await clean.getByLabel('Analyze and look up the name automatically').uncheck();
  assert.equal(await clean.getByLabel('Clear the name and details I typed').isChecked(), false);
  assert.equal(await clean.getByLabel('Clear my cover choice').isChecked(), false);
  await clean.getByRole('button', { name: 'Check what will change', exact: true }).click();
  await clean.getByRole('region', { name: 'What will change', exact: true }).waitFor();
  await clean.getByRole('button', { name: 'Run it again', exact: true }).click();
  await waitItem(
    (item) => item.captures.length === 1 && item.captures[0].id !== first.captures[0].id,
  );
  const second = await readItem();
  assert.equal(second.id, first.id);
  assert.equal(second.inventory_title, first.inventory_title);
  assert.equal(second.inventory_subtitle, first.inventory_subtitle);
  assert.equal(second.wishlist, true);
  assert.equal(second.domain.payload.artist, 'Existing artist');
  // Cross the independent player's periodic access recheck after replacement.
  await page.waitForTimeout(5500);
  assert.equal(await player.locator('audio').evaluate((element) => element.paused), false);
  assert.equal(
    await player.locator('audio').getAttribute('data-representation-id'),
    first.captures[0].representations[0].id,
  );
  clean = await importAction('Replace with new files');
  await clean.getByLabel('Replacement files').setInputFiles(packageFiles);
  await clean.getByLabel('Analyze and look up the name automatically').uncheck();
  await clean.getByRole('button', { name: 'Check what will change', exact: true }).click();
  // Hold the upload: while it runs there is one view of the replacement (this
  // card), no resume form, and no way to start a second replacement.
  let releaseUpload;
  const uploadHeld = new Promise((resolve) => {
    releaseUpload = resolve;
  });
  let uploadReached;
  const reached = new Promise((resolve) => {
    uploadReached = resolve;
  });
  await page.route(
    '**/api/v1/imports/*/files/*',
    async (route) => {
      uploadReached();
      await uploadHeld;
      await route.fulfill({
        status: 503,
        json: { error: { code: 'unavailable', message: 'Interrupted replacement upload' } },
      });
    },
    { times: 1 },
  );
  await clean.getByRole('button', { name: 'Start replacement', exact: true }).click();
  await reached;
  await clean.getByRole('progressbar').waitFor();
  assert.equal(
    await page.getByRole('region', { name: 'Replacement in progress', exact: true }).count(),
    0,
    'a running upload was shown a second time',
  );
  assert.equal(
    await page.getByRole('form', { name: 'Resume upload' }).count(),
    0,
    'a running upload was offered as resumable',
  );
  await page
    .getByRole('button', { name: /^Imported .* actions$/ })
    .first()
    .click();
  assert.equal(
    await page.getByRole('button', { name: 'Replace with new files', exact: true }).count(),
    0,
    'a second replacement could start during the upload',
  );
  await page.keyboard.press('Escape');
  releaseUpload();
  await clean.getByRole('alert').filter({ hasText: 'Interrupted replacement upload' }).waitFor();
  // Once the upload has stopped, the one panel offers to resume it.
  await page
    .getByRole('region', { name: 'Replacement in progress', exact: true })
    .getByRole('form', { name: 'Resume upload' })
    .waitFor();
  assert.equal(
    (await readItem()).captures[0].id,
    second.captures[0].id,
    'failed upload displaced usable capture',
  );
  await page.getByRole('button', { name: '‹ Library', exact: true }).click();
  await page.getByRole('searchbox', { name: 'Search collection' }).waitFor();
  await openEntry(page, seeded.id, 'files');
  clean = page.getByRole('region', { name: 'Replacement in progress', exact: true });
  await clean.getByLabel('Resume original files').setInputFiles(packageFiles);
  await clean.getByRole('button', { name: 'Resume upload', exact: true }).click();
  await waitItem(
    (item) => item.captures.length === 1 && item.captures[0].id !== second.captures[0].id,
  );
  await page.setViewportSize({ width: 390, height: 844 });
  await openEntry(page, seeded.id, 'files');
  clean = await importAction('Run this import again');
  await clean.getByRole('button', { name: 'Check what will change', exact: true }).click();
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
  await page.screenshot({ path: '/tmp/audio-reimport-mobile-review.png', fullPage: true });
  await clean.getByRole('button', { name: 'Back to options', exact: true }).click();
  await clickAction(page.locator('.entry-actions'), 'Remove or delete…');
  await page
    .getByRole('dialog', { name: /^Remove / })
    .getByRole('button', { name: 'Remove entry', exact: true })
    .click();
  const removedRow = page.locator(`[data-item-id="${seeded.id}"]`);
  await removedRow.waitFor();
  assert.equal(await page.getByLabel('Show', { exact: true }).inputValue(), 'removed');
  await page.waitForFunction(() => document.querySelector('.music-player audio')?.paused === true);
  await removedRow.click();
  await page.locator('h1#entry-title').waitFor();
  await clickAction(page.locator('.entry-actions'), 'Restore');
  await page
    .getByRole('button', { name: 'Remove or delete…', exact: true, includeHidden: true })
    .waitFor({ state: 'attached' }); // Opening the restored entry put the stopped player away; the queue resumes from its bar.
  await page
    .getByRole('button', { name: /^Resume queue/ })
    .or(player.getByRole('button', { name: 'Play', exact: true }))
    .first()
    .click();
  await page.waitForFunction(() => {
    const audio = document.querySelector('.music-player audio');
    return audio && !audio.paused && audio.currentTime > 0.1;
  });
  assert.deepEqual(errors, []);
  console.log(
    'Audio reimport browser passed: retained reuse, reviewed defaults, same identity, upload failure/reopen/resume, uninterrupted historical playback, mobile review, removal/restoration.',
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
