import type { ScrollTarget } from './browse-scroll-restore';
import { useEffect, useRef, useState, uploadsRunning } from '../shared/runtime';
import {
  browseUrl,
  readLocation,
  placeOf,
  pageFields,
  type BrowseLocation,
  type Place,
} from './browse-location';
export { browseUrl, readLocation, placeOf, type BrowseLocation, type Place };
import { historyIndex, pushHistory } from './work-navigation';

// The path the current address should have: no trailing slash, and an entry
// address with nothing after its tab. Only the path changes; the query is
// kept as written, since some pages read fields this file does not know.
// Other paths only lose a trailing slash.
export function canonicalPath(route: BrowseLocation): string {
  // Segments are kept as written (not decoded and encoded again), so a
  // malformed address stays the one the person typed.
  const raw = location.pathname.split('/').filter(Boolean);
  if (raw[0] === 'entry' && route.page !== 'entry') return '/';
  if (route.page === 'entry')
    return '/' + raw.slice(0, route.tab && route.tab !== 'overview' ? 3 : 2).join('/');
  return '/' + raw.join('/');
}

// A form with typed but unsaved text marks itself data-unsaved="true", and
// an upload that belongs to the page (and would stop if the page closed)
// data-uploading="true". Moving to another page asks first, so a draft is
// never dropped silently. Uploads started on Add are different: they keep
// running while the person moves around (the upload bar shows them), so only
// leaving the site or signing out asks about them.
const pending = '#workspace [data-unsaved="true"], #workspace [data-uploading="true"]';
// An upload that would stop is named as such, with how to resume it, and
// asked about once.
const uploadingHere = '#workspace [data-uploading="true"]',
  unsavedHere = '#workspace [data-unsaved="true"]';
export function unsavedWorkConfirmed(): boolean {
  if (!document.querySelector(pending)) return true;
  if (document.querySelector(uploadingHere))
    return window.confirm(
      `Pause this upload and leave? To resume, select the same files again.${document.querySelector(unsavedHere) ? ' Your unsaved changes here will be lost too.' : ''}`,
    );
  return window.confirm('Leave this page? Your unsaved changes here will be lost.');
}
// Before signing out: page drafts and every running upload.
export function signOutConfirmed(): boolean {
  if (uploadsRunning())
    return window.confirm(
      'Sign out and stop your uploads? Files not yet sent will need to be chosen again.',
    );
  return unsavedWorkConfirmed();
}
// Whether closing or reloading the tab would lose something.
export function workWouldBeLost(): boolean {
  return uploadsRunning() || !!document.querySelector(pending);
}

