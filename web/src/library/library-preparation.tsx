import { useBrowseScrollRestore, type BrowseRestore } from '../shell/browse-scroll-restore';
import MoreButton from '../shared/more-button';
import React, {
  useEffect,
  useRef,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
} from '@collector/runtime';
import type { components } from '../generated/api';
import ExtraFormats from '../entry/extra-formats';
import BulkReview, { type Summary } from '../review/bulk-library-review';
import {
  PreparationFormat,
  conversionProfile,
  preparationPreset,
  preparationQuery,
  profileLabel,
  type PreparationPreset,
} from '../shared/audio-profiles';
import SavedFormats from '../entry/saved-formats';

type S = components['schemas'];
type Entry = S['PreparationCareEntry'];
type Page = S['PreparationCarePage'];
type Selection = {
  selected: string[];
  all: boolean;
  exclusions: string[];
  sources: Record<string, string[]>;
};
const emptySelection: Selection = { selected: [], all: false, exclusions: [], sources: {} };
const endpoint = '/library-care/music-preparation';

export type Props = {
  restore: BrowseRestore;
  navigationRevision: number;
  pages: number;
  onMore: () => void;
  userId: string;
  collection: string;
  search: string;
  attention: boolean;
  preset: PreparationPreset;
  itemId: string;
  batchId: string;
  onQuery: (v: {
    item?: string;
    batch?: string;
    attention?: boolean;
    collection?: string;
    preparationPreset?: PreparationPreset;
  }) => void;
  onChanged: () => void;
  onSessionExpired: () => void;
};

