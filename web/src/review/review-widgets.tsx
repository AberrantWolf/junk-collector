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
export type S = components['schemas'];
export type Item = S['PresentedItem'];
export type Row = S['MetadataCareEntry'];
export type CollectionType = S['ModuleDescriptor'];
export type Ingest = S['IngestSummary'];
export type Counts = S['ReviewCounts'];
export type Page<T> = { items: T[]; next_cursor: string | null };
export const shownTabs = ['needs', 'progress', 'added'] as const;
export type ReasonGroup = S['ReviewReasonGroup'];
export function toRow(item: Item): Row {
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
export const combinesEntries = (module: string) => !!collectionType(module).albumGroups;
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
export type Query = {
  reason?: string;
  system?: string;
  tab?: string;
  intake?: string;
  ingest?: string;
  group?: string;
  item?: string;
};
export function Cover({ item }: { item: Item | Row }) {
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
export type ReadReport = { failed: (error: unknown) => void; succeeded: () => void };
export function usePagedList<T>(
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

export function AutoMore({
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
export function ReasonFilter({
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

export function ReasonChips({ reasons }: { reasons: ReviewReasonView[] }) {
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
export const identifying = (row: Row) =>
  !!row.matching && ['queued', 'running', 'cancel_requested'].includes(row.matching.state);
export const settling = (row: Row) => identifying(row) || row.summary_state !== 'ready';
// The second line of a row with no subtitle names what is missing in the
// type's own words.
export const noDetails = (row: Row) => collectionType(row.module).noDetails;
// Entries waiting for a catalog (Review's counts list them by system): the
// type whose Settings section gives catalogs (the one that fixes
// `game_catalogs`) names the entries and the place. The registry is filled
// before Review draws, so this is looked up when it is drawn.
export function catalogWaitWords() {
  for (const type of knownCollectionTypes())
    for (const section of type.components.settings ?? [])
      if (section.fixes?.includes('game_catalogs'))
        return { noun: type.nouns.entry, place: `Settings → This collection → ${section.label}` };
  return { noun: collectionType(undefined).nouns.entry, place: 'Settings → This collection' };
}

export function IngestRow({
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
