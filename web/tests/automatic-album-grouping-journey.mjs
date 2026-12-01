import { mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import assert from 'node:assert/strict';
import { expect } from '@playwright/test';

export async function automaticAlbumGroupingJourney(
  page,
  { scratch, collectionId, restartServer },
) {
  const origin = new URL(page.url()).origin;
  const names = Array.from({ length: 4 }, (_, index) => `Automatic soundtrack disc ${index + 1}`);
  for (const [index, name] of names.entries()) {
    const folder = path.join(scratch, 'inbox', name);
    await mkdir(folder);
    await writeFile(
      path.join(folder, 'disc.cue'),
      'FILE "disc.bin" BINARY\n TRACK 01 AUDIO\n INDEX 01 00:00:00\n',
    );
    await writeFile(path.join(folder, 'disc.bin'), Buffer.alloc((225 + index) * 2352, 1));
  }
  await page.goto(`${origin}/imports?collection=${collectionId}`);
  const imports = page.getByRole('region', { name: 'Add', exact: true });
  await imports.getByRole('radio', { name: 'Server folder' }).check();
  const chooser = imports.getByRole('region', { name: 'Folders in the server folder' });
  await chooser.getByRole('searchbox').fill('Automatic soundtrack');
  for (const name of names) await chooser.getByLabel(name, { exact: true }).check();
  await imports.getByRole('button', { name: 'Check folders', exact: true }).click();
  await imports.getByRole('button', { name: 'Start import', exact: true }).click();
  // Inbox imports stay on Add, on this batch's page.
  await expect.poll(() => new URL(page.url()).searchParams.get('item')).toBeTruthy();
  const intake = new URL(page.url()).searchParams.get('item');
  await expect
    .poll(() =>
      page.evaluate(
        async (id) =>
          (await readCatalog(`/api/v1/intakes/${id}`, { busyAsNull: true }))?.package_count,
        intake,
      ),
    )
    .toBe(4);
  await expect(imports.getByRole('button', { name: 'Open in Review', exact: true })).toHaveCount(4);
  await expect
    .poll(
      () =>
        page.evaluate(
          async (id) => (await readCatalog(`/api/v1/intakes/${id}`, { busyAsNull: true }))?.state,
          intake,
        ),
      { timeout: 90000 },
    )
    .toBe('completed');
  const members = () =>
    page.evaluate(
      async (id) => (await readCatalog(`/api/v1/intakes/${id}/members?limit=32`)).items,
      intake,
    );
  await expect
    .poll(
      async () => new Set((await members()).map((member) => member.import.target_item_id)).size,
      { timeout: 60000 },
    )
    .toBe(1);
  const rows = await members();
  const destination = rows[0].import.target_item_id;
  const album = await page.evaluate(
    async (id) => await readCatalog(`/api/v1/items/${id}`),
    destination,
  );
  assert.equal(album.captures.length, 4);
  assert.equal(album.specimens.length, 4);
  const originals = await page.evaluate(
    async (album) =>
      Promise.all(
        album.captures
          .flatMap((capture) => capture.representations)
          .filter((source) => source.role === 'preservation_master')
          .flatMap((source) =>
            source.files
              .filter((file) => file.name.endsWith('.bin'))
              .map(async (file) => {
                const response = await fetch(
                  `/api/v1/items/${album.id}/representations/${source.id}/${file.index}`,
                );
                if (!response.ok) throw Error(await response.text());
                const bytes = new Uint8Array(await response.arrayBuffer());
                return { length: bytes.length, unchanged: bytes.every((value) => value === 1) };
              }),
          ),
      ),
    album,
  );
  assert.deepEqual(
    originals.map((file) => file.length).sort((a, b) => a - b),
    [225, 226, 227, 228].map((sectors) => sectors * 2352),
  );
  assert.ok(
    originals.every((file) => file.unchanged),
    'Automatic grouping changed original bytes',
  );
  if (process.env.GROUPING_AMBIGUITY) {
    const metadata = await page.evaluate(
      async (id) => await readCatalog(`/api/v1/items/${id}/metadata`),
      destination,
    );
    assert.equal(metadata.display.resolution, 'tentative');
    assert.equal(metadata.authority.selected_candidate ?? null, null);
    assert.equal(metadata.authority.automatic_candidate ?? null, null);
    assert.equal(
      new Set(
        metadata.candidates
          .filter((candidate) => candidate.current)
          .map((candidate) => candidate.music_layout.album_id),
      ).size,
      2,
    );
  }
  const undo = await page.evaluate(
    async (id) => await readCatalog(`/api/v1/album-groups/${id}/undo`),
    album.merge_group,
  );
  assert.equal(undo.group.automatic, true, JSON.stringify(undo));
  assert.equal(undo.can_undo, true, JSON.stringify(undo));
  const separated = undo.group.sources.length + 1;
  await page.goto(`${origin}/?collection=${collectionId}`);
  await page.getByRole('searchbox', { name: 'Search collection' }).fill(album.title);
  await expect(page.locator('.collection-row').filter({ hasText: album.title })).toHaveCount(1);
  await page.getByRole('button', { name: `Open ${album.title}`, exact: true }).click();
  await page.locator('h1#entry-title').waitFor();
  if (!process.env.GROUPING_AMBIGUITY)
    await expect(
      page.getByRole('region', { name: 'Album tracks' }).locator('.music-track'),
    ).toHaveCount(4);
  // The grouping's undo is on the album's Identity tab, with the album
  // grouping section.
  const identity = page.getByRole('region', { name: 'Identity', exact: true });
  const history = identity.getByRole('region', { name: 'Album grouping history' });
  await page
    .getByRole('navigation', { name: `${album.title} sections` })
    .getByRole('button', { name: 'Identity', exact: true })
    .click();
  await expect(
    history.getByRole('button', { name: 'Undo album grouping', exact: true }),
  ).toBeVisible();
  assert.equal(new URL(page.url()).pathname, `/entry/${destination}/identity`);
  if (process.env.GROUPING_AMBIGUITY) {
    const review = identity;
    await expect(
      review.getByRole('button', { name: 'Use this album release', exact: true }).first(),
    ).toBeVisible();
    await expect(review.getByText('Another possible album', { exact: true }).first()).toBeVisible();
  }
  await page.setViewportSize({ width: 390, height: 844 });
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
  await page.screenshot({
    path: path.join(scratch, 'automatic-grouping-mobile.png'),
    fullPage: true,
  });
  if (process.env.GROUPING_AMBIGUITY) {
    const readMetadata = () =>
      page.evaluate(async (id) => await readCatalog(`/api/v1/items/${id}/metadata`), destination);
    const review = identity;
    await review
      .getByRole('article')
      .filter({ has: page.getByText('Bulk resolved album', { exact: true }) })
      .first()
      .getByRole('button', { name: 'Use this album release', exact: true })
      .click();
    await expect
      .poll(async () => (await readMetadata()).authority?.selected_candidate?.provider_record_id)
      .toBe('11111111-1111-4111-8111-111111111111');
    // The match in use stays first, apart from the other matches.
    const ledger = review.locator('#fix-match');
    await expect(ledger.getByRole('article', { name: 'Chosen match' })).toContainText(
      'Bulk resolved album',
    );
    await expect(
      ledger
        .locator('.identity-others')
        .getByRole('article')
        .filter({ hasText: 'Another possible album' })
        .first(),
    ).toBeVisible();
    await expect(
      history.getByRole('button', { name: 'Undo album grouping', exact: true }),
    ).toBeDisabled();
    const outcomes = (await members()).map((member) => member.import.outcome);
    await restartServer();
    await page.reload({ waitUntil: 'domcontentloaded' });
    await expect.poll(async () => (await readMetadata()).display.resolution).toBe('selected');
    const recovered = await members();
    assert.equal(new Set(recovered.map((member) => member.import.target_item_id)).size, 1);
    // The synthetic discs can't be confirmed by AccurateRip, so they honestly end
    // as needing input. A restart must keep whatever outcome each import had.
    assert.deepEqual(
      recovered.map((member) => member.import.outcome),
      outcomes,
      'Grouping must retain import outcomes after restart',
    );
    console.log(
      'Ambiguous MusicBrainz grouping passed: four discs grouped before an album choice, alternatives retained, exact original downloads, old links, mobile review, manual selection and restart persistence.',
    );
    return;
  }
  await history.getByRole('button', { name: 'Undo album grouping', exact: true }).click();
  await expect
    .poll(async () => new Set((await members()).map((member) => member.import.target_item_id)).size)
    .toBe(separated);
  // The entry stays open, now one disc again, with no grouping to undo.
  await expect(history).toHaveCount(0);
  await restartServer();
  await page.goto(`${origin}/review?collection=${collectionId}`, { waitUntil: 'domcontentloaded' });
  const metadata = page.getByRole('region', { name: 'Review', exact: true });
  await metadata.getByRole('switch', { name: /Also show nice-to-haves/ }).check();
  await page.getByRole('searchbox', { name: 'Search collection' }).fill('Bulk resolved album');
  await expect(metadata.locator('[data-item-id]')).toHaveCount(separated);
  assert.equal(
    new Set((await members()).map((member) => member.import.target_item_id)).size,
    separated,
  );
  // Separated again, each entry suggests the others. A Review row's "Open
  // the entry page" opens its entry page at the Identity tab's album grouping, which offers
  // the choice; the page menu offers removing or deleting the entry, for a
  // disc imported twice.
  const [first] = [...new Set((await members()).map((member) => member.import.target_item_id))];
  await page.setViewportSize({ width: 1440, height: 1000 });
  const proposals = identity.getByRole('region', { name: 'Album grouping proposals' });
  const entryId = () => decodeURIComponent(new URL(page.url()).pathname.split('/')[2] || '');
  await metadata
    .locator(`[data-item-id="${first}"]`)
    .locator('..')
    .getByRole('button', { name: /^Open the entry page/ })
    .click();
  await expect.poll(() => new URL(page.url()).pathname).toBe(`/entry/${first}/identity`);
  await expect(proposals).toBeVisible();
  await expect(
    identity.getByRole('heading', { name: 'Album grouping', exact: true }),
  ).toBeFocused();
  await expect(proposals.locator('.grouping-proposal')).toHaveCount(separated - 1);
  await page.screenshot({
    path: path.join(scratch, 'review-grouping-desktop.png'),
    fullPage: true,
  });
  const removeFromMenu = async () => {
    await page
      .locator('.entry-actions')
      .getByRole('button', { name: / actions$/ })
      .click();
    await page
      .getByRole('button', { name: 'Remove or delete…', exact: true })
      .or(page.getByRole('menuitem', { name: 'Remove or delete…', exact: true }))
      .first()
      .click();
  };
  await removeFromMenu();
  const dialog = page.getByRole('dialog', { name: /^Remove / });
  await expect(dialog.getByRole('radio')).toHaveCount(3);
  await dialog.getByRole('button', { name: 'Cancel', exact: true }).click();
  await expect(dialog).toHaveCount(0);
  // In queue mode, an entry opened from a suggestion keeps the way back to
  // Review but is not a step of the queue: it has no queue bar, and Back
  // returns to the queued entry with its queue as it was.
  const queueBar = page.getByRole('group', { name: 'Review queue' });
  const reviewBack = page
    .getByRole('navigation', { name: 'Entry navigation' })
    .getByRole('button', { name: '‹ Review', exact: true });
  await page.goBack();
  await metadata
    .getByRole('button', { name: 'Work through these one at a time', exact: true })
    .click();
  await expect(queueBar).toBeVisible();
  const queued = entryId();
  await page
    .locator('nav.entry-tabs')
    .getByRole('button', { name: 'Identity', exact: true })
    .click();
  await expect(proposals).toBeVisible();
  const queueAddress = new URL(page.url()).searchParams.get('queue');
  assert.ok(queueAddress);
  const suggested = proposals.locator('.grouping-proposal').first();
  await suggested.getByRole('button', { name: 'Open', exact: true }).click();
  await expect.poll(entryId).not.toBe(queued);
  const sideEntry = entryId();
  await expect(reviewBack).toBeVisible();
  await expect(queueBar).toHaveCount(0);
  assert.equal(new URL(page.url()).searchParams.get('queue'), null);
  await page.goBack();
  await expect.poll(entryId).toBe(queued);
  await expect(queueBar).toBeVisible();
  assert.equal(new URL(page.url()).searchParams.get('queue'), queueAddress);
  assert.ok(
    !(new URLSearchParams(queueAddress).get('p') || '').split(',').includes(sideEntry),
    'the suggested entry must not be marked passed',
  );
  await page.goto(`${origin}/entry/${first}/identity?from=review&collection=${collectionId}`);
  await expect(proposals).toBeVisible();
  await proposals
    .locator('.grouping-proposal')
    .filter({ has: page.locator(`img, .care-cover-empty`) })
    .first()
    .getByRole('button', { name: 'Open', exact: true })
    .click();
  await expect.poll(entryId).not.toBe(first);
  // The suggested entry keeps the way back to Review.
  await expect(
    page
      .getByRole('navigation', { name: 'Entry navigation' })
      .getByRole('button', { name: '‹ Review', exact: true }),
  ).toBeVisible();
  // Removing it leads to the Library's removed entries, where it can be
  // restored or deleted for good.
  const opened = entryId();
  await page.locator('h1#entry-title').waitFor();
  await removeFromMenu();
  await dialog.getByRole('button', { name: 'Remove entry', exact: true }).click();
  await expect(dialog).toHaveCount(0, { timeout: 30000 });
  await expect.poll(() => new URL(page.url()).searchParams.get('filter')).toBe('removed');
  // A removed entry's page menu offers deleting it for good.
  await page
    .getByRole('button', { name: /^Open / })
    .first()
    .click();
  await page.locator('h1#entry-title').waitFor();
  await page
    .locator('.entry-actions')
    .getByRole('button', { name: / actions$/ })
    .click();
  await page
    .getByRole('button', { name: 'Delete permanently…' })
    .or(page.getByRole('menuitem', { name: 'Delete permanently…' }))
    .first()
    .click();
  const purge = page.getByRole('dialog', { name: /permanently\?$/ });
  await purge.getByRole('button', { name: 'Delete permanently', exact: true }).click();
  await expect(purge).toHaveCount(0, { timeout: 30000 });
  await expect(page.getByText(/permanently and freed/)).toBeVisible();
  assert.equal(
    await page.evaluate(async (id) => (await fetch(`/api/v1/items/${id}`)).status, opened),
    404,
  );
  await page.goto(`${origin}/entry/${first}/identity?collection=${collectionId}`);
  await expect(proposals).toBeVisible();
  // "These are separate" records the others as different albums, after
  // asking, so Review stops proposing them; nothing is combined or removed.
  const proposes = async () =>
    (
      await page.evaluate(
        async (id) => (await readCatalog(`/api/v1/items/${id}/metadata`)).review_reasons,
        first,
      )
    ).some((reason) => reason.ways_out.some((way) => way.action === 'group_album'));
  assert.equal(await proposes(), true);
  const left = await proposals.locator('.grouping-proposal').count();
  const separate = proposals.getByRole('button', { name: /are separate$/ });
  page.once('dialog', (dialog) => dialog.dismiss());
  await separate.click();
  await expect(proposals.locator('.grouping-proposal')).toHaveCount(left);
  assert.equal(await proposes(), true, 'declining the question changed nothing');
  await page.screenshot({
    path: path.join(scratch, 'these-are-separate-before-desktop.png'),
    fullPage: true,
  });
  page.once('dialog', (dialog) => dialog.accept());
  await separate.click();
  await expect(proposals).toHaveCount(0);
  await expect.poll(proposes).toBe(false);
  assert.equal(
    await page.evaluate(
      async (id) => (await readCatalog(`/api/v1/items/${id}`)).merged_into ?? null,
      first,
    ),
    null,
    'keeping separate combines nothing',
  );
  await page.screenshot({
    path: path.join(scratch, 'these-are-separate-after-desktop.png'),
    fullPage: true,
  });
  await page.setViewportSize({ width: 390, height: 844 });
  assert.equal(
    await page.evaluate(() => document.documentElement.scrollWidth > innerWidth),
    false,
    'Album grouping overflows on mobile',
  );
  await page.screenshot({
    path: path.join(scratch, 'these-are-separate-after-mobile.png'),
    fullPage: true,
  });
  await page.setViewportSize({ width: 1440, height: 1000 });
  console.log(`Album grouping screenshots: ${scratch}`);
  console.log(
    'Automatic MusicBrainz grouping passed: four imported discs, one canonical album with all originals/copies/tracks, undo on the Identity tab, mobile, guarded undo and restart separation.',
  );
}
