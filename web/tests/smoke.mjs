import { waitForServer as waitUntilReady } from './support/runtime.mjs';
import { closeHttpFixture, fixturePort, stopProcess } from './support/runtime.mjs';
import { clickAction, showAction } from './actions.mjs';
import { chromium, expect, chooseFolder } from './support/browser.mjs';
import { spawn, spawnSync } from './support/runtime.mjs';
import { chmod, mkdir, mkdtemp, readFile, readdir, writeFile, rm } from 'node:fs/promises';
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
import { deflateSync, crc32 } from 'node:zlib';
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
const localSetup = process.env.LOCAL_SETUP === '1';
const publicPort = await fixturePort(),
  privatePort = await fixturePort(),
  port = await fixturePort();
const publicOrigin = `http://localhost:${publicPort}`,
  privateOrigin = `http://localhost:${privatePort}`;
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
// Valid original above the former 20 MiB cap; tiny previews remain independent.
function pngChunk(type, data) {
  const name = Buffer.from(type);
  const chunk = Buffer.alloc(data.length + 12);
  chunk.writeUInt32BE(data.length);
  name.copy(chunk, 4);
  data.copy(chunk, 8);
  chunk.writeUInt32BE(crc32(Buffer.concat([name, data])), data.length + 8);
  return chunk;
}
const coverSide = 2700;
const coverHeader = Buffer.alloc(13);
coverHeader.writeUInt32BE(coverSide, 0);
coverHeader.writeUInt32BE(coverSide, 4);
coverHeader[8] = 8;
coverHeader[9] = 2;
const providerLargePng = Buffer.concat([
  providerPng.subarray(0, 8),
  pngChunk('IHDR', coverHeader),
  pngChunk('IDAT', deflateSync(Buffer.alloc((coverSide * 3 + 1) * coverSide), { level: 0 })),
  pngChunk('IEND', Buffer.alloc(0)),
]);
assert.ok(providerLargePng.length > 20 * 1024 * 1024);
let useLargeCover = false;
let refuseCoverSize = false;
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
let accurateRipRequests = 0;
let accurateRipDelay = 0;
const accurateRipServer = createServer(async (_request, response) => {
  accurateRipRequests++;
  if (accurateRipDelay) await new Promise((resolve) => setTimeout(resolve, accurateRipDelay));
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
    if (refuseCoverSize && !url.pathname.endsWith('-250')) {
      response.writeHead(200, {
        'content-type': 'image/png',
        'content-length': 128 * 1024 * 1024 + 1,
      });
      response.end();
      return;
    }
    const body = useLargeCover && !url.pathname.endsWith('-250') ? providerLargePng : providerPng;
    response.writeHead(200, { 'content-type': 'image/png', 'content-length': body.length });
    response.end(body);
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
const datPath = path.join(scratch, 'fixture.dat');
await writeFile(
  datPath,
  '<datafile><header><name>Game Boy</name><author>No-Intro</author><version>1</version></header><game name="Browser game"><rom name="game.bin" size="5" crc="9271ee57"/></game></datafile>',
);
const binary =
  process.env.COLLECTOR_SERVER_BINARY || path.join(root, 'target/debug/collector-server');
if (localSetup)
  await writeFile(
    config,
    `archive = "${scratch}/archive"\nstate = "${scratch}/state"\npublic_bind = "127.0.0.1:${publicPort}"\nprivate_bind = "127.0.0.1:${privatePort}"\nlan_bind = "127.0.0.1:${port}"\nlocal_playback_enabled = false\nallowed_origins = []\n[inboxes]\n"Optical shelf" = "${inbox}"\n`,
  );
if (hasFlac) {
  const slowFlac = path.join(scratch, 'slow-flac.sh');
  await writeFile(
    slowFlac,
    `#!/bin/sh\nif [ "$1" != "--version" ]; then delay=3; for arg in "$@"; do if [ "$arg" = "--input-size=531552" ]; then delay=9; fi; done; sleep "$delay"; fi\nexec "${flacPath}" "$@"\n`,
  );
  await chmod(slowFlac, 0o755);
  const probe = spawnSync(slowFlac, ['--version'], { encoding: 'utf8', timeout: 180000 });
  assert.equal(
    probe.status,
    0,
    `Test encoder wrapper could not start: ${probe.error || probe.stderr}`,
  );
  await writeFile(config, `\n[encoders]\nflac = "${slowFlac}"\n`, { flag: 'a' });
}
await writeFile(
  config,
  `\n[dat_sources.browser]\npath = "${datPath}"\nsystem = "gb"\ncatalog = "No-Intro"\nbyte_domain = "org.junk.game.raw-bytes"\nbyte_domain_version = 1\n`,
  { flag: 'a' },
);
await writeFile(
  config,
  '\n[providers]\nmusicbrainz_user_agent = "junk-collector-smoke/0.1 (test@example.invalid)"\n',
  { flag: 'a' },
);
const init = spawnSync(
  binary,
  ['--config', config, 'setup', '--username', localSetup ? 'collector' : 'owner'],
  { input: password, encoding: 'utf8' },
);
assert.equal(init.status, 0, init.stderr);
if (localSetup) {
  const certificateBefore = await readFile(path.join(scratch, 'state/tls/cert.pem'), 'utf8');
  const repeat = spawnSync(binary, ['--config', config, 'setup'], { input: '', encoding: 'utf8' });
  assert.equal(repeat.status, 0, repeat.stderr);
  assert.equal(
    await readFile(path.join(scratch, 'state/tls/cert.pem'), 'utf8'),
    certificateBefore,
    'repair setup replaced the TLS identity',
  );
  const repairedConfig = await readFile(config, 'utf8');
  assert.ok(repairedConfig.includes(privateOrigin), 'setup did not save the exact private origin');
  assert.match(repairedConfig, /public_curation = false/);
}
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
  if (localSetup) {
    const doctor = spawnSync(binary, ['--config', config, 'doctor'], { encoding: 'utf8' });
    assert.equal(doctor.status, 0, doctor.stderr);
    const features = await (await fetch(`${publicOrigin}/api/v1/features`)).json();
    assert.equal(features.administration, false);
    assert.equal(features.curation, false);
    await page.goto(`http://127.0.0.1:${privatePort}`);
    await page.getByLabel('Username', { exact: true }).fill(localSetup ? 'collector' : 'owner');
    await page.getByLabel('Password', { exact: true }).fill(password);
    await page.getByRole('button', { name: 'Sign in', exact: true }).click();
    await page.getByRole('alert').waitFor();
  }
  await page.goto(localSetup ? privateOrigin : `https://localhost:${port}`);
  await page.getByLabel('Username', { exact: true }).fill(localSetup ? 'collector' : 'owner');
  await page.getByLabel('Password', { exact: true }).fill(password);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await page
    .getByRole('navigation', { name: 'Places' })
    .getByRole('button', { name: 'Settings', exact: true })
    .waitFor();
  // Exercise the actual approval page with the browser's logged-in account.
  const pairBase = localSetup ? privateOrigin : `https://localhost:${port}`;
  const pairingStart = await page.request.post(`${pairBase}/api/v1/enrollments/start`, {
    data: { device_name: 'Trash Amp browser journey' },
  });
  assert.equal(pairingStart.status(), 200);
  const enrollment = await pairingStart.json();
  await page.goto(`${pairBase}${enrollment.verification_url}`);
  await page.getByLabel('Approval code', { exact: true }).fill(enrollment.user_code);
  await page.getByRole('button', { name: 'Check code', exact: true }).click();
  await page.getByRole('button', { name: 'Approve this app', exact: true }).click();
  await page.getByRole('link', { name: 'Open library', exact: true }).waitFor();
  const paired = await page.request.post(
    `${pairBase}/api/v1/enrollments/${enrollment.id}/complete`,
    { data: { completion_secret: enrollment.completion_secret } },
  );
  assert.equal(paired.status(), 200);
  await page.getByRole('link', { name: 'Open library', exact: true }).click();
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
  security = await settingsSection(page, 'Sign-in');
  await security.getByRole('button', { name: 'Make recovery codes', exact: true }).click();
  await expect(
    security.getByRole('list', { name: 'Recovery codes' }).getByRole('listitem'),
  ).toHaveCount(10);
  // Codes on screen count as unsaved: leaving asks, and the person agrees.
  page.once('dialog', (dialog) => dialog.accept());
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
  await settingsSection(page, 'Collections');
  await administration.getByLabel('Collection name').fill('Cartridge shelf');
  await administration
    .getByRole('combobox', { name: /Collection type/ })
    .selectOption('org.junk.games');
  await administration.getByRole('button', { name: 'Create collection', exact: true }).click();
  await expect.poll(collectionNames).toContain('Cartridge shelf');
  await expect(page.getByRole('heading', { name: 'Library', exact: true })).toBeVisible();
  await settingsSection(page, 'Collections');
  await administration.getByLabel('Collection name').fill('Other cartridges');
  await administration
    .getByRole('combobox', { name: /Collection type/ })
    .selectOption('org.junk.games');
  await administration.getByRole('button', { name: 'Create collection', exact: true }).click();
  await expect.poll(collectionNames).toContain('Other cartridges');
  await expect(page.getByRole('heading', { name: 'Library', exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Library', exact: true }).click();
  const chooseCollection = async (name) => {
    await page.locator('.collection-scope summary').click();
    await page
      .getByRole('navigation', { name: 'Collections' })
      .getByRole('button', { name, exact: true })
      .click();
  };
  await chooseCollection('Cartridge shelf');
  await settingsSection(page, 'Game catalogs');
  await administration
    .locator('details')
    .filter({
      has: page.getByRole('button', { name: 'Import catalog', exact: true, includeHidden: true }),
    })
    .locator(':scope > summary')
    .click();
  const [catalogAccepted] = await Promise.all([
    page.waitForResponse(
      (response) =>
        response.request().method() === 'POST' && response.url().endsWith('/catalog-snapshots'),
    ),
    administration.getByRole('button', { name: 'Import catalog', exact: true }).click(),
  ]);
  assert.equal(catalogAccepted.ok(), true);
  const catalogJob = (await catalogAccepted.json()).job_id;
  await expect
    .poll(async () => (await getJson(`/jobs/${catalogJob}`)).state, { timeout: 30000 })
    .toBe('completed');
  await administration.getByRole('button', { name: 'Activate', exact: true }).click();
  await administration.getByRole('button', { name: 'Active', exact: true }).waitFor();
  await chooseCollection('Other cartridges');
  assert.equal(
    await administration.getByRole('button', { name: 'Active', exact: true }).count(),
    0,
    'old collection snapshot remained actionable',
  );
  await chooseCollection('Cartridge shelf');
  await administration.getByRole('button', { name: 'Active', exact: true }).waitFor();
  await page.getByRole('button', { name: 'Library', exact: true }).click();
  await chooseCollection('Shelf & stereo');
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
  const details = page.getByRole('region', { name: 'Name', exact: true });
  // Leaving the entry page guards drafts and keeps the page when declined.
  await entryTab(page, 'identity');
  await details.getByLabel('Title', { exact: true }).fill('Unsaved album title');
  page.once('dialog', async (dialog) => {
    assert.equal(dialog.type(), 'confirm');
    await dialog.dismiss();
  });
  await page.getByRole('button', { name: '‹ Library', exact: true }).click();
  assert.equal(
    await details.getByLabel('Title', { exact: true }).inputValue(),
    'Unsaved album title',
  );
  page.once('dialog', async (dialog) => {
    assert.equal(dialog.type(), 'confirm');
    await dialog.accept();
  });
  await page.getByRole('button', { name: '‹ Library', exact: true }).click();
  await curator.waitFor({ state: 'hidden' });
  await openEntry(page, primaryId, 'identity');
  assert.equal(
    await details.getByLabel('Title', { exact: true }).inputValue(),
    'A test pressing',
    'discard changed the saved album',
  );
  await entryTab(page, 'copies');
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
      identity_link: item.identity_link,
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
  // Fresh text suggestions require disclosure after reopening; they are not disc matches.
  assert.equal(
    await metadataReview.locator('.candidate').count(),
    0,
    'text suggestions cluttered default album matches',
  );
  await metadataReview
    .getByRole('checkbox', { name: 'Show text-search suggestions and earlier results' })
    .check();
  await metadataReview.locator('.candidate.current').first().waitFor();
  assert.equal(
    await metadataReview.locator('.candidate').count(),
    3,
    'provider alternatives were not shown',
  );
  assert.equal(
    await metadataReview.locator('.candidate.current').count(),
    3,
    'fresh search candidates were not current',
  );
  // Each match is set beside the entry's own files.
  await expect(
    metadataReview.locator('.candidate').first().locator('.match-fit-summary'),
  ).toBeVisible();
  await page.setViewportSize({ width: 390, height: 844 });
  await metadataReview.locator('.candidate').first().scrollIntoViewIfNeeded();
  await page.screenshot({
    path: path.join(root, 'web/test-results/metadata-compare-mobile.png'),
    fullPage: true,
  });
  await page.setViewportSize({ width: 1440, height: 1000 });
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
  await page.route('**/metadata/artwork/**/thumbnail?attempt=*', (route) =>
    route.fulfill({ status: 503, body: 'temporary preview failure' }),
  );
  // Remount the image as if its first network load failed, then exercise Retry.
  await providerPreview.evaluate((image) => image.dispatchEvent(new Event('error')));
  await metadataReview
    .getByRole('button', { name: 'Retry front cover preview', exact: true })
    .click();
  await metadataReview
    .getByRole('button', { name: 'Retry front cover preview', exact: true })
    .waitFor();
  await page.unroute('**/metadata/artwork/**/thumbnail?attempt=*');
  await metadataReview
    .getByRole('button', { name: 'Retry front cover preview', exact: true })
    .click();
  await page.waitForFunction(() => {
    const image = document.querySelector('img[alt="Front cover preview"]');
    return image?.complete && image.naturalWidth > 0;
  });
  refuseCoverSize = true;
  await metadataReview.getByRole('button', { name: /Front cover/ }).click();
  await metadataReview.locator('.metadata-job .error').waitFor();
  await metadataReview.getByRole('button', { name: 'Dismiss lookup', exact: true }).click();
  refuseCoverSize = false;
  useLargeCover = true;
  const largeCover = await runLookup(metadataReview.getByRole('button', { name: /Front cover/ }));
  assert.equal(largeCover.stage, 'artwork_image');
  assert.equal(largeCover.result.artwork_error ?? null, null);
  const fullCover = await page.evaluate(async () => {
    const id = localStorage.getItem('primary-music-item-id');
    const item = await readCatalog(`/api/v1/items/${id}`);
    const metadata = await readCatalog(`/api/v1/items/${id}/metadata`);
    const response = await fetch(
      `/api/v1/collections/${item.collection_id}/assets/${metadata.authority.artwork_choice}/original`,
    );
    if (!response.ok) throw new Error(`original cover: ${response.status}`);
    const bytes = await response.arrayBuffer();
    const digest = [...new Uint8Array(await crypto.subtle.digest('SHA-256', bytes))]
      .map((n) => n.toString(16).padStart(2, '0'))
      .join('');
    return { bytes: bytes.byteLength, digest };
  });
  assert.equal(fullCover.bytes, providerLargePng.length);
  assert.equal(
    fullCover.digest,
    createHash('sha256').update(providerLargePng).digest('hex'),
    'saved provider original was resized or altered',
  );

  // A fresh lookup has its own recoverable Job but adds no equivalent provider
  // snapshot, cover Asset or authority revision. Exercise the actual UI commands.
  const retainedCoverState = () =>
    page.evaluate(async () => {
      const id = localStorage.getItem('primary-music-item-id');
      const item = await readCatalog(`/api/v1/items/${id}`);
      const metadata = await readCatalog(`/api/v1/items/${id}/metadata`);
      const snapshots = await readCatalog(
        `/api/v1/collections/${item.collection_id}/catalog-snapshots?limit=100`,
      );
      if (snapshots.next_cursor) throw new Error('fixture snapshot page is incomplete');
      return {
        assets: item.assets.map((asset) => asset.id).sort(),
        revision: metadata.revision,
        artwork: metadata.authority.artwork_choice,
        snapshots: snapshots.items
          .filter((value) => value.snapshot.provider === 'org.junk.providers.cover-art-archive')
          .map((value) => value.snapshot.id)
          .sort(),
      };
    });
  const beforeRepeatedCover = await retainedCoverState();
  async function repeatCoverCommand(button, stage) {
    const resolution = await runLookup(button);
    assert.equal(resolution.stage, stage);
    assert.equal(resolution.result.artwork_error ?? null, null);
    if (stage === 'artwork_listing')
      assert.ok(resolution.result.artwork_options.length > 0, 'cover listing offered no image');
  }
  await repeatCoverCommand(
    japaneseCandidate.getByRole('button', { name: 'Find cover art', exact: true }),
    'artwork_listing',
  );
  await repeatCoverCommand(
    metadataReview.getByRole('button', { name: /Front cover/ }),
    'artwork_image',
  );
  assert.deepEqual(
    await retainedCoverState(),
    beforeRepeatedCover,
    'equivalent cover lookup grew retained collection state',
  );
  // Archive the selected provider cover, reload, then explicitly select it again.
  // The existing archive-control UI is exercised earlier in this same journey.
  const archivedCover = await page.evaluate(async () => {
    const id = localStorage.getItem('primary-music-item-id');
    const item = await readCatalog(`/api/v1/items/${id}`);
    const metadata = await readCatalog(`/api/v1/items/${id}/metadata`);
    const asset = item.assets.find((asset) => asset.id === metadata.authority.artwork_choice);
    if (!asset) throw new Error('selected provider cover is missing');
    const response = await fetch(
      `/api/v1/collections/${item.collection_id}/assets/${asset.id}/archive?expected_revision=${asset.revision}`,
      { method: 'POST', headers: { 'idempotency-key': crypto.randomUUID() } },
    );
    if (!response.ok)
      throw new Error(`archive provider cover: ${response.status} ${await response.text()}`);
    const refreshed = await readCatalog(`/api/v1/items/${id}`);
    if (refreshed.assets.some((value) => value.id === asset.id))
      throw new Error('archived cover stayed active');
    return asset;
  });
  await page.reload();
  await metadataReview.getByRole('button', { name: /Front cover/ }).waitFor();
  await repeatCoverCommand(
    metadataReview.getByRole('button', { name: /Front cover/ }),
    'artwork_image',
  );
  assert.deepEqual(
    await retainedCoverState(),
    beforeRepeatedCover,
    'restoration duplicated provider snapshots, assets or metadata',
  );
  const restoredCover = await page.evaluate(async (id) => {
    const item = await readCatalog(
      `/api/v1/items/${localStorage.getItem('primary-music-item-id')}`,
    );
    const asset = item.assets.find((value) => value.id === id);
    const response = await fetch(
      `/api/v1/collections/${item.collection_id}/assets/${id}/thumbnail`,
    );
    return { asset, status: response.status };
  }, archivedCover.id);
  assert.equal(restoredCover.status, 200);
  assert.equal(restoredCover.asset.revision, archivedCover.revision + 2);
  assert.equal(restoredCover.asset.visibility, archivedCover.visibility);
  assert.equal(restoredCover.asset.alt_text, archivedCover.alt_text);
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
  await metadataReview.locator('.candidate.current').first().waitFor();
  assert.equal(
    await metadataReview.locator('.candidate.current').count(),
    1,
    'superseded versions became current after reopening metadata review',
  );
  assert.equal(
    await metadataReview.locator('.candidate').count(),
    1,
    'reopening metadata review exposed old search history by default',
  );
  await metadataReview
    .getByRole('checkbox', { name: 'Show text-search suggestions and earlier results' })
    .check();
  assert.ok(
    (await metadataReview.locator('.candidate').count()) >= 3,
    'reopening metadata review lost immutable candidate history',
  );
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

  const stalePublicationJob = await page.evaluate(async () => {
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
    const collection = (
      await request('/collection-search?limit=100', { method: 'GET' })
    ).items.find(
      (value) => value.binding.state === 'assigned' && value.binding.module === 'org.junk.music',
    );
    const itemId = crypto.randomUUID();
    const itemCommand = {
      collection_id: collection.id,
      title: 'Stale publication fixture',
      subtitle: 'before review',
      identity_link: { kind: 'none' },
      domain: { module: 'org.junk.music', schema_version: 1, payload: {} },
      identity: 'unidentified',
      translations: [],
      identifiers: [],
      wishlist: false,
    };
    const item = await request(`/items/${itemId}`, {
      method: 'PUT',
      body: JSON.stringify({ command: itemCommand, expected_revision: 0 }),
    });
    const staged = await request('/imports', {
      method: 'POST',
      body: JSON.stringify({
        collection_id: collection.id,
        package_name: 'stale-publication-job',
        files: [{ name: 'empty.bin', bytes: 0, sha256: null }],
      }),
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
    await request(`/items/${item.id}`, {
      method: 'PUT',
      body: JSON.stringify({
        command: { ...itemCommand, subtitle: 'changed after review' },
        expected_revision: item.revision,
      }),
    });
    const accepted = await request(`/imports/${reviewed.id}/publish`, { method: 'POST' });
    for (let attempt = 0; attempt < 100; attempt++) {
      const job = await request(`/jobs/${accepted.job_id}`, { method: 'GET' });
      if (job.state === 'failed') return accepted.job_id;
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
    throw new Error('stale publication job did not fail');
  });
  const workHistory = (await openActivity(page)).locator('.work-history');
  await workHistory.waitFor();
  if (await workHistory.getByRole('button', { name: 'Show work for all entries' }).count())
    await workHistory.getByRole('button', { name: 'Show work for all entries' }).click();
  await workHistory.getByLabel('Search work', { exact: true }).fill('stale-publication-job');
  await workHistory
    .locator('.job-list article')
    .filter({ hasText: 'stale-publication-job' })
    .getByRole('button', { name: 'Open work', exact: true })
    .click();
  assert.equal((await getJson(`/jobs/${stalePublicationJob}`)).attempt, 1);
  await workHistory
    .getByRole('region', { name: 'Task history' })
    .getByRole('button', { name: 'Retry failed work' })
    .click();
  await expect
    .poll(async () => (await getJson(`/jobs/${stalePublicationJob}`)).attempt, { timeout: 15000 })
    .toBe(2);
  await expect(
    workHistory.getByRole('region', { name: 'Task history' }).getByRole('article'),
  ).not.toHaveCount(0);
  await page.setViewportSize({ width: 390, height: 844 });
  await page.screenshot({
    path: path.join(root, 'web/test-results/jobs-mobile.png'),
    fullPage: true,
  });
  // The entry's page by its address, as a bookmark would open it.
  await openImportWork(interruptedId);
  await importWorkspace.scrollIntoViewIfNeeded();
  await page.screenshot({
    path: path.join(root, 'web/test-results/import-mobile.png'),
    fullPage: true,
  });
  // The entry's page by its address, as a bookmark would open it.
  await openEntry(page, primaryId);
  await page.setViewportSize({ width: 1440, height: 1000 });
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
      identity_link: item.identity_link,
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
  await clickAction(restoredCurator, 'Refresh tracks');
  const orderingPaths = ['music-tracks', 'music-disc-coverage', 'music-preparation-plan'].map(
    (endpoint) => `/api/v1/items/${musicItemId}/${endpoint}`,
  );
  const [originalRows, originalCoverage, originalPlan] = await page.evaluate(
    async (paths) => Promise.all(paths.map((path) => readCatalog(path))),
    orderingPaths,
  );
  const originalRow = originalRows[0];
  const originalSource = originalCoverage.sources.find(
    (source) =>
      source.capture_id === originalRow.capture_id &&
      source.source_representation_id === originalRow.source_representation_id,
  );
  const originalDisc = originalPlan.discs.find((disc) =>
    disc.sources.some(
      (source) => source.source_representation_id === originalRow.source_representation_id,
    ),
  );
  assert.ok(originalSource && originalDisc, 'ordering fixture needs a captured music source');
  const firstCapture = '00000000-0000-4000-8000-000000000001';
  const firstSource = '00000000-0000-4000-8000-000000000002';
  const orderedFixture = {
    rows: [
      ...originalRows.filter(
        (row) =>
          row.capture_id === originalRow.capture_id &&
          row.source_representation_id === originalRow.source_representation_id,
      ),
      ...originalRows
        .filter(
          (row) =>
            row.capture_id === originalRow.capture_id &&
            row.source_representation_id === originalRow.source_representation_id,
        )
        .map((row) => ({
          ...row,
          capture_id: firstCapture,
          source_representation_id: firstSource,
        })),
    ],
    coverage: {
      ...originalCoverage,
      release_id: releaseIds.english,
      release_title: 'Ordering fixture',
      media: [
        { position: 2, track_count: 2, registered_disc_ids: [] },
        { position: 1, track_count: 2, registered_disc_ids: [] },
      ],
      sources: [
        { ...originalSource, medium_position: 2, match_state: 'disc_id_matched' },
        {
          ...originalSource,
          capture_id: firstCapture,
          source_representation_id: firstSource,
          medium_position: 1,
          match_state: 'disc_id_matched',
        },
      ],
    },
    plan: {
      ...originalPlan,
      discs: [
        originalDisc,
        {
          ...originalDisc,
          capture_id: firstCapture,
          sources: originalDisc.sources.map((source) => ({
            ...source,
            capture_id: firstCapture,
            source_representation_id: firstSource,
            default_selected: true,
          })),
        },
      ],
    },
  };
  const orderingRoutes = [
    `**/api/v1/items/${musicItemId}/client-tracks/summary`,
    `**/api/v1/items/${musicItemId}/client-tracks?*`,
    ...orderingPaths.slice(1).map((path) => `**${path}`),
  ];
  const orderingSummary = {
    tracks_revision: 'ordering-fixture',
    total_items: orderedFixture.rows.length,
    pending: false,
  };
  for (const [index, route] of orderingRoutes.entries())
    await page.route(route, (handler) =>
      handler.fulfill({
        json: [
          orderingSummary,
          { summary: orderingSummary, items: orderedFixture.rows, next_cursor: null },
          orderedFixture.coverage,
          orderedFixture.plan,
        ][index],
      }),
    );
  await clickAction(restoredCurator, 'Refresh tracks');
  await expect
    .poll(() =>
      restoredCurator
        .locator('.music-disc')
        .evaluateAll((discs) => discs.map((disc) => disc.dataset.discKey)),
    )
    .toEqual([
      `${firstCapture}/${firstSource}`,
      `${originalRow.capture_id}/${originalRow.source_representation_id}`,
    ]);
  for (const route of orderingRoutes) await page.unroute(route);
  await clickAction(restoredCurator, 'Refresh tracks');
  await expect
    .poll(() =>
      restoredCurator
        .locator('.music-disc')
        .evaluateAll((discs) => discs.map((disc) => disc.dataset.discKey)),
    )
    .not.toContain(`${firstCapture}/${firstSource}`);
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
    // One refused request, matched by method: the page also reads the batches list.
    let refused = false;
    const refuse = (route) => {
      if (refused || route.request().method() !== 'POST') return route.fallback();
      refused = true;
      return route.fulfill({
        status: 503,
        contentType: 'application/json',
        body: JSON.stringify({
          error: { code: 'tools_unavailable', message: 'Test encoder unavailable' },
        }),
      });
    };
    await page.route('**/music-preparation-batches', refuse);
    await preparation.getByLabel('Add a format').selectOption('flac');
    await preparation.getByRole('button', { name: 'Add', exact: true }).click();
    await preparation.getByRole('alert').getByText('Test encoder unavailable').waitFor();
    await page.waitForTimeout(250);
    assert.match(
      await preparation.getByRole('alert').innerText(),
      /Test encoder unavailable/,
      'preparation failure was erased by refresh',
    );
    await page.unroute('**/music-preparation-batches', refuse);
    // The track list on Overview keeps its own refresh and failure notice.
    const listening = await entryTab(page, 'overview');
    const trackList = listening.getByRole('region', { name: 'Album tracks' });
    await expect(trackList.locator('.music-track').first()).toBeVisible();
    await showAction(trackList, 'Refresh tracks');
    await page.keyboard.press('Escape');
    await expect(cdCurator).toBeVisible();
    await expect(
      trackList.getByRole('button', { name: 'Album actions', exact: true }),
    ).toBeFocused();
    const availabilityFailure = (route) =>
      route.fulfill({
        status: 503,
        contentType: 'application/json',
        body: JSON.stringify({
          error: { code: 'temporarily_unavailable', message: 'Temporary availability failure' },
        }),
      });
    await page.route('**/client-tracks/summary', availabilityFailure);
    await clickAction(trackList, 'Refresh tracks');
    await trackList
      .getByRole('alert')
      .getByText('Temporary availability failure', { exact: true })
      .waitFor();
    await page.unroute('**/client-tracks/summary', availabilityFailure);
    await page.waitForResponse(
      (response) => response.url().endsWith('/client-tracks/summary') && response.status() === 200,
      { timeout: 15000 },
    );
    await entryTab(page, 'files');
    await preparation.getByLabel('Add a format').selectOption('flac');
    await preparation.getByRole('button', { name: 'Add', exact: true }).click();
    const albumBatch = preparation.getByRole('listitem', { name: 'FLAC' });
    await expect(albumBatch).toContainText('Making');
    assert.equal(
      await preparation.getByLabel('Add a format').isDisabled(),
      false,
      'accepted encoding blocked unrelated controls',
    );
    await expect(
      albumBatch.getByRole('button', { name: 'Finish' }),
      'active album still offers another preparation',
    ).toHaveCount(0);
    await entryTab(page, 'identity');
    assert.equal(
      await cdCurator.getByLabel('Title', { exact: true }).isDisabled(),
      false,
      'accepted encoding blocked unrelated inventory editing',
    );
    await entryTab(page, 'files');
    // Both requested tracks may run for this account; provider IO has reserved capacity.
    await expect
      .poll(
        async () =>
          page.evaluate(
            async () =>
              (
                (await readCatalog('/api/v1/jobs?limit=100', { busyAsNull: true }))?.items ?? []
              ).filter((job) => job.kind === 'music_derivative' && job.state === 'running').length,
          ),
        { timeout: 15000 },
      )
      .toBe(2);
    const beforeDownload = accurateRipRequests;
    accurateRipDelay = 3000;
    const [providerRequest] = await Promise.all([
      page.waitForRequest(
        (request) => request.method() === 'POST' && request.url().includes('/accuraterip-check'),
      ),
      cdDocket.getByRole('button', { name: 'Check now', exact: true }).click(),
    ]);
    // A separate low-level API owner shares the workflow's provider acquisition.
    const duplicate = await page.evaluate(
      async ({ item, source }) => {
        const { api } = await import('/app.js');
        const signal = AbortSignal.timeout(8000);
        const record = await api('/items/' + item, {
          signal,
          operation: 'Read the AccurateRip fixture album',
        });
        const capture = record.captures.find((c) => c.representations.some((r) => r.id === source));
        if (!capture) throw Error('The fixture album does not own the submitted audio source');
        const plan = await api(`/captures/${capture.id}/operations/plan`, {
          method: 'POST',
          signal,
          operation: 'Plan the AccurateRip fixture check',
          body: JSON.stringify({
            operation: 'org.junk.music.accuraterip-verification',
            operation_version: 1,
            representation_id: source,
            snapshot_id: null,
            selection: { maximum_offset: 0 },
          }),
        });
        const response = await fetch(`/api/v1/captures/${capture.id}/accuraterip-snapshots`, {
          method: 'POST',
          headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
          body: JSON.stringify({
            representation_id: source,
            structure_observation_id: plan.accuraterip_structure_observation_id,
          }),
        });
        if (!response.ok) throw Error(await response.text());
        return response.json();
      },
      { item: checkedAlbumId, source: JSON.parse(providerRequest.postData()).representation_id },
    );
    await expect.poll(() => accurateRipRequests, { timeout: 3000 }).toBe(beforeDownload + 1);
    assert.equal(
      await page.evaluate(
        async () =>
          (await readCatalog('/api/v1/jobs?limit=100')).items.filter(
            (job) => job.kind === 'music_derivative' && job.state === 'running',
          ).length,
      ),
      2,
      'provider download waited for encoding capacity',
    );
    await expect(cdCheck.getByRole('button', { name: 'Check now', exact: true })).toHaveCount(0);
    const cancellationPage = await context.newPage();
    await cancellationPage.goto(localSetup ? privateOrigin : `https://localhost:${port}`);
    await openActivity(cancellationPage);
    await cancellationPage
      .locator(`[data-work-open="job:${duplicate.job_id || duplicate.id}"]`)
      .click();
    await cancellationPage.getByRole('button', { name: 'Cancel task', exact: true }).click();
    await expect
      .poll(
        async () =>
          cancellationPage.evaluate(
            async (id) => (await readCatalog('/api/v1/jobs/' + id, { busyAsNull: true }))?.state,
            duplicate.job_id || duplicate.id,
          ),
        { timeout: 30000 },
      )
      .toMatch(/^(cancel_requested|cancelled)$/);
    await cancellationPage.close();
    await page.getByRole('button', { name: '‹ Library', exact: true }).click();
    await page.getByRole('searchbox', { name: 'Search collection' }).waitFor();
    await openEntry(page, null, 'files');
    await expect.poll(verifiedChecks, { timeout: 30000 }).toBe(2);
    await cdCheckSettled();
    await expect
      .poll(
        async () =>
          page.evaluate(
            async (id) => (await readCatalog('/api/v1/jobs/' + id, { busyAsNull: true }))?.state,
            duplicate.job_id || duplicate.id,
          ),
        { timeout: 30000 },
      )
      .toBe('cancelled');
    assert.equal(
      accurateRipRequests,
      beforeDownload + 1,
      'equivalent concurrent requests downloaded twice',
    );
    accurateRipDelay = 0;
    console.log(
      'Concurrent provider journey passed: two same-account encodes, reserved download, shared waiting, one-requester cancellation, reopen and unchanged refresh.',
    );
    await entryTab(page, 'files');
    // Preparing publishes Capture outputs independently of an inventory save.
    const inventoryRevision = await page.evaluate(async () => {
      const id = localStorage.getItem('primary-music-item-id');
      return (await readCatalog(`/api/v1/items/${id}`)).revision;
    });

    assert.equal(
      await page.evaluate(async () => {
        const id = localStorage.getItem('primary-music-item-id');
        return (await readCatalog(`/api/v1/items/${id}/music-preparation-batches`)).some(
          (batch) => batch.queued > 0 || batch.running > 0,
        );
      }),
      true,
      'all batch work settled before concurrent player acceptance could be observed',
    );
    const concurrentPage = await context.newPage();
    await concurrentPage.goto(localSetup ? privateOrigin : `https://localhost:${port}`);
    await concurrentPage.locator('.collection-scope summary').click();
    await concurrentPage.getByRole('button', { name: 'Shelf & stereo', exact: true }).click();
    await concurrentPage
      .locator('.collection-entry')
      .filter({ hasText: 'A test pressing' })
      .locator('button.collection-row')
      .click();
    await concurrentPage
      .locator('.collection-entry.expanded')
      .getByRole('button', { name: /^Add album to queue: / })
      .click(); /* An album that cannot play whole is refused with the server's reason and a way out; nothing is queued. */
    await expect(
      concurrentPage.locator('.collection-entry.expanded .row-message[role=alert]'),
    ).toContainText('Play single tracks');
    assert.equal(await concurrentPage.getByRole('button', { name: /^Resume queue/ }).count(), 0);
    await concurrentPage
      .locator('.collection-entry.expanded .row-track-play:not([disabled])')
      .first()
      .click();
    await concurrentPage.getByRole('region', { name: 'Music player' }).waitFor();
    await concurrentPage.waitForFunction(() => {
      const audio = document.querySelector('.music-player audio');
      return audio && !audio.paused && audio.currentTime > 0.1;
    });
    await concurrentPage.close();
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
    for (const width of [1440, 390]) {
      await page.setViewportSize({ width, height: 1000 });
      await expect(refreshedPlayer.locator('.music-track').first()).toBeVisible();
      await expect(
        refreshedPlayer.getByRole('link', { name: /Download FLAC/ }).first(),
      ).toBeVisible();
      await page.screenshot({ path: `/tmp/junk-compact-album-${width}.png` });
    }
    await page.setViewportSize({ width: 1440, height: 1000 });
    const more = refreshedPlayer.getByRole('button', { name: 'Track 1 actions', exact: true });
    await more.focus();
    await page.keyboard.press('Enter');
    await refreshedPlayer.getByRole('button', { name: 'Add to queue', exact: true }).waitFor();
    await page.keyboard.press('Escape');
    await expect(more).toBeFocused();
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
  await openExpert(page);
  const restoredWork = (await openActivity(page)).locator('.work-history');
  await page.context().setOffline(true);
  await restoredWork.getByRole('button', { name: 'Refresh work', exact: true }).click();
  await restoredWork.locator(':scope > .notice.error').waitFor();
  await page.context().setOffline(false);
  await restoredWork.getByRole('button', { name: 'Refresh work', exact: true }).click();
  await restoredWork.locator(':scope > .notice.error').waitFor({ state: 'detached' });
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
    await playbackPage.goto(localSetup ? privateOrigin : `https://localhost:${port}`);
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
    if (localSetup) {
      await playbackPage.goto(publicOrigin);
      await playbackPage.getByRole('note').first().waitFor();
    } else await playbackPage.reload();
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
    // A rejected old play promise must not overwrite a newer track's state.
    await player.locator('audio').evaluate((element) => {
      const play = element.play.bind(element);
      window.obsoletePlay = { started: false };
      element.play = () => {
        element.play = play;
        window.obsoletePlay.started = true;
        return new Promise((_, reject) => {
          window.obsoletePlay.reject = reject;
        });
      };
    });
    await player.getByRole('button', { name: 'Play', exact: true }).click();
    await playbackPage.waitForFunction(() => window.obsoletePlay?.started);
    await player.getByRole('button', { name: 'Next track' }).click();
    await playbackPage.waitForFunction((id) => {
      const audio = document.querySelector('.music-player audio');
      return audio?.dataset.representationId === id && !audio.paused && audio.currentTime > 0.1;
    }, expected[1].representation);
    await playbackPage.evaluate(async () => {
      window.obsoletePlay.reject(new DOMException('Obsolete request', 'AbortError'));
      await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      delete window.obsoletePlay;
    });
    assert.equal(
      await player.getByRole('alert').count(),
      0,
      'obsolete play failure overwrote the current track',
    );
    await player.getByRole('button', { name: 'Previous track' }).click();
    await player.getByRole('button', { name: 'Pause', exact: true }).click();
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
    await playbackPage.reload();
    await playbackPage.locator('h1#entry-title').waitFor();
    const rebuiltPlayer = playbackPage.getByRole('region', { name: 'Music player' });
    await playbackPage.getByRole('button', { name: 'Show queue', exact: true }).click();
    await rebuiltPlayer.waitFor();
    await rebuiltPlayer.locator('.now-playing').waitFor();
    await expect(rebuiltPlayer.locator('audio')).toHaveAttribute(
      'data-representation-id',
      expected[1].representation,
    );
    await expect(rebuiltPlayer.getByRole('button', { name: 'Play', exact: true })).toBeEnabled();
    assert.equal(
      await rebuiltPlayer.locator('audio').getAttribute('src'),
      null,
      'refresh retained stale playback state',
    );
    const brokenMedia = `**/api/v1/items/${playbackFixture.itemId}/representations/${expected[1].representation}/*`;
    await playbackPage.route(brokenMedia, (route) =>
      route.request().method() === 'GET'
        ? route.fulfill({
            status: 409,
            contentType: 'application/json',
            body: JSON.stringify({
              error: {
                code: 'prepared_media_invalid',
                message: 'Prepared audio differs from its recorded bytes.',
              },
            }),
          })
        : route.continue(),
    );
    await rebuiltPlayer.getByRole('button', { name: 'Play', exact: true }).click();
    await rebuiltPlayer.getByRole('alert').waitFor();
    await playbackPage.unroute(brokenMedia);
    await rebuiltPlayer.getByRole('button', { name: 'Play', exact: true }).click();
    await playbackPage.waitForFunction(() => {
      const audio = document.querySelector('.music-player audio');
      return audio && !audio.paused && audio.currentTime > 0.1;
    });
    const detachedAudio = await rebuiltPlayer.locator('audio').elementHandle();
    await playbackPage.getByRole('button', { name: '‹ Library', exact: true }).click();
    await playbackPage.getByRole('searchbox', { name: 'Search collection' }).waitFor();
    await rebuiltPlayer.waitFor();
    assert.deepEqual(
      await detachedAudio.evaluate((element) => ({
        connected: element.isConnected,
        paused: element.paused,
      })),
      { connected: true, paused: false },
      'closing album interrupted persistent playback',
    );
    if (!(await rebuiltPlayer.getByRole('region', { name: 'Currently playing list' }).isVisible()))
      await rebuiltPlayer.getByRole('button', { name: 'Queue (2)', exact: true }).click();
    await rebuiltPlayer
      .getByRole('button', { name: 'Remove Track 02 from queue', exact: true })
      .click();
    assert.deepEqual(
      await detachedAudio.evaluate((element) => ({
        paused: element.paused,
        src: element.getAttribute('src'),
      })),
      { paused: true, src: null },
      'removing current track retained buffered playback',
    );
    await rebuiltPlayer.getByRole('button', { name: 'Queue (1)', exact: true }).click();
    await rebuiltPlayer.getByRole('button', { name: 'Play', exact: true }).click();
    await detachedAudio.dispose();
    await playbackPage.getByRole('button', { name: 'Open A test pressing', exact: true }).click();
    await playbackPage.locator('h1#entry-title').waitFor();
    await rebuiltPlayer.waitFor();
    const expiredAudio = await rebuiltPlayer.locator('audio').elementHandle();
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
    await playbackPage.goto(localSetup ? privateOrigin : `https://localhost:${port}`);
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
    if (localSetup) await playbackPage.goto(publicOrigin);
    else await playbackPage.reload();
    await playbackPage.locator('.collection-scope summary').click();
    await playbackPage.getByRole('button', { name: 'Shelf & stereo', exact: true }).click();
    await playbackPage.getByRole('button', { name: 'Open A test pressing', exact: true }).click();
    await playbackPage.locator('h1#entry-title').waitFor();
    await playbackPage.getByRole('button', { name: /^Resume queue/ }).click();
    await rebuiltPlayer.waitFor();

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
    await rebuiltPlayer.getByRole('alert').waitFor();
    assert.equal(
      await rebuiltPlayer.locator('audio').getAttribute('src'),
      null,
      'revoked viewer retained an active media request',
    );
    assert.deepEqual(playbackErrors, []);
    console.log(
      `Browser playback qualified: Google Chrome ${browserVersion}; audio/flac=${codec.support}; actual start, pause/resume, seek, next/previous, natural ended advance, clean reload, and grant revocation passed.`,
    );
    await playbackContext.close();
  }
  await page.locator('.collection-row img').waitFor({ state: 'visible' });
  assert.equal(await page.locator('.collection-row img').count(), 1);
  if (localSetup) {
    const clientPage = await context.newPage();
    await clientPage.goto(publicOrigin);
    await clientPage.getByRole('note').first().waitFor();
    assert.equal(
      await clientPage
        .getByRole('navigation', { name: 'Places' })
        .getByRole('button', { name: 'Review', exact: true })
        .count(),
      0,
    );
    assert.equal(
      await clientPage.evaluate(async () => {
        const response = await fetch('/administration.js');
        return response.status;
      }),
      404,
    );
    await clientPage.close();
  }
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
  assert.equal(await guided.getByLabel('Look up names and covers').isChecked(), true);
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
  let importAudio;
  if (hasFlac) {
    const providerRow = page
      .locator('.collection-entry')
      .filter({ hasText: 'Provider pressing' })
      .first()
      .locator('button.collection-row');
    if ((await providerRow.getAttribute('aria-expanded')) !== 'true') await providerRow.click();
    const player = page.getByRole('region', { name: 'Music player' });
    if (!(await player.isVisible()))
      await page.getByRole('button', { name: 'Show queue', exact: true }).click();
    if (!(await player.getByRole('region', { name: 'Currently playing list' }).isVisible()))
      await player.getByRole('button', { name: /Queue \(/ }).click();
    await player.getByRole('button', { name: 'Clear queue', exact: true }).click();
    await page
      .locator('.collection-entry.expanded')
      .getByRole('button', { name: /^Add album to queue: / })
      .click();
    importAudio = await player.locator('audio').elementHandle();
    await importAudio.evaluate((element) => {
      element.loop = true;
    });
    await player.getByRole('button', { name: 'Play', exact: true }).click();
    await page.waitForFunction(() => {
      const audio = document.querySelector('.music-player audio');
      return audio && !audio.paused && audio.currentTime > 0.1;
    });
  }
  // Queue playback remains the same element while browsing and adding another album.
  if (importAudio) {
    await page.locator('.collection-entry.expanded button.collection-row').click();
    await page.locator('.collection-row').filter({ hasText: 'A test pressing' }).click();
    assert.deepEqual(
      await importAudio.evaluate((element) => ({
        connected: element.isConnected,
        paused: element.paused,
      })),
      { connected: true, paused: false },
      'browsing another album stopped the queue',
    );
    // This album cannot be queued whole (its disc list is not known); its tracks append one by one.
    const pressing = page
      .locator('.collection-entry.expanded')
      .getByRole('region', { name: 'Tracks of A test pressing', exact: true });
    await pressing.locator('.row-track').nth(1).waitFor();
    const pressingTracks = await pressing.locator('.row-track').count();
    for (let index = 0; index < pressingTracks; index++)
      await pressing
        .locator('.row-track')
        .nth(index)
        .getByRole('button', { name: /^Add to queue: / })
        .click();
    const dock = page.getByRole('region', { name: 'Music player' });
    if (!(await dock.isVisible()))
      await page.getByRole('button', { name: 'Show queue', exact: true }).click();
    if (!(await dock.getByRole('region', { name: 'Currently playing list' }).isVisible()))
      await dock.getByRole('button', { name: /Queue \(/ }).click();
    const queue = dock.getByRole('region', { name: 'Currently playing list' });
    assert.ok((await queue.locator('li').count()) >= 3, 'second album did not append to the queue');
    await queue
      .getByRole('button', { name: /Move .* up/ })
      .last()
      .click();
    await queue
      .getByRole('button', { name: /Remove .* from queue/ })
      .last()
      .click();
    assert.deepEqual(
      await importAudio.evaluate((element) => ({
        connected: element.isConnected,
        paused: element.paused,
      })),
      { connected: true, paused: false },
      'editing a different queued track stopped playback',
    );
    await dock.getByRole('button', { name: /Queue \(/ }).click();
  }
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
  await folderImport.getByLabel('Look up names and covers').uncheck();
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
  if (importAudio) {
    assert.deepEqual(
      await importAudio.evaluate((element) => ({
        connected: element.isConnected,
        paused: element.paused,
      })),
      { connected: true, paused: false },
      'background imports displaced the playing album',
    );
    await importAudio.evaluate((element) => {
      element.pause();
      element.loop = false;
    });
  }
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
  const fixtureBase = localSetup ? privateOrigin : `https://localhost:${port}`;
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
  // Descriptor availability alone must not enable an unsupported stored Item.
  await fixturePage.route('**/api/v1/library?*', async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    body.items = body.items
      .slice(0, 1)
      .map((item) => ({ ...item, title: 'Unsupported schema fixture', can_edit: false }));
    await route.fulfill({ response, json: body });
  });
  // Curation now refreshes the Item instead of trusting a possibly stale browse row;
  // keep this synthetic unsupported schema consistent on both read surfaces.
  await fixturePage.route('**/api/v1/items/*', async (route) => {
    if (route.request().method() !== 'GET') return route.fallback();
    const response = await route.fetch();
    const item = await response.json();
    await route.fulfill({
      response,
      json: {
        ...item,
        title: 'Unsupported schema fixture',
        domain: { ...item.domain, schema_version: 99 },
        effective_permissions: { ...item.effective_permissions, can_curate: false },
        content_permissions: {
          can_edit: false,
          status: 'item_schema_unsupported',
          message: 'Unsupported stored schema fixture.',
        },
      },
    });
  });
  await fixturePage.goto(fixtureBase + '/');
  await fixturePage
    .getByRole('button', { name: 'Open Unsupported schema fixture', exact: true })
    .click();
  await fixturePage.locator('h1#entry-title').waitFor();
  assert.equal(
    await fixturePage
      .getByRole('button', { name: 'Remove or delete…', exact: true, includeHidden: true })
      .count(),
    0,
  );
  await clickAction(fixturePage, 'People with access');
  const readOnlyForm = fixturePage.getByRole('region', { name: 'People', exact: true });
  await readOnlyForm.waitFor();
  assert.equal(await readOnlyForm.getByLabel('Title', { exact: true }).count(), 0);
  await fixturePage.goBack();
  await fixturePage.unroute('**/api/v1/collection-types');
  await fixturePage.route('**/api/v1/collection-types', (route) => route.fulfill({ json: [] }));
  await fixturePage.reload();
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
      identity_link: { kind: 'none' },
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
  if (!localSetup) {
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
            identity_link: { kind: 'none' },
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
    localSetup
      ? 'Local setup smoke passed: wrong-origin guidance, repaired origin, preserved TLS/account state, client-only routing, private management, inventory/assets, typed collection creation/wrong-owner rejection, role denial and session expiry.'
      : 'Browser smoke passed: session login/expiry, management bundles, inventory, role-aware artwork controls/rows, typed collection creation/wrong-owner rejection, search, role denial and WebAuthn registration/login.',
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
