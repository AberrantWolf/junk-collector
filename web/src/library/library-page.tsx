import React, {
  useEffect,
  useRef,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
  retainUnchanged,
  collectionTypeOf,
  knownCollectionTypes,
} from '../shared/runtime';
import type { components } from '../generated/api';
import { useBrowseScrollRestore, type ScrollTarget } from '../shell/browse-scroll-restore';
import MoreButton from '../shared/more-button';
import { LibraryRowView, resetRowTrackCache } from './library-rows';
import LibraryFilters from './library-filters';
import LibraryCredits from './library-credits';
import LibrarySelection, { LibraryGrouping, useLibrarySelection } from './library-selection';
import type { BrowseLocation } from '../shell/browse-navigation';
import type { EntryTab } from '../entry/entry-tab';

// The Library page: search, sort and filter, Add, and the list of entries.
// Owned by chunk L4; rows are L1's (library-rows.tsx), filters L2's
// (library-filters.tsx), selection L3's (library-selection.tsx). The router
// (app.tsx) passes the address and what each action does.
//
// There is no side pane: a row expands in place, and the address's `item`
// names the expanded row, so coming back from an entry's page shows it
// still open. Expanding replaces the address instead of adding to history,
// and keeps the scroll where it is.
//
// Curators can tick rows to act on several at once; while the address names
// ticked entries to combine (`group`), the grouping screen replaces the list.

type Collection = components['schemas']['PresentedCollection'];
type CollectionType = components['schemas']['ModuleDescriptor'];
type LibraryRow = components['schemas']['LibraryEntry'];
type Page = components['schemas']['LibraryPage'];

// The pages read so far for the current scope, kept across visits so coming
// back to the Library shows the same rows and scroll position at once.
type PageCache = {
  scope: string;
  refresh: number;
  items: LibraryRow[];
  cursor: string | null;
  pages: number;
  summaryState: Page['summary_state'];
  catalogRevision: string;
  membershipRevision: string;
  poll: number;
};
let pageCache: PageCache | undefined;
// Signing out forgets the cached rows.
export function resetLibraryCache() {
  pageCache = undefined;
  resetRowTrackCache();
}

// Sorts and filters every type has.
const commonSorts = ['title', 'recently_added'];
const commonFilters = ['all', 'wishlist', 'files_attached', 'removed'];

export type Props = {
  route: BrowseLocation;
  userId: string;
  pages: number;
  onPages: (pages: number) => void;
  restore: React.MutableRefObject<ScrollTarget | null>;
  navigationRevision: number;
  curation: boolean;
  canCurate: boolean;
  canAdminister: boolean;
  canAddAnywhere: boolean;
  collectionTypes: CollectionType[];
  collection?: Collection;
  noCollections: boolean;
  refresh: number;
  onNavigate: (change: Partial<BrowseLocation>, replace?: boolean) => void;
  onOpenEntry: (item: string, tab: EntryTab, collection: string) => void;
  // Adds one track of a row's entry to a list (curators).
  onAddTrackToList: (
    entry: { id: string; collection_id: string; title: string; module: string },
    source: string,
    track: number,
  ) => void;
  onCreateCollection: () => void;
  onAdd: () => void;
  onRefresh: () => void;
  onFailure: (error: unknown) => void;
  onSessionExpired: () => void;
  // The count beside the page heading, which the router draws.
  onCount: (count: string) => void;
};

