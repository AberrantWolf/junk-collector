import { waitForServer } from './support/runtime.mjs';
import { stopProcess } from './support/runtime.mjs';
// Library pagination and navigation regression (explicit scale mode is optional) against a temporary real server/profile.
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
const scratch = await mkdtemp(path.join(tmpdir(), 'collector-library-paging-'));
const config = path.join(scratch, 'collector.toml');
const binary =
  process.env.COLLECTOR_SERVER_BINARY || path.join(root, 'target/debug/collector-server');
const password = randomBytes(24).toString('hex');
const origin = `http://localhost:${ports[1]}`;
const count = Number(process.env.COLLECTOR_SCALE_COUNT || 102);
assert.ok(Number.isInteger(count) && count >= 102 && count <= 3000, 'Choose 102–3000 fixture rows');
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
  server.stderr.on('data', (chunk) => (logs += chunk));
  server.stdout.on('data', (chunk) => (logs += chunk));
  await waitForServer(origin + '/healthz', server, { logs: () => logs });
  browser = await chromium.launch({ headless: true });
  page = await browser.newPage({ viewport: { width: 1440, height: 1000 } });
  page.setDefaultTimeout(30000);
  const errors = [];
  page.on('pageerror', (error) => errors.push(error.message));
  await page.goto(origin);
  await page.getByLabel('Username', { exact: true }).fill('owner');
  await page.getByLabel('Password', { exact: true }).fill(password);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await page.getByRole('button', { name: 'Create collection' }).click();
  const admin = page.locator('.settings-content');
  await admin.getByLabel('Collection name').fill('Scale music');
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
        'Scale music',
      ),
    )
    .toBe(true);
  await page.getByRole('button', { name: 'Library', exact: true }).click();
  const seeded = await page.evaluate(async (count) => {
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
      (value) => value.name === 'Scale music',
    );
    const ids = new Array(count),
      imports = new Array(count);
    let next = 0;
    await Promise.all(
      Array.from({ length: 1 }, async () => {
        for (;;) {
          const index = next++;
          if (index >= count) return;
          const id = crypto.randomUUID();
          const response = await request('/items/' + id, {
            method: 'PUT',
            body: JSON.stringify({
              expected_revision: 0,
              edit: {
                collection_id: collection.id,
                title:
                  index >= count - 2 ? 'Album 2999' : 'Album ' + String(index).padStart(4, '0'),
                subtitle:
                  index === count - 2
                    ? 'Edition alternate'
                    : 'Edition ' + Math.floor(index / Math.ceil(count / 3)),
                identity_link: { kind: 'none' },
                domain_edit: {
                  module: 'org.junk.music',
                  fields: {
                    artist:
                      index === count - 2
                        ? 'Artist alternate'
                        : 'Artist ' + Math.floor(index / Math.ceil(count / 3)),
                  },
                },
                identity: 'unidentified',
                translations: [],
                identifiers: [],
                wishlist: false,
              },
            }),
          });
          ids[index] = response.id;
        }
      }),
    );
    next = 0;
    await Promise.all(
      Array.from({ length: 1 }, async () => {
        for (;;) {
          const index = next++;
          if (index >= count) return;
          const result = await request('/imports', {
            method: 'POST',
            body: JSON.stringify({
              collection_id: collection.id,
              package_name:
                index === count - 1 ? 'Package 2999' : 'Package ' + String(index).padStart(4, '0'),
              files: [{ name: 'disc.bin', bytes: 4, sha256: null }],
            }),
          });
          imports[index] = result.id;
        }
      }),
    );
    return { collection: collection.id, ids, imports };
  }, count);
  // Work history is on the Activity page, reached from Settings.
  const work = (await openActivity(page)).locator('.work-history');
  await work.locator('.job-list > article').first().waitFor();
  assert.equal(await work.locator('.job-list > article').count(), 25);
  await work.getByLabel('Search work').fill('Package 2999');
  await work.getByText('Package 2999', { exact: true }).waitFor();
  const row = work.locator('.job-list > article').filter({ hasText: 'Package 2999' });
  assert.equal(await row.count(), 1);
  let catalogReads = 0;
  const read = (request) => {
    const url = new URL(request.url());
    if (['/api/v1/items', '/api/v1/library'].includes(url.pathname)) catalogReads++;
  };
  page.on('request', read);
  await row.getByRole('button', { name: 'Open work' }).click();
  await work.getByRole('region', { name: 'Selected work' }).waitFor();
  assert.equal(await work.locator('.job-list').count(), 0);
  assert.ok(page.url().includes(`work=import%3A${seeded.imports.at(-1)}`));
  assert.equal(catalogReads, 0, 'opening import details fetched the catalog');
  await work.getByRole('button', { name: 'Back to activity' }).click();
  await row.waitFor();
  assert.equal(await work.getByLabel('Search work').inputValue(), 'Package 2999');
  await row.getByRole('button', { name: 'Open work' }).click();
  await page.goBack();
  await row.waitFor();
  await page.goForward();
  await page.getByRole('region', { name: 'Selected work' }).waitFor();
  await page.reload();
  await page.getByRole('region', { name: 'Selected work' }).waitFor();
  assert.equal(await page.locator('.job-list').count(), 0);

  // Add is one of the five places.
  await page
    .getByRole('navigation', { name: 'Places' })
    .getByRole('button', { name: 'Add', exact: true })
    .click();
  const imports = page.getByRole('region', { name: 'Add', exact: true });
  const cue = Buffer.from('FILE "disc.bin" BINARY\n TRACK 01 AUDIO\n INDEX 01 00:00:00\n');
  const pcm = Buffer.alloc(2352 * 10);
  await imports.getByLabel('Choose files', { exact: true }).setInputFiles([
    { name: 'disc.cue', mimeType: 'text/plain', buffer: cue },
    { name: 'disc.bin', mimeType: 'application/octet-stream', buffer: pcm },
  ]);
  await imports.locator('.check-folder').first().waitFor();
  const folderRow = imports.locator('.check-folder').first();
  await folderRow.getByRole('button', { name: /^More for / }).click();
  await folderRow.getByRole('button', { name: /^Add to an existing (album|entry)/ }).click();
  await imports.getByRole('searchbox', { name: 'Search existing entries' }).fill('Album');
  await imports.locator('.destination-chooser .destination-results button').first().waitFor();
  assert.equal(
    await imports.locator('.destination-chooser .destination-results button').count(),
    50,
  );
  await imports.getByRole('button', { name: 'More results' }).click();
  await imports.locator('.destination-chooser .destination-results button').nth(99).waitFor();
  await imports.getByRole('searchbox', { name: 'Search existing entries' }).fill('Album 2999');
  await imports.locator('.destination-chooser .destination-results button').first().waitFor();
  assert.equal(
    await imports.locator('.destination-chooser .destination-results button').count(),
    2,
  );
  const destination = imports
    .locator('.destination-chooser .destination-results button')
    .filter({ hasText: 'Artist 2' });
  await destination.waitFor();
  assert.match(await destination.innerText(), /Edition 2/);
  await destination.click();
  assert.match(await imports.locator('.destination-chooser').innerText(), /Album 2999/);
  await imports.getByLabel('Copy label').fill('Copy 1');
  await imports.getByRole('button', { name: 'Start import', exact: true }).click();
  await page.waitForFunction(
    async (id) => {
      const response = await fetch('/api/v1/items/' + id);
      return response.ok && (await response.json()).captures.length > 0;
    },
    seeded.ids.at(-1),
    { timeout: 30000 },
  );
  await page
    .getByRole('navigation', { name: 'Places' })
    .getByRole('button', { name: 'Library', exact: true })
    .click();
  await page.setViewportSize({ width: 390, height: 844 });
  const phoneWork = (await openActivity(page)).locator('.work-history');
  await phoneWork.getByLabel('Search work').fill('Package 2999');
  await phoneWork
    .locator('.job-list > article')
    .first()
    .getByRole('button', { name: 'Open work' })
    .click();
  await phoneWork.getByRole('region', { name: 'Selected work' }).waitFor();
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
  assert.deepEqual(errors, []);
  console.log(
    `Library paging browser passed: ${count} entries, ${count} imports, paged destination, attachment, separate direct-linked history, draft and mobile.`,
  );
} catch (error) {
  if (page) {
    console.error(
      await page
        .locator('body')
        .ariaSnapshot({ timeout: 2000 })
        .catch(() => '[browser diagnostic unavailable]'),
    );
    console.error(logs.slice(-5000));
    await page
      .screenshot({
        path: '/tmp/library-paging-browser-failure.png',
        fullPage: true,
        timeout: 2000,
      })
      .catch(() => {});
  }
  throw error;
} finally {
  if (browser) await browser.close();
  await stopProcess(server);
  await rm(scratch, { recursive: true, force: true });
}
