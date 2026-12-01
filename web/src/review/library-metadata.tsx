import React, {
  useEffect,
  useRef,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
  retainUnchanged,
  collectionType,
  knownCollectionTypes,
} from '@collector/runtime';
import { useBrowseScrollRestore, type BrowseRestore } from '../shell/browse-scroll-restore';
import type { components } from '../generated/api';
import GuidedIngest from './guided-ingest';
import { IngestFormatNote } from '../imports/ingest-status';
import { importStep } from '../shared/import-step';
import { plainAccept, type ReviewReasonView } from './review-reasons';
import BulkReview from './bulk-library-review';
import AlbumGrouping from './album-grouping';
import { bytes } from '../shared/work-progress';
import {
  acceptSummary,
  acceptableShown,
  filtersHideImports,
  groupingAllowed,
  maxGroupedAlbums,
  needsCountsPath,
  needsEntriesPath,
  needsFilterParams,
  niceToHaveOnly,
  offeredReasons,
  reviewTab,
  shownSelection,
  splitReason,
  tabCount,
  type NeedsFilters,
  type OfferedGroup,
} from './review-list';
import { useReadAlerts } from '../shared/read-alerts';
import { startQueue } from './review-queue';
import { RemoveEntryDialog } from '../entry/remove-entry';
import { afterDeleting } from '../entry/deletion-notice';
import ReviewRowFixes from './review-row-fixes';
import {
  fixSettings,
  openingPlace,
  type EntryPlace,
  type FixContext,
} from '../entry/entry-problems';
import ReviewEntryPanel from './review-entry-panel';
type S = components['schemas'];
type Item = S['PresentedItem'];
type Row = S['MetadataCareEntry'];
type CollectionType = S['ModuleDescriptor'];
type Ingest = S['IngestSummary'];
type Counts = S['ReviewCounts'];
type Page<T> = { items: T[]; next_cursor: string | null };
const shownTabs = ['needs', 'progress', 'added'] as const;
type ReasonGroup = S['ReviewReasonGroup'];
function toRow(item: Item): Row {
  const art = item.assets.find((a) => a.id === item.primary_artwork);
  return {
    id: item.id,
    collection_id: item.collection_id,
    title: item.title,
    subtitle: item.subtitle,
    module: item.domain.module,
    artwork: art ? { id: art.id, revision: art.revision, alt_text: art.alt_text } : null,
    summary_state: 'ready',
    metadata_provisional: item.effective_metadata.title.source.source === 'provisional',
    metadata_tentative: item.effective_metadata.resolution === 'tentative',
    matching: null,
    reasons: [],
  };
}
// Whether a type combines several entries into one (the registry's albumGroups).
const combinesEntries = (module: string) => !!collectionType(module).albumGroups;
// Review is for status and fixing. An entry row opens its fix panel beside
// the list while the address names it (`item`); the row's "Open the entry
// page" link, and the panel's button, open the entry page (`onOpenEntry`, at
// `place`, where its first reason is fixed; `queue` for queue mode). An
// import that never became an entry, or one still working, opens beside the
// list while the address names it (`ingest`). Grouping the ticked entries
// and a bulk lookup show in place of the list while the address names them
// (`group`, `batch`). `collectionTypes` is for the entry page's parts the
// panel shows.
export type Props = {
  restore: BrowseRestore;
  navigationRevision: number;
  userId: string;
  collection: string;
  search: string;
  intake: string;
  tab: string;
  reason: string;
  system: string;
  batchId: string;
  groupIds: string;
  ingestId: string;
  itemId: string;
  collectionTypes: CollectionType[];
  onScreen: (change: { batch?: string; group?: string }, row?: string) => void;
  onLeaveScreen: () => void;
  onLibrary: (item: Item) => void;
  onOpenEntry: (item: string, collection: string, queue?: string, place?: EntryPlace) => void;
  onOpenWork: (work: string) => void;
  onQuery: (change: Query, replace?: boolean) => void;
  onChanged: () => void;
  onCounts?: (counts: Counts) => void;
  onSessionExpired: () => void;
  // For row buttons that lead to a Settings section of a collection.
  // Without it those buttons are left out.
  canAdminister?: boolean;
  onOpenSettings?: (section: string, collection: string) => void;
};
type Query = {
  reason?: string;
  system?: string;
  tab?: string;
  intake?: string;
  ingest?: string;
  group?: string;
  item?: string;
};
function Cover({ item }: { item: Item | Row }) {
  const row = 'assets' in item ? toRow(item) : item;
  return row.artwork ? (
    <img
      loading="lazy"
      src={`/api/v1/collections/${row.collection_id}/assets/${row.artwork.id}/thumbnail?revision=${row.artwork.revision}`}
      alt={row.artwork.alt_text || `${row.title} cover`}
    />
  ) : (
    <span className="care-cover-empty" aria-label="No cover">
      ◇
    </span>
  );
}

