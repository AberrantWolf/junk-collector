// Screenshots of the shell's changed screens for review, against a running
// throwaway server. Usage: node shots-shell.mjs <origin> <out dir> <user> <password file> [viewer user] [viewer password]
import { chromium } from './browser.mjs';
import { readFile, mkdir } from 'node:fs/promises';
const [origin, out, user, passwordFile, viewer, viewerPassword] = process.argv.slice(2);
const password = (await readFile(passwordFile, 'utf8')).trim();
await mkdir(out, { recursive: true });
const browser = await chromium.launch({ headless: true });
async function signedIn(name, secret, width) {
  const page = await browser.newPage({ viewport: { width, height: width < 500 ? 812 : 900 } });
  page.setDefaultTimeout(20000);
  await page.goto(origin);
  await page.getByLabel('Username', { exact: true }).fill(name);
  await page.getByLabel('Password', { exact: true }).fill(secret);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await page
    .locator('nav[aria-label="Places"]')
    .waitFor({ state: 'attached' })
    .catch(async (error) => {
      console.error((await page.locator('body').innerText()).slice(0, 500));
      throw error;
    });
  return page;
}
const shot = (page, name) => page.screenshot({ path: `${out}/${name}.png`, fullPage: false });
for (const width of [1440, 375]) {
  const page = await signedIn(user, password, width);
  await page
    .getByText(/entr(y|ies)$/)
    .first()
    .waitFor()
    .catch(() => {});
  await page.waitForTimeout(800);
  await shot(page, `library-top-bar-${width}`);
  // Upload bar: one sending, then one stopped. The registry is app.js's own.
  await page.evaluate(async () => {
    const app = await import('/app.js');
    app.startUpload('shot:1', '5 files', '00000000-0000-0000-0000-000000000000');
    app.updateUpload('shot:1', 2_500_000, 9_000_000);
  });
  await page.waitForTimeout(200);
  await shot(page, `upload-bar-sending-${width}`);
  await page.evaluate(async () => {
    const app = await import('/app.js');
    app.failUpload('shot:1', 'The connection to the server was lost.');
  });
  await page.waitForTimeout(200);
  await shot(page, `upload-bar-stopped-${width}`);
  await page.evaluate(async () => {
    const app = await import('/app.js');
    app.dismissUpload('shot:1');
  });
  // "Which collection?" for a collection section named without a collection.
  await page.goto(origin + '/settings/email');
  await page.getByText('Which collection?').waitFor();
  await page.waitForTimeout(500);
  await shot(page, `settings-which-collection-${width}`);
  await page.goto(origin + '/settings/people');
  await page.getByText('Which collection?').waitFor();
  await page.waitForTimeout(500);
  await shot(page, `settings-which-collection-people-owner-only-${width}`);
  // An entry address without an id opens the Library; a malformed one says so without Retry.
  await page.goto(origin + '/entry/%E0%A4%A');
  await page.getByRole('alert').first().waitFor();
  await shot(page, `entry-malformed-address-${width}`);
  await page.close();
  if (viewer) {
    const view = await signedIn(viewer, viewerPassword, width);
    await view.goto(origin + '/settings/email');
    await view.waitForTimeout(1500);
    await shot(view, `viewer-settings-email-${width}`);
    await view.close();
  }
}
await browser.close();
console.log('saved');
