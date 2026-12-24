import { stopProcess } from './support/runtime.mjs';
// Actual browser setup, mixed-mode game intake and listening against an isolated server.
import { chromium, expect, fixtureCertificateArgs } from './support/browser.mjs';
import { spawn, spawnSync } from './support/runtime.mjs';
import { mkdtemp, mkdir, writeFile, readFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import assert from 'node:assert/strict';
import { openEntry } from './shell.mjs';
import { randomBytes } from 'node:crypto';
import { clickAction } from './actions.mjs';
import { fixturePorts } from './support/runtime.mjs';
const ports = await fixturePorts(3);
const root = path.resolve(import.meta.dirname, '../..');
const ffmpegPath =
  process.env.COLLECTOR_TEST_FFMPEG ||
  spawnSync('which', ['ffmpeg'], { encoding: 'utf8' }).stdout?.trim();
assert.ok(ffmpegPath, 'Install ffmpeg or set COLLECTOR_TEST_FFMPEG before game-audio acceptance');
assert.equal(
  spawnSync(ffmpegPath, ['-version'], { timeout: 10000 }).status,
  0,
  'The test FFmpeg encoder must be executable',
);
const scratch = await mkdtemp(path.join(tmpdir(), 'collector-game-audio-'));
const config = path.join(scratch, 'collector.toml');
const password = randomBytes(24).toString('hex');
const origin = `https://localhost:${ports[2]}`;
const fixture = path.join(scratch, 'Game soundtrack');
await mkdir(fixture);
let files, trackCount;
if (process.env.COLLECTOR_GAME_CUE) {
  const cue = path.resolve(process.env.COLLECTOR_GAME_CUE);
  const text = await readFile(cue, 'utf8');
  assert.ok(text.length <= 1024 * 1024);
  files = [
    cue,
    ...[...text.matchAll(/^\s*FILE "([^"\n]+)" BINARY\s*$/gm)].map((match) =>
      path.join(path.dirname(cue), match[1]),
    ),
  ];
  trackCount = [...text.matchAll(/^\s*TRACK \d+ AUDIO\s*$/gm)].length;
  assert.ok(trackCount > 0);
} else {
  await writeFile(
    path.join(fixture, 'game.cue'),
    'FILE "disc.bin" BINARY\n TRACK 01 MODE2/2352\n INDEX 01 00:00:00\n TRACK 02 AUDIO\n INDEX 01 00:01:00\n TRACK 03 AUDIO\n INDEX 01 00:06:00\n',
  );
  const pcm = Buffer.alloc(11 * 75 * 2352);
  for (let frame = 0; frame < pcm.length / 4; frame++) {
    pcm.writeInt16LE(Math.round(Math.sin((frame * 2 * Math.PI * 440) / 44100) * 4096), frame * 4);
    pcm.writeInt16LE(
      Math.round(Math.sin((frame * 2 * Math.PI * 660) / 44100) * 4096),
      frame * 4 + 2,
    );
  }
  await writeFile(path.join(fixture, 'disc.bin'), pcm);
  files = ['game.cue', 'disc.bin'].map((file) => path.join(fixture, file));
  trackCount = 2;
}
await writeFile(
  config,
  `archive = "${scratch}/archive"\nstate = "${scratch}/state"\npublic_bind = "127.0.0.1:${ports[0]}"\nprivate_bind = "127.0.0.1:${ports[1]}"\nlan_bind = "127.0.0.1:${ports[2]}"\nlocal_playback_bind = "127.0.0.1:0"\nauthentication_origin = "${origin}"\nallowed_origins = ["${origin}"]\ntls_names = ["localhost", "127.0.0.1"]\nendpoints = ["${origin}"]\n[exposure]\npublic_curation = true\npublic_administration = true\n[encoders]\nffmpeg = ${JSON.stringify(ffmpegPath)}\n[inboxes]\npurchases = "${scratch}"\n`,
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
let browser, page;
try {
  for (let i = 0; i < 300; i++) {
    try {
      if ((await fetch(`http://127.0.0.1:${ports[0]}/healthz`)).ok) break;
    } catch {}
    if (server.exitCode !== null) throw Error(logs);
    await new Promise((r) => setTimeout(r, 100));
  }
  browser = await chromium.launch({
    mode: process.env.COLLECTOR_TEST_BROWSER || 'chrome',
    args: fixtureCertificateArgs(await readFile(path.join(scratch, 'state/tls/cert.pem'), 'utf8')),
    headless: true,
  });
  const context = await browser.newContext({
    ignoreHTTPSErrors: true,
    viewport: { width: 1440, height: 1000 },
  });
  context.setDefaultTimeout(30000);
  page = await context.newPage();
  const errors = [];
  const api = (url) => page.evaluate((u) => readCatalog(u), url);
  page.on('pageerror', (e) => errors.push(e.message));
  await page.goto(origin);
  await page.getByLabel('Username', { exact: true }).fill('owner');
  await page.getByLabel('Password', { exact: true }).fill(password);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await page.getByRole('button', { name: 'Create collection', exact: true }).click();
  const admin = page.locator('.settings-content');
  await admin.getByLabel('Collection name').fill('Game shelf');
  await admin.getByRole('combobox', { name: /Collection type/ }).selectOption('org.junk.games');
  await admin.getByRole('button', { name: 'Create collection', exact: true }).click();
  await expect
    .poll(async () =>
      (await api('/api/v1/collection-search?limit=50')).items.some((c) => c.name === 'Game shelf'),
    )
    .toBe(true);
  await expect(admin.getByRole('alert')).toHaveCount(0);
  await page.getByRole('button', { name: 'Library', exact: true }).click();
  const collection = await page.evaluate(async () => {
    const data = await readCatalog('/api/v1/collection-search?limit=50');
    return data.items.find((c) => c.name === 'Game shelf').id;
  });
  await page.goto(`${origin}/imports?collection=${collection}`);
  const imports = page.getByRole('region', { name: 'Add', exact: true });
  await imports.getByLabel('Choose files', { exact: true }).setInputFiles(files);
  await expect(imports.getByRole('button', { name: 'Start import', exact: true })).toBeEnabled();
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
      { timeout: process.env.COLLECTOR_GAME_CUE ? 600000 : 60000 },
    )
    .toBe('succeeded');
  await openEntry(page, item, 'overview');
  const tracks = page.getByRole('region', { name: 'Album tracks' });
  await expect(tracks.locator('.music-track')).toHaveCount(trackCount);
  await expect(
    tracks.locator('.music-track[data-track-position="2"] .track-title strong'),
  ).toHaveAttribute('title', 'Track 02');
  // Track titles are edited on the Overview tab with the Edit tracks switch.
  const editor = page.locator('.entry-page');
  await editor.getByRole('switch', { name: 'Edit tracks' }).click();
  const trackForm = editor.getByRole('form', { name: 'Edit tracks' });
  await trackForm
    .locator('.track-edit-row[data-track-position="2"]')
    .getByLabel(/^Title of /)
    .fill('Game theme');
  await trackForm.getByRole('button', { name: 'Save tracks', exact: true }).click();
  await expect(trackForm).toHaveCount(0);
  await expect(
    editor.locator('.music-track[data-track-position="2"] .track-title strong'),
  ).toHaveAttribute('title', 'Game theme');
  // Saving System on Identity (and resetting it) must preserve soundtrack track_overrides.
  await openEntry(page, item, 'identity');
  const systemRegion = page.getByRole('region', { name: 'System', exact: true });
  await systemRegion.getByRole('combobox').selectOption('Sega - Saturn');
  await systemRegion.getByRole('button', { name: 'Save system', exact: true }).click();
  await expect(
    systemRegion.getByRole('button', { name: 'Save system', exact: true }),
  ).toBeDisabled();
  await systemRegion.getByRole('combobox').selectOption({ index: 0 });
  await systemRegion.getByRole('button', { name: 'Save system', exact: true }).click();
  await expect(
    systemRegion.getByRole('button', { name: 'Save system', exact: true }),
  ).toBeDisabled();
  await openEntry(page, item, 'overview');
  await expect(
    editor.locator('.music-track[data-track-position="2"] .track-title strong'),
  ).toHaveAttribute('title', 'Game theme');
  // Per-track on-demand FLAC export works for game soundtrack disc tracks.
  const flacLinks = tracks.locator('a.track-format.ready[href*="/music-exports/"]');
  await expect(flacLinks).toHaveCount(trackCount);
  const flacHref = await flacLinks.first().getAttribute('href');
  assert.ok(flacHref);
  const exported = await page.evaluate(async (href) => {
    const response = await fetch(href);
    const bytes = new Uint8Array(await response.arrayBuffer());
    return { status: response.status, magic: String.fromCharCode(...bytes.slice(0, 4)) };
  }, flacHref);
  assert.deepEqual(exported, { status: 200, magic: 'fLaC' });
  await openEntry(page, item, 'overview');
  await expect(
    tracks.locator('.music-track[data-track-position="2"] .track-title strong'),
  ).toHaveAttribute('title', 'Game theme');
  // A game's header plays its soundtrack, where an album's header has Play.
  await page
    .locator('.entry-actions')
    .getByRole('button', { name: 'Play soundtrack', exact: true })
    .click();
  const player = page.getByRole('region', { name: 'Music player' });
  await page.waitForFunction(() => {
    const a = document.querySelector('.music-player audio');
    return a && !a.paused && a.currentTime > 0.05;
  });
  await player.locator('audio').evaluate((a) => (a.currentTime = 2));
  await page.waitForFunction(
    () => document.querySelector('.music-player audio')?.currentTime > 2.05,
  );
  await player.locator('.queue-toggle').click();
  await expect(
    page.getByRole('region', { name: 'Currently playing list' }).locator('ol > li'),
  ).toHaveCount(trackCount);
  await player.locator('.queue-toggle').click();
  await player.getByRole('button', { name: 'Pause', exact: true }).click();
  await clickAction(tracks, 'Add album to list');
  const chooser = page.getByRole('dialog', { name: 'Add to list', exact: true });
  await chooser.getByLabel('New list name').fill('Game playlist');
  await chooser.getByRole('button', { name: 'Append to list', exact: true }).click();
  await chooser.getByRole('button', { name: 'Open list', exact: true }).click();
  const lists = page.getByRole('region', { name: 'Collection lists' });
  await expect(lists.locator('.saved-list-entries li')).toHaveCount(trackCount);
  await lists.getByRole('button', { name: 'Play playlist', exact: true }).click();
  await page.waitForFunction(() => {
    const a = document.querySelector('.music-player audio');
    return a && !a.paused && a.currentTime > 0.05;
  });
  const songs = await page.evaluate(
    async (id) => await readCatalog(`/api/v1/collections/${id}/music-search?search=Game%20theme`),
    collection,
  );
  assert.equal(songs.items.length, 1);
  assert.equal(songs.items[0].sources[0].track_position, 2);
  await page.setViewportSize({ width: 390, height: 844 });
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
  assert.deepEqual(errors, []);
  console.log(
    `Game CD audio browser acceptance passed (Chrome ${await browser.version()}): setup, mixed-mode import, title edit/reload, real FLAC preparation, playback/seek, audio-only playlist, source-bound search and mobile layout. Artifacts: ${scratch}`,
  );
} catch (error) {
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
  await browser?.close();
  await stopProcess(server);
}