export default function Preparation({
  restore,
  navigationRevision,
  pages,
  onMore,
  userId,
  collection,
  search,
  attention,
  preset,
  itemId,
  batchId,
  onQuery,
  onChanged,
  onSessionExpired,
}: Props) {
  const scope = JSON.stringify([userId, collection, search, attention, preset]);
  const draftKey = `collector:preparation-selection:${userId}`;
  const [draft, setDraft] = useState<{ key: string; value: Selection }>();
  const selection = draft?.key === scope ? draft.value : emptySelection;
  const [list, setList] = useState<{
    scope: string;
    rows: Entry[];
    cursor?: string | null;
    state: Page['summary_state'];
  }>();
  const [item, setItem] = useState<S['PresentedItem']>();
  const [error, setError] = useState('');
  const [listError, setListError] = useState('');
  const [loading, setLoading] = useState(true);
  const [starting, setStarting] = useState(false);
  const [reload, setReload] = useState(0);
  const [mode, setMode] = useState<'saved' | 'add'>('saved');
  // An album opened from Saved formats returns there once it closes, by any
  // route including the browser's Back button.
  const [openedFromSaved, setOpenedFromSaved] = useState(false);
  // Opened at an album or batch from elsewhere (Activity, Review): its Back
  // button leads to the preparation results, not Saved formats.
  useEffect(() => {
    if ((itemId || batchId) && !openedFromSaved) setMode('add');
  }, [itemId, batchId]);
  const albumShown = useRef(false);
  useEffect(() => {
    if (itemId) {
      albumShown.current = true;
      return;
    }
    if (albumShown.current && openedFromSaved) {
      setMode('saved');
      setOpenedFromSaved(false);
    }
    albumShown.current = false;
  }, [itemId, openedFromSaved]);
  const lastRevision = useRef('');
  const startRequest = useRef<AbortController | null>(null);
  const startReceipt = useRef<{ body: string; key: string } | undefined>(undefined);
  const callbacks = useRef({ onSessionExpired, onChanged, onQuery });
  callbacks.current = { onSessionExpired, onChanged, onQuery };
  const profile = conversionProfile(preset);
  const label = profileLabel(profile);
  const rows = list?.scope === scope ? list.rows : [];
  const current = list?.scope === scope ? list : undefined;

  function fail(e: unknown) {
    if (isApiRequestError(e) && e.code === 'unauthenticated') callbacks.current.onSessionExpired();
    else setError(requestErrorMessage(e));
  }
  function updateSelection(change: (value: Selection) => Selection) {
    setDraft((current) => ({
      key: scope,
      value: change(current?.key === scope ? current.value : emptySelection),
    }));
  }
  useEffect(() => {
    try {
      const saved = JSON.parse(sessionStorage.getItem(draftKey) || 'null');
      setDraft(
        saved?.key === scope
          ? saved
          : { key: scope, value: { ...emptySelection, sources: saved?.value?.sources || {} } },
      );
    } catch {
      setDraft({ key: scope, value: emptySelection });
    }
  }, [scope, draftKey]);
  useEffect(() => () => startRequest.current?.abort(), [scope, itemId, batchId]);
  useEffect(() => {
    if (draft?.key === scope)
      try {
        sessionStorage.setItem(draftKey, JSON.stringify(draft));
      } catch {}
  }, [draft, draftKey, scope]);

  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    let timer: ReturnType<typeof setTimeout>;
    let loaded = false;
    async function load() {
      let next: string | null = null;
      let state: Page['summary_state'] = 'pending';
      let revision = '';
      const found: Entry[] = [];
      for (let n = 0; n < pages; n++) {
        const params = new URLSearchParams(preparationQuery(preset));
        params.set('search', search);
        params.set('needs_attention', String(attention));
        params.set('limit', '50');
        if (collection) params.set('collection_id', collection);
        if (next) params.set('cursor', next);
        const page: Page = await api(`${endpoint}?${params}`, { signal });
        signal.throwIfAborted();
        found.push(...page.items);
        next = page.next_cursor ?? null;
        state = page.summary_state;
        revision = page.catalog_revision;
        if (!next) break;
      }
      setList({ scope, rows: found, cursor: next, state });
      lastRevision.current = revision;
      loaded = true;
    }
    async function poll() {
      try {
        if (
          !loaded ||
          (await api<string>(`${endpoint}/revision`, { signal })) !== lastRevision.current
        ) {
          await load();
        }
        if (!signal.aborted) setListError('');
      } catch (e) {
        if (signal.aborted) return;
        loaded = false;
        if (isApiRequestError(e) && e.code === 'unauthenticated')
          callbacks.current.onSessionExpired();
        else if (!isApiRequestError(e) || e.status !== 409) setListError(requestErrorMessage(e));
      } finally {
        if (!signal.aborted) {
          setLoading(false);
          timer = setTimeout(poll, 1500);
        }
      }
    }
    setLoading(true);
    setError('');
    setListError('');
    void poll();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [scope, reload, pages]);

  useBrowseScrollRestore(
    restore,
    !itemId && !batchId && !loading && !!rows.length,
    navigationRevision,
    true,
  );
  useEffect(() => {
    if (!itemId) return;
    const controller = new AbortController();
    api<S['PresentedItem']>(`/items/${itemId}`, { signal: controller.signal })
      .then((value) => {
        if (!controller.signal.aborted) setItem(value);
      })
      .catch((e) => {
        if (!controller.signal.aborted) fail(e);
      });
    return () => controller.abort();
  }, [itemId, reload]);
  useEffect(() => {
    if (itemId || batchId)
      document.querySelector<HTMLElement>('.care-review')?.focus({ preventScroll: true });
  }, [itemId, batchId]);

  async function start() {
    const controller = new AbortController();
    startRequest.current = controller;
    setStarting(true);
    setError('');
    const query = {
      collection_id: collection || null,
      search,
      needs_attention: attention,
      reason: null,
      cursor: null,
      limit: null,
    };
    const sources = selection.all
      ? selection.sources
      : Object.fromEntries(
          selection.selected.flatMap((id) =>
            selection.sources[id]?.length ? [[id, selection.sources[id]]] : [],
          ),
        );
    const body = JSON.stringify({
      profile,
      selection: selection.all
        ? { selection: 'all_matching', query, exclusions: selection.exclusions }
        : { selection: 'explicit', items: selection.selected },
      sources,
    });
    if (startReceipt.current?.body !== body)
      startReceipt.current = { body, key: crypto.randomUUID() };
    try {
      const result = await api<Summary>('/bulk-library/music-preparation', {
        method: 'POST',
        signal: controller.signal,
        headers: { 'Idempotency-Key': startReceipt.current.key },
        body,
      });
      if (!controller.signal.aborted) {
        startReceipt.current = undefined;
        callbacks.current.onQuery({ batch: result.id, item: '' });
      }
    } catch (e) {
      if (!controller.signal.aborted) fail(e);
    } finally {
      if (startRequest.current === controller) setStarting(false);
    }
  }
  function toggle(id: string, on: boolean) {
    updateSelection((value) =>
      value.all
        ? {
            ...value,
            exclusions: on ? value.exclusions.filter((x) => x !== id) : [...value.exclusions, id],
          }
        : {
            ...value,
            selected: on ? [...value.selected, id] : value.selected.filter((x) => x !== id),
          },
    );
  }
  // The list of extra formats is the default view; making new ones is one action in it.
  if (mode === 'saved' && !itemId && !batchId)
    return (
      <SavedFormats
        collection={collection}
        search={search}
        onOpenAlbum={(item) => {
          setMode('add');
          setOpenedFromSaved(true);
          onQuery({ item });
        }}
        onAddFormat={() => {
          setOpenedFromSaved(false);
          setMode('add');
        }}
        onSessionExpired={onSessionExpired}
      />
    );
  return (
    <section
      className={`care-workspace ${itemId || batchId ? 'care-review-open' : ''}`}
      aria-label="Make extra formats"
    >
      <button
        className="care-return"
        onClick={() => {
          setMode('saved');
          onQuery({ item: '', batch: '' });
        }}
      >
        Back to extra formats
      </button>
      <div className="care-list">
        {!itemId && (
          <PreparationFormat
            value={preset}
            disabled={starting}
            onChange={(preparationPreset) => onQuery({ preparationPreset, item: '', batch: '' })}
          />
        )}
        <label>
          Show
          <select
            aria-label="Show"
            value={attention ? 'missing' : 'all'}
            disabled={starting}
            onChange={(e) =>
              onQuery({ attention: e.target.value === 'missing', item: '', batch: '' })
            }
          >
            <option value="missing">Albums without {label}</option>
            <option value="all">All music albums</option>
          </select>
        </label>
        {error && (
          <p role="alert" className="notice error">
            {error}
          </p>
        )}
        {listError && (
          <p role="alert" className="notice error">
            {listError}{' '}
            <button onClick={() => setReload((v) => v + 1)}>Retry loading albums</button>
          </p>
        )}
        <div className="care-selection">
          <strong>
            {selection.all
              ? 'All matching results'
              : `${selection.selected.length} albums selected`}
            {selection.all && selection.exclusions.length
              ? ` · ${selection.exclusions.length} excluded`
              : ''}
          </strong>
          <button
            disabled={starting || !rows.length || (attention && current?.state !== 'ready')}
            onClick={() =>
              updateSelection((v) => ({ ...v, all: true, selected: [], exclusions: [] }))
            }
          >
            Select all matching results
          </button>
          <button
            disabled={
              starting ||
              loading ||
              (selection.all && attention && current?.state !== 'ready') ||
              (!selection.all && !selection.selected.length)
            }
            className="primary"
            onClick={() => void start()}
          >
            {starting ? 'Starting…' : `Make ${label} extra formats`}
          </button>
          <button
            disabled={starting}
            onClick={() =>
              updateSelection((v) => ({ ...v, selected: [], all: false, exclusions: [] }))
            }
          >
            Clear selection
          </button>
        </div>
        {rows.map(({ item: i, readiness }) => (
          <div className="care-selectable-row" key={i.id}>
            <input
              type="checkbox"
              aria-label={`Select ${i.title}`}
              checked={
                selection.all
                  ? !selection.exclusions.includes(i.id)
                  : selection.selected.includes(i.id)
              }
              disabled={starting}
              onChange={(e) => toggle(i.id, e.target.checked)}
            />
            <button
              className="care-row"
              data-item-id={i.id}
              onClick={() => onQuery({ item: i.id, batch: '' })}
            >
              {i.artwork ? (
                <img
                  loading="lazy"
                  src={`/api/v1/collections/${i.collection_id}/assets/${i.artwork.id}/thumbnail`}
                  alt={i.artwork.alt_text || `${i.title} cover`}
                />
              ) : (
                <span className="care-cover-empty">◇</span>
              )}
              <span>
                <strong>{i.title}</strong>
                {readiness ? (
                  <small>
                    {readiness.tracks} {readiness.incomplete_coverage ? 'known ' : ''}tracks ·{' '}
                    {readiness.ready} ready
                    {readiness.incomplete_coverage ? ' · some tracks unknown' : ''}
                    {readiness.preparing > 0 ? ` · ${readiness.preparing} being made` : ''}
                  </small>
                ) : (
                  <small>Updating…</small>
                )}
              </span>
            </button>
          </div>
        ))}
        {!rows.length && !loading && !error && !listError && current?.state === 'ready' && (
          <p>No matching albums.</p>
        )}
        {current?.cursor && (
          <MoreButton
            loading={loading}
            loadingText="Loading albums…"
            disabled={starting}
            onClick={onMore}
          >
            More albums
          </MoreButton>
        )}
        {loading && <p role="status">Loading albums…</p>}
        {!loading && current && current.state !== 'ready' && (
          <p role="status">{current.state === 'retrying' ? 'Retrying…' : 'Updating…'}</p>
        )}
      </div>
      {batchId ? (
        <div>
          <button className="care-return" onClick={() => onQuery({ batch: '' })}>
            Back to the album list
          </button>
          <BulkReview
            key={batchId}
            id={batchId}
            onOpen={(item, collection, _kind, profile) =>
              onQuery({
                item,
                collection,
                batch: '',
                preparationPreset: preparationPreset(
                  profile?.codec === 'opus' ? String(profile.bitrate_kbps) : null,
                ),
              })
            }
            onChanged={onChanged}
            onSessionExpired={onSessionExpired}
          />
        </div>
      ) : (
        itemId && (
          <section className="care-review" tabIndex={-1} aria-label="Album extra formats">
            <button className="care-return" onClick={() => onQuery({ item: '' })}>
              Back to the album list
            </button>
            {item?.id === itemId ? (
              <>
                <h2>{item.title}</h2>
                <section aria-label="Extra formats">
                  <ExtraFormats
                    key={item.id}
                    item={item}
                    sources={selection.sources[item.id]}
                    onSources={(sources) =>
                      updateSelection((v) => ({
                        ...v,
                        sources: { ...v.sources, [item.id]: sources },
                      }))
                    }
                    onChanged={(saved) => {
                      setItem(saved);
                      callbacks.current.onChanged();
                    }}
                    onSessionExpired={onSessionExpired}
                  />
                </section>
              </>
            ) : (
              <p role="status">Opening album…</p>
            )}
          </section>
        )
      )}
    </section>
  );
}
