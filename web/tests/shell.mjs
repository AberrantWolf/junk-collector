// Steps through the app shell that many journeys share: the five places,
// Settings sections, Activity, an entry's page and its tabs, and creating a
// collection.
import { expect } from './support/browser.mjs';

// Goes to one of the five sidebar places, opening the phone menu if needed.
export async function goToPlace(page, name) {
  await page.locator('.sidebar').waitFor();
  const menu = page.locator('.menu-toggle');
  if ((await menu.isVisible()) && (await menu.getAttribute('aria-expanded')) !== 'true')
    await menu.click();
  await page
    .getByRole('navigation', { name: 'Places' })
    .getByRole('button', { name, exact: true })
    .click();
}
// Opens a Settings section by its label and returns its content region.
export async function settingsSection(page, label) {
  await goToPlace(page, 'Settings');
  await page
    .getByRole('navigation', { name: 'Settings sections' })
    .getByRole('button', { name: label, exact: true })
    .click();
  // The section's page and a form inside it can share the name; the page holds both.
  const region = page.getByRole('region', { name: label, exact: true }).first();
  await region.waitFor();
  return region;
}
export async function openActivity(page) {
  const section = await settingsSection(page, 'Activity');
  await section.getByRole('button', { name: 'Open Activity', exact: true }).click();
  const activity = page.getByRole('region', { name: 'Activity', exact: true });
  await activity.waitFor();
  return activity;
}
// Creates a collection from Settings → Collections; the app then opens it.
export async function createCollection(page, name, type) {
  const section = await settingsSection(page, 'Collections');
  await section.getByLabel('Collection name').fill(name);
  await section.getByLabel('Collection type').selectOption(type);
  await section.getByRole('button', { name: 'Create collection', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Library', exact: true })).toBeVisible();
  await expect(page.locator('.collection-scope summary')).toContainText(name);
}
// Opens an entry's page: by address, or the one already open, or from the
// Library: the expanded row's Open, else the row Back returned focus to.
export async function openEntry(page, id, tab) {
  if (id) {
    await page.goto(new URL(`/entry/${id}${tab ? '/' + tab : ''}`, page.url()).href);
  } else {
    const entry = page.locator('.entry-page'),
      open = page.locator('.collection-entry.expanded').getByRole('button', { name: /^Open / }),
      focused = page.locator('button[data-item-id]:focus');
    await entry.or(open).or(focused).first().waitFor({ state: 'attached' });
    if (!(await entry.count())) await ((await open.count()) ? open : focused).click();
  }
  await page.locator('.entry-page h1#entry-title').waitFor({ state: 'attached' });
  if (tab && !id) await entryTab(page, tab);
  return page.locator('.entry-page');
}
export async function entryTab(page, label) {
  const name = label[0].toUpperCase() + label.slice(1);
  await page.locator('nav.entry-tabs').getByRole('button', { name, exact: true }).click();
  const region = page.getByRole('region', { name, exact: true });
  await region.waitFor();
  return region;
}
// Opens the expert checks, closed by default at the bottom of the Files tab.
export async function openExpert(page) {
  await entryTab(page, 'files');
  const details = page.locator('details.entry-expert');
  await details.waitFor();
  if (!(await details.evaluate((element) => element.open)))
    await details.locator(':scope > summary').click();
  return details;
}
