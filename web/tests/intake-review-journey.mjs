import { mkdir, writeFile, readFile, rm } from 'node:fs/promises';
import path from 'node:path';
import assert from 'node:assert/strict';
import { expect } from '@playwright/test';

export async function inboxSelectorJourney(page, { scratch }) {
  const names = Array.from(
    { length: 52 },
    (_, i) =>
      `Chooser ${String(i).padStart(2, '0')}${i === 0 ? ' ' + 'LongFolderName'.repeat(12) : ''}`,
  );
  for (const name of names) {
    const folder = path.join(scratch, 'inbox', name);
    await mkdir(folder);
    await writeFile(path.join(folder, 'note.txt'), 'Chooser fixture');
  }
  const chooser = page.getByRole('region', { name: 'Folders in the server folder' });
  try {
    await page.getByRole('radio', { name: 'Server folder' }).check();
    const rows = chooser.locator('.inbox-package-results input');
    await expect(rows).toHaveCount(50);
    const checked = chooser.locator('.inbox-package-results input:checked');
    const all = chooser.getByRole('checkbox', { name: 'Tick all shown', exact: true });
    await all.check();
    await expect(checked).toHaveCount(50);
    await expect(page.getByRole('button', { name: 'Check folders', exact: true })).toBeEnabled();
    await chooser.getByRole('button', { name: 'More folders', exact: true }).click();
    await expect(rows).toHaveCount(52);
    await expect(checked).toHaveCount(50);
    assert.equal(
      await all.evaluate((node) => node.indeterminate),
      true,
      'Newly loaded rows must not be silently selected',
    );
    await all.focus();
    await page.keyboard.press('Space');
    await expect(checked).toHaveCount(52);
    await chooser.getByLabel(names[0], { exact: true }).uncheck();
    await expect(checked).toHaveCount(51);
    assert.equal(await all.evaluate((node) => node.indeterminate), true);
    await all.check();
    await expect(rows.first()).toBeChecked();
    await expect(checked).toHaveCount(52);
    // Changing the selection of a filtered view retains selections hidden by the filter.
    await chooser.getByLabel('Search folders').fill('Chooser 51');
    await expect(rows).toHaveCount(1);
    await all.uncheck();
    await expect(rows.first()).not.toBeChecked();
    await chooser.getByLabel('Search folders').fill('');
    await expect(rows).toHaveCount(50);
    await expect(checked).toHaveCount(50);
    await chooser.getByLabel('Search folders').fill('Chooser 51');
    await expect(rows).toHaveCount(1);
    await expect(rows.first()).not.toBeChecked();
    await all.check();
    await expect(rows.first()).toBeChecked();
    await chooser.getByRole('button', { name: 'Clear ticks', exact: true }).click();
    await expect(checked).toHaveCount(0);
    await expect(page.getByRole('button', { name: 'Check folders', exact: true })).toBeDisabled();
    await chooser.getByLabel('Search folders').fill('');
    await expect(rows).toHaveCount(50);
    await expect(checked).toHaveCount(0);
    for (const [width, height, label] of [
      [1440, 1000, 'desktop'],
      [390, 844, 'mobile'],
    ]) {
      await page.setViewportSize({ width, height });
      await chooser.getByLabel(names[1], { exact: true }).check();
      assert.equal(
        await page.evaluate(() => document.documentElement.scrollWidth > innerWidth),
        false,
        'Inbox chooser overflows',
      );
      await chooser.screenshot({ path: path.join(scratch, `inbox-selector-${label}.png`) });
    }
  } finally {
    await page.setViewportSize({ width: 1440, height: 1000 });
    for (const name of names)
      await rm(path.join(scratch, 'inbox', name), { recursive: true, force: true });
    await page.reload({ waitUntil: 'domcontentloaded' });
  }
  console.log(
    'Inbox selector: paginated bulk selection, mixed state, keyboard, filtered selection retention/clear, desktop/mobile alignment and long names passed.',
  );
}

