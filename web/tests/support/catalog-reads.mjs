// Reads server data the way the app does. The server may refuse a read for a
// moment with 503 catalog_busy while all its read connections are in use, so
// a read tries again for up to 5 s ({busyMs} changes how long). Any other
// failure stops the journey with the server's answer, and an entry read must
// carry the entry's revision.
//
// Inside expect.poll, pass {busyAsNull:true}: a busy server then answers null
// at once, so the poll keeps waiting on its own timeout (expect.poll stops at
// the first thrown error instead of trying again).
//
// The browser tests install this in every page (support/browser.mjs), so code
// run in a page calls `readCatalog('/api/v1/...')` or `readEntry(id)`. Node
// code calls the exported `readCatalog(page,url)` or `readEntry(page,id)`.
function installCatalogReads() {
  const entryPath = /^\/api\/v1\/items\/[^/?]+$/;
  globalThis.readCatalog = async (url, { busyAsNull = false, busyMs = 5000 } = {}) => {
    const until = busyAsNull ? 0 : Date.now() + busyMs;
    for (;;) {
      const response = await fetch(url);
      if (response.ok) {
        const body = await response.json();
        if (
          entryPath.test(new URL(url, location.href).pathname) &&
          typeof body?.revision !== 'number'
        )
          throw Error(`${url}: entry answer has no revision`);
        return body;
      }
      const text = await response.text();
      let error;
      try {
        error = JSON.parse(text).error;
      } catch {}
      if (response.status === 503 && error?.code === 'catalog_busy') {
        if (busyAsNull) return null;
        if (Date.now() < until) {
          await new Promise((resolve) => setTimeout(resolve, 100));
          continue;
        }
      }
      throw Error(`${url}: ${response.status} ${text}`);
    }
  };
  globalThis.readEntry = (id, options) => globalThis.readCatalog('/api/v1/items/' + id, options);
}
export const catalogReadsScript = `(${installCatalogReads})()`;
export const readCatalog = (page, url, options) =>
  page.evaluate(([url, options]) => readCatalog(url, options), [url, options]);
export const readEntry = (page, id, options) =>
  page.evaluate(([id, options]) => readEntry(id, options), [id, options]);
