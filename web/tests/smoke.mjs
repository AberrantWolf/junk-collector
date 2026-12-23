import { waitForServer as waitUntilReady } from './support/runtime.mjs';
import { closeHttpFixture, fixturePort, stopProcess } from './support/runtime.mjs';
import { clickAction } from './actions.mjs';
import { chromium, expect, chooseFolder } from './support/browser.mjs';
import { spawn, spawnSync } from './support/runtime.mjs';
import { mkdir, mkdtemp, readFile, readdir, writeFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { createHash, randomBytes } from 'node:crypto';
import assert from 'node:assert/strict';
import {
  settingsSection,
  openActivity,
  openEntry,
  entryTab,
  goToPlace,
  openExpert,
} from './shell.mjs';
import { createServer } from 'node:http';
import { collectionListsJourney } from './collection-lists-journey.mjs';
import { bulkLibraryJourney } from './bulk-library-journey.mjs';
async function deadline(promise, label, millis = 20000) {
  let timer;
  try {
    return await Promise.race([
      promise,
      new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error(label + ' timed out')), millis);
      }),
    ]);
  } finally {
    clearTimeout(timer);
  }
}
const root = path.resolve(import.meta.dirname, '../..');
const scratch = await mkdtemp(path.join(tmpdir(), 'collector-browser-'));
const password = randomBytes(24).toString('hex');
const publicPort = await fixturePort(),
  privatePort = await fixturePort(),
  port = await fixturePort();
const releaseIds = {
  english: '11111111-1111-4111-8111-111111111111',
  alternate: '22222222-2222-4222-8222-222222222222',
  japanese: '33333333-3333-4333-8333-333333333333',
};
// Full public entity shapes are required by the community MusicBrainz decoder.
const fixtureMedium = (discId, index, tracks = []) => ({
  id: `77777777-7777-4777-8777-${String(index + 1).padStart(12, '0')}`,
  position: index + 1,
  'track-count': tracks.length,
  discs: [{ id: discId, 'offset-count': 1, offsets: [150], sectors: 300 }],
  tracks: tracks.map((title, n) => ({
    id: `88888888-8888-4888-8888-${String(index * 100 + n + 1).padStart(12, '0')}`,
    position: n + 1,
    number: String(n + 1),
    title,
  })),
});
const release = (id, title, language, disambiguation) => ({
  id,
  title,
  disambiguation,
  'text-representation': {
    language: language === 'ja' ? 'jpn' : 'eng',
    script: language === 'ja' ? 'Jpan' : 'Latn',
  },
  'artist-credit': [
    {
      name: 'Test ensemble',
      artist: { id: '44444444-4444-4444-8444-444444444444', name: 'Test ensemble' },
    },
  ],
  media: [fixtureMedium('fixture-disc-id', 0)],
  'release-group': { id: '55555555-5555-4555-8555-555555555555', title: 'Fixture release group' },
});
const releases = [
  release(releaseIds.english, 'Provider pressing', 'en', '2001 fixture'),
  release(releaseIds.alternate, 'Provider pressing alternate', 'en', '2001 fixture'),
  release(releaseIds.japanese, '試験盤', 'ja', '日本盤'),
];
const providerPng = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=',
  'base64',
);
const hasFlac = spawnSync('flac', ['--version'], { encoding: 'utf8' }).status === 0;
const flacPath = hasFlac ? spawnSync('which', ['flac'], { encoding: 'utf8' }).stdout.trim() : '';
const trackFrames = [225 * 588, 226 * 588];
const frames = trackFrames[0] + trackFrames[1];
const sum32 = (first, last) =>
  Number(((BigInt(first + last) * BigInt(last - first + 1)) / 2n) & 0xffff_ffffn);
const checksums = [sum32(2940, trackFrames[0]), sum32(1, trackFrames[1] - 2940)];
const dbar = Buffer.alloc(31);
dbar[0] = 2;
dbar.writeUInt32LE(676, 1);
dbar.writeUInt32LE(1804, 5);
dbar.writeUInt32LE(0x07000602, 9);
for (let index = 0; index < 2; index++) {
  const offset = 13 + index * 9;
  dbar[offset] = 17;
  dbar.writeUInt32LE(checksums[index], offset + 1);
  dbar.writeUInt32LE(0, offset + 5);
}
const accurateRipServer = createServer((_request, response) => {
  response.writeHead(200, {
    'content-type': 'application/octet-stream',
    'content-length': dbar.length,
  });
  response.end(dbar);
});
await new Promise((resolve, reject) => {
  accurateRipServer.once('error', reject);
  accurateRipServer.listen(0, '127.0.0.1', resolve);
});
let bulkFixture = false;
const bulkDiscIds = [];
const metadataRequests = [];
const servedDiscReleases = new Map();
const metadataProviderServer = createServer((request, response) => {
  metadataRequests.push(request.url);
  const url = new URL(request.url, 'http://fixture.invalid');
  if (url.pathname.startsWith('/ws/2/discid/')) {
    const discId = url.pathname.split('/').at(-1);
    if (bulkFixture && !bulkDiscIds.includes(discId)) bulkDiscIds.push(discId);
    const resolvedReleases = releases.map((value) => {
      const entry = {
        ...value,
        ...(bulkFixture ? { title: 'Bulk resolved album' } : {}),
        media: bulkFixture
          ? bulkDiscIds.map((id, index) =>
              fixtureMedium(
                bulkDiscIds[
                  value.id === releaseIds.japanese ? bulkDiscIds.length - 1 - index : index
                ],
                index,
                ['Opening'],
              ),
            )
          : [fixtureMedium(discId, 0)],
      };
      servedDiscReleases.set(entry.id, entry);
      return entry;
    });
    const body = Buffer.from(
      JSON.stringify({
        id: discId,
        releases: resolvedReleases,
      }),
    );
    response.writeHead(200, { 'content-type': 'application/json', 'content-length': body.length });
    response.end(body);
    return;
  }
  if (url.pathname === '/ws/2/release/') {
    const matches = url.searchParams.get('query')?.includes('unmatched fixture') ? [] : releases;
    const body = Buffer.from(JSON.stringify({ releases: matches }));
    response.writeHead(200, { 'content-type': 'application/json', 'content-length': body.length });
    response.end(body);
    return;
  }
  if (url.pathname.startsWith('/ws/2/release/')) {
    const id = url.pathname.split('/').filter(Boolean).at(-1);
    const body = Buffer.from(
      JSON.stringify(
        servedDiscReleases.get(id) || releases.find((value) => value.id === id) || releases[0],
      ),
    );
    response.writeHead(200, { 'content-type': 'application/json', 'content-length': body.length });
    response.end(body);
    return;
  }
  if (url.pathname.match(/^\/release\/[^/]+$/)) {
    const id = url.pathname.split('/').at(-1);
    const body = Buffer.from(
      JSON.stringify({
        release: `https://musicbrainz.org/release/${id}`,
        images: [
          {
            id: '9001',
            front: true,
            back: false,
            approved: true,
            types: ['Front'],
            comment: 'Fixture cover',
            edit: 42,
          },
        ],
      }),
    );
    response.writeHead(200, { 'content-type': 'application/json', 'content-length': body.length });
    response.end(body);
    return;
  }
  if (url.pathname.match(/^\/release\/[^/]+\/9001(?:-250)?$/)) {
    response.writeHead(200, { 'content-type': 'image/png', 'content-length': providerPng.length });
    response.end(providerPng);
    return;
  }
  response.writeHead(404);
  response.end();
});
await new Promise((resolve, reject) => {
  metadataProviderServer.once('error', reject);
  metadataProviderServer.listen(0, '127.0.0.1', resolve);
});
const accurateRipPort = accurateRipServer.address().port,
  metadataProviderPort = metadataProviderServer.address().port;
const config = path.join(scratch, 'collector.toml');
const inbox = path.join(scratch, 'inbox');
await mkdir(path.join(inbox, 'reference-disc'), { recursive: true });
await writeFile(path.join(inbox, 'reference-disc', 'disc.bin'), 'inbox data');
await writeFile(
  config,
  `archive = "${scratch}/archive"\nstate = "${scratch}/state"\npublic_bind = "127.0.0.1:${publicPort}"\nprivate_bind = "127.0.0.1:${privatePort}"\nlan_bind = "127.0.0.1:${port}"\nlocal_playback_enabled = false\nauthentication_origin = "https://localhost:${port}"\nallowed_origins = ["https://localhost:${port}"]\ntls_names = ["localhost", "127.0.0.1"]\nendpoints = ["https://localhost:${port}"]\n[exposure]\npublic_curation = true\npublic_administration = true\n[inboxes]\n"Optical shelf" = "${inbox}"\n`,
);
const binary =
  process.env.COLLECTOR_SERVER_BINARY || path.join(root, 'target/debug/collector-server');
