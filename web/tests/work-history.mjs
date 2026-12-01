import { waitForServer } from './support/runtime.mjs';
import { stopProcess } from './support/runtime.mjs';
// Real-server history lifecycle regression. All archive/state roots are temporary.
import { chromium, expect } from './support/browser.mjs';
import { spawn, spawnSync } from './support/runtime.mjs';
import { mkdtemp, writeFile, readFile, rm, mkdir, readdir, stat, chmod } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { randomBytes, randomUUID } from 'node:crypto';
import assert from 'node:assert/strict';
import { fixturePorts } from './support/runtime.mjs';
const ports = await fixturePorts(3);
import { openActivity } from './shell.mjs';
const root = path.resolve(import.meta.dirname, '../..');
const scratch = await mkdtemp(path.join(tmpdir(), 'collector-work-'));
const config = path.join(scratch, 'collector.toml');
const binary =
  process.env.COLLECTOR_SERVER_BINARY || path.join(root, 'target/debug/collector-server');
const password = randomBytes(24).toString('hex');
const origin = `http://localhost:${ports[1]}`;
let server,
  browser,
  page,
  logs = '';
try {
  await writeFile(
    config,
    `archive = "${scratch}/archive"\nstate = "${scratch}/state"\npublic_bind = "127.0.0.1:${ports[0]}"\nprivate_bind = "127.0.0.1:${ports[1]}"\nlan_bind = "127.0.0.1:${ports[2]}"\nlocal_playback_bind = "127.0.0.1:0"\nallowed_origins = []\n`,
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
  for (const name of ['app.js', 'app.css', 'library-activity.js'])
    assert.equal(
      await page.evaluate(async (name) => await (await fetch('/' + name)).text(), name),
      await readFile(path.join(root, 'web/dist', name), 'utf8'),
      'server contains stale ' + name,
    );
  await page.getByLabel('Username', { exact: true }).fill('owner');
  await page.getByLabel('Password', { exact: true }).fill(password);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await page.getByRole('button', { name: 'Create collection', exact: true }).click();
  const admin = page.getByRole('region', { name: 'Collections' });
  await admin.getByLabel('Collection name').fill('Work games');
  await admin.getByLabel('Collection type').selectOption('org.junk.games');
  await admin.getByRole('button', { name: 'Create collection', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Library', exact: true })).toBeVisible();
  await expect
    .poll(async () =>
      (
        await page.evaluate(
          async () =>
            (
              await readCatalog('/api/v1/collection-search?limit=100', { busyAsNull: true })
            )?.items.map((c) => c.name) ?? [],
        )
      ).includes('Work games'),
    )
    .toBe(true);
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
      return response.status === 204 ? null : response.json();
    };
    const collection = (await request('/collection-search?limit=100')).items.find(
      (c) => c.name === 'Work games',
    );
    const imports = [];
    for (let i = 0; i < 28; i++)
      imports.push(
        await request('/imports', {
          method: 'POST',
          body: JSON.stringify({
            collection_id: collection.id,
            package_name: `Package ${String(i).padStart(2, '0')}`,
            files: [{ name: 'disc.bin', bytes: 4, sha256: null }],
          }),
        }),
      );
    let staged = await request(`/imports/${imports[0].id}/files/0?offset=0`, {
      method: 'PUT',
      headers: { 'content-type': 'application/octet-stream' },
      body: new Uint8Array([1, 2, 3, 4]),
    });
    staged = await request(`/imports/${staged.id}/review`, {
      method: 'PUT',
      body: JSON.stringify({
        expected_revision: staged.revision,
        identity: { identity: 'unidentified' },
        association: { item_id: null, specimen_id: null, component_id: null, carrier_id: null },
        expected_item_revision: null,
      }),
    });
    const accepted = await request(`/imports/${staged.id}/publish`, { method: 'POST' });
    for (let n = 0; n < 100; n++) {
      const j = await request('/jobs/' + accepted.job_id);
      if (j.state === 'completed') break;
      if (j.state === 'failed') throw new Error(j.error);
      await new Promise((r) => setTimeout(r, 100));
    }
    await request(`/imports/${imports[1].id}/files/0?offset=0`, {
      method: 'PUT',
      headers: { 'content-type': 'application/octet-stream' },
      body: new Uint8Array([1, 2]),
    });
    return {
      collection: collection.id,
      imports: imports.map((i) => i.id),
      capture: staged.capture_id,
    };
  });
  // Work history is part of the Activity page, reached from Settings.
  const work = (await openActivity(page)).locator('.work-history');
  const workEntry = (target) =>
    page.evaluate(async (target) => {
      const response = await fetch('/api/v1/work/entry', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(target),
      });
      if (!response.ok) throw new Error(await response.text());
      return response.json();
    }, target);
  const importEntry = (id) => workEntry({ kind: 'import', id });
  const outcomes = work.locator('ul[role=status] > li');
  const rows = work.locator('.job-list > article');
  await rows.nth(24).waitFor();
  assert.equal(await rows.count(), 25);
  await work.getByRole('button', { name: 'Load older work' }).click();
  await rows.nth(27).waitFor();
  assert.equal(await rows.count(), 28);
  await work.getByRole('button', { name: 'Refresh work', exact: true }).click();
  await page.waitForTimeout(700);
  assert.equal(await rows.count(), 28, 'poll discarded older page');
  const oldestTarget = await rows
    .nth(27)
    .locator('[data-work-open]')
    .getAttribute('data-work-open');
  await page.waitForTimeout(1200);
  await page.evaluate(async (collectionId) => {
    for (let index = 0; index < 25; index++) {
      const response = await fetch('/api/v1/imports', {
        method: 'POST',
        headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
        body: JSON.stringify({
          collection_id: collectionId,
          package_name: `New work ${String(index).padStart(2, '0')}`,
          files: [{ name: 'disc.bin', bytes: 4, sha256: null }],
        }),
      });
      if (!response.ok) throw new Error(await response.text());
    }
  }, fixture.collection);
  await work.getByRole('button', { name: 'Refresh work', exact: true }).click();
  await rows.nth(52).waitFor();
  assert.equal(await rows.count(), 53, 'new work displaced a loaded older page');
  assert.equal(
    await work.locator(`[data-work-open="${oldestTarget}"]`).count(),
    1,
    'refresh lost the oldest loaded entry',
  );
  await work.getByLabel('Search work', { exact: true }).fill('Package 0');
  await page.waitForFunction(
    () => document.querySelectorAll('.work-history .job-list > article').length === 10,
  );
  await work.getByLabel('Select Package 00', { exact: true }).check();
  await work.getByLabel('Select Package 01', { exact: true }).check();
  await work.getByRole('button', { name: 'Dismiss history', exact: true }).click();
  const review = work.getByRole('region', { name: 'Check selected work changes' });
  await expect(outcomes).toHaveCount(2);
  await expect.poll(async () => (await importEntry(fixture.imports[0])).archived).toBe(true);
  assert.equal(
    (await importEntry(fixture.imports[1])).archived,
    false,
    'ineligible work was dismissed',
  );
  await work.getByLabel('Show dismissed history').check();
  await work.getByLabel('Select Package 00', { exact: true }).check();
  await work.getByRole('button', { name: 'Restore history', exact: true }).click();
  await expect(outcomes).toHaveCount(1);
  await expect.poll(async () => (await importEntry(fixture.imports[0])).archived).toBe(false);
  await work.getByLabel('Show dismissed history').uncheck();
  await work.getByLabel('Select Package 01', { exact: true }).check();
  await work.getByRole('button', { name: 'Cancel and clear unfinished work', exact: true }).click();
  assert.equal((await importEntry(fixture.imports[1])).received_bytes, 2);
  await expect(review.getByRole('listitem')).toHaveCount(1);
  await expect(review.getByRole('listitem')).toContainText('Package 01');
  await review.getByRole('button', { name: 'Apply', exact: true }).click();
  await review.getByRole('status').waitFor();
  await review.getByRole('button', { name: 'Close', exact: true }).click();
  await work.getByLabel('Show dismissed history').check();
  await rows.filter({ hasText: 'Package 01' }).waitFor();
  await expect
    .poll(
      async () => {
        const entry = await importEntry(fixture.imports[1]);
        return [entry.archived, entry.reclaimed_bytes, entry.pending_bytes];
      },
      { timeout: 30000 },
    )
    .toEqual([true, 2, 0]);
  await expect(rows.filter({ hasText: 'Package 01' }).getByRole('alert')).toHaveCount(0);
  await page.reload();
  await work.getByLabel('Show dismissed history').check();
  await rows.filter({ hasText: 'Package 01' }).waitFor();
  await page.setViewportSize({ width: 390, height: 844 });
  await page.screenshot({ path: '/tmp/work-history-mobile.png', fullPage: true });
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
  await work.getByLabel('Show dismissed history').uncheck();
  await work.getByLabel('Search work', { exact: true }).fill('Package 02');
  await rows.first().getByRole('button', { name: 'Open work', exact: true }).click();
  await work
    .getByRole('region', { name: 'Selected work' })
    .getByLabel('Original files', { exact: true })
    .setInputFiles({
      name: 'disc.bin',
      mimeType: 'application/octet-stream',
      buffer: Buffer.from([1, 2, 3, 4]),
    });
  await work.getByRole('button', { name: 'Resume upload', exact: true }).click();
  await expect
    .poll(async () => {
      const record = await page.evaluate(
        async (id) => await readCatalog('/api/v1/imports/' + id, { busyAsNull: true }),
        fixture.imports[2],
      );
      return [record?.phase !== 'staging', record?.files.map((file) => file.received_bytes)];
    })
    .toEqual([true, [4]]);
  await expect(work.locator('[data-uploading="false"]')).toBeAttached();
  await expect(work.getByRole('button', { name: 'Resume upload', exact: true })).toHaveCount(0);
  assert.equal(
    await work.locator('.job-list').count(),
    0,
    'selected work still renders global history',
  );
  await work.getByRole('button', { name: 'Back to activity' }).click();
  await page.route(
    '**/api/v1/work?*',
    (r) =>
      r.fulfill({
        status: 503,
        json: {
          error: { code: 'temporarily_unavailable', message: 'History temporarily unavailable' },
        },
      }),
    { times: 1 },
  );
  await work.getByRole('button', { name: 'Refresh work', exact: true }).click();
  await work.getByRole('alert').waitFor();
  await work.getByRole('button', { name: 'Refresh work', exact: true }).click();
  await work.getByRole('alert').waitFor({ state: 'detached' });
  await work.getByLabel('Search work', { exact: true }).fill('');
  await rows.nth(24).waitFor();
  await work.getByRole('button', { name: 'Load older work' }).click();
  await rows.nth(26).waitFor();
  const olderTargets = await rows.evaluateAll((values) =>
    values
      .slice(25)
      .map((value) => value.querySelector('[data-work-open]')?.getAttribute('data-work-open'))
      .filter(Boolean),
  );
  const olderToClear = await page.evaluate(async (targets) => {
    for (const value of targets) {
      const [kind, id] = value.split(':');
      const response = await fetch('/api/v1/work/entry', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ kind, id }),
      });
      const entry = await response.json();
      if (entry.actions.includes('cancel_and_clear')) return { kind, id };
    }
    throw new Error(`No cancellable older work among ${targets.join(', ')}`);
  }, olderTargets);
  await page.evaluate(async (target) => {
    const response = await fetch('/api/v1/work', {
      method: 'POST',
      headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
      body: JSON.stringify({ target, action: 'cancel_and_clear' }),
    });
    if (!response.ok) throw new Error(await response.text());
  }, olderToClear);
  await page.waitForFunction(
    async (target) => {
      const response = await fetch('/api/v1/work/entry', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(target),
      });
      return response.ok && (await response.json()).archived;
    },
    olderToClear,
    { timeout: 30000 },
  );
  await work.getByRole('button', { name: 'Refresh work', exact: true }).click();
  await page.waitForFunction(
    (value) => !document.querySelector(`[data-work-open="${value}"]`),
    `${olderToClear.kind}:${olderToClear.id}`,
  );
  const matrix = await page.evaluate(async (collectionId) => {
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
    const entries = [];
    for (let index = 1; index <= 3; index++) {
      const itemId = crypto.randomUUID();
      const item = await request('/items/' + itemId, {
        method: 'PUT',
        body: JSON.stringify({
          expected_revision: 0,
          edit: {
            collection_id: collectionId,
            title: `Matrix entry ${index}`,
            subtitle: '',
            identity_link: { kind: 'none' },
            domain_edit: { module: 'org.junk.games', fields: { platform: 'nes' } },
            identity: 'unidentified',
            translations: [],
            identifiers: [],
            wishlist: false,
          },
        }),
      });
      const bytes = new Uint8Array([index + 10, index + 20, index + 30, index + 40]);
      let staged = await request('/imports', {
        method: 'POST',
        body: JSON.stringify({
          collection_id: collectionId,
          package_name: `Matrix package ${index}`,
          files: [{ name: 'game.bin', bytes: bytes.length, sha256: null }],
        }),
      });
      staged = await request(`/imports/${staged.id}/files/0?offset=0`, {
        method: 'PUT',
        headers: { 'content-type': 'application/octet-stream' },
        body: bytes,
      });
      const reviewed = await request(`/imports/${staged.id}/review`, {
        method: 'PUT',
        body: JSON.stringify({
          expected_revision: staged.revision,
          identity: { identity: 'unidentified' },
          association: {
            item_id: item.id,
            specimen_id: null,
            component_id: null,
            carrier_id: null,
          },
          expected_item_revision: item.revision,
        }),
      });
      const accepted = await request(`/imports/${reviewed.id}/publish`, { method: 'POST' });
      for (let attempt = 0; attempt < 200; attempt++) {
        const job = await request('/jobs/' + accepted.job_id);
        if (job.state === 'completed') break;
        if (job.state === 'failed') throw new Error(job.error);
        if (attempt === 199) throw new Error('matrix publication timed out');
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
      entries.push({
        itemId: item.id,
        importId: reviewed.id,
        captureId: reviewed.capture_id,
        representationId: reviewed.representation_id,
        bytes: Array.from(bytes),
      });
    }
    return entries;
  }, fixture.collection);
  async function findMatrixPayload(directory, expected) {
    for (const entry of await readdir(directory, { withFileTypes: true })) {
      const candidate = path.join(directory, entry.name);
      if (entry.isDirectory()) {
        const match = await findMatrixPayload(candidate, expected);
        if (match) return match;
      } else if (
        entry.isFile() &&
        (await stat(candidate)).size === expected.length &&
        (await readFile(candidate)).equals(Buffer.from(expected))
      )
        return candidate;
    }
    return null;
  }
  const failedPayload = await findMatrixPayload(path.join(scratch, 'archive'), matrix[2].bytes);
  assert.ok(failedPayload, 'matrix original was not published');
  await writeFile(failedPayload, Buffer.from([90, 91, 92, 93]));
  await work.getByLabel('Search work', { exact: true }).fill('Matrix package');
  for (let index = 1; index <= 3; index++)
    await work.locator('.job-list').getByText(`Matrix package ${index}`, { exact: true }).waitFor();
  const analysis = await page.evaluate(async (entries) => {
    const ids = [];
    for (const entry of entries) {
      const response = await fetch(`/api/v1/captures/${entry.captureId}/operations`, {
        method: 'POST',
        headers: { 'content-type': 'application/json', 'idempotency-key': crypto.randomUUID() },
        body: JSON.stringify({
          operation: 'org.junk.games.hash',
          operation_version: 1,
          representation_id: entry.representationId,
          snapshot_id: null,
          selection: { profile: 'raw' },
        }),
      });
      if (!response.ok)
        throw new Error(`analysis admission: ${response.status} ${await response.text()}`);
      ids.push((await response.json()).job_id);
    }
    return ids;
  }, matrix);
  await page.waitForFunction(
    async (ids) => {
      const jobs = await Promise.all(
        ids.map((id) => fetch('/api/v1/jobs/' + id).then((response) => response.json())),
      );
      return (
        jobs[0].state === 'completed' && jobs[1].state === 'completed' && jobs[2].state === 'failed'
      );
    },
    analysis,
    { timeout: 30000 },
  );
  await work.getByLabel('Search work', { exact: true }).fill('Matrix entry 3');
  await work.locator(`[data-work-open="import:${matrix[2].importId}"]`).waitFor();
  await work.locator(`[data-work-open="job:${analysis[2]}"]`).waitFor();
  await work.locator(`[data-work-open="job:${analysis[2]}"]`).click();
  const executions = work.getByRole('region', { name: 'Task history' });
  const job = (id) => page.evaluate(async (id) => await readCatalog('/api/v1/jobs/' + id), id);
  const taskDetails = executions.locator('article details');
  await expect(executions.locator('article')).toHaveCount(1);
  assert.deepEqual(await job(analysis[2]).then((value) => [value.state, value.attempt]), [
    'failed',
    1,
  ]);
  await expect(taskDetails).toHaveCount(1);
  await taskDetails.first().locator('summary').click();
  await expect(taskDetails.first()).toContainText(analysis[2]);
  await executions.getByRole('button', { name: 'Retry failed work' }).click();
  await expect
    .poll(
      async () => {
        const value = await job(analysis[2]);
        return [value.state, value.attempt];
      },
      { timeout: 30000 },
    )
    .toEqual(['failed', 2]);
  await expect(taskDetails).toHaveCount(2, { timeout: 30000 });
  await expect(executions.getByRole('button', { name: 'Retry failed work' })).toBeVisible();
  await taskDetails.nth(1).locator('summary').click();
  await expect(taskDetails.nth(1).locator('p')).toHaveCount(1);
  const priorFailures = await page.evaluate(
    async (id) =>
      (
        await (
          await fetch('/api/v1/work/jobs', {
            method: 'POST',
            headers: { 'content-type': 'application/json' },
            body: JSON.stringify({ target: { kind: 'job', id }, cursor: null, limit: 25 }),
          })
        ).json()
      ).items[0].prior_failures.map((value) => value.attempt),
    analysis[2],
  );
  assert.deepEqual(priorFailures, [1]);
  await writeFile(failedPayload, Buffer.from(matrix[2].bytes));
  await work.getByRole('button', { name: 'Back to activity' }).click();
  await work.getByLabel('Search work', { exact: true }).fill('Matrix entry 1');
  await work.locator(`[data-work-open="job:${analysis[0]}"]`).click();
  await expect(executions.locator('article')).toHaveCount(1);
  await expect(executions.locator('article details')).toHaveCount(1);
  await expect(executions.getByRole('button', { name: 'Retry failed work' })).toHaveCount(0);
  await expect(executions.locator('progress')).toHaveCount(0);
  await work.getByRole('button', { name: 'Back to activity' }).click();
  await work.getByLabel('Search work', { exact: true }).fill('Matrix entry 2');
  await work.locator(`[data-work-open="job:${analysis[1]}"]`).click();
  await expect(executions.locator('article')).toHaveCount(1);
  await expect(executions.locator('article details')).toHaveCount(1);
  await expect(executions.getByRole('button', { name: 'Retry failed work' })).toHaveCount(0);
  await expect(executions.locator('progress')).toHaveCount(0);
  await work.getByRole('button', { name: 'Back to activity' }).click();
  const cleanupFixture = await page.evaluate(async (collectionId) => {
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
    let value = await request('/imports', {
      method: 'POST',
      body: JSON.stringify({
        collection_id: collectionId,
        package_name: 'Matrix cleanup retry',
        files: [{ name: 'mistake.bin', bytes: 4, sha256: null }],
      }),
    });
    value = await request(`/imports/${value.id}/files/0?offset=0`, {
      method: 'PUT',
      headers: { 'content-type': 'application/octet-stream' },
      body: new Uint8Array([80, 81]),
    });
    return value.id;
  }, fixture.collection);
  const cleanupDirectory = path.join(scratch, 'state', 'imports', cleanupFixture);
  await chmod(cleanupDirectory, 0o000);
  await work.getByLabel('Search work', { exact: true }).fill('Matrix cleanup retry');
  await work.getByLabel('Select Matrix cleanup retry', { exact: true }).check();
  await work.getByRole('button', { name: 'Cancel and clear unfinished work', exact: true }).click();
  await review.getByRole('button', { name: 'Apply', exact: true }).click();
  await review.getByRole('status').waitFor();
  await review.getByRole('button', { name: 'Close', exact: true }).click();
  await work
    .locator('.job-list > article')
    .filter({ hasText: 'Matrix cleanup retry' })
    .getByRole('alert')
    .waitFor({ timeout: 30000 });
  await chmod(cleanupDirectory, 0o700);
  await work.getByLabel('Select Matrix cleanup retry', { exact: true }).check();
  await work.getByRole('button', { name: 'Retry cleanup', exact: true }).click();
  await review.getByRole('button', { name: 'Apply', exact: true }).click();
  await review.getByRole('status').waitFor();
  await review.getByRole('button', { name: 'Close', exact: true }).click();
  await work.getByLabel('Show dismissed history').check();
  await work.locator('.job-list > article').filter({ hasText: 'Matrix cleanup retry' }).waitFor();
  await expect
    .poll(
      async () => {
        const entry = await importEntry(cleanupFixture);
        return [
          entry.archived,
          entry.reclaimed_bytes,
          entry.pending_bytes,
          entry.cleanup_error ?? null,
        ];
      },
      { timeout: 30000 },
    )
    .toEqual([true, 2, 0, null]);
  await expect(
    work
      .locator('.job-list > article')
      .filter({ hasText: 'Matrix cleanup retry' })
      .getByRole('alert'),
  ).toHaveCount(0);
  const restartCleanup = await page.evaluate(async (collectionId) => {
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
    let value = await request('/imports', {
      method: 'POST',
      body: JSON.stringify({
        collection_id: collectionId,
        package_name: 'Matrix cleanup restart',
        files: [{ name: 'mistake.bin', bytes: 4, sha256: null }],
      }),
    });
    value = await request(`/imports/${value.id}/files/0?offset=0`, {
      method: 'PUT',
      headers: { 'content-type': 'application/octet-stream' },
      body: new Uint8Array([82, 83]),
    });
    return value.id;
  }, fixture.collection);
  const restartDirectory = path.join(scratch, 'state', 'imports', restartCleanup);
  await chmod(restartDirectory, 0o000);
  await work.getByLabel('Show dismissed history').uncheck();
  await work.getByLabel('Search work', { exact: true }).fill('Matrix cleanup restart');
  await work.getByLabel('Select Matrix cleanup restart', { exact: true }).check();
  await work.getByRole('button', { name: 'Cancel and clear unfinished work', exact: true }).click();
  await review.getByRole('button', { name: 'Apply', exact: true }).click();
  await review.getByRole('status').waitFor();
  await review.getByRole('button', { name: 'Close', exact: true }).click();
  await work
    .locator('.job-list > article')
    .filter({ hasText: 'Matrix cleanup restart' })
    .getByRole('alert')
    .waitFor({ timeout: 30000 });
  server.kill('SIGINT');
  await Promise.race([
    new Promise((resolve) => server.once('exit', resolve)),
    new Promise((resolve) =>
      setTimeout(() => {
        server.kill('SIGKILL');
        resolve();
      }, 5000),
    ),
  ]);
  await chmod(restartDirectory, 0o700);
  server = spawn(binary, ['--config', config, 'serve'], { stdio: ['ignore', 'pipe', 'pipe'] });
  server.stderr.on('data', (v) => (logs += v));
  server.stdout.on('data', (v) => (logs += v));
  let restarted = false;
  for (let attempt = 0; attempt < 200; attempt++) {
    try {
      if ((await fetch(origin + '/healthz')).ok) {
        restarted = true;
        break;
      }
    } catch {}
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  assert.ok(restarted, 'server did not restart after pending cleanup: ' + logs);
  await page.reload();
  await work.waitFor();
  await work.getByLabel('Search work', { exact: true }).fill('Matrix cleanup restart');
  await work.getByLabel('Show dismissed history').check();
  await work.locator('.job-list > article').filter({ hasText: 'Matrix cleanup restart' }).waitFor();
  await expect
    .poll(
      async () => {
        const entry = await importEntry(restartCleanup);
        return [entry.archived, entry.reclaimed_bytes, entry.pending_bytes];
      },
      { timeout: 30000 },
    )
    .toEqual([true, 2, 0]);
  assert.equal(
    await stat(restartDirectory).then(
      () => true,
      () => false,
    ),
    false,
    'restart cleanup retained staged bytes',
  );
  assert.deepEqual(errors, []);
  console.log(
    `Work history browser passed (${await browser.version()}): 53-import paging, three-import failed-twice analysis, mixed eligibility, measured cleanup, failure/retry, and restart reclamation.`,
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
      .screenshot({ path: '/tmp/work-history-browser-failure.png', fullPage: true, timeout: 2000 })
      .catch(() => {});
  }
  throw error;
} finally {
  if (browser) await browser.close();
  await stopProcess(server);
  await rm(scratch, { recursive: true, force: true });
}
