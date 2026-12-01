import { waitForServer } from './support/runtime.mjs';
import { stopProcess } from './support/runtime.mjs';
// Review regressions against a temporary real server and browser profile.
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
const scratch = await mkdtemp(path.join(tmpdir(), 'collector-review-regressions-'));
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
  browser = await chromium.launch({ headless: true });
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
  // An entry's Files tab adds files through Add, with the entry chosen.
  const nameSection = page.getByRole('region', { name: 'Name', exact: true });
  const editor = page.locator('section[aria-labelledby=entry-details-heading]');
  await page.goto(`${origin}/?collection=${seeded.collectionId}&item=${seeded.id}`);
  await openEntry(page, null, 'files');
  await page.getByRole('button', { name: 'Add files', exact: true }).click();
  const imports = page.getByRole('region', { name: 'Add', exact: true });
  await imports.getByText('Adding files to').waitFor();
  const cue = Buffer.from('FILE "disc.bin" BINARY\n TRACK 01 AUDIO\n INDEX 01 00:00:00\n');
  const pcm = Buffer.alloc(2352 * 10);
  await imports.getByLabel('Choose files', { exact: true }).setInputFiles([
    { name: 'disc.cue', mimeType: 'text/plain', buffer: cue },
    { name: 'disc.bin', mimeType: 'application/octet-stream', buffer: pcm },
  ]);
  await imports.locator('.check-folder').first().waitFor();
  await expect(imports.locator('.check-folder').first()).toContainText('Added to Existing album');
  await imports.getByLabel('Copy label').fill('Copy 1');
  await imports.getByRole('checkbox', { name: /Save originals only/ }).check();
  await imports.getByRole('button', { name: 'Start import', exact: true }).click();
  await expect
    .poll(
      () =>
        page.evaluate(async (id) => {
          const response = await fetch('/api/v1/items/' + id);
          return response.ok ? (await response.json()).captures.length : -1;
        }, seeded.id),
      { timeout: 60000 },
    )
    .toBe(1);
  await openEntry(page, seeded.id, 'identity');
  // The name in use is edited in one place; the details keep the type's own
  // fields, and a filled-in Artist stays visible.
  await expect(nameSection.getByLabel('Title', { exact: true })).toHaveValue('Existing album');
  await expect(nameSection.getByLabel('Artist / edition', { exact: true })).toHaveValue(
    'First edition',
  );
  assert.equal(
    await editor.getByLabel('Title', { exact: true }).count(),
    0,
    'the details offered a second title',
  );
  assert.equal(await editor.getByLabel('Artist').inputValue(), 'Existing artist');
  assert.equal(await editor.getByLabel('Wishlist').isChecked(), true);
  await nameSection.getByLabel('Title', { exact: true }).fill('Draft after import');
  await page.evaluate(async (id) => {
    for (let attempt = 0; ; attempt++) {
      const current = await readCatalog('/api/v1/items/' + id + '/metadata');
      const response = await fetch('/api/v1/items/' + id + '/metadata', {
        method: 'PUT',
        headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
        body: JSON.stringify({
          expected_revision: current.revision,
          change: {
            change: 'set_field_override',
            field: 'title',
            value: 'Background metadata update',
            language: null,
          },
        }),
      });
      if (response.ok) return;
      // Import work finishing in the background can save metadata in between; read again.
      if (response.status !== 409 || attempt >= 5) throw new Error(await response.text());
      await new Promise((resolve) => setTimeout(resolve, 300));
    }
  }, seeded.id);
  await page.waitForTimeout(3500);
  assert.equal(
    await page
      .locator('nav.entry-tabs')
      .getByRole('button', { name: 'Identity', exact: true })
      .getAttribute('aria-current'),
    'page',
    'background Item update changed the editing section',
  );
  assert.equal(
    await nameSection.getByLabel('Title', { exact: true }).inputValue(),
    'Draft after import',
    'background update discarded the title draft',
  );
  await expect(nameSection).toHaveAttribute('data-unsaved', 'true');
  await nameSection.getByRole('button', { name: 'Save name', exact: true }).click();
  await expect
    .poll(() =>
      page.evaluate(
        async (id) => (await readCatalog('/api/v1/items/' + id, { busyAsNull: true }))?.title,
        seeded.id,
      ),
    )
    .toBe('Draft after import');
  await expect(nameSection).toHaveAttribute('data-unsaved', 'false');
  await expect(nameSection).toContainText('Typed by you');
  const saved = await page.evaluate(
    async (id) => await readCatalog('/api/v1/items/' + id),
    seeded.id,
  );
  assert.equal(
    saved.inventory_title,
    'Existing album',
    'the name typed when the entry was added changed',
  );
  assert.equal(saved.inventory_subtitle, 'First edition');
  assert.equal(saved.wishlist, true);
  assert.equal(saved.domain.payload.artist, 'Existing artist');
  assert.equal(saved.captures.length, 1);
  // Synthetic provider responses exercise presentation without external provider requests.
  let automaticTitle = 'Accepted release';
  let using = 'selected';
  const fixtureRevision = () => JSON.stringify([using, automaticTitle]);
  await page.route(`**/api/v1/items/${seeded.id}/metadata/summary`, (route) =>
    route.fulfill({ json: { revision: fixtureRevision() } }),
  );
  await page.route(`**/api/v1/items/${seeded.id}/metadata`, async (route) => {
    if (route.request().method() !== 'GET') {
      await route.continue();
      return;
    }
    const response = await route.fetch();
    const review = await response.json();
    review.read_revision = fixtureRevision();
    const candidate = (title, strength, current, extra = {}) => ({
      identity: {
        provider: 'org.junk.providers.musicbrainz',
        provider_record_id: title,
        provider_record_version: null,
      },
      title: { value: title, language: 'en' },
      subtitle: null,
      artwork: null,
      complete_identity: true,
      strength,
      provider_priority: 0,
      current,
      selected: false,
      accepted_automatically: false,
      unmatched: false,
      details: null,
      music_layout: null,
      ...extra,
    });
    review.candidates = [
      candidate('Saved name choice', 'name', false, {
        selected: using === 'selected',
        unmatched: using === 'selected',
      }),
      candidate(automaticTitle, 'name', true, { accepted_automatically: true }),
      candidate('Detected disc match', 'disc_layout', true),
      candidate('Recorded release match', 'identifier', true),
      candidate('Obsolete name search', 'name', false),
      candidate('New name suggestion', 'name', true),
      candidate('Old disc match', 'disc_layout', false),
    ];
    review.authority.selected_candidate =
      using === 'selected' ? review.candidates[0].identity : null;
    review.display.candidate =
      using === 'selected'
        ? review.candidates[0].identity
        : using === 'automatic'
          ? review.candidates[1].identity
          : null;
    review.display.resolution =
      using === 'selected' ? 'selected' : using === 'automatic' ? 'automatic' : 'manual';
    review.display.title.source = { source: 'manual' };
    if (using === 'automatic') review.candidates.push(review.candidates.splice(1, 1)[0]);
    await route.fulfill({ response, json: review });
  });
  // The Identity tab reads the entry's match list again.
  await page
    .getByRole('region', { name: 'Name, match and cover', exact: true })
    .getByRole('button', { name: 'Reload', exact: true })
    .click();
  const ledger = page.locator('.candidate-ledger');
  const candidates = ledger.getByRole('article');
  const titles = candidates.locator('strong');
  const inUse = ledger.locator('article.in-use');
  const clearSelection = /^Use automatic /;
  await titles.getByText('Saved name choice', { exact: true }).waitFor();
  for (const title of ['Accepted release', 'Detected disc match', 'Recorded release match'])
    assert.equal(await titles.getByText(title, { exact: true }).count(), 1);
  for (const title of ['Obsolete name search', 'New name suggestion', 'Old disc match'])
    assert.equal(await titles.getByText(title, { exact: true }).count(), 0);
  await expect(inUse).toHaveCount(1);
  await expect(inUse).toContainText('Saved name choice');
  await expect(inUse).toContainText('Chosen by you');
  await expect(inUse.getByRole('button', { name: clearSelection })).toHaveCount(1);
  await expect(nameSection).toContainText('Typed by you');
  const disclosure = ledger.getByRole('checkbox', {
    name: 'Show text-search suggestions and earlier results',
  });
  await disclosure.check();
  await titles.getByText('Obsolete name search', { exact: true }).waitFor();
  assert.equal(await titles.getByText('New name suggestion', { exact: true }).count(), 1);
  await disclosure.uncheck();
  assert.equal(await titles.getByText('Obsolete name search', { exact: true }).count(), 0);
  // A later disc result changes the automatic fit without closing the workspace.
  await nameSection.getByLabel('Title', { exact: true }).fill('Keep this unsaved correction');
  using = 'automatic';
  automaticTitle = 'Normal edition (2 discs)';
  await titles.getByText(automaticTitle, { exact: true }).waitFor();
  assert.equal(await titles.getByText('Accepted release', { exact: true }).count(), 0);
  assert.equal(
    await nameSection.getByLabel('Title', { exact: true }).inputValue(),
    'Keep this unsaved correction',
  );
  await expect(inUse).toHaveCount(1);
  await expect(inUse).toContainText('Normal edition (2 discs)');
  await expect(inUse).toContainText('Picked automatically');
  assert.equal(
    await titles.first().innerText(),
    'Normal edition (2 discs)',
    'active automatic release was not shown first',
  );
  await expect(inUse.getByRole('button', { name: clearSelection })).toHaveCount(0);
  await expect(ledger.getByRole('button', { name: clearSelection })).toHaveCount(0);
  await page.setViewportSize({ width: 390, height: 844 });
  await inUse.scrollIntoViewIfNeeded();
  assert.equal(
    await page.evaluate(() => document.documentElement.scrollWidth > innerWidth),
    false,
    'active release overflows mobile',
  );
  await page.screenshot({
    path: path.join(root, 'web/test-results/metadata-active-release-mobile.png'),
    fullPage: true,
  });
  using = 'manual';
  await expect(inUse).toHaveCount(0, { timeout: 10000 });
  await expect(nameSection).toContainText('Typed by you');
  await nameSection.scrollIntoViewIfNeeded();
  await page.screenshot({
    path: path.join(root, 'web/test-results/metadata-manual-source-mobile.png'),
    fullPage: true,
  });

  // A cover upload uses real storage and authority commands, with lost-response
  // recovery, and the uploaded cover is used at once.
  await page.unroute(`**/api/v1/items/${seeded.id}/metadata`);
  await page.unroute(`**/api/v1/items/${seeded.id}/metadata/summary`);
  await page.getByRole('button', { name: 'Reload', exact: true }).click();
  const coverForm = page.getByRole('form', { name: 'Upload a cover' });
  const covers = page.getByRole('list', { name: 'Saved covers' });
  await expect(coverForm).toBeVisible();
  await coverForm.getByLabel('Cover image', { exact: true }).setInputFiles({
    name: 'invalid.png',
    mimeType: 'image/png',
    buffer: Buffer.from('invalid image bytes'),
  });
  await coverForm.getByRole('button', { name: 'Upload cover', exact: true }).click();
  await expect(coverForm.getByRole('alert')).toBeVisible();
  assert.equal(
    (
      await page.evaluate(
        async (id) => (await readCatalog('/api/v1/items/' + id)).assets,
        seeded.id,
      )
    ).length,
    0,
    'invalid image was saved',
  );
  const png = Buffer.from(
    await page.evaluate(() => {
      const canvas = document.createElement('canvas');
      canvas.width = 180;
      canvas.height = 180;
      const ctx = canvas.getContext('2d');
      ctx.fillStyle = '#375e53';
      ctx.fillRect(0, 0, 180, 180);
      ctx.fillStyle = '#e5d69a';
      ctx.beginPath();
      ctx.arc(90, 90, 60, 0, Math.PI * 2);
      ctx.fill();
      return canvas.toDataURL('image/png').split(',')[1];
    }),
    'base64',
  );
  await coverForm.getByLabel('Cover image', { exact: true }).setInputFiles({
    name: 'manual-cover-with-a-long-filename-for-mobile-wrapping.png',
    mimeType: 'image/png',
    buffer: png,
  });
  await expect(coverForm.getByRole('img', { name: 'Selected image preview' })).toBeVisible();
  await coverForm.scrollIntoViewIfNeeded();
  assert.equal(
    await page.evaluate(() => document.documentElement.scrollWidth > innerWidth),
    false,
    'cover draft overflows mobile',
  );
  await page.screenshot({
    path: path.join(root, 'web/test-results/metadata-cover-draft-mobile.png'),
    fullPage: true,
  });
  await page.route(
    `**/api/v1/collections/${seeded.collectionId}/assets?*`,
    (route) =>
      route.fulfill({
        status: 413,
        json: { error: { code: 'payload_too_large', message: 'Upload exceeds the 20 MiB limit.' } },
      }),
    { times: 1 },
  );
  await coverForm.getByRole('button', { name: 'Upload cover', exact: true }).click();
  await expect(coverForm.getByRole('alert')).toBeVisible();
  await expect(coverForm.getByLabel('Cover image', { exact: true })).toBeEnabled();
  await expect(coverForm.getByRole('button', { name: 'Upload cover', exact: true })).toBeEnabled();
  const uploadKeys = [];
  page.on('request', (request) => {
    if (
      request.method() === 'POST' &&
      new URL(request.url()).pathname === `/api/v1/collections/${seeded.collectionId}/assets`
    )
      uploadKeys.push(request.headers()['idempotency-key']);
  });
  await page.route(
    `**/api/v1/collections/${seeded.collectionId}/assets?*`,
    async (route) => {
      const response = await route.fetch();
      assert.equal(response.status(), 200);
      await route.abort('failed');
    },
    { times: 2 },
  );
  await coverForm.getByRole('button', { name: 'Upload cover', exact: true }).click();
  const tryAgain = coverForm.getByRole('button', { name: 'Try again', exact: true });
  await expect(tryAgain).toBeEnabled();
  await expect(coverForm.getByLabel('Cover image', { exact: true })).toBeDisabled();
  // Each try after a lost answer sends the same request again until one answer arrives.
  const usedAtOnce = page.getByRole('status').filter({ hasText: 'Cover uploaded and in use.' });
  await expect
    .poll(
      async () => {
        if (await usedAtOnce.count()) return true;
        if ((await tryAgain.count()) && (await tryAgain.isEnabled()))
          await tryAgain.click().catch(() => {});
        return false;
      },
      { timeout: 30000 },
    )
    .toBe(true);
  const firstCover = covers.getByRole('listitem').filter({ hasText: 'In use · chosen by you' });
  await expect(firstCover).toHaveCount(1);
  assert.ok(uploadKeys.length >= 2);
  assert.equal(new Set(uploadKeys).size, 1, 'retry changed upload receipt inputs');
  const uploaded = await page.evaluate(
    async (id) => await readCatalog('/api/v1/items/' + id),
    seeded.id,
  );
  assert.equal(uploaded.assets.length, 1, 'retry duplicated the uploaded cover');
  const asset = uploaded.assets[0];
  assert.equal(asset.kind, 'cover');
  assert.equal(asset.subject.kind, 'item');
  assert.equal(asset.subject.item_id, seeded.id);
  assert.equal(
    await page.evaluate(
      async (id) =>
        (await readCatalog('/api/v1/items/' + id + '/metadata')).authority.artwork_choice,
      seeded.id,
    ),
    asset.id,
    'the uploaded cover was not used at once',
  );
  const original = await page.request.get(
    `${origin}/api/v1/collections/${seeded.collectionId}/assets/${asset.id}/original`,
  );
  assert.equal(original.status(), 200);
  assert.deepEqual(await original.body(), png, 'manual original changed');
  // Nothing is left unsaved by the upload; the title draft typed earlier stays.
  await expect(coverForm).toHaveAttribute('data-unsaved', 'false');
  await page.waitForTimeout(3500);
  await expect(nameSection.getByLabel('Title', { exact: true })).toHaveValue(
    'Keep this unsaved correction',
  );
  // The cover chosen can't be deleted until another is chosen.
  await expect(firstCover.getByRole('button', { name: /^Delete / })).toBeDisabled();
  await coverForm.scrollIntoViewIfNeeded();
  assert.equal(
    await page.evaluate(() => document.documentElement.scrollWidth > innerWidth),
    false,
    'cover uploader overflows mobile',
  );
  await page.screenshot({
    path: path.join(root, 'web/test-results/metadata-cover-upload-mobile.png'),
    fullPage: true,
  });
  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.locator('.identity-cover').scrollIntoViewIfNeeded();
  await page.screenshot({
    path: path.join(root, 'web/test-results/metadata-cover-upload-desktop.png'),
    fullPage: true,
  });
  await page.setViewportSize({ width: 390, height: 844 });
  // A saved choice followed by a failed entry read says so plainly.
  await page.route(`**/api/v1/items/${seeded.id}`, (route) =>
    route.fulfill({
      status: 503,
      json: { error: { code: 'unavailable', message: 'Fixture metadata refresh outage' } },
    }),
  );
  await page.getByRole('button', { name: 'Use the automatic cover', exact: true }).click();
  await expect(page.getByRole('alert').filter({ hasText: 'Saved.' })).toBeVisible();
  assert.equal(
    await page.evaluate(() => document.documentElement.scrollWidth > innerWidth),
    false,
    'post-commit feedback overflows mobile',
  );
  await page.screenshot({
    path: path.join(root, 'web/test-results/metadata-committed-refresh-mobile.png'),
    fullPage: true,
  });
  await page.unroute(`**/api/v1/items/${seeded.id}`);
  await page.waitForFunction(async (id) => {
    const response = await fetch('/api/v1/items/' + id + '/metadata');
    return response.ok && (await response.json()).authority.artwork_choice == null;
  }, seeded.id);
  await page.reload();
  await expect(page.getByRole('form', { name: 'Upload a cover' })).toBeVisible();
  await expect(covers.getByRole('listitem').filter({ hasText: 'In use' })).toHaveCount(1);
  const retained = await page.evaluate(
    async (id) => await readCatalog('/api/v1/items/' + id),
    seeded.id,
  );
  assert.equal(retained.primary_artwork, asset.id);
  // A confirmed upload followed by a failed reload retries only the read.
  const postsBefore = uploadKeys.length;
  await coverForm
    .getByLabel('Cover image', { exact: true })
    .setInputFiles({ name: 'second-cover.png', mimeType: 'image/png', buffer: png });
  let blockRefresh = false;
  await page.route(`**/api/v1/items/${seeded.id}`, (route) =>
    blockRefresh
      ? route.fulfill({
          status: 503,
          json: { error: { code: 'unavailable', message: 'Fixture item read outage' } },
        })
      : route.continue(),
  );
  await page.route(
    `**/api/v1/collections/${seeded.collectionId}/assets?*`,
    async (route) => {
      const response = await route.fetch();
      assert.equal(response.status(), 200);
      blockRefresh = true;
      await route.fulfill({ response });
    },
    { times: 1 },
  );
  await coverForm.getByRole('button', { name: 'Upload cover', exact: true }).click();
  await expect(coverForm.getByRole('alert')).toBeVisible();
  await coverForm.screenshot({
    path: path.join(root, 'web/test-results/metadata-attachment-refresh-mobile.png'),
  });
  await expect(
    coverForm.getByRole('button', { name: 'Reload the entry', exact: true }),
  ).toBeEnabled();
  assert.equal(uploadKeys.length, postsBefore + 1);
  blockRefresh = false;
  await coverForm.getByRole('button', { name: 'Reload the entry', exact: true }).click();
  await page.getByRole('status').filter({ hasText: 'Cover uploaded and in use.' }).waitFor();
  assert.equal(uploadKeys.length, postsBefore + 1, 'reloading resubmitted the confirmed upload');
  await page.unroute(`**/api/v1/items/${seeded.id}`);
  // The older cover, no longer in use, is deleted for good after asking.
  const older = covers.getByRole('listitem').filter({ hasNotText: 'In use' });
  await expect(older).toHaveCount(1);
  await older.getByRole('button', { name: /^Delete / }).click();
  const dialog = page.getByRole('dialog');
  await expect(dialog).toContainText("You can't undo this.");
  await dialog.getByRole('button', { name: 'Cancel', exact: true }).click();
  await expect(dialog).toHaveCount(0);
  assert.equal(
    (
      await page.evaluate(
        async (id) => (await readCatalog('/api/v1/items/' + id)).assets,
        seeded.id,
      )
    ).length,
    2,
    'Cancel deleted a cover',
  );
  await older.getByRole('button', { name: /^Delete / }).click();
  await page.getByRole('dialog').getByRole('button', { name: 'Delete', exact: true }).click();
  await page
    .getByRole('status')
    .filter({ hasText: /^Deleted / })
    .waitFor();
  const remaining = await page.evaluate(
    async (id) => (await readCatalog('/api/v1/items/' + id)).assets,
    seeded.id,
  );
  assert.deepEqual(
    remaining.map((value) => value.id),
    [
      await page.evaluate(
        async (id) =>
          (await readCatalog('/api/v1/items/' + id + '/metadata')).authority.artwork_choice,
        seeded.id,
      ),
    ],
    'the wrong cover was deleted',
  );
  await expect(covers.getByRole('listitem')).toHaveCount(1);
  await page.route(`**/api/v1/items/${seeded.id}/metadata`, async (route) => {
    const response = await route.fetch();
    const review = await response.json();
    review.read_revision = fixtureRevision();
    review.permissions.can_update = false;
    await route.fulfill({ response, json: review });
  });
  await page.getByRole('button', { name: 'Reload', exact: true }).click();
  await expect(page.getByRole('form', { name: 'Upload a cover' })).toHaveCount(0);
  await expect(covers.getByRole('button')).toHaveCount(0);

  assert.deepEqual(errors, []);
  console.log(
    'Review regressions browser passed: existing destination drafts, preserved fields, stable section during background updates, album-match/history disclosure, and cover upload/retry/use at once/delete/reload with mobile layout.',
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