export function useBrowseNavigation() {
  const [route, setRoute] = useState(readLocation);
  const [revision, setRevision] = useState(0);
  const workspaces = useRef(
    new Map<BrowseLocation['page'], { route: BrowseLocation; state: Record<string, unknown> }>(),
  );
  const restore = useRef<ScrollTarget | null>(null);
  const shown = useRef({ index: historyIndex(), route });
  useEffect(() => {
    shown.current = { index: historyIndex(), route };
  });
  useEffect(() => {
    const previous = history.scrollRestoration;
    history.scrollRestoration = 'manual';
    if (!Number.isSafeInteger(history.state?.index))
      history.replaceState({ ...history.state, index: 0 }, '', location.href);
    const path = canonicalPath(route);
    if (path !== location.pathname)
      history.replaceState(history.state, '', path + location.search + location.hash);
    let undoing = false;
    const pop = () => {
      if (undoing) {
        undoing = false;
        return;
      }
      // Back and Forward cannot be cancelled; when the person keeps their
      // draft, step back to the page they were on, whichever way they went.
      const next = readLocation();
      const current = shown.current;
      const was = current.route;
      if (
        (next.page !== was.page ||
          next.item !== was.item ||
          next.collection !== was.collection ||
          (next.page === 'entry' && next.tab !== was.tab) ||
          (next.page === 'settings' && next.section !== was.section)) &&
        !unsavedWorkConfirmed()
      ) {
        const distance = current.index - historyIndex();
        if (distance) {
          undoing = true;
          history.go(distance);
        }
        return;
      }
      restore.current = {
        scroll: history.state?.scroll || 0,
        focus: history.state?.focus,
        restoring: true,
      };
      setRoute(next);
      setRevision((v) => v + 1);
    };
    const save = () =>
      history.replaceState({ ...history.state, scroll: window.scrollY }, '', location.href);
    const unload = (event: BeforeUnloadEvent) => {
      if (workWouldBeLost()) {
        event.preventDefault();
        event.returnValue = '';
      }
    };
    window.addEventListener('popstate', pop);
    window.addEventListener('pagehide', save);
    window.addEventListener('beforeunload', unload);
    // History state survives a reload without storing any collection contents.
    restore.current = {
      scroll: history.state?.scroll || 0,
      focus: history.state?.focus,
      restoring: true,
    };
    return () => {
      history.scrollRestoration = previous;
      window.removeEventListener('popstate', pop);
      window.removeEventListener('pagehide', save);
      window.removeEventListener('beforeunload', unload);
    };
  }, []);
  // Moves to `change` over the current location. `replace` corrects the
  // address in place instead of adding a history entry. Returns false when
  // the person chose to keep a draft.
  function navigate(change: Partial<BrowseLocation>, replace = false) {
    const switching = !!change.page && change.page !== route.page;
    const leaving =
      switching ||
      (change.item !== undefined && change.item !== route.item) ||
      (change.tab !== undefined && change.tab !== route.tab && route.page === 'entry') ||
      (change.section !== undefined && change.section !== route.section) ||
      (change.collection !== undefined && change.collection !== route.collection);
    if (leaving && !unsavedWorkConfirmed()) return false;
    const remembered = switching ? workspaces.current.get(change.page!) : undefined;
    const saved =
      remembered?.route.collection === (change.collection ?? route.collection)
        ? remembered
        : undefined;
    const collectionChanged =
      change.collection !== undefined && change.collection !== route.collection;
    const base = switching ? { ...route, ...pageFields } : route;
    const next = {
      ...base,
      ...(saved ? { ...saved.route, collection: route.collection } : {}),
      ...(collectionChanged && change.person === undefined ? { person: '' } : {}),
      ...change,
    };
    if (browseUrl(next) === location.pathname + location.search) return true;
    const sameScope =
      !switching && browseUrl({ ...next, item: '' }) === browseUrl({ ...route, item: '' });
    history.replaceState(
      { ...history.state, scroll: window.scrollY, focus: change.item || history.state?.focus },
      '',
      location.href,
    );
    if (switching) workspaces.current.set(route.page, { route, state: history.state });
    const depth =
      next.item && sameScope
        ? !route.item
          ? 1
          : history.state?.depth
            ? history.state.depth + (replace ? 0 : 1)
            : 0
        : 0;
    const returning = sameScope && route.item && !next.item;
    // `previous` names the page the entry before this one shows, so "‹ Library"
    // can go back to it (keeping its search and scroll) instead of stacking a
    // new copy. A replaced entry keeps what it had.
    const previousPage = replace
      ? history.state?.previousPage
      : {
          page: route.page,
          from: route.from,
          collection: route.collection,
          section: route.section,
        };
    // `origin` is the history entry this page was opened from, kept while
    // the person moves around inside the page, so leavePage can go back
    // there however many steps that is.
    const origin =
      switching && !replace
        ? { index: historyIndex(), page: route.page, from: route.from }
        : history.state?.origin;
    const state = {
      pages: sameScope ? history.state?.pages || 1 : saved?.state.pages || 1,
      scroll: returning ? history.state?.return_scroll || 0 : saved?.state.scroll || 0,
      focus: returning ? route.item : saved?.state.focus,
      return_scroll:
        next.item && sameScope
          ? route.item
            ? history.state?.return_scroll
            : window.scrollY
          : undefined,
      depth,
      previousPage,
      origin,
      // A tab or section change on the same entry keeps where "‹ Library" goes.
      ...(replace && !switching && next.item === route.item && history.state?.returnInstead
        ? { returnInstead: history.state.returnInstead }
        : {}),
    };
    if (replace) history.replaceState({ ...state, index: historyIndex() }, '', browseUrl(next));
    else pushHistory(state, browseUrl(next));
    restore.current = {
      scroll: Number(state.scroll),
      focus: state.focus as string | undefined,
      restoring: false,
    };
    setRoute(next);
    setRevision((v) => v + 1);
    return true;
  }
  // Goes to `page`: back, when the previous history entry is that page in the
  // same collection, otherwise as a new entry.
  function returnTo(page: BrowseLocation['page']) {
    // A change made on this page (see returnInstead) means the page before
    // it would no longer show what the person is looking at.
    const instead = history.state?.returnInstead as
      | { page?: string; change?: Partial<BrowseLocation> }
      | undefined;
    if (instead?.page === page) {
      navigate({ ...instead.change, page });
      return;
    }
    const previous = history.state?.previousPage as
      | { page?: string; collection?: string }
      | undefined;
    // An entry page switches to its own collection, so a page opened from all
    // collections is still the one to go back to.
    if (
      previous?.page === page &&
      (previous.collection === route.collection || !previous.collection) &&
      historyIndex() > 0
    )
      history.back();
    else navigate({ page });
  }
  // The page the current one was opened from (see `origin` in navigate), or
  // nothing when it was opened from an address or a link.
  function originPage(): Pick<BrowseLocation, 'page' | 'from'> | undefined {
    const origin = history.state?.origin as
      | { index?: number; page?: BrowseLocation['page']; from?: string }
      | undefined;
    return origin?.page && Number.isSafeInteger(origin.index) && origin.index! < historyIndex()
      ? { page: origin.page, from: origin.from ?? '' }
      : undefined;
  }
  // Goes back to the page this one was opened from, as the browser's Back
  // would, or to `fallback` when there is none.
  function leavePage(fallback: Partial<BrowseLocation>) {
    const origin = history.state?.origin as { index?: number } | undefined;
    if (originPage()) history.go(origin!.index! - historyIndex());
    else navigate(fallback);
  }
  // Opens a Settings section. Leaving the list for a section adds a history
  // entry, so phone Back returns to the list; moving between sections
  // replaces it, so Back then leaves Settings instead of stepping through
  // every section visited.
  function openSection(section: string) {
    if (!section) {
      const previous = history.state?.previousPage as
        | { page?: string; section?: string; collection?: string }
        | undefined;
      if (
        previous?.page === 'settings' &&
        !previous.section &&
        previous.collection === route.collection &&
        historyIndex() > 0
      )
        history.back();
      else navigate({ section }, true);
      return;
    }
    navigate({ section }, !!route.section);
  }
  // Leaves a screen a page shows in place of its own list (Review's grouping
  // or bulk lookup) for that list. It goes back when the entry before this
  // one is that list, so the list's scroll and focused row come back as with
  // the browser's Back; otherwise `change` is a new entry.
  function leaveScreen(change: Partial<BrowseLocation>) {
    const previous = history.state?.previousPage as
      | { page?: string; collection?: string }
      | undefined;
    if (
      previous?.page === route.page &&
      previous.collection === route.collection &&
      historyIndex() > 0
    )
      history.back();
    else navigate(change);
  }
  // Names the row to focus when Back returns to the current entry.
  function rememberFocus(item: string) {
    history.replaceState({ ...history.state, focus: item }, '', location.href);
  }
  // Makes returnTo(page) go to a new place with `change` instead of back to the
  // page before this one, for when something done here (such as restoring a
  // removed entry) means that page would no longer show it. Kept with this
  // history entry, so it holds after Back and Forward too.
  function returnInstead(page: BrowseLocation['page'], change: Partial<BrowseLocation>) {
    history.replaceState({ ...history.state, returnInstead: { page, change } }, '', location.href);
  }
  // A plain click on a link to one of the app's own pages moves there like
  // any other control does (asking first about unsaved work), instead of
  // the browser loading the whole app again. Clicks with a modifier key,
  // links that open elsewhere or download, file addresses (/api/) and links
  // within the page are left to the browser.
  function followLink(event: {
    target: EventTarget | null;
    button: number;
    metaKey: boolean;
    ctrlKey: boolean;
    shiftKey: boolean;
    altKey: boolean;
    defaultPrevented: boolean;
    preventDefault: () => void;
  }) {
    if (
      event.defaultPrevented ||
      event.button !== 0 ||
      event.metaKey ||
      event.ctrlKey ||
      event.shiftKey ||
      event.altKey
    )
      return;
    const link = event.target instanceof Element ? event.target.closest('a[href]') : null;
    if (
      !(link instanceof HTMLAnchorElement) ||
      link.hasAttribute('download') ||
      (link.target && link.target !== '_self') ||
      link.getAttribute('href')!.startsWith('#')
    )
      return;
    const url = new URL(link.href);
    if (
      url.origin !== location.origin ||
      url.pathname.startsWith('/api/') ||
      url.pathname === '/pair'
    )
      return;
    event.preventDefault();
    if (!navigate(readLocation(url))) return;
    // Activity's work page (`work`) is kept in the address beside the route.
    const work = url.searchParams.get('work');
    if (work) {
      const next = new URL(location.href);
      next.searchParams.set('work', work);
      history.replaceState(history.state, '', next);
    }
  }
  function setPages(pages: number) {
    history.replaceState({ ...history.state, pages }, '', location.href);
    setRevision((v) => v + 1);
  }
  return {
    route,
    revision,
    navigate,
    followLink,
    returnTo,
    originPage,
    leavePage,
    returnInstead,
    leaveScreen,
    rememberFocus,
    openSection,
    setPages,
    restore,
    reset: () => workspaces.current.clear(),
    pages:
      Number.isSafeInteger(history.state?.pages) && history.state.pages > 0
        ? history.state.pages
        : 1,
  };
}
