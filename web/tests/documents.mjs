import { stopProcess } from './support/runtime.mjs';
// Actual document attachment and preview workflow against an isolated server.
import { chromium, expect } from './support/browser.mjs';
import { spawn, spawnSync } from './support/runtime.mjs';
import { mkdtemp, writeFile, readFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import assert from 'node:assert/strict';
import { entryTab } from './shell.mjs';
import { randomBytes, createHash } from 'node:crypto';
import { fixturePorts } from './support/runtime.mjs';
const ports = await fixturePorts(3);

const root = path.resolve(import.meta.dirname, '../..');
const scratch = await mkdtemp(path.join(tmpdir(), 'collector-documents-'));
const config = path.join(scratch, 'collector.toml');
const password = randomBytes(24).toString('hex');
const origin = `https://localhost:${ports[2]}`;

await writeFile(
  config,
  `archive = "${scratch}/archive"\nstate = "${scratch}/state"\npublic_bind = "127.0.0.1:${ports[0]}"\nprivate_bind = "127.0.0.1:${ports[1]}"\nlan_bind = "127.0.0.1:${ports[2]}"\nlocal_playback_bind = "127.0.0.1:0"\nauthentication_origin = "${origin}"\nallowed_origins = ["${origin}"]\ntls_names = ["localhost", "127.0.0.1"]\nendpoints = ["${origin}"]\n[exposure]\npublic_curation = true\npublic_administration = true\n[inboxes]\npurchases = "${scratch}"\n`,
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
  const publicKey = spawnSync('openssl', [
    'x509',
    '-in',
    path.join(scratch, 'state/tls/cert.pem'),
    '-pubkey',
    '-noout',
  ]);
  assert.equal(publicKey.status, 0);
  const publicDer = spawnSync('openssl', ['pkey', '-pubin', '-outform', 'DER'], {
    input: publicKey.stdout,
  });
  assert.equal(publicDer.status, 0);
  const certificatePin = createHash('sha256').update(publicDer.stdout).digest('base64');
  browser = await chromium.launch({
    mode: process.env.COLLECTOR_TEST_BROWSER || 'chrome',
    args: [`--ignore-certificate-errors-spki-list=${certificatePin}`],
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
  await admin.getByLabel('Collection name').fill('Document shelf');
  await admin.getByRole('combobox', { name: /Collection type/ }).selectOption('org.junk.music');
  await admin.getByRole('button', { name: 'Create collection', exact: true }).click();
  await expect
    .poll(async () =>
      (await api('/api/v1/collection-search?limit=50')).items.some(
        (c) => c.name === 'Document shelf',
      ),
    )
    .toBe(true);
  await expect(admin.getByRole('alert')).toHaveCount(0);
  await page.getByRole('button', { name: 'Library', exact: true }).click();
  const collection = await page.evaluate(async () => {
    const data = await readCatalog('/api/v1/collection-search?limit=50');
    return data.items.find((c) => c.name === 'Document shelf').id;
  });
  await page.goto(`${origin}/?collection=${collection}`);
  await page.getByRole('main').getByRole('button', { name: 'Add', exact: true }).click();
  await page
    .getByRole('region', { name: 'Add', exact: true })
    .getByRole('radio', { name: 'No files, just record it' })
    .check();
  const adding = page.getByRole('region', { name: 'Record an entry without files' });
  await adding.getByLabel('Title', { exact: true }).fill('Manuals and receipts');
  await adding.getByRole('button', { name: 'Add entry', exact: true }).click();
  await page.locator('h1#entry-title').getByText('Manuals and receipts').waitFor();
  await expect
    .poll(
      async () =>
        (await api('/api/v1/items?search=Manuals%20and%20receipts&limit=10')).items.length,
    )
    .toBe(1);
  const item = await page.evaluate(async () => {
    const data = await readCatalog('/api/v1/items?search=Manuals%20and%20receipts&limit=10');
    return data.items[0].id;
  });
  const editor = await entryTab(page, 'attachments');
  const attach = editor.getByRole('region', { name: 'Add attachments' });
  const files = attach.locator('input[type=file]');
  // A file over the limit is refused before anything is sent, and stays out of the way of the others.
  const requests = [];
  page.on('request', (request) => {
    if (
      request.method() === 'POST' &&
      new URL(request.url()).pathname === `/api/v1/collections/${collection}/assets`
    )
      requests.push(request.headers()['idempotency-key']);
  });
  await files.setInputFiles({
    name: 'huge.pdf',
    mimeType: 'application/pdf',
    buffer: Buffer.alloc(20 * 1024 * 1024 + 1),
  });
  const huge = attach.locator('.upload-row').filter({ hasText: 'huge.pdf' });
  await huge.getByText(/at most 20 MiB/).waitFor();
  await expect(attach.getByRole('button', { name: /^Add \d+ files?$/ })).toHaveCount(0);
  await huge.getByRole('button', { name: "Don't add huge.pdf", exact: true }).click();
  await expect(huge).toHaveCount(0);
  await files.setInputFiles(
    path.join(root, 'crates/collector-store/tests/fixtures/documents/manual.pdf'),
  );
  const staged = attach.locator('.upload-row').filter({ hasText: 'manual.pdf' });
  await expect(staged.getByLabel('Who can see it')).toHaveValue('curators');
  await expect(staged.getByLabel('Name')).toHaveValue('manual');
  await staged.getByLabel('Who can see it').selectOption('shared');
  // The answer is lost twice after the server saved the file; trying again must not add a second copy.
  await page.route(
    `**/api/v1/collections/${collection}/assets?*`,
    async (route) => {
      const response = await route.fetch();
      assert.equal(response.status(), 200);
      await route.abort('failed');
    },
    { times: 2 },
  );
  await attach.getByRole('button', { name: 'Add 1 file', exact: true }).click();
  await staged.getByRole('button', { name: 'Try again', exact: true }).waitFor();
  // The stopped upload is listed in the app's upload bar too, until it is sent.
  const stoppedBar = page
    .locator('.upload-bar.error')
    .filter({ hasText: '1 attachment for “Manuals and receipts”' });
  await stoppedBar.waitFor();
  await expect(staged.getByLabel('Who can see it')).toBeDisabled();
  await expect(staged.getByLabel('Name')).toBeDisabled();
  await staged.getByRole('button', { name: 'Try again', exact: true }).click();
  const editorDocuments = editor.getByRole('region', { name: 'Documents', exact: true });
  await editorDocuments.getByText('manual', { exact: true }).waitFor();
  await expect(staged).toHaveCount(0);
  await expect(stoppedBar).toHaveCount(0);
  await expect.poll(async () => (await api(`/api/v1/items/${item}`)).assets.length).toBe(1);
  assert.equal(requests.length, 3);
  assert.equal(new Set(requests).size, 1);
  const pdfAsset = await page.evaluate(async (id) => {
    const data = await readCatalog(`/api/v1/items/${id}`);
    if (data.assets.length !== 1) throw Error('Upload retry duplicated document');
    if (data.primary_artwork) throw Error('Document became artwork');
    return data.assets[0].id;
  }, item);
  await entryTab(page, 'overview');
  const documents = page.getByRole('region', { name: 'Documents', exact: true });
  await documents.getByText('manual', { exact: true }).waitFor();
  const [popup] = await Promise.all([
    page.waitForEvent('popup'),
    documents.getByRole('link', { name: 'Open manual', exact: true }).click(),
  ]);
  await popup.waitForLoadState('load');
  assert.match(popup.url(), new RegExp(`/assets/${pdfAsset}/original$`));
  await expect
    .poll(
      () =>
        popup
          .frames()
          .some((frame) =>
            frame.url().startsWith('chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/'),
          ),
      { timeout: 30000 },
    )
    .toBe(true);
  const viewer = popup
    .frames()
    .find((frame) =>
      frame.url().startsWith('chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/'),
    );
  await viewer.locator('embed').waitFor({ state: 'attached' });
  await expect
    .poll(() => viewer.locator('pdf-viewer').evaluate((element) => element.loadProgress_), {
      timeout: 30000,
    })
    .toBe(100);
  await popup.screenshot({ path: path.join(scratch, 'pdf-preview.png') });
  await popup.close();
  await documents.getByRole('button', { name: 'Edit attachments', exact: true }).click();
  await editor.waitFor();
  const text =
    '<script>globalThis.documentExecuted=true</script>\n' +
    ('日本語 longword'.repeat(30) + '\n').repeat(1000);
  await files.setInputFiles({
    name: 'notes.txt',
    mimeType: 'text/plain',
    buffer: Buffer.from(text),
  });
  await attach.locator('.upload-row').getByLabel('Who can see it').selectOption('shared');
  await page.route(
    `**/api/v1/collections/${collection}/assets?*`,
    async (route) => {
      await new Promise((resolve) => setTimeout(resolve, 2000));
      await route.continue();
    },
    { times: 1 },
  );
  // Leaving the tab while a file is sent neither asks nor stops it; the upload bar shows it meanwhile.
  page.once('dialog', (dialog) => {
    errors.push(`unexpected dialog: ${dialog.message()}`);
    void dialog.dismiss();
  });
  await attach.getByRole('button', { name: 'Add 1 file', exact: true }).click();
  await entryTab(page, 'overview');
  await page
    .getByRole('status', { name: 'Uploads in progress' })
    .getByText('1 attachment for “Manuals and receipts”', { exact: false })
    .waitFor();
  await expect(page.getByRole('status', { name: 'Uploads in progress' })).toHaveCount(0);
  await entryTab(page, 'attachments');
  await editorDocuments.getByText('notes', { exact: true }).waitFor();
  await expect.poll(async () => (await api(`/api/v1/items/${item}`)).assets.length).toBe(2);
  await entryTab(page, 'overview');
  await page.reload();
  await documents.getByRole('button', { name: 'Read notes', exact: true }).click();
  const preview = page.getByRole('dialog', { name: 'notes', exact: true });
  await preview.locator('pre').getByText('<script>', { exact: false }).waitFor();
  await expect(preview.locator('.notice')).toHaveCount(1);
  assert.ok((await preview.locator('pre').textContent()).length < text.length);
  assert.equal(await page.evaluate(() => globalThis.documentExecuted), undefined);
  assert.equal(await preview.locator('script').count(), 0);
  await page.setViewportSize({ width: 390, height: 844 });
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
  await page.screenshot({ path: path.join(scratch, 'text-mobile.png'), fullPage: true });
  await preview.getByRole('button', { name: 'Close document preview' }).click();
  const [download] = await Promise.all([
    page.waitForEvent('download'),
    documents.getByRole('link', { name: 'Download notes', exact: true }).click(),
  ]);
  assert.equal(download.suggestedFilename(), 'notes.txt');
  const downloaded = path.join(scratch, 'notes.txt');
  await download.saveAs(downloaded);
  assert.equal(await readFile(downloaded, 'utf8'), text);
  await page.setViewportSize({ width: 1440, height: 1000 });
  await documents.getByRole('button', { name: 'Edit attachments', exact: true }).click();
  await editorDocuments.getByRole('button', { name: 'Edit notes', exact: true }).click();
  const edit = editorDocuments.getByRole('form', { name: 'Edit notes' });
  await edit.getByLabel('Who can see it').selectOption('curators');
  await expect(edit).toHaveAttribute('data-unsaved', 'true');
  await edit.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(edit).toHaveCount(0);
  await expect
    .poll(
      async () =>
        (await api(`/api/v1/items/${item}`)).assets.find((a) => a.alt_text === 'notes')?.visibility,
    )
    .toBe('curators');
  // Deleting asks first and deletes only the named document.
  await editorDocuments.getByRole('button', { name: 'Delete notes', exact: true }).click();
  const confirm = page.getByRole('dialog', { name: 'Delete “notes”?' });
  await confirm.getByText(/can't undo/).waitFor();
  await confirm.getByRole('button', { name: 'Cancel', exact: true }).click();
  await expect(confirm).toHaveCount(0);
  assert.equal((await api(`/api/v1/items/${item}`)).assets.length, 2, 'cancel deleted something');
  await editorDocuments.getByRole('button', { name: 'Delete notes', exact: true }).click();
  await confirm.getByRole('button', { name: 'Delete', exact: true }).click();
  await expect(confirm).toHaveCount(0);
  await expect(editorDocuments.getByText('notes', { exact: true })).toHaveCount(0);
  await expect
    .poll(async () => (await api(`/api/v1/items/${item}`)).assets.map((a) => a.id))
    .toEqual([pdfAsset]);
  await entryTab(page, 'overview');
  await expect(documents.getByText('notes', { exact: true })).toHaveCount(0);
  await documents.getByText('manual', { exact: true }).waitFor();
  assert.deepEqual(errors, []);
  console.log(
    `Document browser acceptance passed (Chrome ${await browser.version()}): setup, oversize refusal, private default, PDF upload, uncertain-response receipt recovery, native PDF preview, escaped bounded text/mobile preview, exact original download, visibility edit and confirmed delete. Artifacts: ${scratch}`,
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
