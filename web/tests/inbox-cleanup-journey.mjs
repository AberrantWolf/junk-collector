// Web opt-in from Settings → Storage, changed-source refusal shown on the
// import's page, retry, and preserved downloads.
import { readFile, writeFile, mkdir } from 'node:fs/promises';
import path from 'node:path';
import assert from 'node:assert/strict';
import { expect } from '@playwright/test';

export async function inboxCleanupJourney(
  page,
  { importId, itemId, source, scratch, restartServer },
) {
  const original = await readFile(path.join(source, '.unknown'));
  // Removing the files is offered in Settings → Storage (and at the end of
  // the import on Add); the import's own page says how it went.
  const importPage = new URL(page.url());
  importPage.searchParams.set('work', `import:${importId}`);
  const baseline = await page.evaluate(
    async (id) => ({
      detail: await readCatalog(`/api/v1/ingests/${id}`),
      work: await (
        await fetch('/api/v1/work/entry', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ kind: 'import', id }),
        })
      ).json(),
    }),
    importId,
  );
  const storage = new URL(
    `/settings/storage?collection=${encodeURIComponent(baseline.detail.summary.collection_id)}`,
    page.url(),
  );
  const offer = page.getByRole('region', { name: 'Server folder files' });
  const removeFrom = async () => {
    await page.goto(storage.href);
    // Rows can share a folder name; the list shows them in the server's order.
    const listed = await page.evaluate(
      async (collection) =>
        (
          await readCatalog(
            `/api/v1/ingests?collection_id=${collection}&status=inbox_files&limit=50`,
          )
        ).items.map((row) => row.import_id),
      baseline.detail.summary.collection_id,
    );
    assert.ok(listed.includes(importId), 'the import is offered in Storage');
    const row = offer.getByRole('listitem').nth(listed.indexOf(importId));
    await expect(row).toContainText(baseline.detail.summary.package_name);
    const remove = row.getByRole('button', { name: 'Remove server folder files', exact: true });
    await remove.waitFor();
    await expect(remove).toBeDisabled();
    await offer.getByRole('checkbox').check();
    return remove;
  };
  const cleanup = page.getByRole('region', { name: 'Server folder files' });
  assert.deepEqual(await readFile(path.join(source, '.unknown')), original);
  await writeFile(path.join(source, '.unknown'), Buffer.alloc(original.length, 0x42));
  await (await removeFrom()).click();
  await page.goto(importPage.href);
  await expect(cleanup.getByRole('alert')).toBeVisible({ timeout: 30000 });
  assert.equal((await readFile(path.join(source, '.unknown')))[0], 0x42);
  const detail = await page.evaluate(
    async (id) => await readCatalog(`/api/v1/ingests/${id}`),
    importId,
  );
  assert.equal(detail.inbox_cleanup.removed_bytes, 0);
  assert.equal(
    detail.summary.outcome,
    baseline.detail.summary.outcome,
    'Optional cleanup failure changed the preserved import outcome',
  );
  // The import's page offers no removal of its own; it points to where it is.
  await expect(cleanup.getByRole('link', { name: 'Settings → Storage' })).toBeVisible();
  await expect(cleanup.getByRole('checkbox')).toHaveCount(0);
  await writeFile(path.join(source, '.unknown'), original);
  const retry = await removeFrom();
  const response = page.waitForResponse(
    (response) =>
      response.url().endsWith(`/ingests/${importId}/inbox-cleanup`) &&
      response.request().method() === 'POST',
  );
  await retry.click();
  const accepted = await response;
  assert.equal(accepted.status(), 202);
  const receipt = accepted.request().headers()['idempotency-key'];
  await page.goto(importPage.href);
  const cleanupState = () =>
    page.evaluate(
      async (id) => (await readCatalog(`/api/v1/ingests/${id}`)).inbox_cleanup,
      importId,
    );
  // Completed cleanup leaves a status and no further cleanup controls or errors.
  const expectCompleted = async () => {
    await expect(cleanup.getByRole('status')).toBeVisible({ timeout: 30000 });
    await expect(cleanup.getByRole('button')).toHaveCount(0, { timeout: 30000 });
    await expect(cleanup.getByRole('alert')).toHaveCount(0);
    assert.equal((await cleanupState()).completed, true);
  };
  await expect.poll(async () => (await cleanupState())?.completed, { timeout: 30000 }).toBe(true);
  await expectCompleted();
  const recovery = path.join(path.dirname(source), `.collector-cleanup-${importId}`, 'package');
  assert.equal(await readFile(path.join(recovery, '.DS_Store'), 'utf8'), 'housekeeping');
  await assert.rejects(readFile(path.join(recovery, '.unknown')), { code: 'ENOENT' });
  await assert.rejects(readFile(path.join(source, '.unknown')), { code: 'ENOENT' });
  const item = await page.evaluate(async (id) => await readCatalog(`/api/v1/items/${id}`), itemId);
  const capture = item.captures.find((c) => c.id === detail.import.capture_id);
  const master = capture.representations.find((r) => r.id === detail.import.representation_id);
  const file = master.files.find((f) => f.name === '.unknown');
  const downloaded = await page.evaluate(
    async ({ item, representation, index }) => {
      const r = await fetch(`/api/v1/items/${item}/representations/${representation}/${index}`);
      return { status: r.status, bytes: Array.from(new Uint8Array(await r.arrayBuffer())) };
    },
    { item: itemId, representation: master.id, index: file.index },
  );
  assert.equal(downloaded.status, 200);
  assert.deepEqual(Buffer.from(downloaded.bytes), original);
  await page.setViewportSize({ width: 390, height: 844 });
  assert.equal(
    await page.evaluate(() => document.documentElement.scrollWidth > innerWidth),
    false,
    'Cleanup recovery path overflows the phone layout',
  );
  await page.screenshot({ path: path.join(scratch, 'inbox-cleanup-mobile.png'), fullPage: true });
  await mkdir(source);
  await writeFile(path.join(source, '.unknown'), 'new package must survive receipt replay');
  await restartServer();
  await page.reload({ waitUntil: 'domcontentloaded' });
  await expectCompleted();
  const replay = await page.evaluate(
    async ({ id, key }) => {
      const r = await fetch(`/api/v1/ingests/${id}/inbox-cleanup`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'Idempotency-Key': key },
        body: JSON.stringify({ source_is_idle: true }),
      });
      return r.status;
    },
    { id: importId, key: receipt },
  );
  assert.equal(replay, 202);
  assert.equal(
    await readFile(path.join(source, '.unknown'), 'utf8'),
    'new package must survive receipt replay',
  );
  const work = await page.evaluate(
    async (id) =>
      await (
        await fetch('/api/v1/work/entry', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ kind: 'import', id }),
        })
      ).json(),
    importId,
  );
  assert.equal(
    work.status,
    baseline.work.status,
    'A prior rejected cleanup changed the completed import’s independent review state',
  );
  assert.equal(await cleanup.getByRole('checkbox').count(), 0);
  await page.setViewportSize({ width: 1440, height: 1000 });
  console.log(
    'HL-09 cleanup passed: explicit web opt-in, changed-source refusal, retry/reload, retained housekeeping, archive download, phone layout, restart and safe command replay.',
  );
}