if (hasFlac) {
  await writeFile(config, `\n[encoders]\nflac = "${flacPath}"\n`, { flag: 'a' });
}
await writeFile(
  config,
  '\n[providers]\nmusicbrainz_user_agent = "junk-collector-smoke/0.1 (test@example.invalid)"\n',
  { flag: 'a' },
);
const init = spawnSync(binary, ['--config', config, 'setup', '--username', 'owner'], {
  input: password,
  encoding: 'utf8',
});
assert.equal(init.status, 0, init.stderr);
let logs = '';
let server;
function startServer() {
  const child = spawn(binary, ['--config', config, 'serve'], {
    stdio: ['ignore', 'pipe', 'pipe'],
    env: {
      ...process.env,
      JUNK_COLLECTOR_TEST_ACCURATERIP_ORIGIN: `http://127.0.0.1:${accurateRipPort}/`,
      JUNK_COLLECTOR_TEST_MUSICBRAINZ_ORIGIN: `http://127.0.0.1:${metadataProviderPort}/`,
      JUNK_COLLECTOR_TEST_COVER_ART_ORIGIN: `http://127.0.0.1:${metadataProviderPort}/`,
    },
  });
  child.stderr.on('data', (d) => (logs += d));
  child.stdout.on('data', (d) => (logs += d));
  return child;
}
async function waitForServer() {
  await waitUntilReady(`http://127.0.0.1:${publicPort}/healthz`, server, {
    logs: () => logs,
    timeout: 120000,
  });
}
async function stopServer() {
  await stopProcess(server);
}
async function archiveUnavailableOwnerFixture(collectionId, itemId) {
  const collectionRoot = path.join(scratch, 'archive/collections');
  const collectionDirectory = (await readdir(collectionRoot)).find((name) =>
    name.endsWith(`--${collectionId}`),
  );
  assert.ok(collectionDirectory, 'collection archive directory not found');
  const directory = path.join(collectionRoot, collectionDirectory);
  const collectionFile = path.join(directory, 'collection.toml');
  const collectionToml = await readFile(collectionFile, 'utf8');
  assert.match(collectionToml, /module = "org\.junk\.music"/);
  await writeFile(
    collectionFile,
    collectionToml.replace('module = "org.junk.music"', 'module = "org.example.absent"'),
  );
  const itemsRoot = path.join(directory, 'items');
  const itemDirectories = await readdir(itemsRoot);
  const itemDirectory = itemDirectories.find((name) => name.includes(itemId));
  assert.ok(
    itemDirectory,
    `item archive directory not found for ${itemId}; found ${itemDirectories.join(', ')}`,
  );
  for (const entry of itemDirectories) {
    const revisionsRoot = path.join(itemsRoot, entry, 'revisions');
    const revision = (await readdir(revisionsRoot)).sort().at(-1);
    const recordFile = path.join(revisionsRoot, revision, 'record.v3.json');
    const manifestFile = path.join(revisionsRoot, revision, 'manifest.v3.toml');
    const record = JSON.parse(await readFile(recordFile, 'utf8'));
    if (record.record.id === itemId) {
      record.record.title = 'Opaque module fixture';
      record.record.subtitle = 'Unavailable owner preserved from archive';
    }
    record.record.domain = {
      module: 'org.example.absent',
      schema_version: 8,
      payload: { z: 100, a: null },
    };
    const bytes = `${JSON.stringify(record, null, 2)}\n`;
    await writeFile(recordFile, bytes);
    const digest = createHash('sha256').update(bytes).digest('hex');
    const manifest = await readFile(manifestFile, 'utf8');
    await writeFile(
      manifestFile,
      manifest.replace(/record_sha256 = "[^"]+"/, `record_sha256 = "${digest}"`),
    );
  }
  // This is a synthetic replacement archive. Its grouped commit manifests must
  // describe the edited fixture bytes too; production archives remain immutable.
  const groups = path.join(directory, 'publication-groups');
  for (const name of await readdir(groups).catch((error) =>
    error.code === 'ENOENT' ? [] : Promise.reject(error),
  )) {
    const file = path.join(groups, name);
    const group = JSON.parse(await readFile(file, 'utf8'));
    for (const member of group.members)
      member.sha256 = createHash('sha256')
        .update(await readFile(path.join(scratch, 'archive', member.path)))
        .digest('hex');
    await writeFile(file, JSON.stringify(group));
  }
  await rm(path.join(scratch, 'state/catalog.sqlite'), { force: true });
  await rm(path.join(scratch, 'state/catalog.sqlite-wal'), { force: true });
  await rm(path.join(scratch, 'state/catalog.sqlite-shm'), { force: true });
}
server = startServer();
let browser;
let page;
try {
  await waitForServer();
  // Test-only self-signed HTTPS acceptance. Product clients never disable certificate validation.
  browser = await chromium.launch({
    mode: process.env.COLLECTOR_TEST_BROWSER || 'chrome',
    headless: true,
  });
  const browserVersion = await browser.version();
  const context = await browser.newContext({
    ignoreHTTPSErrors: true,
    viewport: { width: 1440, height: 1000 },
  });
  context.setDefaultTimeout(30000);
  context.setDefaultNavigationTimeout(30000);
  page = await context.newPage();
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  const getJson = (path) =>
    page.evaluate(async (path) => {
      const response = await fetch(`/api/v1${path}`);
      if (!response.ok) throw new Error(`${path}: ${response.status} ${await response.text()}`);
      return response.json();
    }, path);
  const collectionNames = async () =>
    (await getJson('/collection-search?limit=100')).items.map((value) => value.name);
  await page.goto(`https://localhost:${port}`);
  await page.getByLabel('Username', { exact: true }).fill('owner');
  await page.getByLabel('Password', { exact: true }).fill(password);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await page
    .getByRole('navigation', { name: 'Places' })
    .getByRole('button', { name: 'Settings', exact: true })
    .waitFor();
  let security = await settingsSection(page, 'Profile');
  await security.getByLabel('Language tag', { exact: true }).waitFor();
  assert.equal(await security.getByLabel('Language tag', { exact: true }).inputValue(), 'en');
  await security.getByLabel('Language tag', { exact: true }).fill('ja');
  await security.getByRole('button', { name: 'Save language', exact: true }).click();
  await expect.poll(async () => (await getJson('/me/metadata-preferences')).language).toBe('ja');
  await security.getByRole('status').waitFor();
  // Another section and back reloads the saved language.
  await settingsSection(page, 'Appearance');
  security = await settingsSection(page, 'Profile');
  await expect(security.getByLabel('Language tag', { exact: true })).toHaveValue('ja');
  await security.getByLabel('Language tag', { exact: true }).fill('en');
  await security.getByRole('button', { name: 'Save language', exact: true }).click();
  await expect.poll(async () => (await getJson('/me/metadata-preferences')).language).toBe('en');
  await security.getByRole('status').waitFor();
  await goToPlace(page, 'Library');
  await page.getByRole('button', { name: 'Create collection', exact: true }).click();
  const administration = page.locator('.settings-content');
  await administration.getByLabel('Collection name').fill('Shelf & stereo');
  await administration
    .getByRole('combobox', { name: /Collection type/ })
    .selectOption('org.junk.music');
  await administration.getByRole('button', { name: 'Create collection', exact: true }).click();
  await expect.poll(collectionNames).toContain('Shelf & stereo');
  await expect(page.getByRole('heading', { name: 'Library', exact: true })).toBeVisible();
  await page.locator('.entry-list .empty').waitFor();
  await expect(page.locator('.collection-row')).toHaveCount(0);
  await page.getByRole('main').getByRole('button', { name: 'Add', exact: true }).click();
  await page
    .getByRole('region', { name: 'Add', exact: true })
    .getByRole('radio', { name: 'No files, just record it' })
    .check();
  const addForm = page.getByRole('region', { name: 'Record an entry without files' });
  await addForm.getByLabel('Title', { exact: true }).fill('A test pressing');
  await addForm.getByLabel('Edition / variant details', { exact: true }).fill('Japan · CD');
  await addForm.getByLabel('Artist', { exact: true }).fill('Test ensemble');
  await addForm.getByLabel('Label', { exact: true }).fill('Fixture Records');
  await addForm.getByLabel('Release year', { exact: true }).fill('2001');
  await addForm.getByRole('button', { name: 'Add entry', exact: true }).click();
  await expect
    .poll(
      async () =>
        (await getJson('/items?search=A%20test%20pressing&limit=10')).items.some(
          (value) => value.title === 'A test pressing',
        ),
      { timeout: 15000 },
    )
    .toBe(true);
  const primaryId = await page.evaluate(async () => {
    const items = await readCatalog('/api/v1/items?search=A%20test%20pressing&limit=10');
    const item = items.items.find((value) => value.title === 'A test pressing');
    localStorage.setItem('primary-music-item-id', item.id);
    return item.id;
  });
  const primaryItem = () => getJson(`/items/${primaryId}`);
  const referenceCopy = async () =>
    (await primaryItem()).specimens.find((value) => value.label === 'Reference copy');
  const curator = page.locator('.entry-page');
  await openEntry(page, primaryId, 'copies');
  await curator.getByRole('button', { name: 'Add a copy', exact: true }).click();
  const copyForm = curator.getByRole('form', { name: 'New copy' });
  await copyForm.getByLabel('Name', { exact: true }).fill('Reference copy');
  await copyForm.getByLabel('Condition').selectOption('excellent');
  await copyForm.getByLabel('Purchase details (private)').check();
  await copyForm.getByLabel('Purchase date').fill('2026-09-10');
  await copyForm.getByLabel('Store').fill('Synthetic browser fixture');
  await copyForm.getByLabel('Currency').fill('JPY');
  await copyForm.getByLabel('Price').fill('2400');
  await copyForm.getByLabel('Private notes').fill('Keep the obi with disc one.');
  await copyForm.getByRole('button', { name: 'Add copy', exact: true }).click();
  const copyRecord = curator.getByRole('article', { name: /Reference copy/ });
  await copyRecord.waitFor();
  assert.deepEqual(
    await (async () => {
      const copy = await referenceCopy();
      return [copy.condition, copy.private_notes ?? copy.notes, copy.acquisition.cost];
    })(),
    ['excellent', 'Keep the obi with disc one.', { currency: 'JPY', minor_units: 2400 }],
  );
  await copyRecord.getByRole('button', { name: 'Add part', exact: true }).click();
  let partForm = copyRecord.getByRole('form', { name: 'New part' });
  await partForm.getByLabel('Name', { exact: true }).fill('Disc 2');
  await partForm.getByLabel('Position').fill('2');
  await partForm.getByRole('button', { name: 'Save part', exact: true }).click();
  await copyRecord.locator('.part-position').first().waitFor();
  await copyRecord.getByRole('button', { name: 'Add part', exact: true }).click();
  partForm = copyRecord.getByRole('form', { name: 'New part' });
  await partForm.getByLabel('Name', { exact: true }).fill('Disc 1');
  await partForm.getByLabel('Position').fill('1');
  await partForm.getByRole('button', { name: 'Save part', exact: true }).click();
  await copyRecord.locator('.part-position').nth(1).waitFor();
  assert.deepEqual(await copyRecord.locator('.part-position').allTextContents(), ['1', '2']);
  await copyRecord.getByRole('button', { name: 'Lend this copy', exact: true }).click();
  const loanForm = copyRecord.getByRole('form', { name: 'Lend this copy' });
  await loanForm.getByLabel('Lent to').fill('Archive reviewer');
  await loanForm.getByLabel('Since').fill('2026-09-10');
  await loanForm.getByRole('button', { name: 'Lend', exact: true }).click();
  await copyRecord.getByRole('button', { name: 'Mark as returned', exact: true }).click();
  const returnForm = copyRecord.getByRole('form', { name: 'Mark as returned' });
  await returnForm.getByLabel('Returned on').fill('2026-09-11');
  await returnForm.getByRole('button', { name: 'Mark as returned', exact: true }).click();
  await expect
    .poll(async () =>
      ((await referenceCopy()).loans || []).map((loan) => [loan.contact, loan.returned_at]),
    )
    .toEqual([['Archive reviewer', '2026-09-11']]);
  await copyRecord.getByRole('button', { name: 'Lend this copy', exact: true }).waitFor();
  await copyRecord.getByRole('button', { name: 'Edit copy', exact: true }).click();
  const editCopy = curator.getByRole('form', { name: 'Edit Reference copy' });
  await editCopy.getByLabel('Private notes').fill('Draft survives a concurrent revision.');
  await page.evaluate(async () => {
    const item = await readCatalog(
      `/api/v1/items/${localStorage.getItem('primary-music-item-id')}`,
    );
    const command = {
      collection_id: item.collection_id,
      title: item.title,
      subtitle: 'Concurrent server edit',
      domain: { ...item.domain, payload: item.domain.payload || {} },
      identity: item.identity,
      translations: item.translations,
      identifiers: item.identifiers,
      wishlist: item.wishlist,
    };
    const response = await fetch(`/api/v1/items/${item.id}`, {
      method: 'PUT',
      headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
      body: JSON.stringify({ command, expected_revision: item.revision }),
    });
    if (!response.ok)
      throw new Error(`concurrent item edit: ${response.status} ${await response.text()}`);
  });
  await editCopy.getByRole('button', { name: 'Save copy', exact: true }).click();
  await curator.getByRole('alert').waitFor();
  await curator.getByRole('button', { name: 'Keep what I typed', exact: true }).waitFor();
  assert.equal(
    await editCopy.getByLabel('Private notes').inputValue(),
    'Draft survives a concurrent revision.',
  );
  await curator.getByRole('button', { name: 'Keep what I typed', exact: true }).click();
  await editCopy.getByRole('button', { name: 'Save copy', exact: true }).click();
  await editCopy.waitFor({ state: 'detached' });
  await expect(copyRecord).toContainText('Draft survives a concurrent revision.');
  await expect
    .poll(async () => {
      const copy = await referenceCopy();
      return copy.private_notes ?? copy.notes;
    })
    .toBe('Draft survives a concurrent revision.');
  assert.equal(
    (await primaryItem()).subtitle,
    'Concurrent server edit',
    'keeping the draft discarded the concurrent edit',
  );
  await page.setViewportSize({ width: 390, height: 844 });
  await page.screenshot({
    path: path.join(root, 'web/test-results/inventory-mobile.png'),
    fullPage: true,
  });
  await page.setViewportSize({ width: 1440, height: 1000 });
  // Synthetic one-pixel fixture; image decoding and real thumbnail bounds have separate Rust coverage.
  const png = Buffer.from(
    await page.evaluate(() => {
      const c = document.createElement('canvas');
      c.width = 160;
      c.height = 160;
      const ctx = c.getContext('2d');
      ctx.fillStyle = '#375e53';
      ctx.fillRect(0, 0, 160, 160);
      ctx.fillStyle = '#e5d69a';
      ctx.beginPath();
      ctx.arc(80, 80, 52, 0, Math.PI * 2);
      ctx.fill();
      ctx.fillStyle = '#375e53';
      ctx.beginPath();
      ctx.arc(80, 80, 12, 0, Math.PI * 2);
      ctx.fill();
      return c.toDataURL('image/png').split(',')[1];
    }),
    'base64',
  );
  await entryTab(page, 'attachments');
  // Two pictures added in one go, each named and set up before it is sent.
  const adding = curator.getByRole('region', { name: 'Add attachments' });
  await adding.locator('input[type=file]').setInputFiles([
    { name: 'archival.png', mimeType: 'image/png', buffer: png },
    { name: 'handling.png', mimeType: 'image/png', buffer: png },
  ]);
  const staged = adding.locator('.upload-row');
  await staged.nth(0).getByLabel('Description').fill('Archival cover');
  await staged.nth(0).getByLabel('Kind').selectOption('scan');
  await staged.nth(1).getByLabel('Description').fill('Temporary handling photo');
  await adding.getByRole('button', { name: 'Add 2 files', exact: true }).click();
  await expect(staged).toHaveCount(0);
  await expect
    .poll(async () =>
      (await primaryItem()).assets
        .map((asset) => [asset.alt_text, asset.kind, asset.visibility])
        .sort(),
    )
    .toEqual([
      ['Archival cover', 'scan', 'shared'],
      ['Temporary handling photo', 'photo', 'shared'],
    ]);
  const pictures = curator.getByRole('region', { name: 'Photos and scans' });
  const coverRecord = pictures.locator('.picture-card').filter({ hasText: 'Archival cover' });
  await coverRecord
    .getByRole('link', { name: 'Open Archival cover full size' })
    .locator('img')
    .waitFor();
  await coverRecord.getByRole('button', { name: 'Edit Archival cover', exact: true }).click();
  const metadataForm = coverRecord.getByRole('form', { name: 'Edit Archival cover' });
  await metadataForm.getByLabel('Description').fill('Private archival cover');
  await metadataForm.getByLabel('Who can see it').selectOption('curators');
  await metadataForm.getByRole('button', { name: 'Save', exact: true }).click();
  await coverRecord.getByText('Curators only').waitFor();
  await expect
    .poll(async () =>
      (await primaryItem()).assets
        .filter((asset) => asset.kind === 'scan')
        .map((asset) => [asset.alt_text, asset.visibility, asset.revision]),
    )
    .toEqual([['Private archival cover', 'curators', 2]]);
  // Deleting asks first, names the picture, and deletes only that one.
  await pictures
    .getByRole('button', { name: 'Delete Temporary handling photo', exact: true })
    .click();
  const confirmDelete = page.getByRole('dialog', { name: 'Delete “Temporary handling photo”?' });
  await confirmDelete.getByRole('button', { name: 'Delete', exact: true }).click();
  await confirmDelete.waitFor({ state: 'detached' });
  await expect(pictures.locator('.picture-card')).toHaveCount(1);
  await expect
    .poll(async () => (await primaryItem()).assets.map((asset) => asset.alt_text))
    .toEqual(['Private archival cover']);
  await expect(
    pictures.getByRole('heading', { name: 'Photos and scans' }),
    'focus was not moved after deleting a picture',
  ).toBeFocused();
  await page.setViewportSize({ width: 390, height: 844 });
  await coverRecord.scrollIntoViewIfNeeded();
  await page.screenshot({
    path: path.join(root, 'web/test-results/assets-mobile.png'),
    fullPage: true,
  });
  await page.setViewportSize({ width: 1440, height: 1000 });
  await openExpert(page);
  // The name, match and cover are on the Identity tab.
  const identityTab = () =>
    page.locator('nav.entry-tabs').getByRole('button', { name: 'Identity', exact: true });
  const showIdentity = async () => {
    if ((await identityTab().getAttribute('aria-current')) !== 'page') await identityTab().click();
  };
  await showIdentity();
  const metadataReview = page.getByRole('region', { name: 'Name, match and cover' });
  const nameField = (label) =>
    metadataReview
      .getByRole('region', { name: 'Name', exact: true })
      .getByLabel(label, { exact: true });
  // Runs one metadata/artwork lookup through the UI and returns its recorded resolution once the page has settled.
  async function runLookup(button) {
    const [response] = await Promise.all([
      page.waitForResponse(
        (response) =>
          response.request().method() === 'POST' &&
          response.url().endsWith('/metadata/resolutions'),
      ),
      button.click(),
    ]);
    assert.equal(response.status(), 202);
    const { job_id } = await response.json();
    await expect
      .poll(async () => (await getJson(`/jobs/${job_id}`)).state, { timeout: 30000 })
      .toBe('completed');
    await expect(metadataReview.locator('.metadata-job')).toHaveCount(0, { timeout: 30000 });
    await expect(metadataReview.getByRole('alert')).toHaveCount(0);
    const resolution = (await getJson(`/items/${primaryId}/metadata/resolutions`)).find(
      (value) => value.job.id === job_id,
    );
    assert.ok(resolution?.result, 'lookup completed without a recorded result');
    return resolution;
  }
  await expect(metadataReview).toBeVisible();
  assert.match(new URL(page.url()).pathname, /^\/entry\/[^/]+\/identity$/);
  const sourceSelect = metadataReview.getByRole('combobox', { name: 'Search method' });
  const clientCompletionCalls = [];
  page.on('request', (request) => {
    if (request.method() === 'POST' && request.url().includes('/metadata/acquisitions/complete'))
      clientCompletionCalls.push(request.url());
  });
  await metadataReview.getByRole('button', { name: 'Find possible albums', exact: true }).click();
  await page
    .getByRole('navigation', { name: 'Places' })
    .getByRole('button', { name: 'Library', exact: true })
    .click();
  await expect
    .poll(
      () =>
        page.evaluate(async () => {
          const id = localStorage.getItem('primary-music-item-id');
          return (await readCatalog(`/api/v1/items/${id}/metadata`, { busyAsNull: true }))
            ?.revision;
        }),
      { timeout: 30000 },
    )
    .toBe(1);
  const settled = await page.evaluate(
    async () =>
      await readCatalog(`/api/v1/items/${localStorage.getItem('primary-music-item-id')}/metadata`),
  );
  assert.equal(settled.revision, 1, 'accepted lookup did not resolve after leaving its page');
  assert.equal(
    settled.display.title.value,
    'A test pressing',
    'a text search overwrote a manual title',
  );
  assert.deepEqual(clientCompletionCalls, [], 'the browser composed metadata publication');
  await page
    .getByRole('navigation', { name: 'Places' })
    .getByRole('button', { name: 'Review', exact: true })
    .click();
  await page
    .getByRole('region', { name: 'Review', exact: true })
    .getByRole('switch', { name: /Also show nice-to-haves/ })
    .check();
  // A Review row's "Open the entry page" opens the entry page where its
  // first reason is fixed.
  await page
    .getByRole('button', { name: /^Open the entry page for A test pressing/ })
    .first()
    .click();
  await page.waitForURL((url) => url.pathname.startsWith('/entry/'));
  await showIdentity();
  await metadataReview
    .getByRole('checkbox', { name: 'Show text-search suggestions and earlier results' })
    .check();
  await metadataReview.locator('.candidate.current').first().waitFor();
  const japaneseCandidate = metadataReview.locator('.candidate').filter({ hasText: '試験盤' });
  await japaneseCandidate
    .getByRole('button', { name: 'Use this album release', exact: true })
    .click();
  await metadataReview.getByRole('button', { name: 'Use the match’s name', exact: true }).click();
  await expect(nameField('Title')).toHaveValue('試験盤');
  await sourceSelect.selectOption('custom-search');
  await metadataReview.getByLabel('Search value').fill('unmatched fixture');
  assert.equal(
    (
      await runLookup(
        metadataReview.getByRole('button', { name: 'Find possible albums', exact: true }),
      )
    ).result.outcome,
    'no_match',
  );
  assert.equal(
    await metadataReview.locator('.candidate.current').count(),
    0,
    'no-match lookup left automatic current candidates',
  );
  assert.equal(
    await metadataReview.locator('.candidate').count(),
    3,
    'no-match lookup lost selectable observation history',
  );
  await expect(metadataReview.locator('.candidate.in-use')).toHaveCount(1);
  await expect(metadataReview.locator('.candidate.in-use')).toContainText('試験盤');
  const titleAuthority = nameField('Title');
  await titleAuthority.fill('Draft survives metadata conflict');
  await page.evaluate(async () => {
    const id = localStorage.getItem('primary-music-item-id');
    const review = await readCatalog(`/api/v1/items/${id}/metadata`);
    const response = await fetch(`/api/v1/items/${id}/metadata`, {
      method: 'PUT',
      headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
      body: JSON.stringify({
        expected_revision: review.revision,
        change: {
          change: 'set_field_override',
          field: 'subtitle',
          value: 'Concurrent metadata edit',
          language: null,
        },
      }),
    });
    if (!response.ok)
      throw new Error(`concurrent metadata edit: ${response.status} ${await response.text()}`);
  });
  await metadataReview.getByRole('button', { name: 'Save name', exact: true }).click();
  await metadataReview.getByRole('alert').waitFor();
  assert.equal(await titleAuthority.inputValue(), 'Draft survives metadata conflict');
  await metadataReview.getByRole('button', { name: 'Save name', exact: true }).click();
  await metadataReview.getByRole('status').filter({ hasText: 'Name saved.' }).waitFor();
  await expect(metadataReview.getByRole('region', { name: 'Name', exact: true })).toContainText(
    'Typed by you',
  );
  await metadataReview.getByRole('button', { name: 'Use the match’s name', exact: true }).click();
  await expect(titleAuthority).toHaveValue('試験盤');
  await japaneseCandidate.getByRole('button', { name: 'Find cover art', exact: true }).click();
  await metadataReview.getByRole('button', { name: /Front cover/ }).waitFor();
  const providerPreview = metadataReview.getByRole('img', {
    name: 'Front cover preview',
    exact: true,
  });
  await providerPreview.scrollIntoViewIfNeeded();
  await page.waitForFunction(() => {
    const image = document.querySelector('img[alt="Front cover preview"]');
    return image?.complete && image.naturalWidth > 0;
  });
  const previewUrl = await providerPreview.getAttribute('src');
  await page.evaluate((url) => sessionStorage.setItem('artwork-preview-url', url), previewUrl);
  const previewChecks = await page.evaluate(async (url) => {
    const id = url.split('/')[4];
    const before = await readCatalog(`/api/v1/items/${id}`);
    const response = await fetch(url);
    const after = await readCatalog(`/api/v1/items/${id}`);
    const invalid = await fetch(url.replace('/9001/thumbnail', '/99999/thumbnail'));
    return {
      status: response.status,
      type: response.headers.get('content-type'),
      before: before.assets.map((asset) => asset.id),
      after: after.assets.map((asset) => asset.id),
      invalid: invalid.status,
    };
  }, previewUrl);
  assert.equal(previewChecks.status, 200);
  assert.equal(previewChecks.type, 'image/png');
  assert.equal(previewChecks.invalid, 404);
  assert.deepEqual(
    previewChecks.before,
    previewChecks.after,
    'preview archived an image before selection',
  );
  const selectedCover = await runLookup(
    metadataReview.getByRole('button', { name: /Front cover/ }),
  );
  assert.equal(selectedCover.stage, 'artwork_image');
  assert.equal(selectedCover.result.artwork_error ?? null, null);
  // An explicit release lookup produces a new version; artwork publication itself
  // must not depend on a second network request or change metadata selection.
  await sourceSelect.selectOption('custom-release');
  await metadataReview.getByLabel('Search value').fill(releaseIds.japanese);
  assert.equal(
    (
      await runLookup(
        metadataReview.getByRole('button', { name: 'Look up all album tracks', exact: true }),
      )
    ).result.outcome,
    'candidates',
  );
  const automaticChoice = metadataReview.getByRole('button', {
    name: 'Use automatic album matching',
    exact: true,
  });
  if (await automaticChoice.count()) await automaticChoice.click();
  await expect(nameField('Title')).toHaveValue('試験盤');
  await page.setViewportSize({ width: 390, height: 844 });
  await metadataReview.scrollIntoViewIfNeeded();
  await page.screenshot({
    path: path.join(root, 'web/test-results/metadata-mobile.png'),
    fullPage: true,
  });
  await page.setViewportSize({ width: 1440, height: 1000 });
  // Covers are used as soon as they are picked, so Review has nothing unsaved.
  await expect(metadataReview).toHaveAttribute('data-unsaved', 'false');
  await page
    .getByRole('navigation', { name: 'Places' })
    .getByRole('button', { name: 'Library', exact: true })
    .click();
  await page.getByRole('heading', { name: 'Library', exact: true }).waitFor();
  // Search is asynchronous: a fixed delay can inspect the cleared old scope.
  // Hold one actual response past the former 350 ms wait, then require its row.
  const matchingSearch = (url) =>
    url.pathname === '/api/v1/library' && url.searchParams.get('search') === '試験盤';
  let delayedMetadataSearch = false;
  await page.route(
    matchingSearch,
    async (route) => {
      delayedMetadataSearch = true;
      await new Promise((resolve) => setTimeout(resolve, 600));
      await route.continue();
    },
    { times: 1 },
  );
  const searched = page.waitForResponse(
    (response) => matchingSearch(new URL(response.url())) && response.ok(),
  );
  await page.getByRole('searchbox', { name: 'Search collection' }).fill('試験盤');
  await searched;
  await expect(
    page.locator('.collection-row'),
    'effective metadata was not searchable',
  ).toHaveCount(1);
  await expect(page.locator('.collection-row').first()).toContainText('試験盤');
  assert.equal(delayedMetadataSearch, true, 'metadata search must exercise a slow response');
  await page.getByRole('button', { name: 'Open 試験盤', exact: true }).click();
  await page.locator('h1#entry-title').waitFor();
  await showIdentity();
  await nameField('Title').fill('A test pressing');
  await nameField('Artist / edition').fill('Japan · CD');
  await metadataReview.getByRole('button', { name: 'Save name', exact: true }).click();
  await metadataReview.getByRole('status').filter({ hasText: 'Name saved.' }).waitFor();
  // Both saves have landed before leaving, so Review has nothing unsaved.
  await expect(metadataReview).toHaveAttribute('data-unsaved', 'false');
  await page
    .getByRole('navigation', { name: 'Places' })
    .getByRole('button', { name: 'Library', exact: true })
    .click();
  await page.getByRole('heading', { name: 'Library', exact: true }).waitFor();
  await page.getByRole('searchbox', { name: 'Search collection' }).fill('A test pressing');
  await page.locator('.collection-row').filter({ hasText: 'A test pressing' }).click();
  // A manual import (an upload not started from Add) is finished from its
  // work in Activity: choose the entry, then resume, review and save it.
  // Creates one through the API, sending only the first `sent` bytes of each
  // file, as an upload that stopped part way.
  // Imports created by the page so far, counted when each request is sent,
  // so a step that must not create one can check the count around it.
  let importsCreated = 0;
  page.on('request', (request) => {
    if (request.method() === 'POST' && new URL(request.url()).pathname === '/api/v1/imports')
      importsCreated++;
  });
  // The import the workspace was last opened on (openImportWork).
  let openedImport = null;
  const stageImport = (name, files, sent = Infinity) =>
    page.evaluate(
      async ({ id, name, files, sent }) => {
        const request = async (path, init = {}) => {
          const response = await fetch(`/api/v1${path}`, {
            ...init,
            headers: {
              'content-type': 'application/json',
              'idempotency-key': crypto.randomUUID(),
              ...init.headers,
            },
          });
          if (!response.ok) throw new Error(`${path}: ${response.status} ${await response.text()}`);
          return response.json();
        };
        const item = await request(`/items/${id}`, { method: 'GET' });
        const decoded = files.map((file) => ({
          name: file.name,
          bytes: Uint8Array.from(atob(file.base64), (c) => c.charCodeAt(0)),
        }));
        const staged = await request('/imports', {
          method: 'POST',
          body: JSON.stringify({
            collection_id: item.collection_id,
            package_name: name,
            files: decoded.map((file) => ({
              name: file.name,
              bytes: file.bytes.length,
              sha256: null,
            })),
          }),
        });
        for (const [index, file] of decoded.entries())
          for (let offset = 0; offset < Math.min(file.bytes.length, sent); offset += 4194304) {
            const end = Math.min(offset + 4194304, file.bytes.length, sent);
            const response = await fetch(
              `/api/v1/imports/${staged.id}/files/${index}?offset=${offset}`,
              {
                method: 'PUT',
                headers: { 'idempotency-key': crypto.randomUUID() },
                body: file.bytes.slice(offset, end),
              },
            );
            if (!response.ok)
              throw new Error(`upload: ${response.status} ${await response.text()}`);
          }
        return staged.id;
      },
      {
        id: primaryId,
        name,
        files: files.map((file) => ({ name: file.name, base64: file.buffer.toString('base64') })),
        sent,
      },
    );
  const importWork = page.getByRole('region', { name: 'Selected work' });
  const importWorkspace = importWork.getByRole('region', { name: 'Manual import' });
  async function openImportWork(id) {
    openedImport = id;
    await page.goto(
      new URL(`/activity?work=${encodeURIComponent(`import:${id}`)}`, page.url()).href,
    );
    await importWork.waitFor();
    const chooser = importWork.getByRole('region', { name: 'Destination entry' });
    await expect(chooser.or(importWorkspace).first()).toBeVisible();
    if (!(await importWorkspace.count())) {
      await chooser.getByRole('button', { name: 'Search existing entries', exact: true }).click();
      await chooser.getByLabel('Search existing entries').fill('A test pressing');
      await chooser
        .getByRole('button', { name: /A test pressing/ })
        .first()
        .click();
    }
    await importWorkspace.waitFor();
  }
  const uploadBytes = Buffer.alloc(4 * 1024 * 1024 + 17, 37);
  const interruptedId = await stageImport(
    'browser-disc',
    [{ name: 'browser-disc.bin', buffer: uploadBytes }],
    4194304,
  );
  // Resuming it, with the wrong file first and then the right one, must not
  // start another import.
  const createdBeforeResume = importsCreated;
  assert.equal((await getJson(`/imports/${interruptedId}`)).files[0].received_bytes, 4194304);
  // Search is retained on reload. Explicitly leave the old provider-title search
  // after overriding that title, so subsequent list selections use all entries.
  await page.getByRole('button', { name: 'Library', exact: true }).first().click();
  await page.getByRole('searchbox', { name: 'Search collection' }).fill('');
  await page.reload();
  await openImportWork(interruptedId);
  const resumeForm = importWorkspace.getByRole('form', { name: 'Resume upload' });
  await resumeForm.waitFor();
  // A same-name/same-size different source must not append a mixed master.
  await resumeForm.getByLabel('Original files').setInputFiles({
    name: 'browser-disc.bin',
    mimeType: 'application/octet-stream',
    buffer: Buffer.alloc(uploadBytes.length, 38),
  });
  await resumeForm.getByRole('button', { name: 'Resume upload', exact: true }).click();
  await page.waitForFunction(
    () => !document.querySelector('form[aria-label="Resume upload"] button')?.disabled,
  );
  const retained = await page.evaluate((id) => readCatalog(`/api/v1/imports/${id}`), interruptedId);
  assert.equal(retained.files[0].received_bytes, 4194304, 'mismatched source appended bytes');
  let lostFinalResponse = false;
  await page.route('**/api/v1/imports/*/files/*', async (route) => {
    if (
      !lostFinalResponse &&
      new URL(route.request().url()).searchParams.get('offset') === '4194304'
    ) {
      lostFinalResponse = true;
      const received = await route.fetch();
      assert.equal(received.status(), 200);
      await route.abort('failed');
    } else await route.continue();
  });
  let releasePrefix;
  const prefixHeld = new Promise((resolve) => {
    releasePrefix = resolve;
  });
  await page.route(
    '**/api/v1/imports/*/files/*?offset=0',
    async (route) => {
      await prefixHeld;
      await route.continue();
    },
    { times: 1 },
  );
  await resumeForm.getByLabel('Original files').setInputFiles({
    name: 'browser-disc.bin',
    mimeType: 'application/octet-stream',
    buffer: uploadBytes,
  });
  await resumeForm.getByRole('button', { name: 'Resume upload', exact: true }).click();
  await importWorkspace
    .getByRole('progressbar', { name: 'Checking uploaded files', exact: true })
    .waitFor();
  releasePrefix();
  const importState = () => getJson(`/imports/${interruptedId}`);
  const currentImport = async () => (openedImport ? getJson(`/imports/${openedImport}`) : null);
  await expect.poll(async () => (await importState()).phase, { timeout: 30000 }).toBe('analyzing');
  await expect(
    importWorkspace.getByRole('progressbar', { name: 'Checking uploaded files', exact: true }),
  ).toHaveCount(0);
  const resumed = await page.evaluate((id) => readCatalog(`/api/v1/imports/${id}`), interruptedId);
  assert.equal(resumed.files[0].received_bytes, uploadBytes.length);
  assert.equal(lostFinalResponse, true);
  await page.unroute('**/api/v1/imports/*/files/*');
  assert.equal(importsCreated, createdBeforeResume, 'resume created another Import');
  assert.match(await importWorkspace.textContent(), /browser-disc\.bin/);
  await importWorkspace.getByRole('button', { name: 'Check import', exact: true }).click();
  await importWorkspace.locator('.import-limitations li').first().waitFor();
  assert.ok(
    (await importState()).limitations.length > 0,
    'unrecognized upload reported no analysis limitations',
  );
  const reviewForm = importWorkspace.getByRole('form', { name: 'Check import' });
  await reviewForm.getByLabel('Leave unattached').check();
  await reviewForm.getByRole('button', { name: 'Save choices', exact: true }).click();
  await expect.poll(async () => !!(await importState()).review, { timeout: 30000 }).toBe(true);
  await importWorkspace.getByRole('button', { name: 'Save originals', exact: true }).click();
  await expect.poll(async () => (await importState()).phase, { timeout: 30000 }).toBe('published');
  await expect(
    importWorkspace.getByRole('button', { name: 'Save originals', exact: true }),
  ).toHaveCount(0);
  // The entry's page by its address, as a bookmark would open it.
  await openEntry(page, primaryId);
  await entryTab(page, 'copies');
  await copyRecord.getByRole('button', { name: 'Record that it’s gone', exact: true }).click();
  const disposalForm = copyRecord.getByRole('form', { name: 'Record that it’s gone' });
  await disposalForm.getByLabel('Something else').check();
  await disposalForm.getByLabel('Date', { exact: true }).fill('2026-09-12');
  await disposalForm
    .getByLabel('What happened', { exact: true })
    .fill('Synthetic lifecycle completion');
  page.once('dialog', (dialog) => dialog.accept());
  await disposalForm.getByRole('button', { name: 'Move to past copies', exact: true }).click();
  await expect
    .poll(async () => {
      const copy = await referenceCopy();
      return [
        copy.ownership.state,
        copy.ownership.date,
        (copy.loans || []).map((loan) => loan.returned_at),
      ];
    })
    .toEqual(['disposed', '2026-09-12', ['2026-09-11']]);
  await expect(copyRecord.getByRole('button', { name: 'Edit copy', exact: true })).toHaveCount(0);
  const conflictId = await stageImport('review-conflict', [
    { name: 'review-conflict.bin', buffer: Buffer.from('review conflict') },
  ]);
  await openImportWork(conflictId);
  await expect
    .poll(
      async () => {
        const value = await currentImport();
        return value && [value.files.map((file) => file.name), value.phase];
      },
      { timeout: 30000 },
    )
    .toEqual([['review-conflict.bin'], 'analyzing']);
  await importWorkspace.getByRole('button', { name: 'Check import', exact: true }).click();
  const conflictReview = importWorkspace.getByRole('form', { name: 'Check import' });
  await conflictReview.getByLabel(/Attach to A test pressing/).check();
  await conflictReview
    .getByRole('combobox', { name: 'Physical copy', exact: true })
    .selectOption({ label: 'Reference copy' });
  await conflictReview
    .getByRole('combobox', { name: 'Part', exact: true })
    .selectOption({ label: '1. Disc 1' });
  await conflictReview
    .getByRole('combobox', { name: 'Carrier', exact: true })
    .selectOption({ label: 'Disc 1' });
  const selectedCopy = await conflictReview
    .getByRole('combobox', { name: 'Physical copy', exact: true })
    .inputValue();
  const selectedPart = await conflictReview
    .getByRole('combobox', { name: 'Part', exact: true })
    .inputValue();
  const selectedCarrier = await conflictReview
    .getByRole('combobox', { name: 'Carrier', exact: true })
    .inputValue();
  await page.evaluate(async () => {
    const item = await readCatalog(
      `/api/v1/items/${localStorage.getItem('primary-music-item-id')}`,
    );
    const command = {
      collection_id: item.collection_id,
      title: item.title,
      subtitle: 'Changed during import review',
      domain: { ...item.domain, payload: item.domain.payload || {} },
      identity: item.identity,
      translations: item.translations,
      identifiers: item.identifiers,
      wishlist: item.wishlist,
    };
    const response = await fetch(`/api/v1/items/${item.id}`, {
      method: 'PUT',
      headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
      body: JSON.stringify({ command, expected_revision: item.revision }),
    });
    if (!response.ok)
      throw new Error(`stale review fixture: ${response.status} ${await response.text()}`);
  });
  await conflictReview.getByRole('button', { name: 'Save choices', exact: true }).click();
  await importWorkspace.getByRole('alert').waitFor();
  assert.notEqual(
    (await currentImport()).expected_item_revision,
    (await primaryItem()).revision,
    'a review against a stale entry revision was accepted',
  );
  await expect(conflictReview).toHaveCount(1);
  assert.equal(
    await conflictReview.getByRole('combobox', { name: 'Physical copy', exact: true }).inputValue(),
    selectedCopy,
  );
  assert.equal(
    await conflictReview.getByRole('combobox', { name: 'Part', exact: true }).inputValue(),
    selectedPart,
  );
  assert.equal(
    await conflictReview.getByRole('combobox', { name: 'Carrier', exact: true }).inputValue(),
    selectedCarrier,
  );
  await conflictReview.getByRole('button', { name: 'Save choices', exact: true }).click();
  await expect(conflictReview).toHaveCount(0);
  const savedConflictImport = await currentImport();
  assert.equal(savedConflictImport.expected_item_revision, (await primaryItem()).revision);
  assert.equal(savedConflictImport.review.association.carrier_id, selectedCarrier);
  await page.reload();
  await openImportWork(conflictId);
  const restoredCurator = page.locator('.entry-page');
  const restoredImport = importWorkspace;
  await restoredImport.getByRole('button', { name: 'Edit choices', exact: true }).waitFor();
  await expect(restoredImport.getByRole('form', { name: 'Check import' })).toHaveCount(0);
  await restoredImport.getByRole('button', { name: 'Edit choices', exact: true }).click();
  const savedReview = restoredImport.getByRole('form', { name: 'Check import' });
  assert.equal(
    await savedReview.getByRole('combobox', { name: 'Carrier', exact: true }).inputValue(),
    selectedCarrier,
    'saved association was lost when editing review',
  );
  const conflictImport = (await currentImport()).id;
  await savedReview.getByRole('button', { name: 'Save choices', exact: true }).click();
  await expect(savedReview).toHaveCount(0);
  await expect(restoredImport.getByRole('alert')).toHaveCount(0);
  assert.equal(
    (await getJson(`/imports/${conflictImport}`)).review.association.carrier_id,
    selectedCarrier,
  );
  await restoredImport.getByRole('button', { name: 'Save originals', exact: true }).click();
  await expect
    .poll(async () => (await getJson(`/imports/${conflictImport}`)).phase, { timeout: 30000 })
    .toBe('published');
  await expect(
    restoredImport.getByRole('button', { name: 'Save originals', exact: true }),
  ).toHaveCount(0);
  const cueBytes = Buffer.from(
    'FILE "disc.bin" BINARY\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    INDEX 01 00:03:00\n',
  );
  const pcmBytes = Buffer.alloc(frames * 4);
  for (let index = 0; index < frames; index++) pcmBytes[index * 4] = 1;
  const cdStaged = await stageImport('disc', [
    { name: 'disc.cue', buffer: cueBytes },
    { name: 'disc.bin', buffer: pcmBytes },
  ]);
  await openImportWork(cdStaged);
  await restoredImport.getByRole('button', { name: 'Check import', exact: true }).click();
  const cdReview = restoredImport.getByRole('form', { name: 'Check import' });
  await cdReview.waitFor();
  await cdReview.getByLabel('Attach to A test pressing').check();
  await cdReview.getByRole('button', { name: 'Save choices', exact: true }).click();
  await restoredImport.getByRole('button', { name: 'Save originals', exact: true }).click();
  const cdImport = (await currentImport()).id;
  assert.notEqual(cdImport, conflictImport);
  await expect
    .poll(async () => (await getJson(`/imports/${cdImport}`)).phase, { timeout: 30000 })
    .toBe('published');
  await expect(
    restoredImport.getByRole('button', { name: 'Save originals', exact: true }),
  ).toHaveCount(0);
  // The CD import is on the entry's Files tab, with which album disc it is;
  // its tracks are on Overview.
  await openEntry(page, primaryId, 'files');
  const cdImportCard = restoredCurator
    .locator('.entry-import')
    .filter({ has: page.locator('a', { hasText: /^disc\.cue$/ }) });
  await cdImportCard.locator('.disc-status').first().waitFor();
  await expect
    .poll(async () =>
      (await getJson(`/items/${primaryId}/music-disc-coverage`)).sources.some(
        (source) => source.track_count === 2,
      ),
    )
    .toBe(true);
  // An import without a recorded CD layout can be inspected under Expert checks.
  const structureChecks = await openExpert(page);
  await expect(
    structureChecks.locator('option', { hasText: 'Inspect CD structure' }),
    'missing structure lacks a next action',
  ).not.toHaveCount(0);
  await entryTab(page, 'overview');
  await expect(
    restoredCurator.getByRole('region', { name: 'Album tracks' }).locator('.music-track'),
  ).toHaveCount(2);
  const musicItemId = await page.evaluate(() => localStorage.getItem('primary-music-item-id'));
  // A release-ID lookup must apply track names before a Disc ID is registered.
  const submissionOriginalChoice = await page.evaluate(async (id) => {
    const review = await readCatalog(`/api/v1/items/${id}/metadata`);
    return review.authority.selected_candidate ?? review.display.candidate;
  }, musicItemId);
  const submissionReleaseId = '66666666-6666-4666-8666-666666666666';
  const submissionRelease = {
    ...release(submissionReleaseId, 'Unregistered CD fixture', 'en', ''),
    media: [
      { ...fixtureMedium('unused', 0, ['Unregistered opening', 'Unregistered finale']), discs: [] },
    ],
  };
  releases.push(submissionRelease);
  const submissionCollection = await page.evaluate(
    async (id) => (await readCatalog(`/api/v1/items/${id}`)).collection_id,
    musicItemId,
  );
  await page.getByRole('button', { name: '‹ Library', exact: true }).click();
  await page.goto(
    `https://localhost:${port}/entry/${musicItemId}/identity?collection=${submissionCollection}`,
  );
  const submissionReview = page.getByRole('region', { name: 'Identity', exact: true });
  await submissionReview
    .getByRole('combobox', { name: 'Search method' })
    .selectOption('custom-release');
  await submissionReview.getByLabel('Search value').fill(submissionReleaseId);
  await submissionReview
    .getByRole('button', { name: 'Look up all album tracks', exact: true })
    .click();
  // A release looked up by its ID matches by identifier, so it is put in use
  // without a further choice.
  const submissionCandidate = submissionReview
    .locator('article.candidate[aria-label="Chosen match"]')
    .filter({ has: page.getByText('Unregistered CD fixture', { exact: true }) });
  await expect(submissionCandidate).toBeVisible();
  await expect(
    submissionCandidate.getByRole('button', { name: 'Use this album release', exact: true }),
  ).toHaveCount(0);
  async function openSubmissionTracks() {
    await page.goto(`https://localhost:${port}/?collection=${submissionCollection}`);
    await page.getByRole('button', { name: 'Open A test pressing', exact: true }).click();
    await openEntry(page, null, 'overview');
  }
  const submissionLink = submissionCandidate.getByRole('link', {
    name: 'Submit Disc ID to MusicBrainz',
    exact: true,
  });
  await expect(submissionLink).toHaveCount(1); // Only the complete CD source, never the uninspected original.
  const submissionUrl = new URL(await submissionLink.getAttribute('href'));
  assert.equal(submissionUrl.origin, 'https://musicbrainz.org');
  assert.equal(submissionUrl.pathname, '/cdtoc/attach');
  assert.equal(submissionUrl.searchParams.get('filter-release.query'), submissionReleaseId);
  assert.equal(submissionUrl.searchParams.get('toc'), '1 2 601 150 375');
  await page.setViewportSize({ width: 390, height: 844 });
  await submissionLink.scrollIntoViewIfNeeded();
  await page.screenshot({
    path: path.join(root, 'web/test-results/disc-id-submission-mobile.png'),
    fullPage: true,
  });
  await page.setViewportSize({ width: 1440, height: 1000 });
  // Follow the real link, intercepting only the external destination so no live edit is entered.
  await page.context().route('https://musicbrainz.org/cdtoc/attach?**', (route) =>
    route.fulfill({
      contentType: 'text/html',
      body: '<title>MusicBrainz submission destination</title>',
    }),
  );
  const popupPromise = page.waitForEvent('popup');
  await submissionLink.click();
  const submissionPopup = await popupPromise;
  await submissionPopup.waitForLoadState();
  assert.equal(new URL(submissionPopup.url()).searchParams.get('toc'), '1 2 601 150 375');
  await submissionPopup.close();
  await page.context().unroute('https://musicbrainz.org/cdtoc/attach?**');
  // Metadata exposes the action without visiting the collapsed disc details.
  await expect(
    submissionReview.getByRole('link', { name: 'Submit Disc ID to MusicBrainz', exact: true }),
  ).toHaveCount(1);
  // Coverage for another release must not expose its submission links here.
  const coveragePath = `**/api/v1/items/${musicItemId}/music-disc-coverage`;
  await page.route(coveragePath, async (route) => {
    const response = await route.fetch();
    const coverage = await response.json();
    await route.fulfill({ json: { ...coverage, release_id: releaseIds.english } });
  });
  await expect(submissionLink).toHaveCount(0, { timeout: 10000 });
  await page.unroute(coveragePath);
  await expect(submissionLink).toHaveCount(1, { timeout: 10000 });
  await openSubmissionTracks();
  await expect(
    restoredCurator
      .getByRole('region', { name: 'Album tracks' })
      .getByText(/Unregistered opening$/),
  ).toBeVisible();
  await expect(
    restoredCurator.getByRole('region', { name: 'Album tracks' }).getByText(/Unregistered finale$/),
  ).toBeVisible();
  await expect(
    restoredCurator.getByRole('link', { name: 'Submit Disc ID to MusicBrainz', exact: true }),
  ).toHaveCount(0);
  const registeredDisc = await page.evaluate(
    async (id) =>
      (await readCatalog(`/api/v1/items/${id}/music-disc-coverage`)).sources.find(
        (source) => source.recorded_disc_id,
      )?.recorded_disc_id,
    musicItemId,
  );
  assert.ok(registeredDisc);
  submissionRelease.media[0].discs = [
    { id: registeredDisc, 'offset-count': 2, offsets: [150, 375], sectors: 601 },
  ];
  await page.getByRole('button', { name: '‹ Library', exact: true }).click();
  await page.goto(
    `https://localhost:${port}/entry/${musicItemId}/identity?collection=${submissionCollection}`,
  );
  await submissionReview
    .locator('article.candidate')
    .filter({ has: page.getByText('Unregistered CD fixture', { exact: true }) })
    .getByRole('button', { name: 'Refresh release and tracks', exact: true })
    .click();
  await expect
    .poll(
      () =>
        page.evaluate(
          async (id) =>
            (
              await readCatalog(`/api/v1/items/${id}/music-disc-coverage`, { busyAsNull: true })
            )?.sources.find((source) => source.recorded_disc_id)?.musicbrainz_submission_toc,
          musicItemId,
        ),
      { timeout: 30000 },
    )
    .toBeNull();
  await expect(
    submissionReview.getByRole('link', { name: 'Submit Disc ID to MusicBrainz', exact: true }),
  ).toHaveCount(0);
  await openSubmissionTracks();
  await expect(
    restoredCurator
      .getByRole('region', { name: 'Album tracks' })
      .getByText(/Unregistered opening$/),
  ).toBeVisible();
  releases.splice(releases.indexOf(submissionRelease), 1);
  // Restore this shared smoke fixture before the independent playback journey.
  await page.evaluate(
    async ({ id, candidate }) => {
      const review = await readCatalog(`/api/v1/items/${id}/metadata`);
      const response = await fetch(`/api/v1/items/${id}/metadata`, {
        method: 'PUT',
        headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
        body: JSON.stringify({
          expected_revision: review.revision,
          change: candidate
            ? { change: 'select_candidate', candidate }
            : { change: 'clear_selected_candidate' },
        }),
      });
      if (!response.ok)
        throw Error(`restore metadata fixture: ${response.status} ${await response.text()}`);
    },
    { id: musicItemId, candidate: submissionOriginalChoice },
  );
  await page.getByRole('button', { name: '‹ Library', exact: true }).click();
  await page.getByRole('button', { name: 'Open A test pressing', exact: true }).click();
  await openEntry(page, null, 'files');
  const cdCurator = page.locator('.entry-page');
  const cdDocket = cdCurator
    .locator('.entry-import')
    .filter({ has: page.locator('a', { hasText: /^disc\.cue$/ }) });
  await cdDocket.waitFor();
  const cdCheck = cdDocket.getByRole('region', { name: 'AccurateRip' });
  // The check control is idle again and reports no failure once the browser has caught up with the finished check.
  const cdCheckSettled = async () => {
    await expect(cdCheck.getByRole('button', { name: 'Check now', exact: true })).toBeEnabled({
      timeout: 15000,
    });
    await expect(cdCheck.getByRole('alert')).toHaveCount(0);
  };
  const verifiedChecks = async () =>
    (await getJson(`/items/${primaryId}/accuraterip-checks`)).filter(
      (check) =>
        check.job.state === 'completed' &&
        check.result?.discs.some((disc) => disc.status === 'verified'),
    ).length;
  // One command owns structure, acquisition and checksum comparison.
  await page.evaluate(async () => {
    const id = new URL(location.href).searchParams.get('item') || location.pathname.split('/')[2];
    const item = await readCatalog('/api/v1/items/' + id);
    const value = await readCatalog(`/api/v1/collections/${item.collection_id}/cd-settings`);
    const response = await fetch(`/api/v1/collections/${item.collection_id}/cd-settings`, {
      method: 'PUT',
      headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
      body: JSON.stringify({
        expected_revision: value.revision,
        check_accuraterip_on_ingest: false,
        maximum_offset: 0,
      }),
    });
    if (!response.ok) throw Error(await response.text());
    return { collection: item.collection_id };
  });
  await cdDocket.getByRole('button', { name: 'Check now', exact: true }).click();
  await expect.poll(verifiedChecks, { timeout: 30000 }).toBe(1);
  await cdCheckSettled();
  // Per-track outcomes come from the recorded verification, not the rendered summary.
  const verification = await page.evaluate(async (id) => {
    const item = await readCatalog(`/api/v1/items/${id}`);
    const find = (value) => {
      if (!value || typeof value !== 'object') return undefined;
      if (value.result === 'audio_verification' && value.verification) return value.verification;
      for (const entry of Object.values(value)) {
        const found = find(entry);
        if (found) return found;
      }
      return undefined;
    };
    for (const capture of item.captures)
      for (const representation of capture.representations) {
        const found = find(
          await readCatalog(
            `/api/v1/captures/${capture.id}/operations?representation_id=${representation.id}&limit=100`,
          ),
        );
        if (found) return found;
      }
    return null;
  }, primaryId);
  assert.ok(verification, 'no recorded AccurateRip verification');
  assert.deepEqual(
    verification.tracks.map((track) => [track.position, track.status]),
    [
      [1, 'verified'],
      [2, 'verified'],
    ],
  );
  assert.ok(
    verification.tracks.every((track) =>
      track.checksums.some((checksum) => checksum.confidence === 17),
    ),
    'database confidence was not recorded',
  );
  // Each original keeps its own AccurateRip result.
  const checkedAlbumId = await page.evaluate(
    () => new URL(location.href).searchParams.get('item') || location.pathname.split('/')[2],
  );
  const checkedAlbum = await page.evaluate(
    (id) => readCatalog('/api/v1/items/' + id),
    checkedAlbumId,
  );
  assert.equal(checkedAlbum.accuraterip.filter((check) => check.status === 'verified').length, 1);
  assert.ok(
    checkedAlbum.accuraterip.some((check) => check.status === null),
    'the unchecked original must not acquire the other disc’s result',
  );
  await page.getByRole('button', { name: '‹ Library', exact: true }).click();
  await page
    .getByRole('navigation', { name: 'Places' })
    .getByRole('button', { name: 'Library', exact: true })
    .click();
  // A checked album's row shows no status; its checks are on the entry's Files tab.
  await page.locator(`[data-item-id="${checkedAlbumId}"]`).click();
  await expect(cdCurator).toBeVisible();
  await entryTab(page, 'files');
  await expect(
    cdCurator
      .getByRole('region', { name: 'AccurateRip' })
      .getByRole('button', { name: 'Check now', exact: true })
      .first(),
  ).toBeVisible();
  await page.getByRole('button', { name: '‹ Library', exact: true }).click();
  await page.locator(`[data-item-id="${checkedAlbumId}"]`).click();
  await openEntry(page, null);
  await entryTab(page, 'attachments');
  assert.equal(
    await cdCurator
      .getByRole('link', { name: 'Open Private archival cover full size', exact: true })
      .count(),
    1,
    'music analysis displaced a picture from the Attachments tab',
  );
  await entryTab(page, 'files');
  if (hasFlac) {
    // Extra formats on the Files tab: one line per format, made for the whole album.
    const preparation = cdCurator.getByRole('region', { name: 'Extra formats' });
    await preparation.waitFor();
    const inventoryRevision = await page.evaluate(async () => {
      const id = localStorage.getItem('primary-music-item-id');
      return (await readCatalog(`/api/v1/items/${id}`)).revision;
    });
    await preparation.getByLabel('Add a format').selectOption('flac');
    await preparation.getByRole('button', { name: 'Add', exact: true }).click();
    const albumBatch = preparation.getByRole('listitem', { name: 'FLAC' });
    await expect
      .poll(
        async () =>
          (await getJson(`/items/${primaryId}/music-preparation-batches`)).some(
            (batch) =>
              batch.members.length === 2 &&
              batch.succeeded === 2 &&
              batch.queued === 0 &&
              batch.running === 0,
          ),
        { timeout: 30000 },
      )
      .toBe(true);
    await expect(albumBatch).toContainText('2 of 2 tracks');
    await expect(
      albumBatch.getByRole('button', { name: 'Finish' }),
      'completed album still offers preparation',
    ).toHaveCount(0);
    await entryTab(page, 'overview');
    const prepared = cdCurator
      .getByRole('region', { name: 'Album tracks' })
      .getByRole('link', { name: /FLAC/ });
    await prepared.nth(1).waitFor();
    assert.equal(await prepared.count(), 2);
    const hrefs = await prepared.evaluateAll((links) =>
      links.map((link) => link.getAttribute('href')),
    );
    assert.ok(hrefs.every((href) => href?.startsWith('/api/v1/items/')));
    const media = await page.evaluate(async (href) => {
      const full = await fetch(href);
      const bytes = new Uint8Array(await full.arrayBuffer());
      const partial = await fetch(href, { headers: { Range: 'bytes=0-3' } });
      return {
        status: full.status,
        length: bytes.length,
        magic: String.fromCharCode(...bytes.slice(0, 4)),
        etag: full.headers.get('etag'),
        partialStatus: partial.status,
        partialLength: (await partial.arrayBuffer()).byteLength,
      };
    }, hrefs[0]);
    assert.equal(media.status, 200);
    assert.equal(media.magic, 'fLaC');
    assert.ok(media.length > 4);
    assert.match(media.etag, /^"[0-9a-f]{64}"$/);
    assert.equal(media.partialStatus, 206);
    assert.equal(media.partialLength, 4);
    await page.evaluate(
      (values) => sessionStorage.setItem('prepared-flac-urls', JSON.stringify(values)),
      hrefs,
    );
    assert.equal(
      await page.evaluate(async () => {
        const id = localStorage.getItem('primary-music-item-id');
        return (await readCatalog(`/api/v1/items/${id}`)).revision;
      }),
      inventoryRevision,
      'preparation unexpectedly needed an inventory revision',
    );
    // The compact track list is the entry page's Overview.
    const refreshedPlayer = cdCurator.getByRole('region', { name: 'Album tracks' });
    await refreshedPlayer.getByRole('link', { name: /FLAC/ }).nth(1).waitFor();
    await expect(
      refreshedPlayer.getByRole('region', { name: 'Album discs', includeHidden: true }),
    ).toBeHidden();
    await expect(
      page.getByRole('heading', { name: 'Stored files', exact: true, includeHidden: true }),
    ).toBeHidden();
    await page.reload();
    await refreshedPlayer.getByRole('link', { name: /FLAC/ }).nth(1).waitFor();
    await page
      .getByRole('navigation', { name: 'Places' })
      .getByRole('button', { name: 'Library', exact: true })
      .click();
    await page.locator('.collection-scope summary').click();
    await page.getByRole('button', { name: 'Shelf & stereo', exact: true }).click();
    const pressingRow = page.locator('.collection-entry').filter({ hasText: 'A test pressing' });
    if (
      (await pressingRow.locator('button.collection-row').getAttribute('aria-expanded')) !== 'true'
    )
      await pressingRow.locator('button.collection-row').click();
    await pressingRow
      .getByRole('region', { name: 'Tracks of A test pressing', exact: true })
      .locator('.row-track')
      .nth(1)
      .waitFor();
    await openEntry(page, null);
    await cdCurator.waitFor();
    await entryTab(page, 'overview');
    await cdCurator
      .getByRole('region', { name: 'Album tracks' })
      .locator('.music-track')
      .first()
      .waitFor();
  }
  // The entry's page by its address, as a bookmark would open it.
  await openEntry(page, primaryId);
  await openExpert(page);

  const visibleDocket = cdCurator
    .getByRole('region', { name: 'Album file checks' })
    .locator('.import-docket')
    .first();
  await visibleDocket.waitFor();
  await page.evaluate(async (importId) => {
    const jobs = await readCatalog('/api/v1/jobs?limit=1');
    sessionStorage.setItem('owner-import-id', importId || '');
    sessionStorage.setItem('owner-job-id', jobs.items[0].id);
  }, openedImport);
  await page.getByRole('button', { name: '‹ Library', exact: true }).click();
  if (hasFlac) {
    const playbackPassword = randomBytes(24).toString('hex');
    const playbackFixture = await page.evaluate(async (password) => {
      const request = async (path, init = {}) => {
        const needsKey = init.method && init.method !== 'GET' && !path.startsWith('/auth/');
        const response = await fetch(`/api/v1${path}`, {
          ...init,
          headers: {
            ...(init.body ? { 'content-type': 'application/json' } : {}),
            ...(needsKey ? { 'idempotency-key': crypto.randomUUID() } : {}),
            ...init.headers,
          },
        });
        if (!response.ok) throw new Error(`${path}: ${response.status} ${await response.text()}`);
        return response.status === 204 ? undefined : response.json();
      };
      const collection = (await request('/collection-search?limit=100')).items.find(
        (value) => value.binding.state === 'assigned' && value.binding.module === 'org.junk.music',
      );
      const created = await request('/admin/users', {
        method: 'POST',
        body: JSON.stringify({ username: 'playback-viewer', password, administrator: false }),
      });
      await request('/admin/grants', {
        method: 'POST',
        body: JSON.stringify({
          collection_id: collection.id,
          user_id: created.user_id,
          role: 'viewer',
        }),
      });
      return { collectionId: collection.id, itemId: localStorage.getItem('primary-music-item-id') };
    }, playbackPassword);
    const playbackContext = await browser.newContext({
      storageState: await context.storageState(),
      ignoreHTTPSErrors: true,
      viewport: { width: 1100, height: 900 },
    });
    await playbackContext.clearCookies();
    playbackContext.setDefaultTimeout(30000);
    const playbackPage = await playbackContext.newPage();
    const playbackErrors = [];
    playbackPage.on('pageerror', (error) => playbackErrors.push(error.message));
    await playbackPage.goto(`https://localhost:${port}`);
    await playbackPage.evaluate(
      async ({ username, password }) => {
        const response = await fetch('/api/v1/auth/login', {
          method: 'POST',
          headers: { 'content-type': 'application/json' },
          body: JSON.stringify({ username, password, device_name: 'Playback qualification' }),
        });
        if (!response.ok)
          throw new Error(`viewer login: ${response.status} ${await response.text()}`);
      },
      { username: 'playback-viewer', password: playbackPassword },
    );
    await playbackPage.reload();
    await playbackPage.locator('.collection-scope summary').click();
    await playbackPage.getByRole('button', { name: 'Shelf & stereo', exact: true }).click();
    await playbackPage.getByRole('button', { name: 'Open A test pressing', exact: true }).click();
    await playbackPage.locator('h1#entry-title').waitFor();
    const player = playbackPage.getByRole('region', { name: 'Music player' });
    assert.equal(await player.count(), 0, 'an empty queue shows no player bar');
    const album = playbackPage.getByRole('region', { name: 'Album tracks' });
    const viewerArtwork = playbackPage
      .locator('.entry-page')
      .getByRole('img', { name: /Cover Art Archive image/ });
    await viewerArtwork.waitFor();
    assert.equal(
      await viewerArtwork.count(),
      1,
      'viewer player did not receive the shared effective artwork',
    );
    assert.equal(
      await player.getByRole('button', { name: /Prepare/ }).count(),
      0,
      'viewer player exposed derivative preparation',
    );
    assert.equal(
      await playbackPage.evaluate(() =>
        performance
          .getEntriesByType('resource')
          .some((entry) => entry.name.endsWith('/curation.js')),
      ),
      false,
      'viewer player imported the curation bundle',
    );
    // A viewer on the browsing address still gets the stored files to download and the recorded checks, read-only.
    await playbackPage
      .locator('.entry-tabs')
      .getByRole('button', { name: 'Files', exact: true })
      .click();
    const savedFiles = playbackPage.getByRole('region', { name: 'Saved files' });
    await savedFiles.getByRole('link').first().waitFor();
    const listed = await savedFiles
      .getByRole('link')
      .evaluateAll((links) => links.map((link) => link.getAttribute('href')));
    assert.ok(listed.length > 0);
    assert.deepEqual(
      await playbackPage.evaluate(
        async (urls) =>
          Promise.all(
            urls.map(async (url) => {
              const response = await fetch(url, { headers: { range: 'bytes=0-0' } });
              await response.body?.cancel();
              return response.ok;
            }),
          ),
        listed,
      ),
      listed.map(() => true),
      'a file listed for the viewer could not be downloaded',
    );
    const recorded = playbackPage.getByRole('region', {
      name: 'Recorded checks on this entry',
      exact: true,
    });
    await recorded.locator('.evidence').first().waitFor();
    assert.equal(await recorded.getByRole('alert').count(), 0);
    assert.equal(
      await playbackPage.getByRole('button', { name: 'Delete files…' }).count(),
      0,
      'the viewer Files tab offered a curator action',
    );
    assert.equal(
      await playbackPage.evaluate(() =>
        performance
          .getEntriesByType('resource')
          .some((entry) => entry.name.endsWith('/curation.js')),
      ),
      false,
      'the viewer Files tab imported the curation bundle',
    );
    await playbackPage
      .locator('.entry-tabs')
      .getByRole('button', { name: 'Overview', exact: true })
      .click();
    await album.waitFor();
    const expected = await playbackPage.evaluate(async (id) => {
      const rows = await readCatalog(`/api/v1/items/${id}/music-tracks`);
      return rows
        .filter((row) => row.profile.codec === 'flac' && row.state.status === 'available')
        .map((row) => ({
          position: row.track_position,
          representation: row.state.representation_id,
          capture: row.capture_id,
          source: row.source_representation_id,
        }));
    }, playbackFixture.itemId);
    assert.equal(expected.length, 2);
    assert.equal(
      new Set(expected.map((row) => `${row.capture}/${row.source}`)).size,
      1,
      'fixture unexpectedly crossed disc queue boundaries',
    );
    await expect(album.locator('.music-disc')).toHaveCount(1);
    await expect(album.locator('.music-track')).toHaveCount(2);
    assert.equal(
      await album.locator('.music-track').nth(0).getAttribute('data-representation-id'),
      expected[0].representation,
    );
    assert.equal(
      await album.locator('.music-track').nth(1).getAttribute('data-representation-id'),
      expected[1].representation,
    );
    await playbackPage.evaluate(() => {
      window.savedCanPlayType = HTMLMediaElement.prototype.canPlayType;
      HTMLMediaElement.prototype.canPlayType = () => '';
    });
    await clickAction(album, 'Refresh tracks');
    await album.getByRole('button', { name: 'About FLAC playback', exact: true }).first().waitFor();
    assert.equal(await player.count(), 0, 'the player bar appeared with nothing queued');
    assert.equal(
      await album.getByRole('link', { name: /FLAC/ }).count(),
      2,
      'unsupported browser lost download fallback',
    );
    await playbackPage.evaluate(() => {
      HTMLMediaElement.prototype.canPlayType = window.savedCanPlayType;
      delete window.savedCanPlayType;
    });
    await clickAction(album, 'Refresh tracks');
    // The album's disc list is not known, so the header refuses the whole album
    // with the server's reason; each track still queues on its own, in order.
    await playbackPage
      .locator('.entry-actions')
      .getByRole('button', { name: 'Add to queue', exact: true })
      .click();
    await expect(playbackPage.locator('.entry-actions [role=alert]')).toContainText(
      'Play single tracks',
    );
    for (const index of [0, 1])
      await clickAction(album.locator('.music-track').nth(index), 'Add to queue');
    // A queue with nothing playing shows only its buttons; Show queue opens the bar.
    await playbackPage.getByRole('button', { name: 'Show queue', exact: true }).click();
    await player.waitFor();
    const codec = await player.locator('audio').evaluate((element) => ({
      support: element.canPlayType('audio/flac'),
      agent: navigator.userAgent,
    }));
    assert.notEqual(codec.support, '', 'target browser did not report FLAC decoding support');
    await player.getByRole('button', { name: 'Play', exact: true }).click();
    await playbackPage.waitForFunction(() => {
      const audio = document.querySelector('.music-player audio');
      return audio && !audio.paused && audio.readyState >= 2 && audio.currentTime > 0.1;
    });
    assert.equal(
      await player.locator('audio').getAttribute('data-representation-id'),
      expected[0].representation,
      'playback did not bind the first immutable track',
    );
    await player.getByRole('button', { name: 'Pause', exact: true }).click();
    const pausedAt = await player
      .locator('audio')
      .evaluate((element) => ({ paused: element.paused, time: element.currentTime }));
    assert.equal(pausedAt.paused, true);
    await playbackPage.waitForTimeout(250);
    assert.ok(
      Math.abs(
        (await player.locator('audio').evaluate((element) => element.currentTime)) - pausedAt.time,
      ) < 0.08,
      'paused media kept advancing',
    );
    await player.getByRole('button', { name: 'Play', exact: true }).click();
    await playbackPage.waitForFunction((time) => {
      const audio = document.querySelector('.music-player audio');
      return audio && !audio.paused && audio.currentTime > time + 0.1;
    }, pausedAt.time);
    const seek = player.getByRole('slider', { name: 'Seek in Track 01' });
    await seek.fill('1.5');
    await playbackPage.waitForFunction(() => {
      const audio = document.querySelector('.music-player audio');
      return audio && audio.currentTime >= 1.4 && audio.currentTime <= 2.2;
    });
    await player.getByRole('button', { name: 'Next track' }).click();
    await playbackPage.waitForFunction((id) => {
      const audio = document.querySelector('.music-player audio');
      return audio?.dataset.representationId === id && !audio.paused && audio.currentTime > 0.05;
    }, expected[1].representation);
    await expect(player.locator('audio')).toHaveAttribute(
      'data-representation-id',
      expected[1].representation,
    );
    await player.getByRole('button', { name: 'Previous track' }).click();
    await playbackPage.waitForFunction((id) => {
      const audio = document.querySelector('.music-player audio');
      return audio?.dataset.representationId === id && !audio.paused && audio.currentTime > 0.05;
    }, expected[0].representation);
    await player.locator('audio').evaluate((element) => {
      element.currentTime = element.duration - 0.25;
    });
    await playbackPage.waitForFunction(
      (id) => {
        const audio = document.querySelector('.music-player audio');
        return audio?.dataset.representationId === id && !audio.paused && audio.currentTime > 0.05;
      },
      expected[1].representation,
      { timeout: 5000 },
    );
    await expect(
      player.getByRole('button', { name: 'Pause', exact: true }),
      'natural media end did not keep playing the following track',
    ).toBeVisible();
    // Removing the currently playing track stops playback and releases its media source.
    if (!(await player.getByRole('region', { name: 'Currently playing list' }).isVisible()))
      await player.getByRole('button', { name: 'Queue (2)', exact: true }).click();
    await player.getByRole('button', { name: 'Remove Track 02 from queue', exact: true }).click();
    assert.deepEqual(
      await player.locator('audio').evaluate((element) => ({
        paused: element.paused,
        src: element.getAttribute('src'),
      })),
      { paused: true, src: null },
      'removing current track retained buffered playback',
    );
    await player.getByRole('button', { name: 'Queue (1)', exact: true }).click();
    await player.getByRole('button', { name: 'Play', exact: true }).click();
    await playbackPage.waitForFunction(() => {
      const audio = document.querySelector('.music-player audio');
      return audio && !audio.paused && audio.currentTime > 0.05;
    });
    const expiredAudio = await player.locator('audio').elementHandle();
    await playbackContext.clearCookies();
    await playbackPage.getByLabel('Password', { exact: true }).waitFor();
    assert.deepEqual(
      await expiredAudio.evaluate((element) => ({
        paused: element.paused,
        src: element.getAttribute('src'),
      })),
      { paused: true, src: null },
      'expired session retained audio',
    );
    await expiredAudio.dispose();
    await playbackPage.goto(`https://localhost:${port}`);
    await playbackPage.evaluate(async (password) => {
      const response = await fetch('/api/v1/auth/login', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({
          username: 'playback-viewer',
          password,
          device_name: 'Playback reauthentication',
        }),
      });
      if (!response.ok) throw new Error(`viewer reauthentication: ${response.status}`);
    }, playbackPassword);
    await playbackPage.reload();
    await playbackPage.locator('.collection-scope summary').click();
    await playbackPage.getByRole('button', { name: 'Shelf & stereo', exact: true }).click();
    await playbackPage.getByRole('button', { name: 'Open A test pressing', exact: true }).click();
    await playbackPage.locator('h1#entry-title').waitFor();
    await playbackPage.getByRole('button', { name: /^Resume queue/ }).click();
    await player.waitFor();

    let releaseDirect;
    const heldDirect = new Promise((resolve) => {
      releaseDirect = resolve;
    });
    let directRequested;
    const requestedDirect = new Promise((resolve) => {
      directRequested = resolve;
    });
    await playbackPage.route(
      `**/api/v1/items/${playbackFixture.itemId}/client-playback*`,
      async (route) => {
        directRequested();
        await heldDirect;
        await route.continue();
      },
      { times: 1 },
    );
    const queueBeforeDenied = await playbackPage.evaluate(() =>
      Object.entries(localStorage).filter(([key]) => key.startsWith('collector.music-queue.v1.')),
    );
    /* The whole album is refused (its disc list is not known), so a disc's own Play makes the request. */ await playbackPage
      .locator('.entry-page .music-disc header')
      .getByRole('button', { name: /^Play / })
      .first()
      .click();
    await deadline(requestedDirect, 'album playback fixture request');
    await page.evaluate(async ({ collectionId }) => {
      const grants = await readCatalog(`/api/v1/collections/${collectionId}/grants`);
      const grant = grants.items.find((value) => value.username === 'playback-viewer');
      const response = await fetch(
        `/api/v1/collections/${collectionId}/grants/playback-viewer?expected_revision=${grant.revision}`,
        { method: 'DELETE', headers: { 'idempotency-key': crypto.randomUUID() } },
      );
      if (!response.ok)
        throw new Error(`grant revocation: ${response.status} ${await response.text()}`);
    }, playbackFixture);
    releaseDirect();
    await expect
      .poll(() => playbackPage.locator('.entry-page').getByRole('alert').count())
      .toBeGreaterThan(0);
    assert.deepEqual(
      await playbackPage.evaluate(() =>
        Object.entries(localStorage).filter(([key]) => key.startsWith('collector.music-queue.v1.')),
      ),
      queueBeforeDenied,
      'Denied direct album Play changed the queue',
    );
    await player.getByRole('alert').waitFor();
    assert.equal(
      await player.locator('audio').getAttribute('src'),
      null,
      'revoked viewer retained an active media request',
    );
    assert.deepEqual(playbackErrors, []);
    console.log(
      `Browser playback qualified: Google Chrome ${browserVersion}; audio/flac=${codec.support}; actual start, pause/resume, seek, next/previous, natural ended advance, session expiry, and grant revocation passed.`,
    );
    await playbackContext.close();
  }
  await page.locator('.collection-row img').waitFor({ state: 'visible' });
  assert.equal(await page.locator('.collection-row img').count(), 1);
  await page.getByRole('searchbox', { name: 'Search collection' }).fill('pressing');
  await page.waitForTimeout(350);
  assert.equal(await page.locator('.collection-row').count(), 1);
  assert.match(
    await page.locator('.collection-row').innerText(),
    /Test ensemble/,
    'edition text hid the module artist summary',
  );
  await page.getByRole('searchbox', { name: 'Search collection' }).fill('');
  await page.waitForTimeout(350);
  await page.locator('.collection-scope summary').click();
  await page.getByRole('button', { name: 'Shelf & stereo', exact: true }).click();
  // Leaves upload staging once every member of an Add to library import has.
  const uploadedIntake = async (id, count) => {
    const members = (await getJson(`/intakes/${id}/members?limit=32`)).items;
    if (members.length !== count || members.some((m) => !m.import_id)) return false;
    for (const m of members)
      if ((await getJson(`/ingests/${m.import_id}`)).import.phase === 'staging') return false;
    return true;
  };
  // A single package from the Library dialog runs through Add to library too.
  await page.getByRole('main').getByRole('button', { name: 'Add', exact: true }).click();
  const guided = page.getByRole('region', { name: 'Add', exact: true });
  const guidedBytes = Buffer.alloc(2352 * 10);
  const guidedCue = Buffer.from(
    'FILE \"guided-original.bin\" BINARY\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n',
  );
  await guided.getByLabel('Choose files', { exact: true }).setInputFiles([
    { name: 'Guided smoke master.cue', mimeType: 'text/plain', buffer: guidedCue },
    { name: 'guided-original.bin', mimeType: 'application/octet-stream', buffer: guidedBytes },
  ]);
  await guided.locator('.check-folder').first().waitFor();
  assert.equal(await guided.getByLabel('Look up metadata').isChecked(), true);
  if (hasFlac) {
    assert.equal(
      await guided.getByLabel('Also save as').locator('option[value=flac]').isDisabled(),
      false,
    );
    await guided.getByLabel('Also save as').selectOption('flac');
  }
  let releaseGuided;
  const guidedHeld = new Promise((resolve) => {
    releaseGuided = resolve;
  });
  await page.route(
    '**/api/v1/imports/*/files/*',
    async (route) => {
      await guidedHeld;
      await route.continue();
    },
    { times: 1 },
  );
  await guided.getByRole('button', { name: 'Start import', exact: true }).click();
  await guided.getByRole('progressbar', { name: 'Uploading files', exact: true }).waitFor();
  const guidedIntake = new URL(page.url()).searchParams.get('item');
  assert.ok(guidedIntake);
  releaseGuided();
  await expect.poll(() => uploadedIntake(guidedIntake, 1), { timeout: 30000 }).toBe(true);
  await expect(
    guided.getByRole('progressbar', { name: 'Uploading files', exact: true }),
  ).toHaveCount(0);
  await openActivity(page);
  const guidedWork = page
    .getByRole('region', { name: 'Activity', exact: true })
    .locator('.work-history');
  await guidedWork.getByLabel('Search work').fill('Guided smoke master');
  const guidedRow = guidedWork
    .locator('.job-list article')
    .filter({ hasText: 'Guided smoke master' });
  await guidedRow.getByRole('button', { name: 'Open work' }).click();
  const guidedHistory = guidedWork.getByRole('region', { name: 'Import progress' });
  const guidedImportId = new URL(page.url()).searchParams.get('work').split(':')[1];
  await guidedHistory.locator('.ingest-steps').waitFor();
  await expect
    .poll(async () => (await getJson(`/ingests/${guidedImportId}`)).summary.capture_id, {
      timeout: 30000,
    })
    .toMatch(/^[0-9a-f-]{36}$/);
  if (hasFlac)
    assert.ok(
      (await getJson(`/ingests/${guidedImportId}`)).steps.some((step) => /prepar/.test(step.step)),
      'guided import did not plan audio preparation',
    );
  for (
    let attempt = 0;
    attempt < 100 && !metadataRequests.some((value) => value.startsWith('/ws/2/discid/'));
    attempt++
  )
    await new Promise((resolve) => setTimeout(resolve, 100));
  assert.ok(
    metadataRequests.some((value) => value.startsWith('/ws/2/discid/')),
    `automatic guided lookup did not use a disc ID: ${metadataRequests.join(', ')}`,
  );
  assert.equal(
    metadataRequests.some(
      (value) => value.includes('Guided%20smoke%20master') || value.includes('guided-original'),
    ),
    false,
    'automatic lookup used a package name',
  );
  const guidedId = await page.evaluate(async () => {
    const response = await fetch('/api/v1/work?search=Guided%20smoke%20master&limit=10');
    if (!response.ok) throw new Error(await response.text());
    const work = await response.json();
    const id = work.items.find((value) => value.name.startsWith('Guided smoke master'))?.item_id;
    if (!id) throw new Error('guided import has no item');
    return id;
  });
  // Wait through typed catalog contention while publication holds the writer.
  await expect
    .poll(
      () =>
        page.evaluate(async (id) => {
          const body = await readEntry(id, { busyAsNull: true });
          return body && body.title;
        }, guidedId),
      { timeout: 45000 },
    )
    .toBe('Provider pressing');
  const discLookupCount = metadataRequests.filter((value) =>
    value.startsWith('/ws/2/discid/'),
  ).length;
  await page
    .getByRole('navigation', { name: 'Places' })
    .getByRole('button', { name: 'Library', exact: true })
    .click();
  await page.reload();
  await page
    .getByRole('button', { name: /Provider pressing/ })
    .first()
    .waitFor();
  await page.waitForTimeout(1200);
  assert.equal(
    metadataRequests.filter((value) => value.startsWith('/ws/2/discid/')).length,
    discLookupCount,
    'reloading the browser repeated automatic CD lookup',
  );
  // Folder intake needs no blank inventory form and handles every detected package.
  const folderRoot = path.join(scratch, 'Folder intake');
  for (const name of ['Disc A', 'Disc B']) {
    await mkdir(path.join(folderRoot, name), { recursive: true });
    await writeFile(
      path.join(folderRoot, name, 'disc.cue'),
      'FILE "disc.bin" BINARY\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n',
    );
    await writeFile(path.join(folderRoot, name, 'disc.bin'), guidedBytes);
  }
  await writeFile(path.join(folderRoot, 'notes.txt'), 'unassigned note');
  // A folder from the Library dialog is checked and imported in Add to library.
  await page.getByRole('main').getByRole('button', { name: 'Add', exact: true }).click();
  const folderImport = page.getByRole('region', { name: 'Add', exact: true });
  await chooseFolder(page, folderImport.getByLabel('Choose folders', { exact: true }), folderRoot);
  await folderImport.getByRole('button', { name: 'Start import', exact: true }).waitFor();
  await expect(folderImport.locator('.check-folder')).toHaveCount(2);
  await expect(folderImport.locator('details').filter({ hasText: 'notes.txt' })).toHaveCount(1);
  await folderImport.getByLabel('Look up metadata').uncheck();
  await page.screenshot({
    path: path.join(root, 'web/test-results/folder-import.png'),
    fullPage: true,
  });
  await folderImport.getByRole('button', { name: 'Start import', exact: true }).click();
  await folderImport
    .getByRole('button', { name: 'Follow this import in Review', exact: true })
    .waitFor();
  const folderIntake = new URL(page.url()).searchParams.get('item');
  assert.ok(folderIntake);
  await expect.poll(() => uploadedIntake(folderIntake, 2), { timeout: 30000 }).toBe(true);
  await expect(
    folderImport.getByRole('progressbar', { name: 'Uploading files', exact: true }),
  ).toHaveCount(0);
  const { sourceItem, targetItem } = await page.evaluate(async () => {
    const read = async (name) => {
      for (let attempt = 0; attempt < 300; attempt++) {
        const result = await readCatalog(
          `/api/v1/work?search=${encodeURIComponent(name)}&limit=10`,
        );
        const row = result.items.find(
          (value) =>
            value.target.kind === 'import' &&
            value.name === name &&
            value.item_id &&
            value.status === 'completed',
        );
        if (row) return row.item_id;
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
      throw new Error(`No published work for ${name}`);
    };
    return { sourceItem: await read('Disc A'), targetItem: await read('Disc B') };
  });
  assert.notEqual(sourceItem, targetItem, 'folder imports selected the same Item');
  const originals = await page.evaluate(
    async (ids) =>
      Promise.all(ids.map(async (id) => (await readCatalog(`/api/v1/items/${id}`)).title)),
    [sourceItem, targetItem],
  );
  assert.deepEqual(
    originals,
    ['Disc A', 'Disc B'],
    'folder work did not resolve its own created Items',
  );
  await openActivity(page);
  const associationPanel = page
    .getByRole('region', { name: 'Activity', exact: true })
    .locator('.work-history');
  if (await associationPanel.getByRole('button', { name: 'Show work for all entries' }).count())
    await associationPanel.getByRole('button', { name: 'Show work for all entries' }).click();
  await associationPanel.getByLabel('Search work').fill('Disc A');
  await associationPanel
    .locator('.job-list article')
    .filter({ hasText: 'Disc A' })
    .getByRole('button', { name: 'Open work' })
    .click();
  await associationPanel.getByText('Correct destination', { exact: true }).click();
  await associationPanel.getByRole('button', { name: 'Search existing entries' }).waitFor();
  await expect(associationPanel.getByRole('button', { name: 'Save destination' })).toHaveCount(0);
  await associationPanel.getByRole('button', { name: 'Leave unattached', exact: true }).click();
  await associationPanel.getByRole('button', { name: 'Save destination' }).waitFor();
  await associationPanel.getByRole('button', { name: 'Search existing entries' }).click();
  await associationPanel.getByRole('searchbox', { name: 'Search existing entries' }).fill('Disc A');
  await associationPanel
    .locator('.destination-chooser .destination-results button')
    .filter({ hasText: 'Disc A' })
    .click();
  await associationPanel.getByRole('button', { name: 'Search existing entries' }).waitFor();
  await expect(associationPanel.getByRole('button', { name: 'Save destination' })).toHaveCount(0);
  await associationPanel.getByRole('button', { name: 'Search existing entries' }).click();
  await associationPanel.getByRole('searchbox', { name: 'Search existing entries' }).fill('Disc B');
  await associationPanel
    .locator('.destination-chooser .destination-results button')
    .filter({ hasText: 'Disc B' })
    .click();
  await associationPanel.getByRole('button', { name: 'Save destination' }).click();
  const movedImportId = new URL(page.url()).searchParams.get('work').split(':')[1];
  await page.waitForFunction(
    async ({ id, target }) => {
      const response = await fetch(`/api/v1/ingests/${id}`);
      return response.ok && (await response.json()).import.association.item_id === target;
    },
    { id: movedImportId, target: targetItem },
  );
  assert.equal(
    await associationPanel.locator('.guided-ingest').count(),
    1,
    'selected import detail duplicated after reassociation',
  );
  await associationPanel.getByRole('button', { name: 'Search existing entries' }).waitFor();
  await expect(associationPanel.getByRole('button', { name: 'Save destination' })).toHaveCount(0);
  const mergedDiscs = await page.evaluate(
    async ({ sourceItem, targetItem }) => {
      const read = async (path) => {
        const response = await fetch(`/api/v1${path}`);
        if (!response.ok) throw new Error(`${path}: ${response.status} ${await response.text()}`);
        return response.json();
      };
      const source = await read(`/items/${sourceItem}`);
      const target = await read(`/items/${targetItem}`);
      const page = await read(`/items?collection_id=${target.collection_id}&limit=100`);
      return {
        sourceRemoved: source.deleted,
        listed: page.items.some((item) => item.id === sourceItem),
        captures: target.captures.length,
      };
    },
    { sourceItem, targetItem },
  );
  // Tombstones stay curator-readable for Restore; retirement still hides them from ordinary browsing.
  assert.equal(mergedDiscs.sourceRemoved, true, 'retired placeholder remained an active item');
  assert.equal(
    mergedDiscs.listed,
    false,
    'reassociation left its automatic placeholder in browsing',
  );
  assert.equal(mergedDiscs.captures, 2, 'reassociation replaced the destination disc');
  await page
    .getByRole('navigation', { name: 'Places' })
    .getByRole('button', { name: 'Library', exact: true })
    .click();
  await page.getByRole('searchbox', { name: 'Search collection' }).fill('pressing');
  await page.waitForTimeout(350);
  const bulkResult = await bulkLibraryJourney(page, {
    scratch,
    hasFlac,
    startProviderFixture: () => {
      bulkFixture = true;
      bulkDiscIds.splice(
        0,
        bulkDiscIds.length,
        'KMo70rqGAUyPNJCab5I0W0aV7zI-',
        'o5z.aMadhkEVfFTU8yGG4fLXMq0-',
      );
    },
  });
  await collectionListsJourney(page, { ...bulkResult, hasFlac });
  // The generic renderer must accept a third descriptor without a frontend ID branch.
  const fixturePage = await context.newPage();
  const fixtureCollection = crypto.randomUUID();
  await fixturePage.route('**/api/v1/collection-types', async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    body.push({
      id: 'org.example.stamps',
      schema_version: 1,
      display_name: 'Stamp fixture module',
      collection_type_label: 'Postage stamps',
      fields: [
        {
          key: 'denomination',
          label: 'Denomination',
          required: true,
          editable: true,
          kind: { type: 'integer', minimum: 1, maximum: 10000 },
        },
        {
          key: 'unit',
          label: 'Currency unit',
          required: true,
          editable: true,
          kind: { type: 'text', maximum_bytes: 16 },
        },
        {
          key: 'perforations',
          label: 'Perforation observations',
          required: false,
          editable: false,
          kind: { type: 'structured' },
        },
      ],
      capabilities: [],
    });
    await route.fulfill({ response, json: body });
  });
  await fixturePage.route('**/api/v1/collection-search?*', async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    body.items.push({
      id: fixtureCollection,
      revision: 1,
      name: 'Browser stamp fixture',
      created_at: '2026-09-13T00:00:00Z',
      binding: { state: 'assigned', module: 'org.example.stamps' },
      effective_permissions: {
        role: 'owner',
        can_browse: true,
        can_curate: true,
        can_manage_access: true,
      },
      content_permissions: { can_edit: true, status: 'available' },
    });
    await route.fulfill({ response, json: body });
  });
  const fixtureBase = `https://localhost:${port}`;
  await fixturePage.goto(`${fixtureBase}/imports?collection=${fixtureCollection}`);
  await fixturePage
    .getByRole('region', { name: 'Add', exact: true })
    .getByRole('radio', { name: 'No files, just record it' })
    .check();
  const stampForm = fixturePage.getByRole('region', { name: 'Record an entry without files' });
  assert.equal(await stampForm.getByLabel('Denomination').getAttribute('type'), 'number');
  await stampForm.getByLabel('Currency unit').fill('cents');
  await stampForm.locator('.read-only-field').first().waitFor();
  assert.equal(
    await stampForm.getByLabel('Perforation observations').count(),
    0,
    'read-only structured field was editable',
  );
  let submittedStamp;
  await fixturePage.route('**/api/v1/items/*', async (route) => {
    if (route.request().method() !== 'PUT') return route.continue();
    submittedStamp = route.request().postDataJSON();
    await route.fulfill({
      status: 400,
      contentType: 'application/json',
      body: JSON.stringify({
        error: {
          code: 'invalid_request',
          message: 'Renderer fixture: submission inspected without persistence.',
        },
      }),
    });
  });
  await stampForm.getByLabel('Title', { exact: true }).fill('Synthetic stamp');
  await stampForm.getByLabel('Denomination', { exact: true }).fill('20');
  await stampForm.getByRole('button', { name: 'Add entry', exact: true }).click();
  await stampForm.getByRole('alert').waitFor();
  assert.deepEqual(submittedStamp.edit.domain_edit, {
    module: 'org.example.stamps',
    fields: { unit: 'cents', denomination: 20 },
  });
  // The unsaved stamp draft is left behind on purpose.
  fixturePage.once('dialog', (dialog) => void dialog.accept().catch(() => {}));
  await fixturePage.unroute('**/api/v1/collection-types');
  await fixturePage.route('**/api/v1/collection-types', (route) => route.fulfill({ json: [] }));
  await fixturePage.goto(fixtureBase + '/');
  await fixturePage
    .getByRole('navigation', { name: 'Places' })
    .getByRole('button', { name: 'Settings', exact: true })
    .waitFor();
  assert.equal(
    await fixturePage
      .getByRole('navigation', { name: 'Places' })
      .getByRole('button', { name: 'Settings', exact: true })
      .isEnabled(),
    true,
  );
  // Add says plainly that nothing can be recorded without a collection type.
  await fixturePage.goto(`${fixtureBase}/imports?collection=${fixtureCollection}`);
  await fixturePage
    .getByRole('region', { name: 'Add', exact: true })
    .getByRole('radio', { name: 'No files, just record it' })
    .check();
  await expect(
    fixturePage.getByRole('note').filter({ hasText: 'no collection types' }),
  ).toBeVisible();
  assert.equal(
    await fixturePage.getByRole('button', { name: 'Add entry', exact: true }).count(),
    0,
    'no form that cannot be saved',
  );
  await fixturePage.close();
  const rejectedOwner = await page.evaluate(async () => {
    const collection = (await readCatalog('/api/v1/collection-search?limit=100')).items.find(
      (value) => value.binding.state === 'assigned' && value.binding.module === 'org.junk.music',
    );
    const id = crypto.randomUUID();
    const command = {
      collection_id: collection.id,
      title: 'Opaque module fixture',
      subtitle: 'Unavailable schema',
      domain: { module: 'org.example.absent', schema_version: 8, payload: { z: 100, a: null } },
      identity: 'unidentified',
      translations: [],
      identifiers: [],
      wishlist: true,
    };
    const response = await fetch(`/api/v1/items/${id}`, {
      method: 'PUT',
      headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
      body: JSON.stringify({ command, expected_revision: 0 }),
    });
    return { status: response.status, body: await response.json(), id };
  });
  assert.equal(rejectedOwner.status, 400, 'wrong-owner item was accepted');
  assert.equal(rejectedOwner.body.error.code, 'invalid_request');
  await page.getByRole('searchbox', { name: 'Search collection' }).fill('Opaque module');
  await page.waitForTimeout(350);
  assert.equal(await page.locator('.collection-row').count(), 0, 'rejected item was published');
  // Build a valid temporary archived collection whose assigned owner is absent.
  // This exercises preservation/reindex fallback without forging a mixed-type API write.
  const unavailableFixture = await page.evaluate(async () => {
    const collections = (await readCatalog('/api/v1/collection-search?limit=100')).items;
    const collection = collections.find(
      (value) => value.binding.state === 'assigned' && value.binding.module === 'org.junk.music',
    );
    const item = await readCatalog(
      `/api/v1/items/${localStorage.getItem('primary-music-item-id')}`,
    );
    if (!item.captures.length)
      throw new Error('unavailable-owner fixture needs the captured music item');
    let review = await readCatalog(`/api/v1/items/${item.id}/metadata`);
    for (const [field, value] of [
      ['title', 'Opaque module fixture'],
      ['subtitle', 'Unavailable owner preserved from archive'],
    ]) {
      const response = await fetch(`/api/v1/items/${item.id}/metadata`, {
        method: 'PUT',
        headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
        body: JSON.stringify({
          expected_revision: review.revision,
          change: { change: 'set_field_override', field, value, language: null },
        }),
      });
      if (!response.ok)
        throw new Error(`unavailable-owner metadata: ${response.status} ${await response.text()}`);
      review = await response.json();
    }
    return { collectionId: collection.id, itemId: item.id };
  });
  await stopServer();
  await archiveUnavailableOwnerFixture(unavailableFixture.collectionId, unavailableFixture.itemId);
  server = startServer();
  await waitForServer();
  await page.reload();
  await page.locator('.collection-scope summary').click();
  await page.getByRole('button', { name: 'Shelf & stereo', exact: true }).click();
  await page.getByRole('note').filter({ hasText: 'org.example.absent' }).waitFor();
  await page.getByRole('searchbox', { name: 'Search collection' }).fill('Opaque module');
  await page.waitForTimeout(350);
  const opaqueRow = page.locator('.collection-entry').filter({ hasText: 'Opaque module fixture' });
  await opaqueRow.waitFor();
  assert.match(await opaqueRow.innerText(), /Unavailable collection type/);
  await opaqueRow.getByRole('button', { name: /^Open / }).click();
  await page.locator('h1#entry-title').waitFor();
  if (hasFlac) {
    const retained = await page.evaluate(async () => {
      const [url] = JSON.parse(sessionStorage.getItem('prepared-flac-urls'));
      const response = await fetch(url, { headers: { Range: 'bytes=0-3' } });
      return {
        status: response.status,
        magic: String.fromCharCode(...new Uint8Array(await response.arrayBuffer())),
      };
    });
    assert.deepEqual(
      retained,
      { status: 206, magic: 'fLaC' },
      'published FLAC was unreadable after restart with its module unavailable',
    );
    const opaquePlayer = page.getByRole('region', { name: 'Music player' });
    await page
      .locator('.entry-actions')
      .getByRole('button', { name: 'Add to queue', exact: true })
      .click();
    await page.getByRole('button', { name: /^Resume queue/ }).click();
    await page.waitForFunction(() => {
      const audio = document.querySelector('.music-player audio');
      return audio && !audio.paused && audio.currentTime > 0.1;
    });
    await opaquePlayer.getByRole('button', { name: 'Pause', exact: true }).click();
  }
  assert.equal(
    await page
      .getByRole('button', { name: 'Remove or delete…', exact: true, includeHidden: true })
      .count(),
    0,
    'unavailable-owner item exposed content editing',
  );
  await clickAction(page.locator('.entry-actions'), 'People with access');
  const unavailableManagement = page.getByRole('region', { name: 'People', exact: true });
  await unavailableManagement.waitFor();
  assert.equal(
    await unavailableManagement
      .getByRole('button', { name: 'Add physical copy', exact: true })
      .count(),
    0,
    'unavailable-owner item exposed inventory actions',
  );
  await page.goBack();
  // Standard browser WebAuthn, with a virtual authenticator instead of a physical password manager.
  {
    const cdp = await context.newCDPSession(page);
    await cdp.send('WebAuthn.enable');
    await cdp.send('WebAuthn.addVirtualAuthenticator', {
      options: {
        protocol: 'ctap2',
        transport: 'internal',
        hasResidentKey: true,
        hasUserVerification: true,
        isUserVerified: true,
        automaticPresenceSimulation: true,
      },
    });
    await settingsSection(page, 'Sign-in');
    await page.getByRole('button', { name: 'Add a passkey', exact: true }).click();
    await expect
      .poll(async () => (await getJson('/security/passkeys?limit=50')).items.length, {
        timeout: 15000,
      })
      .toBe(1);
    // Two ceremonies verify against the same credential snapshot. Completing the
    // newer assertion first must not let an older ceremony rebase onto its revision.
    const race = await page.evaluate(async () => {
      const start = async () => {
        const r = await fetch('/api/v1/auth/passkeys/login/start', {
          method: 'POST',
          headers: { 'content-type': 'application/json' },
          body: JSON.stringify({ username: 'owner' }),
        });
        if (!r.ok) throw new Error(await r.text());
        return r.json();
      };
      const first = await start();
      const second = await start();
      const assertion = async (ceremony) => {
        const credential = await navigator.credentials.get({
          publicKey: PublicKeyCredential.parseRequestOptionsFromJSON(ceremony.options.publicKey),
        });
        return { ceremony_id: ceremony.ceremony_id, credential: credential.toJSON() };
      };
      const older = await assertion(first);
      const newer = await assertion(second);
      const finish = async (body) =>
        (
          await fetch('/api/v1/auth/passkeys/login/finish', {
            method: 'POST',
            headers: { 'content-type': 'application/json' },
            body: JSON.stringify(body),
          })
        ).status;
      return [await finish(newer), await finish(older)];
    });
    assert.deepEqual(race, [200, 401], 'stale passkey ceremony issued a session');

    await page.getByRole('button', { name: 'Sign out', exact: true }).click();
    await page.getByLabel('Username', { exact: true }).fill('owner');
    await page.getByRole('button', { name: 'Sign in with a passkey', exact: true }).click();
    await page
      .getByRole('navigation', { name: 'Places' })
      .getByRole('button', { name: 'Settings', exact: true })
      .waitFor();
  }
  await page.screenshot({
    path: path.join(root, 'web/test-results/browser-desktop.png'),
    fullPage: true,
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.screenshot({
    path: path.join(root, 'web/test-results/browser-mobile.png'),
    fullPage: true,
  });
  assert.equal(
    await page.evaluate(() => document.documentElement.scrollWidth > innerWidth),
    false,
    'mobile horizontal overflow',
  );
  await page.setViewportSize({ width: 1440, height: 1000 });
  const viewerPassword = randomBytes(24).toString('hex');
  await page.evaluate(async (viewerPassword) => {
    const request = async (path, init = {}) => {
      const needsKey = init.method && init.method !== 'GET' && !path.startsWith('/auth/');
      const response = await fetch(`/api/v1${path}`, {
        ...init,
        headers: {
          ...(init.body ? { 'content-type': 'application/json' } : {}),
          ...(needsKey ? { 'idempotency-key': crypto.randomUUID() } : {}),
          ...init.headers,
        },
      });
      if (!response.ok) throw new Error(`${path}: ${response.status} ${await response.text()}`);
      return response.status === 204 ? undefined : response.json();
    };
    const collections = (await request('/collection-search?limit=100')).items;
    const created = await request('/admin/users', {
      method: 'POST',
      body: JSON.stringify({ username: 'viewer', password: viewerPassword, administrator: false }),
    });
    const unavailable = collections.find(
      (value) =>
        value.binding.state === 'assigned' && value.binding.module === 'org.example.absent',
    );
    await request('/admin/grants', {
      method: 'POST',
      body: JSON.stringify({
        collection_id: unavailable.id,
        user_id: created.user_id,
        role: 'viewer',
      }),
    });
    await request('/auth/logout', { method: 'POST' });
    await request('/auth/login', {
      method: 'POST',
      body: JSON.stringify({
        username: 'viewer',
        password: viewerPassword,
        device_name: 'Viewer browser',
      }),
    });
  }, viewerPassword);
  await page.reload();
  await page
    .getByRole('navigation', { name: 'Places' })
    .getByRole('button', { name: 'Settings', exact: true })
    .waitFor();
  assert.equal(
    await page
      .getByRole('navigation', { name: 'Places' })
      .getByRole('button', { name: 'Add', exact: true })
      .count(),
    0,
  );
  await page.getByRole('button', { name: /Opaque module fixture/ }).waitFor();
  const isolation = await page.evaluate(async () => {
    const collection = (await readCatalog('/api/v1/collection-search?limit=100')).items[0];
    const importId = sessionStorage.getItem('owner-import-id');
    const jobId = sessionStorage.getItem('owner-job-id');
    return {
      importStatus: (await fetch(`/api/v1/imports/${importId}`)).status,
      jobStatus: (await fetch(`/api/v1/jobs/${jobId}`)).status,
      collectionStatus: (
        await fetch('/api/v1/imports', {
          method: 'POST',
          headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
          body: JSON.stringify({
            collection_id: collection.id,
            package_name: 'forbidden',
            files: [{ name: 'empty.bin', bytes: 0, sha256: null }],
          }),
        })
      ).status,
    };
  });
  assert.deepEqual(
    isolation,
    { importStatus: 404, jobStatus: 404, collectionStatus: 403 },
    'viewer crossed Import/Job ownership or collection curation scope',
  );
  assert.equal(
    await page.evaluate(async () => {
      const url = sessionStorage.getItem('artwork-preview-url');
      return (await fetch(url)).status;
    }),
    403,
    'viewer accessed a curator-only provider preview',
  );
  // The artwork-isolation assertion covers the whole collection, not the
  // persisted opaque-module search used above.
  await page.getByRole('searchbox', { name: 'Search collection' }).fill('');
  await expect(
    page.locator('.collection-row img'),
    'viewer lost existing, automatically imported, or merged album shared artwork after reindex',
  ).toHaveCount(3);
  assert.equal(
    await page.getByRole('img', { name: 'Private archival cover', exact: true }).count(),
    0,
    'viewer loaded curator-only artwork',
  );
  await page.getByRole('img', { name: 'No cover' }).first().waitFor();
  assert.equal(
    await page.evaluate(async () => {
      const collection = (await readCatalog('/api/v1/collection-search?limit=100')).items[0];
      const response = await fetch(`/api/v1/items/${crypto.randomUUID()}`, {
        method: 'PUT',
        headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
        body: JSON.stringify({
          command: {
            collection_id: collection.id,
            title: 'Forbidden direct write',
            subtitle: '',
            domain: { module: 'org.junk.games', schema_version: 1, payload: {} },
            identity: 'unidentified',
            translations: [],
            identifiers: [],
            wishlist: false,
          },
          expected_revision: 0,
        }),
      });
      return response.status;
    }),
    403,
  );
  await page.evaluate(async () => {
    const principal = await readCatalog('/api/v1/me');
    const response = await fetch(`/api/v1/devices/${principal.device_id}`, {
      method: 'DELETE',
      headers: { 'idempotency-key': crypto.randomUUID() },
    });
    if (!response.ok) throw new Error(`device revocation: ${response.status}`);
  });
  await page.getByRole('searchbox', { name: 'Search collection' }).fill('session expired');
  await page.getByLabel('Password', { exact: true }).waitFor();
  assert.deepEqual(errors, []);
  console.log(
    'Browser smoke passed: session login/expiry, management bundles, inventory, role-aware artwork controls/rows, typed collection creation/wrong-owner rejection, search, role denial and WebAuthn registration/login.',
  );
} catch (error) {
  console.error(logs);
  const failurePage =
    browser
      ?.contexts()
      .flatMap((context) => context.pages())
      .at(-1) || page;
  if (failurePage) {
    console.error(
      (
        await failurePage
          .locator('body')
          .innerText({ timeout: 2000 })
          .catch(() => '[browser diagnostic unavailable]')
      ).slice(0, 6000),
    );
    await failurePage
      .screenshot({
        path: path.join(root, 'web/test-results/failure.png'),
        fullPage: true,
        timeout: 2000,
      })
      .catch(() => {});
  }
  throw error;
} finally {
  if (browser) await browser.close();
  await stopServer();
  await Promise.all([
    closeHttpFixture(accurateRipServer, 'AccurateRip fixture'),
    closeHttpFixture(metadataProviderServer, 'metadata fixture'),
  ]);
  await rm(scratch, { recursive: true, force: true });
}
