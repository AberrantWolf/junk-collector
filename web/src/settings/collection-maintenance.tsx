import { SearchInput } from '../shared/search-input';
import React, {
  useEffect,
  useRef,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
} from '@collector/runtime';
import type { components } from '../generated/api';
import BulkReview from '../review/bulk-library-review';

// Settings → This collection → Maintenance: inspect metadata coverage across
// the collection, filter entries, select individual entries or all matching
// entries, and launch bulk MusicBrainz refreshes or lookups via the shared
// BulkLibrary pipeline. Ships in collection-access.js.

type S = components['schemas'];
type Collection = S['PresentedCollection'];
type Row = S['MetadataCareEntry'];
type CoverageSummary = S['MetadataCoverageSummary'];
type FreshnessFilter = S['MetadataFreshnessFilter'];
type BatchMode = S['MetadataBatchMode'];

function formatUpdatedDate(iso?: string | null): string {
  if (!iso) return '';
  const parsed = new Date(iso);
  if (Number.isNaN(parsed.getTime())) return '';
  return parsed.toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: 'numeric' });
}

function rowStatusText(row: Row): string {
  const updated = formatUpdatedDate(row.musicbrainz_updated_at);
  const parts: string[] = [];
  if (row.musicbrainz_matched) {
    const base = row.musicbrainz_details_fetched ? 'Matched' : 'Missing credits/dates';
    parts.push(updated ? `${base} · updated ${updated}` : base);
  } else {
    parts.push('Unmatched');
  }
  if (row.has_discogs_credits) parts.push('Discogs credits');
  else if (row.has_discogs_link) parts.push('Discogs link ready');
  return parts.join(' · ');
}