// Loads a cursor-paged list and keeps loading as the end of the list scrolls
// into view, so nothing hides behind a button. Polling refreshes the rows
// already shown without losing the reader's place. Each read tells `report`
// whether it worked, so a failed poll's alert goes away once a later read
// succeeds; a list that is not shown (`off`) reports as fine. `reads` counts
// the reads that succeeded.
type ReadReport = { failed: (error: unknown) => void; succeeded: () => void };
function usePagedList<T>(
  key: string,
  path: (cursor: string | null) => string,
  poll: number | ((items: T[]) => number),
  report: ReadReport,
) {
  const [items, setItems] = useState<T[]>([]),
    [cursor, setCursor] = useState<string | null>(null),
    [loading, setLoading] = useState(true),
    [pages, setPages] = useState(1),
    [version, setVersion] = useState(0),
    [reads, setReads] = useState(0);
  const told = useRef(report);
  told.current = report;
  const latestItems = useRef<T[]>([]);
  latestItems.current = items;
  const delay = () => (typeof poll === 'function' ? poll(latestItems.current) : poll);
  useEffect(() => {
    setItems([]);
    setCursor(null);
    setPages(1);
  }, [key]);
  useEffect(() => {
    if (key === 'off') {
      setLoading(false);
      told.current.succeeded();
      return;
    }
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    // A catalog that changed or was busy mid-read is read again once at once,
    // rather than showing an error for a normal concurrent update.
    async function read(cursor: string | null, retried = false): Promise<Page<T>> {
      try {
        return await api<Page<T>>(path(cursor), { signal: controller.signal });
      } catch (error) {
        if (
          !retried &&
          isApiRequestError(error) &&
          ['revision_conflict', 'catalog_busy'].includes(error.code)
        )
          return read(cursor, true);
        throw error;
      }
    }
    // Background refreshes keep the list as it is; only new reads show loading.
    async function load(background = false) {
      if (!background) setLoading(true);
      try {
        const rows: T[] = [];
        let next: string | null = null;
        for (let n = 0; n < pages; n++) {
          const page: Page<T> = await read(next);
          rows.push(...page.items);
          next = page.next_cursor;
          if (!next) break;
        }
        if (controller.signal.aborted) return;
        latestItems.current = rows;
        setItems((current) => retainUnchanged(current, rows));
        setCursor(next);
        setReads((value) => value + 1);
        told.current.succeeded();
      } catch (error) {
        if (!controller.signal.aborted) told.current.failed(error);
      } finally {
        if (!controller.signal.aborted) {
          setLoading(false);
          const wait = delay();
          if (wait) timer = setTimeout(() => void load(true), wait);
        }
      }
    }
    void load();
    return () => {
      controller.abort();
      if (timer) clearTimeout(timer);
    };
  }, [key, pages, version]);
  return {
    items,
    more: !!cursor,
    loading,
    reads,
    loadMore: () => {
      if (cursor) setPages((value) => value + 1);
    },
    reload: () => setVersion((value) => value + 1),
  };
}

function AutoMore({
  more,
  loading,
  onMore,
  shown,
  label,
}: {
  more: boolean;
  loading: boolean;
  onMore: () => void;
  shown: number;
  label: string;
}) {
  const sentinel = useRef<HTMLDivElement>(null);
  const latest = useRef(onMore);
  latest.current = onMore;
  useEffect(() => {
    const element = sentinel.current;
    if (!element || !more || loading) return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) latest.current();
      },
      { rootMargin: '400px' },
    );
    observer.observe(element);
    return () => observer.disconnect();
  }, [more, loading]);
  return (
    <div ref={sentinel} className="auto-more">
      {more ? (
        <button disabled={loading} onClick={onMore}>
          {loading ? `Loading more ${label}…` : `Show more ${label}`}
        </button>
      ) : (
        shown > 0 && (
          <small className="muted">
            All {shown} {label} shown
          </small>
        )
      )}
    </div>
  );
}

// The reason filter offers each collection type's own reasons, one group per
// type when several collections are shown (see offeredReasons).
function ReasonFilter({
  offered,
  value,
  onChange,
}: {
  offered: OfferedGroup[];
  value: string;
  onChange: (value: string) => void;
}) {
  const options = (group: OfferedGroup) =>
    group.options.map((option) => (
      <option value={option.value} key={option.value}>
        {option.label}
      </option>
    ));
  return (
    <label>
      Reason
      <select aria-label="Reason" value={value} onChange={(event) => onChange(event.target.value)}>
        <option value="">Any reason</option>
        {offered.length === 1
          ? options(offered[0])
          : offered.map((group) => (
              <optgroup key={group.module} label={group.label}>
                {options(group)}
              </optgroup>
            ))}
      </select>
    </label>
  );
}

function ReasonChips({ reasons }: { reasons: ReviewReasonView[] }) {
  return (
    <span className="reason-chips">
      {reasons.map((reason) => (
        <span
          key={reason.code}
          className={`reason-chip level-${reason.level}`}
          title={reason.sentence}
        >
          {reason.label}
        </span>
      ))}
    </span>
  );
}

// A row still being identified or updated shows that instead of its reasons.
const identifying = (row: Row) =>
  !!row.matching && ['queued', 'running', 'cancel_requested'].includes(row.matching.state);
const settling = (row: Row) => identifying(row) || row.summary_state !== 'ready';
// The second line of a row with no subtitle names what is missing in the
// type's own words.
const noDetails = (row: Row) => collectionType(row.module).noDetails;
// Entries waiting for a catalog (Review's counts list them by system): the
// type whose Settings section gives catalogs (the one that fixes
// `game_catalogs`) names the entries and the place. The registry is filled
// before Review draws, so this is looked up when it is drawn.
function catalogWaitWords() {
  for (const type of knownCollectionTypes())
    for (const section of type.components.settings ?? [])
      if (section.fixes?.includes('game_catalogs'))
        return { noun: type.nouns.entry, place: `Settings → This collection → ${section.label}` };
  return { noun: collectionType(undefined).nouns.entry, place: 'Settings → This collection' };
}

