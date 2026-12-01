// Opens the details of folder rows on the Add page's check step. Ready folders
// are one line each; their files, copy label and existing-entry choice sit behind the
// row's menu. `scope` is one row, or anything that contains rows.
export async function showFolderDetails(scope) {
  const single = await scope.evaluate((element) => element.matches('.check-folder'));
  // The check step may still be on its way after Check folders.
  if (!single) await scope.locator('.check-folder').first().waitFor();
  const rows = single ? [scope] : await scope.locator('.check-folder').all();
  for (const row of rows) {
    if (await row.evaluate((element) => element.classList.contains('open'))) continue;
    await row.getByRole('button', { name: /^More for / }).click();
    await row.getByRole('button', { name: 'Show details', exact: true }).click();
  }
}

// Shows "Files and album playback" for every folder in `scope`. A folder that
// waits on a playback choice already has it open; clicking would close it.
export async function showAlbumFiles(scope) {
  await showFolderDetails(scope);
  for (const tree of await scope
    .locator('details')
    .filter({ has: scope.page().locator('summary', { hasText: 'Files and album playback' }) })
    .all()) {
    if (!(await tree.evaluate((element) => element.open)))
      await tree.locator(':scope > summary').click();
  }
}
