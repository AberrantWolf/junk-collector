import { waitForServer } from './support/runtime.mjs';
import { stopProcess } from './support/runtime.mjs';
// Real-server scan lifecycle regression. All archive/state roots are temporary.
import { chromium, expect } from './support/browser.mjs';
import { spawn, spawnSync } from './support/runtime.mjs';
import { mkdtemp, writeFile, readFile, rm, mkdir } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { randomBytes, randomUUID } from 'node:crypto';
import assert from 'node:assert/strict';
import { fixturePorts } from './support/runtime.mjs';
const ports = await fixturePorts(3);
import { settingsSection, openEntry, entryTab } from './shell.mjs';
const root = path.resolve(import.meta.dirname, '../..');
const scratch = await mkdtemp(path.join(tmpdir(), 'collector-scans-'));
const config = path.join(scratch, 'collector.toml');
const binary =
  process.env.COLLECTOR_SERVER_BINARY || path.join(root, 'target/debug/collector-server');
const password = randomBytes(24).toString('hex');
const origin = `http://localhost:${ports[1]}`;
// Recorded check summaries for one capture representation.
async function checks(f) {
  return page.evaluate(
    async (f) =>
      (
        await readCatalog(
          `/api/v1/captures/${f.capture}/operations?representation_id=${f.representation}&limit=100`,
        )
      ).items,
    f,
  );
}
// A running check shows progress and offers no new submission.
async function running(docket) {
  await expect(docket.getByRole('progressbar')).toBeVisible();
  await expect(docket.getByRole('button', { name: 'Run check', exact: true })).toHaveCount(0);
}
// Expert checks sit, closed, at the bottom of the entry page's Files tab.
async function openChecks(editor) {
  const details = editor.locator('details.entry-expert');
  if (!(await details.evaluate((element) => element.open)))
    await details.locator(':scope > summary').click();
}
let server,
  browser,
  page,
  logs = '';