function IngestRow({
  summary,
  selected,
  onOpen,
  action,
}: {
  summary: Ingest;
  selected: boolean;
  onOpen: () => void;
  action?: React.ReactNode;
}) {
  return (
    <div className={`review-row ${selected ? 'selected' : ''}`}>
      <button className="review-row-main" onClick={onOpen}>
        <span className="care-cover-empty" aria-hidden="true">
          ⇣
        </span>
        <span className="row-text">
          <strong>{summary.package_name}</strong>
          <small>
            {importStep(summary)} · {summary.file_count}{' '}
            {summary.file_count === 1 ? 'file' : 'files'} · {bytes(summary.total_bytes)}
            {summary.capture_revision != null ? ' · originals saved ✓' : ''}
          </small>
          <IngestFormatNote summary={summary} />
        </span>
      </button>
      {action}
    </div>
  );
}

export default function Review({
  restore,
  navigationRevision,
  userId,
  collection,
  search,
  intake,
  tab: tabParam,
  reason,
  system,
  batchId,
  groupIds,
  ingestId,
  itemId,
  collectionTypes,
  onScreen,
  onLeaveScreen,
  onLibrary,
  onOpenEntry,
  onOpenWork,
  onQuery,
  onChanged,
  onCounts,
  onSessionExpired,
  canAdminister,
  onOpenSettings,
}: Props) {
  const tab = reviewTab(tabParam);
  const needsTab = tab === 'needs' || tab === 'polish';
  const polish = tab === 'polish';
  const hideImports = filtersHideImports({ system });
  const narrowed = !!search || !!reason || !!system;
  // A reason chosen across collections names its type too.
  const reasonFilter = splitReason(reason);
  // Leaving an open import asks before dropping an unsaved destination or
  // pausing an upload. A change of entry or page needs no `leave`: the app
  // asks itself before it moves (see browse-navigation.ts).
  function leave(action: () => void) {
    const panel = document.querySelector('.care-review');
    if (
      panel?.querySelector('[data-uploading="true"]') &&
      !window.confirm('Pause this upload and leave? To resume, select the same files again.')
    )
      return;
    if (
      !panel?.querySelector('[data-uploading="true"]') &&
      (panel?.matches('[data-unsaved="true"]') || panel?.querySelector('[data-unsaved="true"]')) &&
      !window.confirm('Discard unsaved changes and leave?')
    )
      return;
    action();
  }
  // Moves within Review: a change that closes or switches the open entry is
  // asked about by the app; any other change asks here.
  const move = (change: Query) => {
    if (change.item !== undefined && change.item !== itemId) onQuery(change);
    else leave(() => onQuery(change));
  };
  const [error, setError] = useState('');
  const [acceptNote, setAcceptNote] = useState('');
  const [busy, setBusy] = useState(false);
  const [removal, setRemoval] = useState<Item>();
  const [removalNotice, setRemovalNotice] = useState<{ text: string; removed?: Item }>();
  const [grouped, setGrouped] = useState<{
    text: string;
    destination: string;
    collection: string;
  }>();
  const [selected, setSelected] = useState<Item>();
  const [detailError, setDetailError] = useState('');
  const [panelReads, setPanelReads] = useState(0);
  const [counts, setCounts] = useState<Counts>();
  const [selection, setSelection] = useState<Row[]>([]);
  const [all, setAll] = useState<S['MetadataCareQuery']>();
  const [exclusions, setExclusions] = useState<string[]>([]);
  const [groupItems, setGroupItems] = useState<Item[]>([]);
  const [revision, setRevision] = useState(0);
  const [countReads, setCountReads] = useState(0);
  // `error` is about what the person did; `reads` holds the alerts of the
  // lists and counts that read themselves again, each cleared by its own
  // next successful read.
  const reads = useReadAlerts();
  function fail(e: unknown) {
    if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
    else setError(requestErrorMessage(e));
  }
  const read = (name: string): ReadReport => ({
    failed: (e) => {
      if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
      else reads.failed(name, requestErrorMessage(e));
    },
    succeeded: () => reads.succeeded(name),
  });
  // The collection's type decides which reasons can be filtered by.
  const [reasonGroups, setReasonGroups] = useState<{ key: string; groups: ReasonGroup[] }>();
  const reasonKey = JSON.stringify([userId, collection]);
  useEffect(() => {
    setReasonGroups(undefined);
    const controller = new AbortController();
    api<ReasonGroup[]>(
      `/review/reasons${collection ? `?collection_id=${encodeURIComponent(collection)}` : ''}`,
      { signal: controller.signal },
    )
      .then((groups) => {
        setReasonGroups({ key: reasonKey, groups });
        read('reasons').succeeded();
      })
      .catch((e) => {
        if (!controller.signal.aborted) read('reasons').failed(e);
      });
    return () => controller.abort();
  }, [userId, collection]);
  const needsFilters: NeedsFilters = { collection, search, reason, system, intake, polish };
  const entryQuery = (cursor: string | null) => needsEntriesPath(needsFilters, cursor, 50);
  // Imports that stopped are narrowed by search and reason like the entries
  // (a catalog wait hides them, see filtersHideImports); the other lists by
  // collection and batch import only.
  const listParams = (filtered: boolean, cursor: string | null) => {
    const q = needsFilterParams(
      filtered
        ? { ...needsFilters, system: '' }
        : { collection, intake, search: '', reason: '', system: '' },
    );
    q.set('limit', '50');
    if (cursor) q.set('cursor', cursor);
    return q;
  };
  const ingestQuery = (status: 'active' | 'attention') => (cursor: string | null) => {
    const q = listParams(status === 'attention', cursor);
    q.set('status', status);
    return `/ingests?${q}`;
  };
  const entryKey = JSON.stringify([
    userId,
    collection,
    search,
    reason,
    system,
    tab,
    intake,
    revision,
  ]);
  // Rows still updating or being identified refresh quickly; settled lists slowly.
  const entries = usePagedList<Row>(
    needsTab ? entryKey : 'off',
    entryQuery,
    (rows) => (rows.some(settling) ? 2000 : 10000),
    read('entries'),
  );
  useEffect(() => {
    setAll(undefined);
    setExclusions([]);
  }, [entryKey]);
  // A selection belongs to the list it was made in; leaving that list drops it.
  useEffect(() => {
    if (!groupIds) setSelection([]);
  }, [userId, collection, search, reason, system, tab]);
  // After each read the ticks follow the list: a ticked row shows its latest
  // reasons, and one that left the list loses its tick. The grouping screen
  // holds its own entries, so it is left alone; leaving it takes the list's.
  useEffect(() => {
    if (!groupIds && entries.reads)
      setSelection((current) => shownSelection(current, entries.items));
  }, [entries.reads, groupIds]);
  const problems = usePagedList<Ingest>(
    needsTab && !hideImports
      ? JSON.stringify([userId, collection, intake, search, reason, 'attention', revision])
      : 'off',
    ingestQuery('attention'),
    5000,
    read('imports'),
  );
  const running = usePagedList<Ingest>(
    tab === 'progress' ? JSON.stringify([userId, collection, intake, 'active', revision]) : 'off',
    ingestQuery('active'),
    2000,
    read('working'),
  );
  // Done recently lists entries: a grouped album is one row,
  // and an entry that needs you is under Needs you only. It is what a finished
  // import's summary on Add counts as added.
  const doneQuery = (cursor: string | null) => `/review/done?${listParams(false, cursor)}`;
  const added = usePagedList<S['ReviewDoneEntry']>(
    tab === 'added' ? JSON.stringify([userId, collection, intake, 'done', revision]) : 'off',
    doneQuery,
    10000,
    read('done'),
  );
  useEffect(() => {
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    async function load() {
      try {
        const value = await api<Counts>(needsCountsPath(needsFilters), {
          signal: controller.signal,
        });
        if (controller.signal.aborted) return;
        setCounts((current) => retainUnchanged(current, value));
        // The sidebar badge counts everything in the collection, so filtered
        // counts are not passed up.
        if (!intake && !narrowed) onCounts?.(value);
        read('counts').succeeded();
      } catch (e) {
        if (!controller.signal.aborted) read('counts').failed(e);
      }
      if (!controller.signal.aborted) timer = setTimeout(() => void load(), 5000);
    }
    void load();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [userId, collection, intake, search, reason, system, revision, countReads]);
  const offered =
    reasonGroups?.key === reasonKey ? offeredReasons(reasonGroups.groups, polish) : undefined;
  // A reason the filter no longer offers (the switch was turned off, or the
  // collection changed) is dropped, so the list and the select always agree.
  useEffect(() => {
    if (
      reason &&
      offered &&
      !offered.some((group) => group.options.some((option) => option.value === reason))
    )
      onQuery({ reason: '' }, true);
  }, [reason, offered && JSON.stringify(offered)]);
  // The grouping screen for the ticked entries, while the address names them.
  useEffect(() => {
    setGroupItems([]);
    if (!groupIds) return;
    const controller = new AbortController();
    const ids = groupIds.split(',');
    if (ids.length < 2 || ids.length > maxGroupedAlbums) {
      setError(`Choose 2 to ${maxGroupedAlbums} albums to group.`);
      return;
    }
    Promise.all(
      ids.map((id, index) =>
        api<Item>(`/items/${encodeURIComponent(id)}`, {
          signal: controller.signal,
          operation: `Load grouping entry ${index + 1}`,
        }),
      ),
    )
      .then((items) => {
        if (!controller.signal.aborted) {
          setSelection(items.map(toRow));
          setGroupItems(items);
        }
      })
      .catch((e) => {
        if (!controller.signal.aborted) fail(e);
      });
    return () => controller.abort();
  }, [groupIds]);
  const screen = !!batchId || !!groupIds;
  // The row whose tick box was used last: going back from the grouping or
  // bulk lookup screen focuses it.
  const ticked = useRef('');
  const tickedRow = () =>
    entries.items.some((row) => row.id === ticked.current) ? ticked.current : undefined;
  // The panel opened from a row takes focus; on a narrow screen, where it
  // shows in place of the list, it comes into view.
  useEffect(() => {
    const panel = document.querySelector<HTMLElement>('.review-workspace .care-review');
    if (!(screen || ingestId || itemId) || !panel) return;
    panel.focus({ preventScroll: true });
    const top = panel.getBoundingClientRect().top;
    if (top < 0 || top > innerHeight) panel.scrollIntoView({ block: 'start' });
  }, [screen, ingestId, itemId, groupItems.length]);
  // The entry the address names, for the fix panel. One grouped into another
  // opens as that one; one outside the chosen collection is not shown.
  useEffect(() => {
    setDetailError('');
    if (!itemId) {
      setSelected(undefined);
      return;
    }
    const controller = new AbortController();
    api<Item>(`/items/${encodeURIComponent(itemId)}`, { signal: controller.signal })
      .then((item) => {
        if (controller.signal.aborted) return;
        if (collection && item.collection_id !== collection) {
          setSelected(undefined);
          setDetailError('This entry is outside the selected collection.');
          return;
        }
        if (item.merged_into) {
          onQuery({ item: item.merged_into }, true);
          return;
        }
        setSelected(item);
      })
      .catch((e) => {
        if (controller.signal.aborted) return;
        if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
        else setDetailError(requestErrorMessage(e));
      });
    return () => controller.abort();
  }, [itemId, collection, revision, panelReads]);
  // Coming back from an entry page (Back, or ‹ Review) restores the list's
  // scroll position and focuses the row that was opened, through the app's
  // shared navigation restore.
  useBrowseScrollRestore(
    restore,
    !screen && !ingestId && !itemId && !entries.loading && entries.items.length > 0,
    navigationRevision,
    true,
  );
  async function previewBulk() {
    setBusy(true);
    setError('');
    try {
      const result = await api<S['BulkLibrarySummary']>('/bulk-library/preview', {
        method: 'POST',
        body: JSON.stringify({
          kind: 'metadata',
          selection: all
            ? { selection: 'all_matching', query: all, exclusions }
            : { selection: 'explicit', items: selection.map((i) => i.id) },
          sources: {},
        }),
      });
      onScreen({ batch: result.id }, tickedRow());
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  }
  // Accepting needs each entry's current review state, so it is read first.
  // Only the reasons the list shows on the ticked row are accepted (the
  // ticks follow each read, so that is what is on screen now; a row still
  // updating shows none, so nothing is accepted on it). A reason the entry
  // gained since then was never seen, so it stays; the row stays in the
  // list with it. The note afterwards (acceptSummary) says what was left
  // and why, as information, not as an error.
  async function acceptSelected() {
    setBusy(true);
    setError('');
    setAcceptNote('');
    const tally = { accepted: 0, updating: 0, unseen: 0, needsFix: 0, resolved: 0 };
    try {
      for (const row of selection) {
        // A row still updating shows no reasons, so nothing on it was seen.
        if (settling(row)) {
          tally.updating++;
          continue;
        }
        const review = await api<S['MetadataReviewView']>(`/items/${row.id}/metadata`);
        let revisionNow = review.revision;
        const chosen = acceptableShown(row.reasons, review.review_reasons, plainAccept);
        if (chosen.unseen) tally.unseen++;
        if (chosen.needsFix) tally.needsFix++;
        if (chosen.resolved) tally.resolved++;
        for (const value of chosen.accept) {
          const next = await api<S['MetadataReviewView']>(`/items/${row.id}/metadata`, {
            method: 'PUT',
            body: JSON.stringify({
              expected_revision: revisionNow,
              change: { change: 'accept_review', reason: value.code, state: review.review_state },
            }),
          });
          revisionNow = next.revision;
          tally.accepted++;
        }
      }
      setSelection([]);
      setRevision((v) => v + 1);
      setAcceptNote(acceptSummary(tally));
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  }
  const catalogWait = catalogWaitWords();
  const label = (value: (typeof shownTabs)[number]) =>
    value === 'progress' ? 'Working' : value === 'added' ? 'Done recently' : 'Needs you';
  const filtersOn = narrowed || !!intake;
  // Row buttons: the same fixes the entry page's problem strip makes. After
  // one goes through, the rows and counts read again at once, keeping the
  // reader's place.
  const fixContext = (module: string): FixContext => ({
    tracks: false,
    settings: onOpenSettings
      ? fixSettings(collectionType(module), (requires) =>
          requires === 'administer' ? !!canAdminister : requires === 'curate',
        )
      : [],
  });
  // A fix on the open entry's row also reads the panel's entry again, so the
  // panel never shows what the fix changed (`entry` is the row's entry).
  const rowDone = (entry?: string) => {
    entries.reload();
    problems.reload();
    setCountReads((value) => value + 1);
    if (entry && entry === itemId) setPanelReads((value) => value + 1);
  };
  // An entry row opens its fix panel; its link opens the entry page where
  // its first reason is fixed.
  const openPanel = (row: Row) => onQuery({ item: row.id, ingest: '' });
  const openEntryPage = (row: Row) =>
    onOpenEntry(
      row.id,
      row.collection_id,
      undefined,
      openingPlace(row.reasons, fixContext(row.module)),
    );
  const openImport = (summary: Ingest) => move({ ingest: summary.import_id, item: '' });
  async function removeFromRow(id: string) {
    try {
      setRemoval(await api<Item>(`/items/${encodeURIComponent(id)}`));
    } catch (e) {
      fail(e);
    }
  }
  const rowFixes = (
    reasons: readonly ReviewReasonView[],
    module: string,
    collectionId: string,
    entry?: { id: string; collection_id: string; title: string },
  ) => (
    <ReviewRowFixes
      reasons={reasons}
      entry={entry}
      context={fixContext(module)}
      onRemove={(id) => void removeFromRow(id)}
      onOpenSettings={(section) => onOpenSettings?.(section, collectionId)}
      onOpenWork={onOpenWork}
      onDone={() => rowDone(entry?.id)}
      onSessionExpired={onSessionExpired}
    />
  );
  const notices = (
    <>
      {grouped && (
        <div role="status" className="notice">
          {grouped.text}{' '}
          <button onClick={() => onOpenEntry(grouped.destination, grouped.collection)}>
            Open it
          </button>
          <button onClick={() => setGrouped(undefined)} aria-label="Dismiss notice">
            ×
          </button>
        </div>
      )}
      {acceptNote && (
        <div role="status" className="notice">
          {acceptNote}
          <button onClick={() => setAcceptNote('')} aria-label="Dismiss notice">
            ×
          </button>
        </div>
      )}
      {removalNotice && (
        <div role="status" className="notice">
          {removalNotice.text}
          {removalNotice.removed && (
            <button onClick={() => onLibrary(removalNotice.removed!)}>Open in Library</button>
          )}
          <button onClick={() => setRemovalNotice(undefined)} aria-label="Dismiss notice">
            ×
          </button>
        </div>
      )}
    </>
  );
  // A bulk lookup, or the grouping of the ticked entries, shows in place of
  // the list; leaving it returns to the list as it was.
  if (batchId)
    return (
      <section className="care-workspace review-workspace" aria-label="Review">
        <button className="care-return" onClick={onLeaveScreen}>
          Back to the list
        </button>
        <BulkReview
          key={batchId}
          id={batchId}
          onOpen={(item, itemCollection) => onOpenEntry(item, itemCollection || collection)}
          onSessionExpired={onSessionExpired}
        />
      </section>
    );
  if (groupIds)
    return (
      <section className="care-workspace review-workspace" aria-label="Review">
        {error && (
          <p role="alert" className="notice error">
            {error}{' '}
            <button
              onClick={() => {
                setError('');
                onLeaveScreen();
              }}
            >
              Back to the list
            </button>
          </p>
        )}
        {!error && !groupItems.length && (
          <p role="status" className="muted">
            Loading the entries to combine…
          </p>
        )}
        {!!groupItems.length && (
          <AlbumGrouping
            key={groupIds}
            userId={userId}
            items={groupItems}
            onCancel={onLeaveScreen}
            onCompleted={(destination, result) => {
              const into = groupItems.find((item) => item.id === destination);
              setSelection([]);
              setRevision((value) => value + 1);
              setGrouped({
                text: `Combined ${result.sources.length + 1} entries into ${into ? `“${into.title}”` : 'one album'}.`,
                destination,
                collection: into?.collection_id || collection,
              });
              onQuery({ group: '' }, true);
            }}
          />
        )}
      </section>
    );
  return (
    <section
      className={`care-workspace review-workspace ${ingestId || itemId ? 'care-review-open' : ''}`}
      aria-label="Review"
    >
      <nav className="review-tabs" aria-label="Review lists">
        {shownTabs.map((value) => {
          const current = value === 'needs' ? needsTab : tab === value;
          const n = counts && tabCount(value, tab, counts);
          return (
            <button
              key={value}
              aria-current={current ? 'page' : undefined}
              onClick={() =>
                move({ tab: value === 'needs' && polish ? 'polish' : value, ingest: '', item: '' })
              }
            >
              {label(value)}
              {n !== undefined && <span className="review-tab-count">{n}</span>}
            </button>
          );
        })}
      </nav>
      <div className="care-list">
        {!!counts?.setup_systems.length && (
          <section
            className="notice review-setup"
            aria-label={`${catalogWait.noun.many[0].toUpperCase()}${catalogWait.noun.many.slice(1)} waiting for a catalog`}
          >
            <p>
              {counts.setup}{' '}
              {counts.setup === 1 ? `${catalogWait.noun.one} is` : `${catalogWait.noun.many} are`}{' '}
              waiting for a catalog. Each system is a separate catalog download in{' '}
              {catalogWait.place}; entries are checked again automatically once one is activated.
            </p>
            <ul>
              {counts.setup_systems.map((group) => (
                <li key={group.key}>
                  <strong>
                    {group.systems.length ? group.systems.join(' or ') : 'System not detected'}
                  </strong>{' '}
                  · {group.entries} {group.entries === 1 ? 'entry' : 'entries'}{' '}
                  <button
                    aria-current={system === group.key ? 'true' : undefined}
                    onClick={() =>
                      move({
                        tab: polish ? 'polish' : 'needs',
                        reason: '',
                        system: group.key,
                        ingest: '',
                        item: '',
                      })
                    }
                  >
                    Show
                  </button>
                </li>
              ))}
            </ul>
            {system && <button onClick={() => onQuery({ system: '' })}>Show every system</button>}
          </section>
        )}
        {intake && (
          <p className="notice">
            Showing one import only: every list and count on this page.{' '}
            <button onClick={() => onQuery({ intake: '' })}>Show all imports</button>
          </p>
        )}
        {needsTab && (
          <div className="care-filters">
            <ReasonFilter
              offered={offered ?? []}
              value={reason}
              onChange={(value) => onQuery({ reason: value })}
            />
            <label className="review-polish-switch">
              <input
                type="checkbox"
                role="switch"
                checked={polish}
                onChange={(event) =>
                  move({ tab: event.target.checked ? 'polish' : 'needs', item: '' })
                }
              />
              Also show nice-to-haves{counts ? ` (${counts.nice_to_haves})` : ''}
            </label>
          </div>
        )}
        {error && (
          <p role="alert" className="notice error">
            {error}
          </p>
        )}
        {reads.alert && (
          <p role="alert" className="notice error">
            {reads.alert}
          </p>
        )}
        {notices}
        {needsTab && (
          <section className="review-group" aria-label="Needs you">
            {(!!selection.length || all) && (
              <div className="care-selection" role="region" aria-label="Selected entries">
                <strong>
                  {all ? 'All matching entries' : selection.length + ' selected'}
                  {all && exclusions.length ? ` except ${exclusions.length}` : ''}
                </strong>
                {!all && (
                  <button disabled={busy} onClick={() => void acceptSelected()}>
                    Accept as is
                  </button>
                )}
                <button disabled={busy} onClick={() => void previewBulk()}>
                  Look up again
                </button>
                {!all &&
                  selection.length > 0 &&
                  selection.every((item) => combinesEntries(item.module)) && (
                    <button
                      disabled={!groupingAllowed(selection, combinesEntries)}
                      aria-describedby={
                        selection.length > maxGroupedAlbums ? 'group-limit' : undefined
                      }
                      onClick={() =>
                        onScreen({ group: selection.map((i) => i.id).join(',') }, tickedRow())
                      }
                    >
                      Group as one album
                    </button>
                  )}
                {!all &&
                  selection.length > maxGroupedAlbums &&
                  selection.every((item) => combinesEntries(item.module)) && (
                    <span id="group-limit">Group up to {maxGroupedAlbums} albums at a time.</span>
                  )}
                <button
                  onClick={() => {
                    setSelection([]);
                    setAll(undefined);
                    setExclusions([]);
                  }}
                >
                  Clear selection
                </button>
              </div>
            )}
            {/* Queue mode: the entry page, one entry at a time, in this list's order and under these filters. */}
            {entries.items.length > 0 && (
              <button
                className="review-work-through"
                onClick={() => {
                  const first = entries.items[0];
                  onOpenEntry(
                    first.id,
                    first.collection_id,
                    startQueue(
                      { collection, search, reason, system, intake },
                      polish ? 'polish' : 'needs',
                    ),
                  );
                }}
              >
                Work through these one at a time
              </button>
            )}
            {entries.items.length > 0 && !all && (
              <button
                className="review-select-all"
                onClick={() => {
                  setAll({
                    collection_id: collection || null,
                    search,
                    reason: (reasonFilter.code || null) as S['MetadataCareQuery']['reason'],
                    module: reasonFilter.module || null,
                    level: null,
                    needs_attention: true,
                    setup_system: system || null,
                    intake_id: intake || null,
                    include_polish: polish,
                    cursor: null,
                    limit: null,
                  });
                  setExclusions([]);
                  setSelection([]);
                }}
              >
                Select all matching entries
              </button>
            )}
            {/* One list: an import that never became an entry is its own row, first;
       every other import's trouble is a reason on its entry's row. */}
            <div className="care-rows" aria-busy={entries.loading || problems.loading}>
              {problems.items.map((summary) => (
                <IngestRow
                  key={summary.import_id}
                  summary={summary}
                  selected={ingestId === summary.import_id}
                  onOpen={() => openImport(summary)}
                  action={rowFixes(summary.reasons ?? [], '', summary.collection_id)}
                />
              ))}
              {!problems.more &&
                entries.items.map((row, index) => {
                  const nice = polish && niceToHaveOnly(row.reasons);
                  return (
                    <React.Fragment key={row.id}>
                      {nice &&
                        (index === 0 || !niceToHaveOnly(entries.items[index - 1].reasons)) && (
                          <h3 className="review-divider">Nice-to-haves</h3>
                        )}
                      <div
                        className={`review-row ${itemId === row.id ? 'selected' : ''} ${nice ? 'nice-to-have' : ''}`}
                      >
                        <label className="review-select">
                          <input
                            type="checkbox"
                            aria-label={`Select ${row.title}`}
                            checked={
                              all
                                ? !exclusions.includes(row.id)
                                : selection.some((value) => value.id === row.id)
                            }
                            onChange={(event) => {
                              ticked.current = row.id;
                              if (all)
                                setExclusions((current) =>
                                  event.target.checked
                                    ? current.filter((id) => id !== row.id)
                                    : [...current, row.id],
                                );
                              else
                                setSelection((current) =>
                                  event.target.checked
                                    ? [...current, row]
                                    : current.filter((value) => value.id !== row.id),
                                );
                            }}
                          />
                        </label>
                        <button
                          className="review-row-main care-row"
                          data-item-id={row.id}
                          aria-current={itemId === row.id ? 'true' : undefined}
                          onClick={() => openPanel(row)}
                        >
                          <Cover item={row} />
                          <span className="row-text">
                            <strong>{row.title}</strong>
                            <small>{row.subtitle || noDetails(row)}</small>
                            {settling(row) ? (
                              <small>
                                {!identifying(row)
                                  ? 'Updating'
                                  : row.matching!.phase === 'queued'
                                    ? 'Queued'
                                    : 'Identifying'}
                              </small>
                            ) : (
                              <ReasonChips reasons={row.reasons} />
                            )}
                          </span>
                        </button>
                        {/* The open row's fixes are in its panel, so they aren't offered twice. */}
                        {!settling(row) &&
                          itemId !== row.id &&
                          rowFixes(row.reasons, row.module, row.collection_id, row)}
                        <div className="review-action review-row-open">
                          <button
                            type="button"
                            className="link-button"
                            aria-label={`Open the entry page for ${row.title}`}
                            onClick={() => openEntryPage(row)}
                          >
                            Open the entry page
                          </button>
                        </div>
                      </div>
                    </React.Fragment>
                  );
                })}
            </div>
            {!entries.items.length &&
              !problems.items.length &&
              !entries.loading &&
              !problems.loading && (
                <p className="review-empty">
                  {filtersOn
                    ? 'Nothing here matches these filters.'
                    : polish
                      ? 'Nothing needs you, and nothing could be better.'
                      : 'Nothing needs you right now.'}
                </p>
              )}
            {problems.more ? (
              <AutoMore
                more
                loading={problems.loading}
                onMore={problems.loadMore}
                shown={problems.items.length}
                label="rows"
              />
            ) : (
              <AutoMore
                more={entries.more}
                loading={entries.loading}
                onMore={entries.loadMore}
                shown={entries.items.length + problems.items.length}
                label="rows"
              />
            )}
          </section>
        )}
        {tab === 'progress' && (
          <section className="review-group" aria-label="Working">
            {running.items.map((summary) => (
              <IngestRow
                key={summary.import_id}
                summary={summary}
                selected={ingestId === summary.import_id}
                onOpen={() => openImport(summary)}
              />
            ))}
            {!running.items.length && !running.loading && (
              <p className="review-empty">Nothing is importing right now.</p>
            )}
            <AutoMore
              more={running.more}
              loading={running.loading}
              onMore={running.loadMore}
              shown={running.items.length}
              label="imports"
            />
          </section>
        )}
        {tab === 'added' && (
          <section className="review-group" aria-label="Done recently">
            {added.items.map((entry) => (
              <div key={entry.id} className="review-row">
                <button
                  className="review-row-main"
                  onClick={() => onOpenEntry(entry.id, entry.collection_id)}
                >
                  {entry.artwork ? (
                    <img
                      alt=""
                      src={`/api/v1/collections/${entry.collection_id}/assets/${entry.artwork.id}/thumbnail`}
                    />
                  ) : (
                    <span className="care-cover-empty" aria-hidden="true">
                      ♪
                    </span>
                  )}
                  <span className="row-text">
                    <strong>{entry.title}</strong>
                    <small>
                      {[
                        entry.subtitle,
                        `${entry.imports} ${entry.imports === 1 ? 'import' : 'imports'}`,
                        new Date(entry.finished_at).toLocaleString(),
                      ]
                        .filter(Boolean)
                        .join(' · ')}
                    </small>
                  </span>
                </button>
                <button
                  className="review-action"
                  onClick={() => onOpenEntry(entry.id, entry.collection_id)}
                >
                  Open
                </button>
              </div>
            ))}
            {!added.items.length && !added.loading && (
              <p className="review-empty">Nothing has been added yet.</p>
            )}
            <AutoMore
              more={added.more}
              loading={added.loading}
              onMore={added.loadMore}
              shown={added.items.length}
              label="entries"
            />
          </section>
        )}
      </div>
      {itemId && (
        <section
          className="care-review review-entry-panel"
          aria-label="Review selected entry"
          tabIndex={-1}
        >
          {selected?.id === itemId ? (
            <ReviewEntryPanel
              key={selected.id}
              item={selected}
              rowReasons={entries.items.find((row) => row.id === selected.id)?.reasons ?? []}
              userId={userId}
              collectionTypes={collectionTypes}
              canAdminister={!!canAdminister}
              onBack={() => onQuery({ item: '' })}
              onOpenEntryPage={(place) =>
                onOpenEntry(selected.id, selected.collection_id, undefined, place)
              }
              onShow={(id) => onQuery({ item: id })}
              onRemove={() => setRemoval(selected)}
              onOpenSettings={(section) => onOpenSettings?.(section, selected.collection_id)}
              onOpenWork={onOpenWork}
              onChanged={(item) => {
                setSelected(item);
                onChanged();
                rowDone();
              }}
              onSessionExpired={onSessionExpired}
            />
          ) : (
            <>
              <button className="care-return" onClick={() => onQuery({ item: '' })}>
                Back to the list
              </button>
              {detailError ? (
                <p role="alert" className="notice error">
                  {detailError}
                </p>
              ) : (
                <p role="status">Loading entry…</p>
              )}
            </>
          )}
        </section>
      )}
      {ingestId && !itemId && (
        <section className="care-review" aria-label="Selected import" tabIndex={-1}>
          <button className="care-return" onClick={() => leave(() => onQuery({ ingest: '' }))}>
            Back to the list
          </button>
          <GuidedIngest
            key={ingestId}
            initialImportId={ingestId}
            collectionId={collection}
            busy={busy}
            setBusy={setBusy}
            onPublished={() => {
              onChanged();
              setRevision((v) => v + 1);
            }}
            onError={fail}
          />
        </section>
      )}
      {removal && (
        <RemoveEntryDialog
          key={removal.id}
          item={removal}
          onClose={() => setRemoval(undefined)}
          onSessionExpired={onSessionExpired}
          onDone={({ removed, kept, freed, later }) => {
            const entry = removal;
            setRemoval(undefined);
            if (!kept && itemId === entry.id) onQuery({ item: '' });
            setRemovalNotice(
              kept
                ? {
                    text: `Deleted the files of “${entry.title}”${afterDeleting({ freed, later })} The entry stays.`,
                  }
                : freed !== undefined
                  ? {
                      text: `Deleted “${entry.title}” permanently${afterDeleting({ freed, later })}`,
                    }
                  : removed
                    ? {
                        text: `Removed “${entry.title}”. It’s listed under Removed entries in the Library, where you can restore it or delete it permanently.`,
                        removed,
                      }
                    : undefined,
            );
            setRevision((value) => value + 1);
          }}
        />
      )}
    </section>
  );
}