export default function LibraryPage(props: Props) {
  const {
    route,
    userId,
    pages,
    curation,
    canCurate,
    canAdminister,
    collectionTypes,
    collection: selectedCollection,
    refresh,
    onNavigate,
  } = props;
  const { collection, search, sort, filter } = route;
  const [items, setItems] = useState<LibraryRow[]>(() =>
    pageCache?.scope === scopeOf() ? pageCache.items : [],
  );
  const [cursor, setCursor] = useState<string | null>(() =>
    pageCache?.scope === scopeOf() ? pageCache.cursor : null,
  );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [listFailed, setListFailed] = useState(false);
  const [localRefresh, setLocalRefresh] = useState(0);
  const [libraryTotal, setLibraryTotal] = useState<number | null>(null);
  const [libraryLoaded, setLibraryLoaded] = useState(0);
  const [importPoll, setImportPoll] = useState(0);
  const [summaryState, setSummaryState] = useState<Page['summary_state']>('ready');
  const listScope = useRef(pageCache?.scope === scopeOf() ? scopeOf() : '');
  const generation = useRef(0);
  function scopeOf() {
    return JSON.stringify([userId, route.collection, route.search, route.sort, route.filter]);
  }
  const libraryType = selectedCollection ? collectionTypeOf(selectedCollection) : undefined;
  const shownTypes = libraryType ? [libraryType] : knownCollectionTypes();
  const uniqueChoices = <T extends { id: string }>(values: T[]) =>
    values.filter((value, index) => values.findIndex((other) => other.id === value.id) === index);
  const sortChoices = uniqueChoices(shownTypes.flatMap((type) => type.sorts));
  const filterChoices = uniqueChoices(shownTypes.flatMap((type) => type.filters));
  const chosenFilter = filterChoices.find((choice) => choice.id === filter);
  // A sort or filter this collection's type does not offer (from an old link
  // or another collection) is corrected to the default. So is Removed
  // entries for someone the server says can't curate this collection (it
  // would refuse the list, and Retry the same way).
  const removedRefused =
    filter === 'removed' &&
    !!selectedCollection &&
    !selectedCollection.effective_permissions.can_curate;
  useEffect(() => {
    if (!libraryType) return;
    const change: Partial<BrowseLocation> = {};
    if (!commonSorts.includes(sort) && !sortChoices.some((choice) => choice.id === sort))
      change.sort = 'title';
    if (
      (!commonFilters.includes(filter) && !filterChoices.some((choice) => choice.id === filter)) ||
      removedRefused
    )
      change.filter = 'all';
    if (change.sort || change.filter) onNavigate(change, true);
  }, [libraryType?.key, sort, filter, removedRefused]);
  useEffect(() => {
    if (busy || !(summaryState !== 'ready' || items.some((item) => item.import_in_progress)))
      return;
    const timer = setTimeout(() => setImportPoll((value) => value + 1), 2000);
    return () => clearTimeout(timer);
  }, [collection, search, sort, filter, items, summaryState, importPoll, busy]);
  const showCredits = !!collection && !!libraryType?.creditViews && route.view === 'credits';
  useEffect(() => {
    if (showCredits) return;
    const current = ++generation.current;
    const controller = new AbortController();
    const scope = scopeOf();
    const sameScope = listScope.current === scope;
    const previous = sameScope && pageCache?.scope === scope ? pageCache : undefined;
    const allRefresh = refresh * 1000 + localRefresh;
    const append =
      previous?.refresh === allRefresh && previous.poll === importPoll && previous.pages < pages;
    const background = !!(
      previous &&
      previous.refresh === allRefresh &&
      previous.poll !== importPoll &&
      previous.pages === pages
    );
    if (!background) {
      setBusy(true);
      setListFailed(false);
    }
    if (!sameScope) {
      listScope.current = scope;
      setItems([]);
      setCursor(null);
      setLibraryTotal(null);
      setLibraryLoaded(0);
      setSummaryState('ready');
    }
    const isCurrent = () => !controller.signal.aborted && current === generation.current;
    const scopeQuery = new URLSearchParams({ sort, filter });
    if (collection) scopeQuery.set('collection_id', collection);
    if (search) scopeQuery.set('search', search);
    const readCount = () =>
      api<components['schemas']['CatalogSummary']>(`/library/summary?${scopeQuery}`, {
        signal: controller.signal,
      }).catch(() => undefined);

    async function readPages(start?: PageCache) {
      let next = start?.cursor ?? null;
      let found = start?.items ?? [];
      let pending: Page['summary_state'] = start?.summaryState ?? 'ready';
      let catalogRevision = start?.catalogRevision ?? '';
      let membershipRevision = start?.membershipRevision ?? '';
      for (let index = start?.pages ?? 0; index < pages; index++) {
        const query = new URLSearchParams(scopeQuery);
        query.set('limit', '50');
        if (next) query.set('cursor', next);
        const page = await api<Page>(`/library?${query}`, { signal: controller.signal });
        controller.signal.throwIfAborted();
        if (
          page.summary_state === 'retrying' ||
          (page.summary_state === 'pending' && pending === 'ready')
        )
          pending = page.summary_state;
        next = page.next_cursor ?? null;
        catalogRevision = page.catalog_revision;
        membershipRevision = page.membership_revision;
        found = [...found, ...page.items];
        if (isCurrent() && (!previous || start)) {
          setItems(found);
          setLibraryLoaded(found.length);
          setCursor(next);
          setSummaryState(pending);
        }
        if (!next) break;
      }
      return {
        items: found,
        cursor: next,
        summaryState: pending,
        catalogRevision,
        membershipRevision,
      };
    }

    async function refreshRows(start: PageCache) {
      const pendingRows = start.items.filter(
        (row) => row.summary_state !== 'ready' || row.import_in_progress,
      );
      if (!pendingRows.length) return;
      const changed = new Map<string, LibraryRow>();
      let catalogRevision = start.catalogRevision;
      for (let index = 0; index < pendingRows.length; index += 20) {
        const rows = pendingRows.slice(index, index + 20);
        const query = new URLSearchParams(scopeQuery);
        query.set('row_ids', rows.map((row) => row.id).join(','));
        query.set('membership_revision', start.membershipRevision);
        query.set('max_bytes', '131072');
        const page = await api<Page>(`/library?${query}`, { signal: controller.signal });
        if (page.next_cursor || page.items.length !== rows.length) return;
        for (const row of page.items) changed.set(row.id, row);
        catalogRevision = page.catalog_revision;
      }
      const updated = start.items.map((row) => changed.get(row.id) ?? row);
      const state: Page['summary_state'] = updated.some((row) => row.summary_state === 'retrying')
        ? 'retrying'
        : updated.some((row) => row.summary_state === 'pending')
          ? 'pending'
          : 'ready';
      return { ...start, items: updated, summaryState: state, catalogRevision };
    }

    const timer = setTimeout(async () => {
      try {
        if (previous && background) {
          let updated: Awaited<ReturnType<typeof refreshRows>> | undefined;
          try {
            updated = await refreshRows(previous);
          } catch (error) {
            if (!isApiRequestError(error) || error.code !== 'revision_conflict') throw error;
          }
          if (!isCurrent()) return;
          if (updated) {
            pageCache = { ...updated, poll: importPoll };
            setItems((current) => retainUnchanged(current, updated.items));
            setSummaryState(updated.summaryState);
            setListFailed(false);
            setError('');
            return;
          }
        }
        // Optional counts share the scope, but never gate the page request.
        const count = readCount();
        let result: Awaited<ReturnType<typeof readPages>>;
        try {
          result = await readPages(append ? previous : undefined);
        } catch (error) {
          if (!isCurrent() || !isApiRequestError(error) || error.code !== 'revision_conflict')
            throw error;
          result = await readPages();
        }
        if (!isCurrent()) return;
        pageCache = { ...result, scope, refresh: allRefresh, poll: importPoll, pages };
        setSummaryState(result.summaryState);
        setItems((current) => retainUnchanged(current, result.items));
        setCursor(result.cursor);
        setLibraryLoaded(result.items.length);
        setListFailed(false);
        if (!background || previous.catalogRevision !== result.catalogRevision)
          setLibraryTotal(null);
        setError('');
        setBusy(false);
        const summary = await count;
        if (
          isCurrent() &&
          summary?.catalog_revision === result.catalogRevision &&
          summary.total_is_exact
        )
          setLibraryTotal(summary.total_items);
      } catch (error) {
        if (!isCurrent()) return;
        // A collection the person lost every role in answers as not found.
        const accessLost =
          isApiRequestError(error) &&
          ['forbidden', 'not_found', 'unauthenticated'].includes(error.code);
        if (!background || accessLost) {
          pageCache = undefined;
          setCursor(null);
        }
        if (accessLost) {
          setItems([]);
          setLibraryTotal(null);
          setLibraryLoaded(0);
        }
        if (
          isApiRequestError(error) &&
          ['revision_conflict', 'catalog_busy'].includes(error.code)
        ) {
          setListFailed(error.status === 503);
          setSummaryState('pending');
          setError(
            error.status === 503
              ? 'Library is busy; retrying…'
              : 'Library is changing; refreshing…',
          );
        } else {
          setListFailed(true);
          if (isApiRequestError(error) && error.code === 'unauthenticated') props.onFailure(error);
          else setError(requestErrorMessage(error));
        }
      } finally {
        if (isCurrent()) setBusy(false);
      }
    }, 180);
    return () => {
      clearTimeout(timer);
      controller.abort();
      generation.current++;
    };
  }, [
    userId,
    collection,
    search,
    sort,
    filter,
    refresh,
    localRefresh,
    importPoll,
    pages,
    showCredits,
  ]);

  // Expanding or closing a row keeps the page where it is. Opening a row
  // below an open one closes that one, which would pull the chosen row up by
  // the closed track list's height; the page scrolls by the difference so the
  // chosen row stays under the pointer.
  const anchor = useRef<{ id: string; top: number } | null>(null);
  const rowElement = (id: string) =>
    document.querySelector(`[data-item-id="${CSS.escape(id)}"]`)?.closest('.collection-entry');
  function toggle(id: string) {
    const top =
      route.item && route.item !== id ? rowElement(id)?.getBoundingClientRect().top : undefined;
    anchor.current = top === undefined ? null : { id, top };
    onNavigate({ item: route.item === id ? '' : id }, true);
    props.restore.current = null;
  }
  React.useLayoutEffect(() => {
    const held = anchor.current;
    anchor.current = null;
    if (!held) return;
    const top = rowElement(held.id)?.getBoundingClientRect().top;
    if (top !== undefined && top !== held.top)
      window.scrollBy({ top: top - held.top, behavior: 'instant' });
  }, [route.item]);
  // Arriving with a row named in the address (from Review or a link)
  // brings it into view when it is off screen. Back, Forward and reload put
  // the page back where it was instead.
  const shown = !!route.item && items.some((item) => item.id === route.item);
  useEffect(() => {
    if (!shown || props.restore.current?.restoring) return;
    const frame = requestAnimationFrame(() =>
      requestAnimationFrame(() => {
        const row = document
          .querySelector(`[data-item-id="${CSS.escape(route.item)}"]`)
          ?.closest('.collection-entry');
        const box = row?.getBoundingClientRect();
        if (row && box && (box.bottom < 0 || box.top > innerHeight))
          row.scrollIntoView({ block: 'start' });
      }),
    );
    return () => cancelAnimationFrame(frame);
  }, [route.item, shown]);
  useBrowseScrollRestore(
    props.restore,
    !busy && pageCache?.scope === scopeOf(),
    props.navigationRevision,
    true,
  );
  // An address naming an entry this list doesn't hold. When Back, Forward
  // or reload put back a complete list without it, the entry has left this
  // list since (it was restored, say), so the address quietly forgets it.
  // When the person was sent here to see it (from Review, or a link), a
  // notice says it isn't shown and offers to open it, or to clear the search
  // and filter that hide it.
  const arrival = useRef({ revision: -1, restoring: false });
  if (arrival.current.revision !== props.navigationRevision)
    arrival.current = {
      revision: props.navigationRevision,
      restoring: !!props.restore.current?.restoring,
    };
  const settled = !!route.item && !shown && !busy && !listFailed && pageCache?.scope === scopeOf();
  const quiet = settled && !cursor && arrival.current.restoring;
  // A pending Back or reload position is kept, not replaced by this.
  useEffect(() => {
    if (!quiet) return;
    const pending = props.restore.current;
    onNavigate({ item: '' }, true);
    props.restore.current = pending;
  }, [quiet]);
  const narrowed = !!search || filter !== 'all';
  // Ticks belong to the list they were made in: a new collection, search or
  // filter clears them; a new sort keeps them.
  const selection = useLibrarySelection({
    scope: JSON.stringify([userId, collection, search, filter]),
    rows: items,
    curation: curation && canCurate,
    settled: !busy && !listFailed && pageCache?.scope === scopeOf(),
    complete: !cursor,
  });
  const selectionProps = {
    selection,
    userId,
    onNavigate,
    onRefresh: props.onRefresh,
    onSessionExpired: props.onSessionExpired,
  };

  const countText = `${items.length}${cursor ? '+' : ''} ${items.length === 1 && !cursor ? 'entry' : 'entries'}`;
  useEffect(() => props.onCount(countText), [countText]);
  const canAddHere =
    props.canAddAnywhere &&
    (!selectedCollection || selectedCollection.content_permissions.can_edit);
  if (curation && canCurate && route.group)
    return <LibraryGrouping ids={route.group} {...selectionProps} />;
  return (
    <>
      <LibraryFilters
        sort={sort}
        filter={filter}
        search={search}
        sortChoices={sortChoices}
        filterChoices={filterChoices}
        types={shownTypes}
        canCurate={canCurate}
        canAdd={canAddHere}
        hideSortAndFilter={showCredits}
        onAdd={props.onAdd}
        onNavigate={onNavigate}
      />
      {collection && libraryType?.creditViews && (
        <div className="library-view-switch" role="tablist" aria-label="Library view">
          <button
            type="button"
            role="tab"
            aria-selected={!showCredits}
            className={!showCredits ? 'active' : undefined}
            onClick={() => onNavigate({ view: '', role: '', person: '' })}
          >
            Albums
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={showCredits}
            className={showCredits ? 'active' : undefined}
            onClick={() =>
              onNavigate({ view: 'credits', role: route.role || 'producer', item: '' })
            }
          >
            Credits
          </button>
        </div>
      )}
      {showCredits ? (
        <LibraryCredits
          collection={collection}
          search={search}
          role={route.role}
          person={route.person}
          onNavigate={onNavigate}
          onOpenEntry={(itemId, col) => props.onOpenEntry(itemId, 'overview', col)}
          onSessionExpired={props.onSessionExpired}
        />
      ) : (
        <>
          {libraryTotal !== null && (
            <p role="status" className="muted">
              {libraryLoaded} of {libraryTotal} entries loaded{busy ? '…' : ''}
            </p>
          )}
          {summaryState !== 'ready' && (
            <p role={summaryState === 'retrying' ? 'alert' : 'status'} className="muted">
              {summaryState === 'retrying'
                ? 'Some summaries could not be updated. Retrying…'
                : 'Updating library summaries…'}
            </p>
          )}
          {chosenFilter?.description && <p className="muted">{chosenFilter.description}</p>}
          {filter === 'removed' && (
            <p className="muted">
              Removed entries keep their files and history. Open one to restore it or delete it
              permanently.
            </p>
          )}
          {error && (
            <div role="alert" className="notice error">
              {error}
              <button onClick={() => setError('')} aria-label="Dismiss error">
                ×
              </button>
            </div>
          )}
          {settled && !quiet && (
            <p className="notice">
              {cursor
                ? 'That entry isn’t among the rows loaded so far.'
                : narrowed
                  ? 'That entry isn’t in this list: the search or filter leaves it out.'
                  : 'That entry isn’t in this list.'}{' '}
              <button
                type="button"
                onClick={() => props.onOpenEntry(route.item, 'overview', collection)}
              >
                Open it
              </button>
              {narrowed && (
                <>
                  {' '}
                  <button
                    type="button"
                    onClick={() => onNavigate({ search: '', filter: 'all' }, true)}
                  >
                    Show all entries
                  </button>
                </>
              )}{' '}
              <button type="button" onClick={() => toggle(route.item)}>
                Dismiss
              </button>
            </p>
          )}
          <section className="entry-list" aria-label="Collection entries" aria-busy={busy}>
            {!items.length && !busy && !listFailed && summaryState === 'ready' ? (
              <EmptyState
                search={search || (filter !== 'all' ? 'filtered' : '')}
                noCollections={props.noCollections}
                canAdminister={canAdminister}
                canCurate={canAddHere}
                nouns={libraryType?.nouns.entry.many}
                onCreate={props.onCreateCollection}
                onAdd={props.onAdd}
              />
            ) : (
              items.map((item) => (
                <LibraryRowView
                  key={item.id}
                  row={item}
                  collectionTypes={collectionTypes}
                  expanded={route.item === item.id}
                  tick={
                    selection.offers(item)
                      ? {
                          checked: selection.ids.has(item.id),
                          onChange: (on) => selection.toggle(item, on),
                        }
                      : undefined
                  }
                  onToggle={() => toggle(item.id)}
                  onOpen={() => props.onOpenEntry(item.id, 'overview', item.collection_id)}
                  onAddTrackToList={
                    curation && item.can_edit && !item.deleted
                      ? (source, track) =>
                          props.onAddTrackToList(
                            {
                              id: item.id,
                              collection_id: item.collection_id,
                              title: item.title,
                              module: item.module,
                            },
                            source,
                            track,
                          )
                      : undefined
                  }
                  onSessionExpired={props.onSessionExpired}
                />
              ))
            )}
            <LibrarySelection {...selectionProps} />
            {listFailed && (
              <div className="empty">
                <h2>Entries could not be loaded</h2>
                <button onClick={() => setLocalRefresh((v) => v + 1)}>Retry loading entries</button>
              </div>
            )}
            {cursor && (
              <MoreButton
                className="load-more"
                auto={!listFailed && !error}
                loading={busy}
                loadingText="Loading entries…"
                onClick={() => {
                  if (cursor && !busy) props.onPages(pages + 1);
                }}
              >
                Load more
              </MoreButton>
            )}
            {busy && !cursor && (
              <p role="status" className="muted">
                Loading entries…
              </p>
            )}
          </section>
        </>
      )}
    </>
  );
}