export async function intakeReviewJourney(page, { scratch, startProviderFixture, restartServer }) {
  const nav = page.getByRole('navigation', { name: 'Places' });
  const inbox = path.join(scratch, 'inbox');
  const packageNames = ['Review disc 1', 'Review disc 2'];
  let cleanupFixture;
  for (const [index, name] of packageNames.entries()) {
    const root = path.join(inbox, name);
    for (const dir of ['@eaDir/disc.bin', '#recycle/old', 'notes'])
      await mkdir(path.join(root, dir), { recursive: true });
    await writeFile(
      path.join(root, 'disc.cue'),
      'FILE "disc.bin" BINARY\n TRACK 01 AUDIO\n INDEX 01 00:00:00\n',
    );
    await writeFile(path.join(root, 'disc.bin'), Buffer.alloc((225 + index) * 2352, 1));
    await writeFile(
      path.join(root, 'disc.toc'),
      'Opaque alternate Redumper view, preserved without interpreting it.',
    );
    await writeFile(path.join(root, '.unknown'), `Original hidden note ${index}`);
    await writeFile(
      path.join(root, 'notes', '@eaDir'),
      'A meaningful file with a directory-like name',
    );
    for (const name of ['.DS_Store', '@eaDir/disc.bin/SYNO@EAStream', '#recycle/old/unused.cue'])
      await writeFile(path.join(root, name), 'housekeeping');
  }
  for (const dir of ['#recycle', '@eaDir']) await mkdir(path.join(inbox, dir), { recursive: true });
  startProviderFixture();
  for (const manual of [false, true]) {
    await nav.getByRole('button', { name: 'Add', exact: true }).click();
    const imports = page.getByRole('region', { name: 'Add', exact: true });
    await imports.getByRole('radio', { name: 'Server folder' }).check();
    const chooser = imports.getByRole('region', { name: 'Folders in the server folder' });
    await chooser.getByLabel(packageNames[0], { exact: true }).waitFor();
    assert.equal(await chooser.getByLabel('#recycle', { exact: true }).count(), 0);
    assert.equal(await chooser.getByLabel('@eaDir', { exact: true }).count(), 0);
    for (const name of packageNames) await chooser.getByLabel(name, { exact: true }).check();
    await imports.getByRole('button', { name: 'Check folders', exact: true }).click();
    await imports.getByRole('button', { name: 'Start import', exact: true }).waitFor();
    for (const [index, name] of packageNames.entries()) {
      const row = imports
        .locator('.check-folder')
        .filter({ has: page.getByText(name, { exact: true }) });
      const anchor = row.getByRole('combobox', { name: `Main file for ${name}` });
      assert.equal(
        await anchor.locator('option').count(),
        3,
        'Both CUE and Redumper anchors must remain selectable',
      );
      await row
        .locator('summary')
        .filter({ hasText: /^Files/ })
        .click();
      await row.getByLabel(/Curators only: .unknown/).check();
      const cue = await anchor
        .locator('option')
        .filter({ hasText: 'disc.cue' })
        .getAttribute('value');
      const replanned = page.waitForResponse(
        (response) =>
          new URL(response.url()).pathname === '/api/v1/ingests/plan' &&
          response.request().method() === 'POST',
      );
      await anchor.selectOption(cue);
      const plan = (await (await replanned).json()).packages[0];
      assert.equal(
        plan.analysis_available,
        true,
        'Choosing the CUE anchor must make the package analysable',
      );
      assert.equal(plan.anchors.find((choice) => choice.selected)?.file_index, Number(cue));
      await expect(anchor).toHaveValue(cue);
      await expect(anchor).toBeEnabled();
      assert.equal(
        await row.getByLabel(/Curators only: .unknown/).isChecked(),
        true,
        'Replanning lost reviewed file privacy',
      );
      assert.equal(await row.getByText(/SYNO@EAStream|unused\.cue|\.DS_Store/).count(), 0);
    }
    // Group the two discs: through the server's suggestion, or by ticking both
    // rows. Either way the group shows as one row.
    if (manual) {
      for (const name of packageNames)
        await imports.getByRole('checkbox', { name: `Tick ${name}`, exact: true }).check();
      await page
        .getByRole('group', { name: 'Ticked folders' })
        .getByRole('button', { name: 'Group as one album', exact: true })
        .click();
    } else
      await imports
        .getByRole('region', { name: 'Suggested albums' })
        .getByRole('button', { name: 'Group', exact: true })
        .click();
    const group = imports.locator('.check-album-group');
    await expect(group).toHaveCount(1);
    if (!(await group.locator('.check-folder-details').count()))
      await group.getByRole('button', { name: /^More for / }).click(),
        await page.getByRole('button', { name: 'Show folders', exact: true }).click();
    if (manual)
      await group
        .getByLabel('Album title (optional)', { exact: true })
        .fill('My explicit review title');
    for (const [index, name] of packageNames.entries()) {
      const row = group
        .locator('.check-folder')
        .filter({ has: page.getByText(name, { exact: true }) });
      await row
        .getByLabel('Copy label', { exact: true })
        .fill(manual ? `Purchased copy ${index + 1}` : 'Purchased copy A');
      assert.equal(
        await row.getByLabel(/Curators only: .unknown/).isChecked(),
        true,
        'Grouping lost reviewed file privacy',
      );
    }
    // Draft choices survive a real page reload before submission. Wait until
    // the browser has stored the grouped draft, so the reload tests restoring it
    // and not a race with the save.
    const expectedCopies = packageNames
      .map((_, index) => (manual ? `Purchased copy ${index + 1}` : 'Purchased copy A'))
      .sort()
      .join('|');
    await expect
      .poll(
        () =>
          page.evaluate(
            ({ expectedCopies, title }) =>
              new Promise((resolve, reject) => {
                const request = indexedDB.open('collector-intake-drafts', 1);
                request.onerror = () => reject(request.error);
                request.onsuccess = () => {
                  const read = request.result
                    .transaction('drafts', 'readonly')
                    .objectStore('drafts')
                    .getAll();
                  read.onerror = () => reject(read.error);
                  read.onsuccess = () =>
                    resolve(
                      read.result.some((draft) => {
                        const grouped = (draft?.packages || [])
                          .map((entry) => entry.destination)
                          .filter((destination) => destination?.destination === 'album_group');
                        return (
                          grouped
                            .map((destination) => destination.copy_key)
                            .sort()
                            .join('|') === expectedCopies &&
                          (title === null ||
                            grouped.some((destination) => destination.title === title))
                        );
                      }),
                    );
                };
              }),
            { expectedCopies, title: manual ? 'My explicit review title' : null },
          ),
        { timeout: 15000 },
      )
      .toBe(true);
    await page.reload({ waitUntil: 'domcontentloaded' });
    await imports.getByRole('button', { name: 'Start import', exact: true }).waitFor();
    await expect(group).toHaveCount(1);
    if (manual) {
      await group.getByRole('button', { name: /^More for / }).click();
      await page.getByRole('button', { name: 'Show folders', exact: true }).click();
      await expect(group.getByLabel('Album title (optional)', { exact: true })).toHaveValue(
        'My explicit review title',
      );
    }
    await page.screenshot({
      path: path.join(scratch, `review-${manual ? 'manual' : 'automatic'}-desktop.png`),
      fullPage: true,
    });
    await page.setViewportSize({ width: 390, height: 844 });
    assert.equal(
      await page.evaluate(() => document.documentElement.scrollWidth > innerWidth),
      false,
      'Import review overflows on mobile',
    );
    await page.screenshot({
      path: path.join(scratch, `review-${manual ? 'manual' : 'automatic'}-mobile.png`),
      fullPage: true,
    });
    await imports.getByRole('button', { name: 'Start import', exact: true }).focus();
    await page.keyboard.press('Enter');
    await page.setViewportSize({ width: 1440, height: 1000 });
    // An inbox import stays on Add, on this batch's page, which turns into
    // the finished summary with a link to each group in Review.
    await expect.poll(() => new URL(page.url()).searchParams.get('item')).toBeTruthy();
    const intakeId = new URL(page.url()).searchParams.get('item');
    assert.equal(new URL(page.url()).pathname, '/imports');
    await expect
      .poll(
        () =>
          page.evaluate(
            async (id) => (await readCatalog(`/api/v1/intakes/${id}`, { busyAsNull: true }))?.state,
            intakeId,
          ),
        { timeout: 60000 },
      )
      .toBe('completed');
    const finished = imports.getByRole('region', { name: 'Import finished' });
    await finished.waitFor({ timeout: 60000 });
    await expect(
      finished.getByRole('region', { name: 'Remove server folder files' }),
    ).toBeVisible();
    const members = await page.evaluate(
      async (id) => (await readCatalog(`/api/v1/intakes/${id}/members?limit=32`)).items,
      intakeId,
    );
    assert.equal(members.length, 2);
    assert.equal(new Set(members.map((m) => m.import.target_item_id)).size, 1);
    const itemId = members[0].import.target_item_id;
    cleanupFixture = {
      collectionId: members[0].import.collection_id,
      importId: members[0].import.import_id,
      itemId,
      source: path.join(inbox, packageNames[0]),
    };
    const album = await page.evaluate(
      async (id) => await readCatalog(`/api/v1/items/${id}`),
      itemId,
    );
    assert.equal(album.title, manual ? 'My explicit review title' : 'Bulk resolved album');
    assert.ok(album.primary_artwork, 'Automatic artwork did not reach the grouped album');
    assert.equal(album.specimens.length, manual ? 2 : 1);
    assert.equal(album.captures.length, 2);
    for (const [index, member] of members.entries()) {
      assert.equal(member.plan.files.length, 5);
      const files = member.plan.files;
      assert.equal(files.find((f) => f.name === '.unknown').visibility, 'curators');
      const capture = album.captures.find((c) => c.id === member.import.capture_id);
      const representation = capture.representations.find((r) => r.role === 'preservation_master');
      for (const file of representation.files) {
        const original = await readFile(path.join(inbox, packageNames[index], file.name));
        const downloaded = await page.evaluate(
          async ({ item, representation, index }) => {
            const r = await fetch(
              `/api/v1/items/${item}/representations/${representation}/${index}`,
            );
            return { status: r.status, bytes: Array.from(new Uint8Array(await r.arrayBuffer())) };
          },
          { item: itemId, representation: representation.id, index: file.index },
        );
        assert.equal(downloaded.status, 200);
        assert.deepEqual(Buffer.from(downloaded.bytes), original);
      }
    }
    if (!manual) {
      // Look at the real screens for this import: Review's fix panel for its
      // entry (the entry page's own Identity parts and import history), the
      // entry page it leads to, then Review's Done recently.
      const reviewBase = new URL(
        `/review?collection=${members[0].import.collection_id}`,
        page.url(),
      );
      await page.goto(`${reviewBase}&item=${itemId}`);
      const panel = page.getByRole('region', { name: 'Review selected entry', exact: true });
      await panel.getByRole('region', { name: 'Name, match and cover', exact: true }).waitFor();
      await panel.getByRole('heading', { name: 'Import history', exact: true }).waitFor();
      await page.screenshot({
        path: path.resolve(import.meta.dirname, '../test-results/review-panel-desktop.png'),
        fullPage: true,
      });
      await page.setViewportSize({ width: 390, height: 844 });
      assert.equal(
        await page.evaluate(() => document.documentElement.scrollWidth > innerWidth),
        false,
        'Review panel overflows on mobile',
      );
      await page.screenshot({
        path: path.resolve(import.meta.dirname, '../test-results/review-panel-mobile.png'),
        fullPage: true,
      });
      // The panel's way to the entry page leaves Review for that page, and
      // ‹ Review comes back to the panel.
      await panel.getByRole('button', { name: 'Open the entry page', exact: true }).click();
      await expect
        .poll(() => new URL(page.url()).pathname.startsWith(`/entry/${itemId}`))
        .toBe(true);
      assert.equal(new URL(page.url()).searchParams.get('from'), 'review');
      await page
        .getByRole('region', { name: 'Name, match and cover', exact: true })
        .or(page.getByRole('heading', { level: 1 }))
        .first()
        .waitFor();
      assert.equal(
        await page.evaluate(() => document.documentElement.scrollWidth > innerWidth),
        false,
        'The entry page overflows on mobile',
      );
      await page.screenshot({
        path: path.resolve(import.meta.dirname, '../test-results/review-entry-mobile.png'),
        fullPage: true,
      });
      await page.setViewportSize({ width: 1440, height: 1000 });
      await page
        .getByRole('navigation', { name: 'Entry navigation' })
        .getByRole('button', { name: '‹ Review', exact: true })
        .click();
      await panel.getByRole('heading', { level: 2 }).waitFor();
      // Done recently, for this batch, lists exactly the entries the batch's
      // summary on Add counts as added (an album that needs you is not one).
      await page.goto(`${reviewBase}&tab=added&intake=${intakeId}`);
      const addedList = page.getByRole('region', { name: 'Done recently', exact: true });
      await addedList
        .getByText(/entries shown|Nothing has been added yet/)
        .first()
        .waitFor();
      const batch = await page.evaluate(
        async (id) => await readCatalog(`/api/v1/intakes/${id}/review-summary`),
        intakeId,
      );
      await expect(addedList.locator('.review-row')).toHaveCount(batch.added_count);
      await page.screenshot({
        path: path.resolve(import.meta.dirname, '../test-results/review-added-desktop.png'),
        fullPage: true,
      });
    }
    await restartServer();
    await page.goto(
      new URL(`/imports?collection=${members[0].import.collection_id}&item=${intakeId}`, page.url())
        .href,
      { waitUntil: 'domcontentloaded' },
    );
    await expect(imports.getByRole('button', { name: 'Open in Review', exact: true })).toHaveCount(
      2,
    );
    assert.equal(
      (await page.evaluate(async (id) => await readCatalog(`/api/v1/intakes/${id}`), intakeId))
        .package_count,
      2,
    );
    const recovered = await page.evaluate(
      async (id) => await readCatalog(`/api/v1/items/${id}`),
      itemId,
    );
    assert.equal(recovered.title, album.title);
    assert.equal(recovered.specimens.length, album.specimens.length);
    assert.equal(recovered.captures.length, 2);
    await imports.getByRole('button', { name: 'Back to Add', exact: true }).click();
  }
  console.log(
    'HL-07A passed: real inbox anchor selection, retained privacy/drafts, automatic/manual titles and artwork, one-copy/separate-copy grouping, housekeeping exclusion and restart.',
  );
  return cleanupFixture;
}