try {
  const datPath = path.join(scratch, 'ambiguous.dat');
  await writeFile(
    datPath,
    '<datafile><header><name>Game Boy</name><author>No-Intro</author><version>1</version></header><game name="Ambiguous A"><rom name="game.bin" size="67108864" crc="b2eb30ed"/></game><game name="Ambiguous B"><rom name="game.bin" size="67108864" crc="b2eb30ed"/></game></datafile>',
  );
  await writeFile(
    config,
    `archive = "${scratch}/archive"\nstate = "${scratch}/state"\npublic_bind = "127.0.0.1:${ports[0]}"\nprivate_bind = "127.0.0.1:${ports[1]}"\nlan_bind = "127.0.0.1:${ports[2]}"\nlocal_playback_bind = "127.0.0.1:0"\nallowed_origins = []\n[dat_sources.scan_choices]\npath = "${datPath}"\nsystem = "gb"\ncatalog = "No-Intro"\nbyte_domain = "org.junk.game.raw-bytes"\nbyte_domain_version = 1\n`,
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
  await page.getByRole('button', { name: 'Create collection', exact: true }).click();
  const admin = page.locator('.settings-content');
  await admin.getByLabel('Collection name').fill('Scan games');
  await admin.getByLabel('Collection type').selectOption('org.junk.games');
  await admin.getByRole('button', { name: 'Create collection', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Library', exact: true })).toBeVisible();
  await settingsSection(page, 'Game catalogs');
  await admin
    .locator('details')
    .filter({
      has: page.getByRole('button', { name: 'Import catalog', exact: true, includeHidden: true }),
    })
    .locator(':scope > summary')
    .click();
  const catalogAccepted = page.waitForResponse(
    (r) =>
      /\/catalog-snapshots$/.test(new URL(r.url()).pathname) && r.request().method() === 'POST',
  );
  await admin.getByRole('button', { name: 'Import catalog', exact: true }).click();
  const catalogJob = (await (await catalogAccepted).json()).job_id;
  await expect
    .poll(
      () =>
        page.evaluate(
          async (id) => (await readCatalog('/api/v1/jobs/' + id, { busyAsNull: true }))?.state,
          catalogJob,
        ),
      { timeout: 60000 },
    )
    .toBe('completed');
  await admin.getByRole('button', { name: 'Activate', exact: true }).click();
  await admin.getByRole('button', { name: 'Active', exact: true }).waitFor();
  await page.getByRole('button', { name: 'Library', exact: true }).click();
  const fixture = await page.evaluate(async () => {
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
      (c) => c.name === 'Scan games',
    );
    const id = crypto.randomUUID();
    const item = await request('/items/' + id, {
      method: 'PUT',
      body: JSON.stringify({
        expected_revision: 0,
        edit: {
          collection_id: collection.id,
          title: 'Slow real scan',
          subtitle: '',
          identity_link: { kind: 'none' },
          domain_edit: { module: 'org.junk.games', fields: { platform: 'gb' } },
          identity: 'unidentified',
          translations: [],
          identifiers: [],
          wishlist: false,
        },
      }),
    });
    let staged = await request('/imports', {
      method: 'POST',
      body: JSON.stringify({
        collection_id: collection.id,
        package_name: 'scan package',
        files: [{ name: 'game.bin', bytes: 64 * 1024 * 1024, sha256: null }],
      }),
    });
    const chunk = new Uint8Array(2 * 1024 * 1024);
    for (let offset = 0; offset < 64 * 1024 * 1024; offset += chunk.length)
      staged = await request(`/imports/${staged.id}/files/0?offset=${offset}`, {
        method: 'PUT',
        headers: { 'content-type': 'application/octet-stream' },
        body: chunk,
      });
    const reviewed = await request(`/imports/${staged.id}/review`, {
      method: 'PUT',
      body: JSON.stringify({
        expected_revision: staged.revision,
        identity: { identity: 'unidentified' },
        association: { item_id: item.id, specimen_id: null, component_id: null, carrier_id: null },
        expected_item_revision: item.revision,
      }),
    });
    const accepted = await request(`/imports/${reviewed.id}/publish`, { method: 'POST' });
    for (let n = 0; n < 1200; n++) {
      const job = await request('/jobs/' + accepted.job_id);
      if (job.state === 'completed')
        return {
          item: id,
          collection: collection.id,
          capture: reviewed.capture_id,
          representation: reviewed.representation_id,
        };
      if (job.state === 'failed') throw new Error(job.error);
      await new Promise((r) => setTimeout(r, 100));
    }
    throw new Error('publication timed out');
  });
  await page.goto(origin + '/?collection=' + fixture.collection + '&item=' + fixture.item);
  await openEntry(page, null, 'files');
  const editor = page.locator('.entry-page');
  await openChecks(editor);
  const scans = editor.getByRole('region', { name: 'Game file checks' });
  const docket = scans.locator('.import-docket');
  await docket.locator('select').first().selectOption('org.junk.games.hash');
  await docket.getByRole('button', { name: 'Run check', exact: true }).waitFor();
  const accepted = page.waitForResponse(
    (r) =>
      new URL(r.url()).pathname === `/api/v1/captures/${fixture.capture}/operations` &&
      r.request().method() === 'POST',
  );
  await docket.getByRole('button', { name: 'Run check', exact: true }).click();
  const job = (await (await accepted).json()).job_id;
  await running(docket);
  assert.equal(await docket.getByRole('button', { name: 'Run check', exact: true }).count(), 0);
  await entryTab(page, 'identity');
  assert.equal(
    await editor
      .getByRole('region', { name: 'Name', exact: true })
      .getByLabel('Title', { exact: true })
      .isEnabled(),
    true,
    'scan locked unrelated editor fields',
  );
  await entryTab(page, 'files');
  await openChecks(editor);
  const joined = await page.evaluate(async (f) => {
    const body = {
      operation: 'org.junk.games.hash',
      operation_version: 1,
      representation_id: f.representation,
      snapshot_id: null,
      selection: { profile: 'raw' },
    };
    return Promise.all(
      [1, 2].map(async () => {
        const response = await fetch(`/api/v1/captures/${f.capture}/operations`, {
          method: 'POST',
          headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
          body: JSON.stringify(body),
        });
        if (!response.ok) throw new Error(await response.text());
        return response.json();
      }),
    );
  }, fixture);
  assert.ok(joined.every((value) => value.job_id === job));
  await page.getByRole('button', { name: '‹ Library', exact: true }).click();
  await page.getByRole('searchbox', { name: 'Search collection' }).waitFor();
  await openEntry(page, null, 'files');
  await openChecks(editor);
  // Coming back shows the same check, never a fresh Run check; on a fast
  // machine it may already have finished.
  await expect(
    docket
      .getByRole('progressbar')
      .or(docket.getByRole('button', { name: 'View result', exact: true }))
      .first(),
  ).toBeVisible();
  assert.equal(await docket.getByRole('button', { name: 'Run check', exact: true }).count(), 0);
  await docket
    .getByRole('button', { name: 'View result', exact: true })
    .waitFor({ timeout: 120000 });
  assert.equal(await docket.getByRole('button', { name: 'Run check', exact: true }).count(), 0);
  const hashChecks = async () =>
    (await checks(fixture)).filter((summary) => summary.operation === 'org.junk.games.hash');
  assert.deepEqual(
    (await hashChecks()).map((summary) => summary.occurrences),
    [1],
  );
  await expect(docket.locator('.stored-file')).toHaveCount(1);
  await page.reload();
  await page.locator('h1#entry-title').waitFor();
  await openChecks(editor);
  await docket.getByRole('button', { name: 'View result', exact: true }).waitFor();
  await docket
    .locator('details')
    .filter({
      has: page.getByRole('button', { name: 'Check again', exact: true, includeHidden: true }),
    })
    .locator(':scope > summary')
    .click();
  await docket.getByRole('button', { name: 'Check again', exact: true }).click();
  await running(docket);
  // A repeated identical check is consolidated into the same recorded result.
  await expect
    .poll(async () => (await hashChecks()).map((summary) => summary.occurrences), {
      timeout: 120000,
    })
    .toEqual([2]);
  await docket
    .getByRole('button', { name: 'View result', exact: true })
    .waitFor({ timeout: 120000 });
  assert.equal(await docket.locator('.stored-file').count(), 1);
  await page.route(
    '**/operations/plan',
    (route) =>
      route.fulfill({
        status: 503,
        json: {
          error: { code: 'temporarily_unavailable', message: 'Status temporarily unavailable' },
        },
      }),
    { times: 1 },
  );
  await docket.locator('select').first().selectOption('org.junk.games.hash-tracks');
  await docket.getByRole('button', { name: 'Retry check status' }).click();
  await expect(docket.getByRole('button', { name: 'Run check', exact: true })).toBeDisabled();
  const invalid = await page.evaluate(async (f) => {
    const before = await readCatalog('/api/v1/jobs?limit=100');
    const response = await fetch(`/api/v1/captures/${f.capture}/operations`, {
      method: 'POST',
      headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
      body: JSON.stringify({
        operation: 'org.junk.games.hash-tracks',
        operation_version: 1,
        representation_id: f.representation,
        snapshot_id: null,
        selection: { cue_file_index: 0 },
      }),
    });
    const after = await readCatalog('/api/v1/jobs?limit=100');
    return { status: response.status, before: before.items.length, after: after.items.length };
  }, fixture);
  assert.equal(invalid.status, 400);
  assert.equal(invalid.before, invalid.after);
  await docket.locator('select').first().selectOption('org.junk.games.catalog-verification');
  await docket.getByRole('button', { name: 'Run check', exact: true }).click();
  const catalogResult = async (f) =>
    (await checks(f)).find((summary) => summary.operation === 'org.junk.games.catalog-verification')
      ?.result?.catalog;
  await expect
    .poll(async () => (await catalogResult(fixture))?.match, { timeout: 120000 })
    .toBe('ambiguous_complete_matches');
  // The ambiguous match rests only on CRC32 digests, which must not be presented as cryptographic identity.
  const ambiguous = await catalogResult(fixture);
  const matchedDigests = ambiguous.candidates.flatMap((candidate) =>
    candidate.matched_units.map((unit) => unit.digest.algorithm),
  );
  assert.ok(matchedDigests.length && matchedDigests.every((algorithm) => algorithm === 'crc32'));
  await expect(docket.locator('.stored-file')).toHaveCount(2);
  const unmatched = await page.evaluate(async (collectionId) => {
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
    const itemId = crypto.randomUUID();
    const item = await request('/items/' + itemId, {
      method: 'PUT',
      body: JSON.stringify({
        expected_revision: 0,
        edit: {
          collection_id: collectionId,
          title: 'Unmatched game package',
          subtitle: '',
          identity_link: { kind: 'none' },
          domain_edit: { module: 'org.junk.games', fields: { platform: 'gb' } },
          identity: 'unidentified',
          translations: [],
          identifiers: [],
          wishlist: false,
        },
      }),
    });
    let staged = await request('/imports', {
      method: 'POST',
      body: JSON.stringify({
        collection_id: collectionId,
        package_name: 'Unmatched game package',
        files: [{ name: 'other.bin', bytes: 4, sha256: null }],
      }),
    });
    staged = await request(`/imports/${staged.id}/files/0?offset=0`, {
      method: 'PUT',
      headers: { 'content-type': 'application/octet-stream' },
      body: new Uint8Array([9, 8, 7, 6]),
    });
    const reviewed = await request(`/imports/${staged.id}/review`, {
      method: 'PUT',
      body: JSON.stringify({
        expected_revision: staged.revision,
        identity: { identity: 'unidentified' },
        association: { item_id: item.id, specimen_id: null, component_id: null, carrier_id: null },
        expected_item_revision: item.revision,
      }),
    });
    const accepted = await request(`/imports/${reviewed.id}/publish`, { method: 'POST' });
    for (let attempt = 0; attempt < 200; attempt++) {
      const job = await request('/jobs/' + accepted.job_id);
      if (job.state === 'completed')
        return {
          item: itemId,
          capture: reviewed.capture_id,
          representation: reviewed.representation_id,
        };
      if (job.state === 'failed') throw new Error(job.error);
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
    throw new Error('unmatched publication timed out');
  }, fixture.collection);
  await openEntry(page, unmatched.item, 'files');
  const unmatchedEditor = page.locator('.entry-page');
  await openChecks(unmatchedEditor);
  const unmatchedDocket = unmatchedEditor
    .getByRole('region', { name: 'Game file checks' })
    .locator('.import-docket');
  await unmatchedDocket
    .locator('select')
    .first()
    .selectOption('org.junk.games.catalog-verification');
  await unmatchedDocket.getByRole('button', { name: 'Run check', exact: true }).click();
  await expect
    .poll(async () => (await catalogResult(unmatched))?.match, { timeout: 30000 })
    .toBe('no_match');
  await expect(unmatchedDocket.locator('.stored-file')).toHaveCount(1);
  assert.deepEqual(errors, []);
  console.log(
    `Scan browser passed (${await browser.version()}): real 64 MiB scan, concurrent admission, repeat consolidation, invalid submission without a Job, and ambiguous/no-match DAT verification through the UI.`,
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
      .screenshot({ path: '/tmp/scans-browser-failure.png', fullPage: true, timeout: 2000 })
      .catch(() => {});
  }
  throw error;
} finally {
  if (browser) await browser.close();
  await stopProcess(server);
  await rm(scratch, { recursive: true, force: true });
}