function EmptyState({
  search,
  noCollections,
  canAdminister,
  canCurate,
  nouns = 'entries',
  onCreate,
  onAdd,
}: {
  search: string;
  noCollections: boolean;
  canAdminister: boolean;
  canCurate: boolean;
  nouns?: string;
  onCreate: () => void;
  onAdd: () => void;
}) {
  if (search)
    return (
      <div className="empty">
        <span aria-hidden="true">▤</span>
        <h2>No matching entries</h2>
      </div>
    );
  if (noCollections && canAdminister)
    return (
      <div className="empty">
        <span aria-hidden="true">▤</span>
        <h2>Start with a collection.</h2>
        <button className="primary" onClick={onCreate}>
          Create collection
        </button>
      </div>
    );
  if (noCollections)
    return (
      <div className="empty">
        <span aria-hidden="true">▤</span>
        <h2>No collections are visible.</h2>
        <p>Ask a collection owner for access.</p>
      </div>
    );
  if (canCurate)
    return (
      <div className="empty">
        <span aria-hidden="true">▤</span>
        <h2>Add your first {nouns}</h2>
        <button className="primary" onClick={onAdd}>
          Add {nouns}
        </button>
      </div>
    );
  return (
    <div className="empty">
      <span aria-hidden="true">▤</span>
      <h2>This collection is empty.</h2>
    </div>
  );
}
