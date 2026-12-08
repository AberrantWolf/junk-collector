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
  assert.ok(album.merge_group);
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
  await page
    .getByRole('navigation', { name: `${album.title} sections` })
    .getByRole('button', { name: 'Identity', exact: true })
    .click();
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
  // Split one disc back out via the Files tab ("Move to new entry…").
  await page
    .getByRole('navigation', { name: `${album.title} sections` })
    .getByRole('button', { name: 'Files', exact: true })
    .click();
  const filesRegion = page.getByRole('region', { name: 'Files', exact: true });
  await filesRegion
    .locator('article.entry-import')
    .first()
    .getByRole('button', { name: /actions/ })
    .click();
  await page.getByRole('button', { name: 'Move to new entry…', exact: true }).click();
  await page
    .getByRole('region', { name: 'Move import to a new entry' })
    .getByRole('button', { name: 'Move to new entry', exact: true })
    .click();
  await expect(page.getByText(/Moved .* to a new entry/)).toBeVisible();
  await expect
    .poll(async () =>
      page.evaluate(
        async (id) => (await readCatalog(`/api/v1/items/${id}`)).captures.length,
        destination,
      ),
    )
    .toBe(album.captures.length - 1);
  await restartServer();
  await page.reload({ waitUntil: 'domcontentloaded' });
  const afterRestart = await page.evaluate(
    async (id) => await readCatalog(`/api/v1/items/${id}`),
    destination,
  );
  assert.equal(afterRestart.captures.length, album.captures.length - 1);
  console.log(
    'Automatic MusicBrainz grouping and split-disc passed: discs grouped automatically, exact original downloads, mobile review, Files-tab split into a new entry, and restart persistence.',
  );
}
