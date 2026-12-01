import { clickAction } from './actions.mjs';
import assert from 'node:assert/strict';
import { expect } from '@playwright/test';
import path from 'node:path';
export async function collectionListsJourney(page, { album, hasFlac }) {
  const nav = page.getByRole('navigation', { name: 'Places' });
  const origin = new URL(page.url()).origin;
  const openAlbum = async () => {
    await page.goto(`${origin}/entry/${album.id}?collection=${album.collection_id}`);
    await page
      .getByRole('region', { name: 'Album tracks' })
      .getByRole('button', { name: 'Album actions', exact: true })
      .waitFor();
  };
  await openAlbum();
  const tracks = page.getByRole('region', { name: 'Album tracks' });
  await clickAction(tracks, 'Add album to list');
  const chooser = page.getByRole('dialog', { name: 'Add to list', exact: true });
  await chooser.getByLabel('New list name').fill('Evening mix');
  await chooser.getByRole('button', { name: 'Append to list', exact: true }).click();
  await chooser.getByRole('status').filter({ hasText: 'Evening mix' }).waitFor();
  await chooser.getByRole('button', { name: 'Open list', exact: true }).click();
  const lists = page.getByRole('region', { name: 'Collection lists' });
  await lists.getByRole('heading', { name: 'Evening mix', exact: true }).waitFor();
  const listId = new URL(page.url()).searchParams.get('list');
  assert.ok(listId);
  assert.equal(await lists.locator('.saved-list-entries li').count(), 2);
  const readList = () =>
    page.evaluate(
      async ({ collection, list }) =>
        await readCatalog(`/api/v1/collections/${collection}/lists/${list}?limit=100`),
      { collection: album.collection_id, list: listId },
    );
  // Adding the album appends one entry per disc, in disc order, as shown.
  const added = (await readList()).entries.items;
  assert.deepEqual(
    added.map((entry) => entry.disc_position),
    [1, 2],
  );
  assert.deepEqual(
    await lists
      .locator('.saved-list-entries li')
      .evaluateAll((rows) => rows.map((row) => row.dataset.listEntryId)),
    added.map((entry) => entry.id),
  );
  await openAlbum();
  await clickAction(tracks, 'Add disc to list', 1);
  await chooser.getByLabel('Destination list').selectOption(listId);
  await chooser.getByRole('button', { name: 'Append to list', exact: true }).click();
  await chooser.getByRole('status').waitFor();
  await chooser.getByRole('button', { name: 'Close', exact: true }).click();
  await clickAction(tracks, 'Add track to list', 0);
  await chooser.getByLabel('Destination list').selectOption(listId);
  await chooser.getByRole('button', { name: 'Append to list', exact: true }).click();
  await chooser.getByRole('button', { name: 'Open list', exact: true }).click();
  await expect(lists.locator('.saved-list-entries li')).toHaveCount(4);
  const ids = await lists
    .locator('.saved-list-entries li')
    .evaluateAll((rows) => rows.map((row) => row.dataset.listEntryId));
  assert.equal(new Set(ids).size, 4);
  await lists
    .locator('.saved-list-entries li')
    .nth(0)
    .getByRole('button', { name: /Move .* down/ })
    .focus();
  await page.keyboard.press('Enter');
  await expect
    .poll(() => lists.locator('.saved-list-entries li').first().getAttribute('data-list-entry-id'))
    .toBe(ids[1]);
  const movedLast = page.waitForResponse(
    (r) => r.url().endsWith(`/lists/${listId}`) && r.request().method() === 'PUT',
  );
  await lists
    .locator('.saved-list-entries li')
    .last()
    .getByRole('button', { name: 'Move to end', exact: true })
    .click();
  assert.equal((await movedLast).status(), 200);
  await expect(lists.getByRole('status').filter({ hasText: 'List saved.' })).toBeVisible();
  await expect(lists.getByRole('alert')).toHaveCount(0);
  const reordered = (await readList()).entries.items.map((entry) => entry.id);
  assert.equal(reordered[0], ids[1]);
  assert.deepEqual(
    await lists
      .locator('.saved-list-entries li')
      .evaluateAll((rows) => rows.map((row) => row.dataset.listEntryId)),
    reordered,
  );
  await lists
    .locator('.saved-list-entries li')
    .last()
    .getByRole('button', { name: /Remove .* from list/ })
    .click();
  await expect(lists.locator('.saved-list-entries li')).toHaveCount(3);
  const listSettings = lists
    .locator('details')
    .filter({ has: page.getByLabel('Rename list') })
    .locator(':scope > summary');
  await listSettings.click();
  await lists.getByLabel('Rename list').fill('Night drive');
  await lists.getByRole('button', { name: 'Save name', exact: true }).click();
  await lists.getByRole('heading', { name: 'Night drive', exact: true }).waitFor();
  const saved = await lists
    .locator('.saved-list-entries li')
    .evaluateAll((rows) => rows.map((row) => row.dataset.listEntryId));
  if (hasFlac) {
    await lists.getByRole('button', { name: 'Play playlist', exact: true }).click();
    await page.waitForFunction(() => {
      const audio = document.querySelector('.music-player audio');
      return audio && !audio.paused && audio.currentTime > 0.1;
    });
    const player = page.getByRole('region', { name: 'Music player' });
    await player.locator('audio').evaluate((audio) => (audio.loop = true));
    const element = await player.locator('audio').elementHandle();
    await nav.getByRole('button', { name: 'Library', exact: true }).click();
    await page.waitForTimeout(300);
    assert.equal(
      await element.evaluate((audio) => audio.paused),
      false,
      'Lists navigation stopped playback',
    );
    await nav.getByRole('button', { name: 'Lists', exact: true }).click();
    await lists.getByRole('heading', { name: 'Night drive', exact: true }).waitFor();
    await lists.getByRole('button', { name: 'Shuffle play', exact: true }).click();
    await page.waitForFunction(() => {
      const audio = document.querySelector('.music-player audio');
      return audio && !audio.paused && audio.currentTime > 0.1;
    });
    assert.deepEqual(
      await lists
        .locator('.saved-list-entries li')
        .evaluateAll((rows) => rows.map((row) => row.dataset.listEntryId)),
      saved,
      'Shuffle changed saved order',
    );
    await player.getByRole('button', { name: 'Pause', exact: true }).click();
    await player.locator('audio').evaluate((audio) => (audio.loop = false));
  }
  await page.setViewportSize({ width: 390, height: 844 });
  assert.equal(
    await page.evaluate(() => document.documentElement.scrollWidth > innerWidth),
    false,
    'Lists overflow on mobile',
  );
  await page.screenshot({
    path: path.resolve(import.meta.dirname, '../test-results/collection-lists-mobile.png'),
    fullPage: true,
  });
  await page.reload();
  await lists.getByRole('heading', { name: 'Night drive', exact: true }).waitFor();
  await expect(lists.locator('.saved-list-entries li')).toHaveCount(3);
  if (hasFlac)
    assert.equal(
      await page.locator('.music-player audio').evaluate((audio) => audio.paused),
      true,
      'Playlist reload autoplays',
    );
  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.screenshot({
    path: path.resolve(import.meta.dirname, '../test-results/collection-lists-desktop.png'),
    fullPage: true,
  });
  // A concurrent curator edit leaves the stale draft visible and cannot reorder the changed list.
  await page.evaluate(
    async ({ collection, list }) => {
      const header = { 'Content-Type': 'application/json', 'Idempotency-Key': crypto.randomUUID() };
      const current = await readCatalog(`/api/v1/collections/${collection}/lists/${list}`);
      const result = await fetch(`/api/v1/collections/${collection}/lists/${list}`, {
        method: 'PUT',
        headers: header,
        body: JSON.stringify({
          expected_revision: current.list.revision,
          change: { action: 'rename', name: 'Night drive updated' },
        }),
      });
      if (!result.ok) throw new Error(await result.text());
    },
    { collection: album.collection_id, list: listId },
  );
  await lists
    .locator('.saved-list-entries li')
    .first()
    .getByRole('button', { name: 'Move to end', exact: true })
    .click();
  await lists.getByRole('alert').waitFor();
  await lists.getByRole('button', { name: 'Reload list', exact: true }).click();
  await lists.getByRole('heading', { name: 'Night drive updated', exact: true }).waitFor();
  await lists.getByRole('button', { name: 'Back to lists', exact: true }).click();
  await lists.getByLabel('New list name').fill('Temporary list');
  await lists.getByRole('button', { name: 'Create list', exact: true }).click();
  await lists.getByRole('heading', { name: 'Temporary list', exact: true }).waitFor();
  await listSettings.click();
  await lists.getByRole('button', { name: 'Delete list', exact: true }).click();
  await lists.getByRole('button', { name: 'Confirm delete list', exact: true }).click();
  await lists.getByLabel('New list name').waitFor();
  // Lose the response after a real committed append, then reload and replay
  // its receipt. A retry must not create another intentional-repeat occurrence.
  await openAlbum();
  await clickAction(tracks, 'Add track to list', 0);
  await chooser.getByLabel('Destination list').selectOption(listId);
  const count = () =>
    page.evaluate(
      async ({ collection, list }) =>
        (await readCatalog(`/api/v1/collections/${collection}/lists/${list}`)).list.entry_count,
      { collection: album.collection_id, list: listId },
    );
  const before = await count();
  const attempts = [];
  let loseResponse = true;
  const endpoint = `**/api/v1/collections/${album.collection_id}/lists/${listId}`;
  await page.route(endpoint, async (route) => {
    if (route.request().method() !== 'PUT') {
      await route.continue();
      return;
    }
    attempts.push({
      key: route.request().headers()['idempotency-key'],
      body: route.request().postData(),
    });
    if (loseResponse) {
      loseResponse = false;
      const response = await route.fetch();
      assert.ok(response.ok());
      await route.fulfill({ response, body: '{"id":' });
    } else await route.continue();
  });
  try {
    await chooser.getByRole('button', { name: 'Append to list', exact: true }).click();
    await chooser.getByRole('alert').waitFor();
    assert.equal(await count(), before + 1);
    await chooser.getByRole('button', { name: 'Reload lists', exact: true }).click();
    await chooser.getByRole('button', { name: 'Retry addition', exact: true }).click();
    await chooser.getByRole('status').filter({ hasText: 'Night drive updated' }).waitFor();
    assert.equal(await count(), before + 1, 'receipt recovery duplicated the append');
    assert.deepEqual(attempts[0], attempts[1]);
  } finally {
    await page.unroute(endpoint);
  }
  await chooser.getByRole('button', { name: 'Close', exact: true }).click();
  await page.goto(`${origin}/?collection=${album.collection_id}`);
  await page.getByRole('searchbox', { name: 'Search collection' }).fill('pressing');
  console.log(
    'Collection lists journey passed: album/disc/track append, repeated occurrences, keyboard reorder, removal, rename/delete, conflict reload, committed-response recovery, mobile, paused reload, playlist and shuffle playback.',
  );
}
