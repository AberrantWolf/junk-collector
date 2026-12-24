// Each history entry the app makes carries its position, so a Back or
// Forward the person takes back can be undone by the same distance. Kept
// here, free of imports, because lazily loaded work history uses it too.
export function historyIndex() {
  return Number.isSafeInteger(history.state?.index) ? (history.state.index as number) : 0;
}
export function pushHistory(state: Record<string, unknown>, url: string | URL) {
  history.pushState({ ...state, index: historyIndex() + 1 }, '', url);
}

export function pushWorkLocation(work: string) {
  const url = new URL(location.href);
  url.searchParams.set('work', work);
  if (url.href === location.href) return;
  // Browse depth measures every entry since the results, including nested work.
  // A direct link has no recorded return target and must keep its replace fallback.
  const depth = history.state?.depth || 0;
  pushHistory({ ...history.state, workParent: location.href, depth: depth ? depth + 1 : 0 }, url);
}
// Addresses that older versions made, moved to where those screens live now,
// before the app reads the address: work history (once a dialog over any
// page, `?work=`) is on Activity; the purchase inbox is Add's Email
// receipts source; the retired music-preparation page falls back to its entry
// or the Library.
export function moveOldLinks() {
  const url = new URL(location.href);
  const collection = url.searchParams.get('collection');
  let next: URL | undefined;
  const work = url.searchParams.get('work');
  const barePath = url.pathname.replace(/\/+$/, '') || '/';
  if (work && barePath !== '/activity') {
    next = new URL('/activity', url);
    next.searchParams.set('work', work);
  } else if (barePath === '/purchase-inbox') {
    next = new URL('/imports?tab=receipts', url);
  } else if (barePath === '/library-care/music-preparation') {
    const item = url.searchParams.get('item');
    next = new URL(item ? `/entry/${encodeURIComponent(item)}` : '/', url);
  }
  if (!next) return;
  if (collection) next.searchParams.set('collection', collection);
  history.replaceState(history.state, '', next);
}