export default function CollectionMaintenance({
  collection,
  onSessionExpired,
}: {
  collection: Collection;
  onSessionExpired: () => void;
}) {
  const isMusic = collection.supports_listening;
  const [status, setStatus] = useState<FreshnessFilter>(isMusic ? 'missing_details' : 'all');
  const [search, setSearch] = useState('');
  const [summary, setSummary] = useState<CoverageSummary>();
  const [summaryError, setSummaryError] = useState('');

  const [rows, setRows] = useState<Row[]>([]);
  const [nextCursor, setNextCursor] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadingMore, setLoadingMore] = useState(false);
  const [listError, setListError] = useState('');

  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [allMatching, setAllMatching] = useState(false);
  const [exclusions, setExclusions] = useState<string[]>([]);
  const [acquireArtwork, setAcquireArtwork] = useState(false);

  const [batchId, setBatchId] = useState<string>();
  const [actionBusy, setActionBusy] = useState(false);
  const [actionError, setActionError] = useState('');
  const [refreshTick, setRefreshTick] = useState(0);

  const loadMoreController = useRef<AbortController | null>(null);
  const queryGeneration = useRef(0);

  function fail(e: unknown, report: (message: string) => void) {
    if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
    else report(requestErrorMessage(e));
  }

  // Reset status filter when switching between music and non-music collections.
  useEffect(() => {
    setStatus(collection.supports_listening ? 'missing_details' : 'all');
    setSearch('');
    setBatchId(undefined);
    setActionError('');
  }, [collection.id, collection.supports_listening]);

  // Clear selection whenever the collection or active filter changes.
  useEffect(() => {
    setSelectedIds([]);
    setAllMatching(false);
    setExclusions([]);
    setActionError('');
  }, [collection.id, status, search]);

  // Load MusicBrainz coverage summary strip for music collections.
  useEffect(() => {
    if (!isMusic) {
      setSummary(undefined);
      setSummaryError('');
      return;
    }
    const controller = new AbortController();
    setSummaryError('');
    api<CoverageSummary>(`/collections/${collection.id}/maintenance/metadata-summary`, {
      signal: controller.signal,
      operation: 'Read metadata coverage summary',
    })
      .then((value) => {
        if (!controller.signal.aborted) setSummary(value);
      })
      .catch((e) => {
        if (!controller.signal.aborted) fail(e, setSummaryError);
      });
    return () => controller.abort();
  }, [collection.id, isMusic, refreshTick]);

  function listPath(cursor: string | null): string {
    const q = new URLSearchParams();
    q.set('collection_id', collection.id);
    q.set('needs_attention', 'false');
    q.set('limit', '50');
    if (isMusic) q.set('metadata_status', status);
    const trimmed = search.trim();
    if (trimmed) q.set('search', trimmed);
    if (cursor) q.set('cursor', cursor);
    return `/library-care/metadata?${q}`;
  }

  // Load first page of matching entries.
  useEffect(() => {
    const controller = new AbortController();
    loadMoreController.current?.abort();
    loadMoreController.current = null;
    const generation = ++queryGeneration.current;
    setLoading(true);
    setLoadingMore(false);
    setListError('');
    api<S['Page_MetadataCareEntry']>(listPath(null), {
      signal: controller.signal,
      operation: 'Read maintenance entries',
    })
      .then((page) => {
        if (controller.signal.aborted || generation !== queryGeneration.current) return;
        setRows(page.items);
        setNextCursor(page.next_cursor ?? null);
      })
      .catch((e) => {
        if (!controller.signal.aborted && generation === queryGeneration.current)
          fail(e, setListError);
      })
      .finally(() => {
        if (!controller.signal.aborted && generation === queryGeneration.current) setLoading(false);
      });
    return () => {
      controller.abort();
      loadMoreController.current?.abort();
    };
  }, [collection.id, isMusic, status, search, refreshTick]);

  async function loadMore() {
    if (!nextCursor || loadingMore) return;
    loadMoreController.current?.abort();
    const controller = new AbortController();
    loadMoreController.current = controller;
    const generation = queryGeneration.current;
    setLoadingMore(true);
    setListError('');
    try {
      const page = await api<S['Page_MetadataCareEntry']>(listPath(nextCursor), {
        signal: controller.signal,
        operation: 'Read more maintenance entries',
      });
      if (controller.signal.aborted || generation !== queryGeneration.current) return;
      setRows((current) => {
        const seen = new Set(current.map((row) => row.id));
        return [...current, ...page.items.filter((row) => !seen.has(row.id))];
      });
      setNextCursor(page.next_cursor ?? null);
    } catch (e) {
      if (!controller.signal.aborted && generation === queryGeneration.current)
        fail(e, setListError);
    } finally {
      if (!controller.signal.aborted && generation === queryGeneration.current)
        setLoadingMore(false);
    }
  }

  function isRowSelected(id: string): boolean {
    return allMatching ? !exclusions.includes(id) : selectedIds.includes(id);
  }

  function toggleRow(id: string) {
    if (allMatching) {
      setExclusions((current) =>
        current.includes(id) ? current.filter((item) => item !== id) : [...current, id],
      );
    } else {
      setSelectedIds((current) =>
        current.includes(id) ? current.filter((item) => item !== id) : [...current, id],
      );
    }
  }

  function selectAllVisible() {
    setAllMatching(false);
    setExclusions([]);
    setSelectedIds(rows.map((row) => row.id));
  }

  function selectAllMatching() {
    setAllMatching(true);
    setExclusions([]);
    setSelectedIds([]);
  }

  function clearSelection() {
    setAllMatching(false);
    setExclusions([]);
    setSelectedIds([]);
  }

  const hasSelection = allMatching || selectedIds.length > 0;
  const selectionSummary = allMatching
    ? exclusions.length > 0
      ? `All matching entries selected (${exclusions.length} excluded)`
      : 'All matching entries selected'
    : selectedIds.length > 0
      ? `${selectedIds.length} ${selectedIds.length === 1 ? 'entry' : 'entries'} selected`
      : 'No entries selected';

  function openEntry(item: string, itemCollection = collection.id) {
    window.dispatchEvent(
      new CustomEvent('collector-open-entry', { detail: { item, collection: itemCollection } }),
    );
  }

  async function startBatch(mode: BatchMode) {
    if (!hasSelection || actionBusy) return;
    setActionBusy(true);
    setActionError('');
    try {
      const selection: S['LibrarySelection'] = allMatching
        ? {
            selection: 'all_matching',
            query: {
              collection_id: collection.id,
              search: search.trim(),
              needs_attention: false,
              include_polish: false,
              metadata_status: isMusic ? status : undefined,
              reason: null,
              cursor: null,
              limit: null,
            },
            exclusions,
          }
        : {
            selection: 'explicit',
            items: selectedIds,
          };
      const result = await api<S['BulkLibrarySummary']>('/bulk-library/preview', {
        method: 'POST',
        body: JSON.stringify({
          kind: 'metadata',
          metadata_mode: mode,
          ...(mode === 'refresh_adopted' ? { acquire_artwork: acquireArtwork } : {}),
          selection,
          sources: {},
        }),
        operation:
          mode === 'refresh_adopted'
            ? 'Preview MusicBrainz metadata refresh'
            : mode === 'discogs_credits'
              ? 'Preview Discogs credits fetch'
              : 'Preview metadata lookup',
      });
      setBatchId(result.id);
    } catch (e) {
      fail(e, setActionError);
    } finally {
      setActionBusy(false);
    }
  }

  return (
    <div className="collection-maintenance">
      {isMusic && (
        <section aria-labelledby="maintenance-coverage">
          <h3 id="maintenance-coverage">MusicBrainz coverage</h3>
          {summaryError && (
            <p role="alert" className="notice error">
              {summaryError}
            </p>
          )}
          {summary ? (
            <div className="maintenance-summary" role="group" aria-label="Filter by coverage">
              <button
                type="button"
                className={`maintenance-stat${status === 'all' ? ' active' : ''}`}
                aria-pressed={status === 'all'}
                onClick={() => setStatus('all')}
              >
                <span className="maintenance-stat-value">{summary.total}</span>
                <span className="maintenance-stat-label">Total</span>
              </button>
              <button
                type="button"
                className={`maintenance-stat${status === 'matched_music_brainz' ? ' active' : ''}`}
                aria-pressed={status === 'matched_music_brainz'}
                onClick={() => setStatus('matched_music_brainz')}
              >
                <span className="maintenance-stat-value">{summary.matched_musicbrainz}</span>
                <span className="maintenance-stat-label">Matched on MusicBrainz</span>
              </button>
              <button
                type="button"
                className={`maintenance-stat${status === 'missing_details' ? ' active' : ''}`}
                aria-pressed={status === 'missing_details'}
                onClick={() => setStatus('missing_details')}
              >
                <span className="maintenance-stat-value">{summary.missing_details}</span>
                <span className="maintenance-stat-label">Missing credits/dates</span>
              </button>
              <button
                type="button"
                className={`maintenance-stat${status === 'unmatched' ? ' active' : ''}`}
                aria-pressed={status === 'unmatched'}
                onClick={() => setStatus('unmatched')}
              >
                <span className="maintenance-stat-value">{summary.unmatched}</span>
                <span className="maintenance-stat-label">Unmatched</span>
              </button>
              <button
                type="button"
                className={`maintenance-stat${status === 'has_discogs_link_not_fetched' ? ' active' : ''}`}
                aria-pressed={status === 'has_discogs_link_not_fetched'}
                onClick={() => setStatus('has_discogs_link_not_fetched')}
              >
                <span className="maintenance-stat-value">{summary.discogs_link_pending}</span>
                <span className="maintenance-stat-label">Discogs link ready</span>
              </button>
              <button
                type="button"
                className={`maintenance-stat${status === 'has_discogs_credits' ? ' active' : ''}`}
                aria-pressed={status === 'has_discogs_credits'}
                onClick={() => setStatus('has_discogs_credits')}
              >
                <span className="maintenance-stat-value">{summary.discogs_fetched}</span>
                <span className="maintenance-stat-label">Discogs credits</span>
              </button>
            </div>
          ) : (
            !summaryError && <p role="status">Loading coverage…</p>
          )}
        </section>
      )}

      <section aria-labelledby="maintenance-entries">
        <h3 id="maintenance-entries">Metadata refresh</h3>
        <p className="muted">
          {isMusic
            ? 'Filter entries, select the ones you want to update, and refresh their adopted MusicBrainz releases or search for new matches.'
            : 'Filter entries, select the ones you want to update, and run a metadata lookup.'}
        </p>

        <div className="maintenance-filters">
          <label>
            Search
            <SearchInput
              value={search}
              placeholder={isMusic ? 'Title or artist' : 'Title'}
              onChange={(e) => setSearch(e.target.value)}
              onClear={() => setSearch('')}
            />
          </label>
          {isMusic && (
            <label>
              Status
              <select value={status} onChange={(e) => setStatus(e.target.value as FreshnessFilter)}>
                <option value="missing_details">Missing credits/dates</option>
                <option value="matched_music_brainz">Matched on MusicBrainz</option>
                <option value="unmatched">Unmatched</option>
                <option value="has_discogs_link_not_fetched">Has Discogs link (not fetched)</option>
                <option value="has_discogs_credits">Has Discogs credits</option>
                <option value="all">All entries</option>
              </select>
            </label>
          )}
        </div>

        <div className="maintenance-actions">
          <div className="maintenance-selection-controls">
            <button
              type="button"
              disabled={rows.length === 0 || actionBusy}
              onClick={selectAllVisible}
            >
              Select all visible
            </button>
            <button
              type="button"
              disabled={rows.length === 0 || actionBusy}
              onClick={selectAllMatching}
            >
              Select all matching filter
            </button>
            {hasSelection && (
              <button type="button" disabled={actionBusy} onClick={clearSelection}>
                Clear selection
              </button>
            )}
            <span className="muted" role="status">
              {selectionSummary}
            </span>
          </div>

          {isMusic && (
            <label className="maintenance-artwork-toggle">
              <input
                type="checkbox"
                checked={acquireArtwork}
                disabled={actionBusy}
                onChange={(e) => setAcquireArtwork(e.target.checked)}
              />
              Also check for missing cover art when refreshing
            </label>
          )}

          <div className="maintenance-batch-buttons">
            {isMusic ? (
              <>
                <button
                  type="button"
                  className="primary"
                  disabled={!hasSelection || actionBusy}
                  onClick={() => void startBatch('refresh_adopted')}
                >
                  Refresh MusicBrainz metadata
                </button>
                <button
                  type="button"
                  disabled={!hasSelection || actionBusy}
                  onClick={() => void startBatch('lookup')}
                >
                  Search for MusicBrainz matches
                </button>
                <button
                  type="button"
                  disabled={!hasSelection || actionBusy || !summary?.discogs_configured}
                  title={
                    summary && !summary.discogs_configured
                      ? 'Discogs is not configured on this server.'
                      : undefined
                  }
                  onClick={() => void startBatch('discogs_credits')}
                >
                  Fetch Discogs credits
                </button>
              </>
            ) : (
              <button
                type="button"
                className="primary"
                disabled={!hasSelection || actionBusy}
                onClick={() => void startBatch('lookup')}
              >
                Look up metadata
              </button>
            )}
          </div>
        </div>

        {actionError && (
          <p role="alert" className="notice error">
            {actionError}
          </p>
        )}

        {batchId && (
          <div className="maintenance-batch">
            <BulkReview
              key={batchId}
              id={batchId}
              onOpen={(item, itemCollection) => openEntry(item, itemCollection)}
              onCompleted={() => setRefreshTick((value) => value + 1)}
              onSessionExpired={onSessionExpired}
            />
            <p>
              <button type="button" onClick={() => setBatchId(undefined)}>
                Hide batch
              </button>
            </p>
          </div>
        )}

        {listError && (
          <p role="alert" className="notice error">
            {listError}
          </p>
        )}

        {loading ? (
          <p role="status">Loading entries…</p>
        ) : rows.length === 0 ? (
          <p className="muted">No entries match this filter.</p>
        ) : (
          <>
            <ul className="striped-rows maintenance-list">
              {rows.map((row) => {
                const checked = isRowSelected(row.id);
                return (
                  <li key={row.id} className="maintenance-row">
                    <label className="maintenance-row-check">
                      <input
                        type="checkbox"
                        checked={checked}
                        disabled={actionBusy}
                        aria-label={`Select ${row.title}`}
                        onChange={() => toggleRow(row.id)}
                      />
                    </label>
                    <div className="maintenance-row-body">
                      <div className="maintenance-row-title">
                        <button
                          type="button"
                          className="link-button"
                          onClick={() => openEntry(row.id, row.collection_id)}
                        >
                          {row.title}
                        </button>
                        {row.subtitle && <span className="muted"> — {row.subtitle}</span>}
                      </div>
                      {isMusic && (
                        <div className="muted maintenance-row-status">{rowStatusText(row)}</div>
                      )}
                    </div>
                  </li>
                );
              })}
            </ul>
            {nextCursor && (
              <p>
                <button type="button" disabled={loadingMore} onClick={() => void loadMore()}>
                  {loadingMore ? 'Loading more…' : 'Show more'}
                </button>
              </p>
            )}
          </>
        )}
      </section>
    </div>
  );
}
