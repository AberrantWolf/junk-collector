// Real Collector UI/storage acceptance against synthetic private receipt records.
import { chromium, expect } from './support/browser.mjs';
import { spawn, spawnSync, serverBinary, stopProcess, waitForServer } from './support/runtime.mjs';
import { mkdtemp, writeFile, readFile, rename, rm, mkdir } from 'node:fs/promises';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import path from 'node:path';
import assert from 'node:assert/strict';
import { createHash, X509Certificate } from 'node:crypto';
import { fileURLToPath } from 'node:url';
let scratch,
  server,
  bridge,
  browser,
  page,
  logs = '',
  heartbeat;
let stale = false,
  partial = false;
let reportTail = Promise.resolve(),
  reportError;
async function port() {
  const s = createServer();
  await new Promise((r) => s.listen(0, '127.0.0.1', r));
  const p = s.address().port;
  await new Promise((r) => s.close(r));
  return p;
}
const password = 'Disposable-email-fixture-password';
try {
  scratch = await mkdtemp(path.join(tmpdir(), 'collector-email-'));
  const publicPort = await port(),
    privatePort = await port(),
    lanPort = await port(),
    origin = `http://localhost:${privatePort}`;
  const profiles = path.join(scratch, 'profiles.json'),
    managed = path.join(scratch, 'mail-profiles'),
    status = path.join(scratch, 'bridge-status.json'),
    certificate = path.join(scratch, 'cert.pem'),
    key = path.join(scratch, 'key.pem'),
    mailCommands = path.join(scratch, 'mail-commands.log'),
    mailControls = path.join(scratch, 'mail-controls.json');
  await writeFile(mailControls, '{}');
  await writeFile(profiles, '[]', { mode: 0o600 });
  await mkdir(managed);
  const cert = spawnSync(
    'openssl',
    [
      'req',
      '-x509',
      '-newkey',
      'rsa:2048',
      '-nodes',
      '-subj',
      '/CN=localhost',
      '-days',
      '1',
      '-keyout',
      key,
      '-out',
      certificate,
    ],
    { encoding: 'utf8' },
  );
  assert.equal(cert.status, 0, cert.stderr);
  const amazonReceipt = path.join(scratch, 'amazon.eml');
  const amazonHeaders = [
    'From: shipment-tracking@amazon.co.jp',
    'Subject: Out for delivery - "Fixture Delivery..."',
    'Message-ID: <amazon-delivery@fixture.invalid>',
    'Date: Sun, 8 Nov 2026 09:00:00 +0900',
    'Content-Type: text/html; charset=UTF-8',
    '',
  ];
  await writeFile(
    amazonReceipt,
    [...amazonHeaders, '<p>Item: Fixture Delivery Adventure</p>'].join('\r\n'),
  );
  const recoveredAmazonBody = [
    '<div><span>Order # </span><span>&#8235;123-1234567-1234567&#8236;</span></div>',
    '<a href="https://www.amazon.co.jp/gp/r.html?ref_=pe_1_2_i_fed_asin_title&amp;U=https%3A%2F%2Fwww.amazon.co.jp%2Fdp%2FB000000001"><img alt="Fixture Delivery Adventure"></a>',
    '<a href="https://www.amazon.co.jp/gp/r.html?ref_=pe_1_2_t_fed_asin_title&amp;U=https%3A%2F%2Fwww.amazon.co.jp%2Fdp%2FB000000002">Shortened title...</a>',
  ];
  bridge = spawn(
    'python3',
    [
      '-u',
      fileURLToPath(new URL('./support/mail-bridge.py', import.meta.url)),
      certificate,
      key,
      mailCommands,
      mailControls,
      amazonReceipt,
    ],
    { stdio: ['ignore', 'pipe', 'pipe'] },
  );
  const imapPort = await new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(Error('IMAP fixture startup timed out')), 10000);
    bridge.stdout.once('data', (v) => {
      clearTimeout(timer);
      resolve(Number(v.toString().trim()));
    });
    bridge.once('exit', () => {
      clearTimeout(timer);
      reject(Error('IMAP fixture exited before listening'));
    });
  });
  const fingerprint = createHash('sha256')
    .update(new X509Certificate(await readFile(certificate)).raw)
    .digest('hex');
  function report() {
    const write = reportTail.then(async () => {
      const now = Math.floor(Date.now() / 1000);
      const observedAt = stale ? now - 60 : now;
      await writeFile(
        status + '.pending',
        JSON.stringify({
          schema: 1,
          imap_port: imapPort,
          observed_at: observedAt,
          event_at: partial ? null : observedAt,
          phase: partial ? 'synced' : 'syncing',
          percent: partial ? null : 37.5,
          elapsed_seconds: 12,
          remaining_seconds: partial ? null : 20,
          certificate_sha256: fingerprint,
        }),
      );
      await rename(status + '.pending', status);
    });
    reportTail = write.catch((error) => {
      reportError ??= error;
    });
    return write;
  }
  await report();
  heartbeat = setInterval(() => void report().catch(() => {}), 1000);
  const config = path.join(scratch, 'collector.toml');
  await writeFile(
    config,
    `archive="${scratch}/archive"\nstate="${scratch}/state"\npublic_bind="127.0.0.1:${publicPort}"\nprivate_bind="127.0.0.1:${privatePort}"\nlan_bind="127.0.0.1:${lanPort}"\nlocal_playback_enabled=false\nmulti_user=true\nallowed_origins=["${origin}"]\n`,
  );
  const setup = spawnSync(serverBinary, ['--config', config, 'setup', '--username', 'owner'], {
    input: password,
    encoding: 'utf8',
  });
  assert.equal(setup.status, 0, setup.stderr);
  async function start() {
    server = spawn(serverBinary, ['--config', config, 'serve'], {
      stdio: ['ignore', 'pipe', 'pipe'],
      env: {
        ...process.env,
        COLLECTOR_MAIL_PROFILES: profiles,
        COLLECTOR_MAIL_SETUP_DIRECTORY: managed,
        COLLECTOR_BRIDGE_STATUS: status,
      },
    });
    server.stderr.on('data', (v) => (logs += v));
    await waitForServer(origin + '/healthz', server, { logs: () => logs });
  }
  await start();
  browser = await chromium.launch();
  const context = await browser.newContext({ viewport: { width: 1440, height: 1000 } });
  page = await context.newPage();
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  const api = (url) => page.evaluate((u) => readCatalog(u), url);
  await page.goto(origin);
  await page.getByLabel('Username', { exact: true }).fill('owner');
  await page.getByLabel('Password', { exact: true }).fill(password);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await page.getByLabel('Password', { exact: true }).waitFor({ state: 'detached' });
  const ids = await page.evaluate(async () => {
    const call = async (url, method = 'GET', body) => {
      const r = await fetch('/api/v1' + url, {
        method,
        headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
        ...(body ? { body: JSON.stringify(body) } : {}),
      });
      if (!r.ok) throw Error(await r.text());
      return r.json();
    };
    const actor = await call('/me');
    const collection = await call('/admin/collections', 'POST', {
      name: 'Receipt games',
      module: 'org.junk.games',
    });
    return { owner: actor.user_id, collection: collection.id };
  });
  await page.goto(`${origin}/settings/email?collection=${ids.collection}`);
  const submitted = [];
  page.on('request', (r) => {
    if (r.url().endsWith('/api/v1/mail/setup') && r.method() === 'POST')
      submitted.push({ key: r.headers()['idempotency-key'], body: r.postData() });
  });
  const connection = page.getByRole('region', { name: 'Mail connection', exact: true });
  await connection.getByRole('progressbar', { name: 'Bridge mailbox sync' }).waitFor();
  await page.route('**/api/v1/mail/profiles', (route) =>
    route.fulfill({
      status: 503,
      json: { error: { code: 'unavailable', message: 'Fixture profile read failure' } },
    }),
  );
  await connection.getByRole('button', { name: 'Refresh mail status', exact: true }).click();
  await expect(connection.getByRole('alert')).toBeVisible();
  await expect(connection.getByRole('progressbar', { name: 'Bridge mailbox sync' })).toBeVisible();
  await page.unroute('**/api/v1/mail/profiles');
  await connection.getByRole('button', { name: 'Refresh mail status', exact: true }).click();
  await expect(connection.getByRole('alert')).toHaveCount(0);
  const setupShots = process.env.COLLECTOR_SCREENSHOTS;
  if (setupShots) {
    await mkdir(setupShots, { recursive: true });
    await page.screenshot({
      path: path.join(setupShots, 'mail-setup-desktop.png'),
      fullPage: true,
    });
  }
  await page.setViewportSize({ width: 390, height: 844 });
  assert.equal(
    await page.evaluate(() => document.documentElement.scrollWidth > innerWidth),
    false,
    'mobile mail setup overflow',
  );
  if (setupShots)
    await page.screenshot({ path: path.join(setupShots, 'mail-setup-mobile.png'), fullPage: true });
  await page.setViewportSize({ width: 1440, height: 1000 });
  await connection.getByLabel('Bridge IMAP username', { exact: true }).fill('fixture-local');
  await connection
    .getByLabel('Bridge IMAP password', { exact: true })
    .fill('incorrect-private-password');
  await connection.getByRole('button', { name: 'Find mail folders', exact: true }).click();
  await expect(connection.getByRole('alert')).toBeVisible();
  await expect(connection.getByLabel('Mail folders, one per line', { exact: true })).toHaveValue(
    'INBOX',
  );
  await connection
    .getByLabel('Bridge IMAP password', { exact: true })
    .fill('fixture-imap-password');
  await connection.getByRole('button', { name: 'Find mail folders', exact: true }).click();
  const folderChoices = connection.getByRole('combobox', {
    name: 'Available mail folders',
    exact: true,
  });
  const localizedFolder = 'Folders/日本語 & Shop';
  await expect(
    folderChoices.getByRole('option', { name: localizedFolder, exact: true }),
  ).toBeAttached();
  await expect(folderChoices.getByRole('option', { name: 'Folders', exact: true })).toHaveCount(0);
  assert.equal(await readFile(mailCommands, 'utf8'), 'LIST "" *\n');
  await page.setViewportSize({ width: 390, height: 844 });
  assert.equal(
    await page.evaluate(() => document.documentElement.scrollWidth > innerWidth),
    false,
    'mobile mailbox picker overflow',
  );
  if (setupShots)
    await page.screenshot({
      path: path.join(setupShots, 'mail-folder-picker-mobile.png'),
      fullPage: true,
    });
  await folderChoices.selectOption(localizedFolder);
  await connection.getByRole('button', { name: 'Add folder', exact: true }).click();
  await expect(connection.getByLabel('Mail folders, one per line', { exact: true })).toHaveValue(
    'INBOX\n' + localizedFolder,
  );
  await page.setViewportSize({ width: 1440, height: 1000 });
  await connection
    .getByLabel('Bridge IMAP password', { exact: true })
    .fill('incorrect-private-password');
  await expect(folderChoices).toHaveCount(0);
  await connection.getByRole('button', { name: 'Connect Bridge', exact: true }).click();
  await connection.getByRole('alert').first().waitFor();
  assert.equal(
    await page.evaluate(async () => {
      const r = await fetch('/api/v1/mail/profiles');
      return (await r.json()).length;
    }),
    0,
  );
  await connection
    .getByLabel('Bridge IMAP password', { exact: true })
    .fill('fixture-imap-password');
  await connection.getByRole('button', { name: 'Connect Bridge', exact: true }).click();
  await expect.poll(async () => (await api('/api/v1/mail/profiles')).length).toBe(1);
  await connection.getByRole('region', { name: 'Receipt scan' }).waitFor();
  const configured = await page.evaluate(async () => ({
    profiles: await readCatalog('/api/v1/mail/profiles'),
    connections: await readCatalog('/api/v1/mail/connections'),
  }));
  assert.equal(configured.profiles.length, 1);
  assert.equal(configured.connections.length, 0);
  assert.ok(!JSON.stringify(configured).includes('fixture-imap-password'));
  assert.deepEqual(configured.profiles[0].folders, ['INBOX', localizedFolder]);
  assert.match(await readFile(mailCommands, 'utf8'), /EXAMINE "Folders\/&ZeVnLIqe- &- Shop"/);
  await page.reload();
  await connection.getByRole('button', { name: 'Edit scanned folders', exact: true }).click();
  await connection
    .getByLabel('Mail folders, one per line', { exact: true })
    .fill(Array(17).fill('INBOX').join('\n'));
  await connection.getByRole('button', { name: 'Save folders', exact: true }).click();
  await connection.getByRole('alert').first().waitFor();
  await connection.getByLabel('Mail folders, one per line', { exact: true }).fill('INBOX');
  await connection.getByRole('button', { name: 'Save folders', exact: true }).click();
  await connection.getByRole('button', { name: 'Edit scanned folders', exact: true }).waitFor();
  await expect(
    connection.getByRole('button', { name: 'Enable receipt scanning', exact: true }),
  ).toBeVisible();
  await connection.getByRole('button', { name: 'Enable receipt scanning', exact: true }).click();
  await connection.getByRole('button', { name: 'Pause receipt scanning', exact: true }).waitFor();
  await connection.getByRole('button', { name: 'Edit scanned folders', exact: true }).click();
  await connection.getByRole('button', { name: 'Find mail folders', exact: true }).click();
  await folderChoices.selectOption('Folders/Receipts');
  await connection.getByRole('button', { name: 'Add folder', exact: true }).click();
  // Polling must preserve unsaved edits.
  await connection.getByRole('button', { name: 'Refresh mail status', exact: true }).click();
  await expect(connection.getByLabel('Mail folders, one per line', { exact: true })).toHaveValue(
    'INBOX\nFolders/Receipts',
  );
  await connection.getByRole('button', { name: 'Save folders', exact: true }).click();
  await connection.getByRole('button', { name: 'Edit scanned folders', exact: true }).waitFor();
  await expect(
    connection.getByRole('button', { name: 'Pause receipt scanning', exact: true }),
  ).toBeVisible();
  await page.reload();
  await connection.getByRole('button', { name: 'Edit scanned folders', exact: true }).click();
  await expect(connection.getByLabel('Mail folders, one per line', { exact: true })).toHaveValue(
    'INBOX\nFolders/Receipts',
  );
  const folderShots = process.env.COLLECTOR_SCREENSHOTS;
  if (folderShots)
    await page.screenshot({
      path: path.join(folderShots, 'mail-folders-desktop.png'),
      fullPage: true,
    });
  await page.setViewportSize({ width: 390, height: 844 });
  assert.equal(
    await page.evaluate(() => document.documentElement.scrollWidth > innerWidth),
    false,
    'mobile folder editor overflow',
  );
  if (folderShots)
    await page.screenshot({
      path: path.join(folderShots, 'mail-folders-mobile.png'),
      fullPage: true,
    });
  await page.setViewportSize({ width: 1440, height: 1000 });
  await connection.getByLabel('Mail folders, one per line', { exact: true }).fill('discarded');
  await connection.getByRole('button', { name: 'Cancel folder editing', exact: true }).click();
  await connection.getByRole('button', { name: 'Pause receipt scanning', exact: true }).click();
  await connection.getByRole('button', { name: 'Enable receipt scanning', exact: true }).waitFor();
  await connection.getByRole('button', { name: 'Edit scanned folders', exact: true }).click();
  await connection
    .getByLabel('Mail folders, one per line', { exact: true })
    .fill('Folders/Receipts');
  await connection.getByRole('button', { name: 'Save folders', exact: true }).click();
  await connection.getByRole('button', { name: 'Edit scanned folders', exact: true }).waitFor();
  await expect(
    connection.getByRole('button', { name: 'Enable receipt scanning', exact: true }),
  ).toBeVisible();
  // A concurrent settings change is visible and cannot be overwritten by an old draft.
  await connection.getByRole('button', { name: 'Edit scanned folders', exact: true }).click();
  assert.equal(
    await page.evaluate(async () => {
      const c = (await readCatalog('/api/v1/mail/connections'))[0];
      return (
        await fetch('/api/v1/mail/connections/' + c.profile.id, {
          method: 'PUT',
          headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
          body: JSON.stringify({
            collection_id: c.collection_id,
            enabled: false,
            expected_revision: c.revision,
            folders: ['Folders/Other'],
          }),
        })
      ).status;
    }),
    200,
  );
  await connection.getByRole('button', { name: 'Save folders', exact: true }).click();
  await connection.getByRole('alert').first().waitFor();
  await expect(connection.getByLabel('Mail folders, one per line', { exact: true })).toHaveValue(
    'Folders/Receipts',
  );
  await connection.getByRole('button', { name: 'Cancel folder editing', exact: true }).click();
  await connection.getByRole('button', { name: 'Refresh mail status', exact: true }).click();
  await expect(connection.locator('code').filter({ hasText: /^Folders\/Other$/ })).toHaveCount(2);
  await expect(
    connection
      .getByRole('region', { name: 'Receipt history progress' })
      .locator('code')
      .filter({ hasText: /^Folders\/Other$/ }),
  ).toHaveCount(1);
  await connection.getByRole('button', { name: 'Edit scanned folders', exact: true }).click();
  await expect(connection.getByLabel('Mail folders, one per line', { exact: true })).toHaveValue(
    'Folders/Other',
  );
  await connection
    .getByLabel('Mail folders, one per line', { exact: true })
    .fill('Folders/Receipts');
  await connection.getByRole('button', { name: 'Save folders', exact: true }).click();
  await connection.getByRole('button', { name: 'Edit scanned folders', exact: true }).waitFor();
  const folderConnection = await page.evaluate(
    async () => (await readCatalog('/api/v1/mail/connections'))[0],
  );
  assert.deepEqual(folderConnection.folders, ['Folders/Receipts']);
  assert.equal(folderConnection.enabled, false);

  const successRequest = submitted.at(-1);
  stale = true;
  await report();
  await connection.getByRole('button', { name: 'Refresh mail status', exact: true }).click();
  await connection.getByRole('alert').first().waitFor();
  await expect(connection.getByRole('progressbar')).toHaveCount(0);
  assert.equal(
    await page.evaluate(
      async (request) =>
        (
          await fetch('/api/v1/mail/setup', {
            method: 'POST',
            headers: { 'content-type': 'application/json', 'idempotency-key': request.key },
            body: request.body,
          })
        ).status,
      successRequest,
    ),
    200,
  );
  assert.equal(
    await page.evaluate(
      async (request) =>
        (
          await fetch('/api/v1/mail/setup', {
            method: 'POST',
            headers: { 'content-type': 'application/json', 'idempotency-key': request.key },
            body: JSON.stringify({ ...JSON.parse(request.body), username: 'different-input' }),
          })
        ).status,
      successRequest,
    ),
    409,
  );
  stale = false;
  await Promise.all([report(), report()]);
  await connection.getByRole('button', { name: 'Refresh mail status', exact: true }).click();
  await connection.getByRole('progressbar').waitFor();
  partial = true;
  await report();
  await connection.getByRole('button', { name: 'Refresh mail status', exact: true }).click();
  await expect(connection.getByRole('progressbar')).toHaveCount(0);
  assert.equal(
    await page.evaluate(async () => (await readCatalog('/api/v1/mail/setup')).bridge),
    null,
  );
  partial = false;
  await report();
  await connection.getByRole('button', { name: 'Refresh mail status', exact: true }).click();
  await connection.getByRole('progressbar').waitFor();
  const settings = await page.evaluate(async () => {
    const r = await fetch('/api/v1/admin/users', {
      method: 'POST',
      headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
      body: JSON.stringify({
        username: 'mail-viewer',
        password: 'Disposable-mail-viewer-password',
        administrator: false,
      }),
    });
    if (!r.ok) throw Error(await r.text());
    return r.json();
  });
  const viewer = await browser.newContext();
  const viewerPage = await viewer.newPage();
  await viewerPage.goto(origin);
  await viewerPage.getByLabel('Username', { exact: true }).fill('mail-viewer');
  await viewerPage.getByLabel('Password', { exact: true }).fill('Disposable-mail-viewer-password');
  await viewerPage.getByRole('button', { name: 'Sign in', exact: true }).click();
  await viewerPage.getByLabel('Password', { exact: true }).waitFor({ state: 'detached' });
  for (const method of ['GET', 'POST'])
    assert.equal(
      await viewerPage.evaluate(
        async (method) =>
          (
            await fetch('/api/v1/mail/setup', {
              method,
              headers: {
                'content-type': 'application/json',
                'idempotency-key': crypto.randomUUID(),
              },
              ...(method === 'POST'
                ? {
                    body: JSON.stringify({
                      username: 'fixture-local',
                      password: 'fixture-imap-password',
                      folders: ['INBOX'],
                    }),
                  }
                : {}),
            })
          ).status,
        method,
      ),
      403,
    );
  assert.equal(
    await viewerPage.evaluate(
      async () =>
        (
          await fetch('/api/v1/mail/setup/folders', {
            method: 'POST',
            headers: { 'content-type': 'application/json' },
            body: JSON.stringify({ username: 'fixture-local', password: 'fixture-imap-password' }),
          })
        ).status,
    ),
    403,
  );
  assert.equal(
    await viewerPage.evaluate(
      async (id) => (await fetch('/api/v1/mail/profiles/' + id + '/folders')).status,
      folderConnection.profile.id,
    ),
    404,
  );
  assert.equal(
    await viewerPage.evaluate(
      async (c) =>
        (
          await fetch('/api/v1/mail/profiles/' + c.profile.id + '/repair', {
            method: 'POST',
            headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
            body: JSON.stringify({
              username: 'fixture-local',
              password: 'private',
              certificate_sha256: 'a'.repeat(64),
              expected_revision: 0,
            }),
          })
        ).status,
      folderConnection,
    ),
    403,
  );
  assert.equal(
    await viewerPage.evaluate(
      async (c) =>
        (
          await fetch('/api/v1/mail/connections/' + c.profile.id, {
            method: 'PUT',
            headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
            body: JSON.stringify({
              collection_id: c.collection_id,
              enabled: false,
              expected_revision: c.revision,
              folders: ['INBOX'],
            }),
          })
        ).status,
      folderConnection,
    ),
    404,
  );
  await viewer.close();
  void settings;
  await connection.getByRole('button', { name: 'Enable receipt scanning', exact: true }).click();
  await connection.getByRole('button', { name: 'Pause receipt scanning', exact: true }).waitFor();
  await stopProcess(server);
  server = undefined;
  const seed = spawnSync(
    'python3',
    [
      '-c',
      `
import sqlite3,json,sys
p,owner,collection=sys.argv[1:]
db=sqlite3.connect(p)
for key,title,status in [('a','ゼルダ Collector Switch 2','preordered'),('b','ゼルダ Collector Switch 2','cancelled'),('c','Unwanted accessory','ordered'),('d','Unparsed receipt — review original email','unknown')]:
 source=key*64
 purchase=dict(id=source,retailer='joshin',order_reference='J12345',title=title,platform='Nintendo Switch 2',edition='Collector',format='physical',status=status,observed_at='2026-10-'+('31' if key=='b' else '30')+'T10:00:00Z',intentional_duplicate=False,source_keys=[source])
 record=dict(id=source,connection_id='fixture',owner=owner,collection_id=collection,purchase=purchase,reason='Synthetic receipt for local UI acceptance.',dismissed=False,matches=[],accepted_item=None)
 if key=='d':record.update(issue='unsupported_content',source=dict(folder='Folders/Receipts',uid_validity=42,uid=9,message_id='<private-fixture-receipt>',subject='Synthetic unparsed purchase receipt',date='Fri, 30 Oct 2026 10:00:00 +0000'))
 db.execute('INSERT INTO purchase_suggestions(id,owner,collection_id,record) VALUES(?,?,?,?)',(source,owner,collection,json.dumps(record)))
db.commit()
`,
      path.join(scratch, 'state/private.sqlite'),
      ids.owner,
      ids.collection,
    ],
    { encoding: 'utf8' },
  );
  assert.equal(seed.status, 0, seed.stderr);
  await writeFile(
    mailControls,
    JSON.stringify({ password: 'fixture-rotated-password', uidnext: 201 }),
  );
  await start();
  await page.goto(`${origin}/settings/email?collection=${ids.collection}`);
  await connection.waitFor();
  // The receipts wait on Add → Email receipts. The old Purchase inbox address leads there; Settings keeps only the connection.
  await expect(page.getByRole('region', { name: 'Receipts', exact: true })).toHaveCount(0);
  const receipts = await context.newPage();
  receipts.on('pageerror', (e) => errors.push(e.message));
  await receipts.goto(`${origin}/purchase-inbox?collection=${ids.collection}`);
  await expect(receipts).toHaveURL(/\/imports\?(?=.*tab=receipts)(?=.*collection=)/);
  await expect(receipts.getByRole('radio', { name: 'Email receipts', exact: true })).toBeChecked();
  await receipts.getByRole('region', { name: 'Receipts', exact: true }).waitFor();
  await connection.getByRole('alert').first().waitFor();
  assert.equal(
    await page.evaluate(
      async () => (await readCatalog('/api/v1/mail/connections'))[0].failure.kind,
    ),
    'authentication',
  );
  const beforeRepair = await page.evaluate(
    async () => (await readCatalog('/api/v1/mail/connections'))[0],
  );
  await connection
    .getByRole('button', { name: 'Revalidate Bridge connection', exact: true })
    .click();
  await connection
    .getByLabel('Current Bridge IMAP username', { exact: true })
    .fill('fixture-local');
  await connection
    .getByLabel('Current Bridge IMAP password', { exact: true })
    .fill('wrong-rotated-password');
  await connection.locator('form.bridge-connect-form').getByRole('checkbox').check();
  await connection
    .getByRole('button', { name: 'Save revalidated connection', exact: true })
    .click();
  await connection.getByRole('alert').first().waitFor();
  await connection
    .getByLabel('Current Bridge IMAP password', { exact: true })
    .fill('fixture-rotated-password');
  const repairsShots = process.env.COLLECTOR_SCREENSHOTS;
  if (repairsShots)
    await page.screenshot({
      path: path.join(repairsShots, 'mail-revalidation-desktop.png'),
      fullPage: true,
    });
  await page.setViewportSize({ width: 390, height: 844 });
  assert.equal(
    await page.evaluate(() => document.documentElement.scrollWidth > innerWidth),
    false,
    'mobile revalidation overflow',
  );
  if (repairsShots)
    await page.screenshot({
      path: path.join(repairsShots, 'mail-revalidation-mobile.png'),
      fullPage: true,
    });
  await page.setViewportSize({ width: 1440, height: 1000 });
  await connection
    .getByRole('button', { name: 'Save revalidated connection', exact: true })
    .click();
  await connection
    .getByRole('button', { name: 'Revalidate Bridge connection', exact: true })
    .waitFor();
  const afterRepair = await page.evaluate(
    async () => (await readCatalog('/api/v1/mail/connections'))[0],
  );
  assert.equal(afterRepair.profile.id, beforeRepair.profile.id);
  assert.equal(afterRepair.cursor, beforeRepair.cursor);
  assert.equal(afterRepair.enabled, beforeRepair.enabled);
  assert.ok(afterRepair.problem);
  assert.notEqual(
    (await api('/api/v1/mail/profiles'))[0].configuration_revision,
    afterRepair.profile.configuration_revision,
    'repaired settings should differ from those of the failed scan',
  );
  const scan = connection.getByRole('region', { name: 'Receipt scan' });
  await expect(scan.getByRole('status')).toBeVisible();
  await expect(scan.getByRole('alert')).toHaveCount(0);
  await stopProcess(server);
  server = undefined;
  await start();
  await page.reload();
  await expect
    .poll(
      async () =>
        await page.evaluate(async () =>
          (await readCatalog('/api/v1/mail/connections', { busyAsNull: true }))?.[0].progress?.some(
            (p) => !p.caught_up && p.available_through - p.scanned_through === 100,
          ),
        ),
    )
    .toBe(true);
  await connection.getByRole('region', { name: 'Receipt history progress' }).waitFor();
  await connection.getByRole('button', { name: 'Rescan configured folders', exact: true }).click();
  await connection.getByRole('button', { name: 'Pause receipt scanning', exact: true }).waitFor();
  await expect
    .poll(
      async () =>
        await page.evaluate(
          async () =>
            (await readCatalog('/api/v1/mail/connections', { busyAsNull: true }))?.[0].cursor,
        ),
    )
    .toBe('');
  await stopProcess(server);
  server = undefined;
  await start();
  await page.reload();
  await expect
    .poll(
      async () =>
        await page.evaluate(async () =>
          (await readCatalog('/api/v1/mail/connections', { busyAsNull: true }))?.[0].progress?.some(
            (p) => !p.caught_up && p.available_through - p.scanned_through === 100,
          ),
        ),
    )
    .toBe(true);
  await connection.getByRole('region', { name: 'Receipt history progress' }).waitFor();
  const unparsed = receipts.locator('article').filter({ hasText: /Unparsed receipt/ });
  await unparsed.locator('details > summary').click();
  await expect(unparsed.locator('details')).toHaveAttribute('open', '');
  await expect(unparsed.locator('details')).toContainText('Synthetic unparsed purchase receipt');
  await unparsed.getByRole('button', { name: 'Record purchase', exact: true }).click();
  await unparsed.getByRole('button', { name: 'Dismiss receipt', exact: true }).click();
  await expect(unparsed).toHaveCount(0);

  await connection.getByRole('button', { name: 'Edit scanned folders', exact: true }).click();
  await expect(connection.getByLabel('Mail folders, one per line', { exact: true })).toHaveValue(
    'Folders/Receipts',
  );
  await connection.getByRole('button', { name: 'Cancel folder editing', exact: true }).click();
  await expect
    .poll(async () => await readFile(mailCommands, 'utf8'), { timeout: 20000 })
    .toContain('EXAMINE "Folders/Receipts"');
  const first = receipts.locator('article').filter({ hasText: 'preordered' });
  await first.getByRole('button', { name: 'Record purchase', exact: true }).click();
  await first.getByLabel('Title on the receipt').fill('The Legend of Zelda');
  await first.getByRole('checkbox', { name: 'This duplicate purchase is intentional' }).check();
  await first.getByRole('button', { name: 'Save purchase', exact: true }).click();
  await expect(first).toHaveCount(0);
  // Recording says what comes next: add the entry's files, which opens This computer with that entry as where they go.
  const next = receipts.getByRole('status').filter({ hasText: 'Recorded on' });
  await expect(next).toContainText('The Legend of Zelda');
  await next.getByRole('button', { name: 'Add files to it', exact: true }).click();
  await expect(receipts).toHaveURL(/\/imports\?(?=.*attach=)(?=.*tab=computer)/);
  await expect(receipts.getByRole('radio', { name: 'This computer', exact: true })).toBeChecked();
  await expect(receipts.getByText('Adding files to')).toContainText('The Legend of Zelda');
  await expect(receipts.getByLabel('Choose folders', { exact: true })).toBeEnabled();
  await expect(receipts.getByRole('radio', { name: 'Email receipts', exact: true })).toHaveCount(0);
  await receipts.goBack();
  await expect(receipts.getByRole('radio', { name: 'Email receipts', exact: true })).toBeChecked();
  // Add its files goes to the files first; the receipt stays waiting to be recorded.
  const accessory = receipts.locator('article').filter({ hasText: 'Unwanted accessory' });
  await accessory.getByRole('button', { name: 'Add its files', exact: true }).click();
  await expect(receipts.getByRole('radio', { name: 'This computer', exact: true })).toBeChecked();
  const note = receipts.getByRole('status').filter({ hasText: 'Choose the files for' });
  await expect(note).toContainText('Unwanted accessory');
  await note.getByRole('button', { name: 'Not for this receipt', exact: true }).click();
  await expect(note).toHaveCount(0);
  await receipts.getByRole('radio', { name: 'Email receipts', exact: true }).check();
  await expect(accessory).toHaveCount(1);
  await receipts.getByLabel('Receipts to show', { exact: true }).selectOption('accepted');
  await expect(receipts.locator('article')).toHaveCount(1);
  await receipts.getByLabel('Receipts to show', { exact: true }).selectOption('pending');
  const cancel = receipts.locator('article').filter({ hasText: 'cancelled' });
  await cancel.getByRole('button', { name: 'Record purchase', exact: true }).click();
  await cancel.getByLabel('Find an existing entry').fill('The Legend of Zelda');
  await cancel.getByRole('button', { name: 'The Legend of Zelda', exact: true }).click();
  await cancel.getByLabel('Order action').selectOption('a'.repeat(64));
  await expect(
    cancel.getByRole('checkbox', { name: 'This duplicate purchase is intentional' }),
  ).toBeChecked();
  await cancel.getByRole('button', { name: 'Save purchase', exact: true }).click();
  await expect(cancel).toHaveCount(0);
  const unwanted = receipts.locator('article').filter({ hasText: 'Unwanted accessory' });
  await unwanted.getByRole('button', { name: 'Record purchase', exact: true }).click();
  await unwanted.getByRole('button', { name: 'Dismiss receipt', exact: true }).click();
  await expect(unwanted).toHaveCount(0);
  await receipts.getByLabel('Receipts to show', { exact: true }).selectOption('all');
  await expect(receipts.locator('article')).toHaveCount(4);
  await receipts.reload();
  await receipts.getByLabel('Receipts to show', { exact: true }).selectOption('all');
  await expect(receipts.locator('article')).toHaveCount(4);
  const orders = await page.evaluate(async (collection) => {
    const items = (await readCatalog('/api/v1/library?collection_id=' + collection)).items;
    const detail = await readCatalog('/api/v1/items/' + items[0].id);
    return {
      id: detail.id,
      items: items.length,
      title: detail.title,
      specimens: detail.specimens.length,
      captures: detail.captures.length,
      orders: detail.purchase_orders,
    };
  }, ids.collection);
  assert.equal(orders.items, 1);
  assert.equal(orders.title, 'The Legend of Zelda');
  assert.equal(orders.specimens, 0);
  assert.equal(orders.captures, 0);
  assert.equal(orders.orders.length, 1);
  assert.equal(orders.orders[0].status, 'cancelled');
  assert.equal(orders.orders[0].intentional_duplicate, true);
  // Restore an accidental dismissal, then explicitly reopen an accepted order for correction/reassignment.
  await receipts.getByLabel('Receipts to show', { exact: true }).selectOption('dismissed');
  const dismissed = receipts.locator('article').filter({ hasText: 'Unwanted accessory' });
  await dismissed.getByRole('button', { name: 'Bring back', exact: true }).click();
  await expect(dismissed).toHaveCount(0);
  await receipts.getByLabel('Receipts to show', { exact: true }).selectOption('pending');
  const restored = receipts.locator('article').filter({ hasText: 'Unwanted accessory' });
  await restored.getByRole('button', { name: 'Record purchase', exact: true }).click();
  await restored.getByRole('button', { name: 'Dismiss receipt', exact: true }).click();
  await expect(restored).toHaveCount(0);
  await receipts.getByLabel('Receipts to show', { exact: true }).selectOption('accepted');
  await expect(receipts.locator('article')).toHaveCount(2);
  const accepted = receipts.locator('article').filter({ hasText: 'cancelled' });
  await accepted.getByRole('button', { name: 'Reopen receipt', exact: true }).click();
  await accepted.getByRole('button', { name: 'Confirm reopen', exact: true }).click();
  await expect(receipts.locator('article')).toHaveCount(0);
  await receipts.getByLabel('Receipts to show', { exact: true }).selectOption('pending');
  const correction = receipts.locator('article').filter({ hasText: 'preordered' });
  await correction.getByRole('button', { name: 'Record purchase', exact: true }).click();
  await correction.getByLabel('Title on the receipt').fill('Corrected Zelda');
  await correction.getByLabel('Platform', { exact: true }).fill('Corrected platform');
  await correction.getByRole('button', { name: 'Save purchase', exact: true }).click();
  await expect(correction).toHaveCount(0);
  const reassigned = await page.evaluate(async (id) => {
    const r = await fetch('/api/v1/items/' + id);
    if (!r.ok) throw Error(await r.text());
    const old = await r.json();
    return old.purchase_orders ?? [];
  }, orders.id);
  assert.deepEqual(reassigned, []);
  await receipts.reload();
  await receipts.getByLabel('Receipts to show', { exact: true }).selectOption('accepted');
  await expect(receipts.locator('article')).toHaveCount(1);
  const screenshot = process.env.COLLECTOR_SCREENSHOTS;
  if (screenshot) {
    await mkdir(screenshot, { recursive: true });
    await receipts.screenshot({
      path: path.join(screenshot, 'purchase-inbox-desktop.png'),
      fullPage: true,
    });
  }
  await receipts.setViewportSize({ width: 390, height: 844 });
  assert.equal(
    await receipts.evaluate(() => document.documentElement.scrollWidth > innerWidth),
    false,
    'mobile purchase inbox overflow',
  );
  if (screenshot)
    await receipts.screenshot({
      path: path.join(screenshot, 'purchase-inbox-mobile.png'),
      fullPage: true,
    });
  // Rescan through real IMAP, the embedded parser, private persistence and the review UI.
  await writeFile(
    mailControls,
    JSON.stringify({ password: 'fixture-rotated-password', uidnext: 2, amazon_receipt: true }),
  );
  async function rescanAmazon() {
    await connection
      .getByRole('button', { name: 'Rescan configured folders', exact: true })
      .click();
    await expect
      .poll(
        async () =>
          await page.evaluate(
            async () =>
              (await readCatalog('/api/v1/mail/connections', { busyAsNull: true }))?.[0].cursor,
          ),
      )
      .toBe('');
    await stopProcess(server);
    server = undefined;
    await start();
    await page.reload();
    await receipts.reload();
  }
  async function waitForInbox(content) {
    await expect(async () => {
      await receipts.getByRole('button', { name: 'Refresh', exact: true }).click();
      await expect(content).toBeVisible({ timeout: 500 });
    }).toPass({ timeout: 20000 });
  }
  await rescanAmazon();
  const delivery = receipts.locator('article').filter({
    has: receipts.getByRole('heading', { name: 'Fixture Delivery Adventure', exact: true }),
  });
  await waitForInbox(delivery);
  await expect(delivery.getByText(/123-1234567-1234567/)).toHaveCount(0);
  await writeFile(amazonReceipt, [...amazonHeaders, ...recoveredAmazonBody].join('\r\n'));
  await rescanAmazon();
  await waitForInbox(delivery.getByText(/123-1234567-1234567/));
  const inboxItems = (
    await api(`/api/v1/collections/${ids.collection}/purchase-inbox?view=pending`)
  ).items;
  const incompleteSuggestion = inboxItems.find((s) => s.issue === 'incomplete_item_title');
  assert.ok(incompleteSuggestion, 'incomplete Amazon item was not flagged');
  assert.equal(incompleteSuggestion.purchase.order_reference, '123-1234567-1234567');
  const incomplete = receipts.locator('article').filter({
    has: receipts.getByRole('heading', {
      name: incompleteSuggestion.purchase.title,
      exact: true,
    }),
  });
  await expect(incomplete.getByText(/123-1234567-1234567/)).toBeVisible();
  await incomplete.getByRole('button', { name: 'Record purchase', exact: true }).click();
  await expect(
    incomplete.getByRole('button', { name: 'Save purchase', exact: true }),
  ).toBeDisabled();
  const deliverySuggestion = inboxItems.find(
    (s) => s.purchase.title === 'Fixture Delivery Adventure',
  );
  assert.equal(deliverySuggestion.purchase.status, 'out_for_delivery');
  assert.equal(deliverySuggestion.purchase.order_reference, '123-1234567-1234567');
  assert.equal(deliverySuggestion.issue ?? null, null);
  await expect(delivery.getByText(/123-1234567-1234567/)).toBeVisible();
  await delivery.getByRole('button', { name: 'Record purchase', exact: true }).click();
  await expect(delivery.getByLabel('Status', { exact: true })).toHaveValue('out_for_delivery');
  await expect(delivery.getByLabel('Format', { exact: true })).toHaveValue('physical');
  assert.equal(
    await receipts.evaluate(() => document.documentElement.scrollWidth > innerWidth),
    false,
    'mobile delivery review overflow',
  );
  if (screenshot)
    await receipts.screenshot({
      path: path.join(screenshot, 'amazon-delivery-review-mobile.png'),
      fullPage: true,
    });
  await delivery.getByRole('button', { name: 'Save purchase', exact: true }).click();
  await expect(delivery).toHaveCount(0);
  await receipts.getByLabel('Receipts to show', { exact: true }).selectOption('accepted');
  await expect(delivery).toHaveCount(1);
  await expect
    .poll(
      async () =>
        !!(
          await api(`/api/v1/collections/${ids.collection}/purchase-inbox?view=accepted`)
        ).items.find((s) => s.id === deliverySuggestion.id)?.accepted_item,
    )
    .toBe(true);
  assert.equal(
    await page.evaluate(async () => {
      const r = await fetch('/purchase-inbox.js');
      return r.status;
    }),
    200,
  );
  // The public listener does not compose the inbox page, asset or APIs.
  for (const route of [
    '/purchase-inbox',
    '/purchase-inbox.js',
    '/api/v1/mail/profiles',
    '/api/v1/collections/' + ids.collection + '/purchase-inbox',
  ])
    assert.equal((await fetch(`http://127.0.0.1:${publicPort}${route}`)).status, 404, route);
  assert.deepEqual(errors, []);
  console.log(
    'Email purchase UI passed: accept, link/cancel, intentional duplicate, dismiss, restart, mobile and public listener denial.',
  );
} catch (error) {
  console.error(logs);
  if (page)
    console.error(
      await page
        .locator('body')
        .innerText({ timeout: 2000 })
        .catch(() => ''),
    );
  throw error;
} finally {
  try {
    await browser?.close();
  } finally {
    clearInterval(heartbeat);
    await reportTail;
    const stopped = await Promise.allSettled([stopProcess(server), stopProcess(bridge)]);
    if (scratch) await rm(scratch, { recursive: true, force: true });
    for (const result of stopped) if (result.status === 'rejected') throw result.reason;
    if (reportError) throw reportError;
  }
}
