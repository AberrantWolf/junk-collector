import React, {
  useEffect,
  useRef,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
  retainUnchanged,
} from '../shared/runtime';
import { startMusicTracks, MAX_MUSIC_QUEUE, type QueuedTrack } from '../player/music-queue';
import type { components } from '../generated/api';
type Summary = components['schemas']['CollectionListSummary'];
type View = components['schemas']['CollectionListView'];
type Entry = View['entries']['items'][number];
type Change = components['schemas']['CollectionListChange'];
type Props = {
  collection: string;
  listId: string;
  search: string;
  canEdit: boolean;
  onSelect: (id: string) => void;
  onEntry: (id: string) => void;
  onPrepare: (id: string) => void;
  onSessionExpired: () => void;
};
const status = (e: Entry) =>
  ({
    entry: '',
    available: 'Ready',
    preparing: 'Making an extra format',
    needs_preparation: 'Needs an extra format',
    source_unavailable: 'Original file missing',
    entry_removed: 'Entry removed',
    module_unavailable: 'Can’t play',
  })[e.availability.status];
export default function CollectionLists({
  collection,
  listId,
  search,
  canEdit,
  onSelect,
  onEntry,
  onPrepare,
  onSessionExpired,
}: Props) {
  const [lists, setLists] = useState<Summary[]>([]);
  const [cursor, setCursor] = useState<string | null>(null);
  const [view, setView] = useState<View>();
  const [name, setName] = useState('');
  const [rename, setRename] = useState('');
  const [deleting, setDeleting] = useState(false);
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');
  const [busy, setBusy] = useState(false);
  const [loading, setLoading] = useState(false);
  const [reload, setReload] = useState(0);
  const [pages, setPages] = useState(1);
  const reads = useRef(new AbortController());
  const commands = useRef(new AbortController());
  const request = useRef<{ path: string; body: string; key: string } | undefined>(undefined);
  const scope = `${collection}/${listId}/${search}`;
  const generation = useRef(scope);
  generation.current = scope;
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    const controller = new AbortController();
    commands.current = controller;
    setView(undefined);
    setLists([]);
    setCursor(null);
    setName('');
    setRename('');
    request.current = undefined;
    setError('');
    setNotice('');
    setDeleting(false);
    setBusy(false);
    setPages(1);
    return () => controller.abort();
  }, [scope]);
  async function loadView(signal: AbortSignal) {
    let cursor: string | null = null;
    let next: View | undefined;
    const entries: Entry[] = [];
    for (let page = 0; page < pages; page++) {
      const query = new URLSearchParams({ limit: '100' });
      if (cursor) query.set('cursor', cursor);
      const result = await api<View>(`/collections/${collection}/lists/${listId}?${query}`, {
        signal,
      });
      if (next && next.list.revision !== result.list.revision)
        throw new Error('The list changed while loading. Reload it.');
      next = result;
      entries.push(...result.entries.items);
      cursor = result.entries.next_cursor || null;
      if (!cursor) break;
    }
    return { ...next!, entries: { items: entries, next_cursor: cursor } };
  }
  function report(e: unknown) {
    if (isApiRequestError(e) && e.status === 401) onSessionExpired();
    else
      setError(
        isApiRequestError(e) && e.code === 'revision_conflict'
          ? 'This list was changed elsewhere. Reload it and try again.'
          : requestErrorMessage(
              e,
              'You no longer have access to this collection.',
              'You no longer have access to this collection.',
            ),
      );
  }
  useEffect(() => {
    reads.current.abort();
    const controller = new AbortController();
    reads.current = controller;
    let timer: ReturnType<typeof setTimeout>;
    setLoading(true);
    if (!collection) {
      setLoading(false);
      return;
    }
    async function load() {
      try {
        if (listId) {
          const next = await loadView(controller.signal);
          if (controller.signal.aborted) return;
          setView((current) => retainUnchanged(current, next));
        } else {
          const result = await api<{ items: Summary[]; next_cursor: string | null }>(
            `/collections/${collection}/lists?${new URLSearchParams({ search, limit: '50' })}`,
            { signal: controller.signal },
          );
          setLists(result.items);
          setCursor(result.next_cursor);
        }
        setLoading(false);
        if (listId) timer = setTimeout(load, 5000);
      } catch (e) {
        if (!controller.signal.aborted) {
          setLoading(false);
          if (isApiRequestError(e) && [401, 403, 404].includes(e.status)) setView(undefined);
          report(e);
        }
      }
    }
    void load();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [scope, reload, pages]);
  useEffect(() => {
    if (view) heading.current?.focus();
  }, [listId, !!view]);
  async function more() {
    if (!cursor) return;
    const token = scope;
    setLoading(true);
    try {
      const page = await api<{ items: Summary[]; next_cursor: string | null }>(
        `/collections/${collection}/lists?${new URLSearchParams({ search, cursor, limit: '50' })}`,
        { signal: commands.current.signal },
      );
      if (token !== generation.current) return;
      setLists((v) => [...v, ...page.items]);
      setCursor(page.next_cursor);
    } catch (e) {
      if (token === generation.current && !commands.current.signal.aborted) report(e);
    } finally {
      if (token === generation.current && !commands.current.signal.aborted) setLoading(false);
    }
  }
  async function mutate(change?: Change) {
    const token = scope;
    reads.current.abort();
    setBusy(true);
    setError('');
    try {
      const path = `/collections/${collection}/lists${change ? '/' + listId : ''}`;
      const body = JSON.stringify(
        change ? { expected_revision: view!.list.revision, change } : { name: name.trim() },
      );
      if (request.current?.path !== path || request.current?.body !== body)
        request.current = { path, body, key: crypto.randomUUID() };
      const saved = await api<Summary>(path, {
        method: change ? 'PUT' : 'POST',
        headers: { 'Idempotency-Key': request.current.key },
        body,
        signal: commands.current.signal,
      });
      if (token !== generation.current) return;
      request.current = undefined;
      if (change?.action === 'delete') {
        onSelect('');
        setNotice('List deleted.');
      } else if (!change) {
        setName('');
        onSelect(saved.id);
      } else {
        const next = await loadView(commands.current.signal);
        if (token !== generation.current) return;
        setView(next);
        setNotice('List saved.');
        setReload((v) => v + 1);
      }
    } catch (e) {
      if (token === generation.current && !commands.current.signal.aborted) report(e);
    } finally {
      if (token === generation.current && !commands.current.signal.aborted) {
        setBusy(false);
        setLoading(false);
      }
    }
  }
  async function play(shuffle = false, only?: Entry) {
    const token = scope;
    setBusy(true);
    setError('');
    try {
      const entries: Entry[] = [];
      let cursor: string | null = null;
      let revision: number | undefined;
      if (only) entries.push(only);
      else
        do {
          const query = new URLSearchParams({ limit: '100' });
          if (cursor) query.set('cursor', cursor);
          const result = await api<View>(`/collections/${collection}/lists/${listId}?${query}`, {
            signal: commands.current.signal,
          });
          if (revision !== undefined && revision !== result.list.revision)
            throw new Error('The playlist changed while loading. Try again.');
          revision = result.list.revision;
          entries.push(...result.entries.items);
          cursor = result.entries.next_cursor || null;
        } while (cursor);
      if (token !== generation.current) return;
      const playable: Omit<QueuedTrack, 'id'>[] = entries.flatMap((e) => {
        const saved = e.availability.status === 'available' ? e.availability : undefined;
        const row = e.audio;
        if (!e.item_id || !(saved || row?.can_stream_original)) return [];
        return [
          {
            itemId: e.item_id,
            collectionId: collection,
            album: e.album || e.title,
            artist: e.artist || undefined,
            title: e.title,
            position: e.track_position || e.position,
            representationId: saved?.representation_id || row!.source_representation_id,
            fileIndex: saved?.file_index ?? 0,
            mediaType: saved?.media_type || '',
            artwork: e.artwork || undefined,
            original: !!saved && (!row || saved.representation_id === row.source_representation_id),
            sourceId: row?.source_representation_id,
            sourcePosition: row?.track_position,
            seconds: row
              ? row.frame_count / (row.audio_format?.sample_rate || 44100) || undefined
              : undefined,
            opusBitrate: row?.profile?.codec === 'opus' ? row.profile.bitrate_kbps : undefined,
            liveOnly: !saved,
          },
        ];
      });
      if (!playable.length) throw new Error('No tracks in this playlist can play yet.');
      if (!startMusicTracks(playable, shuffle))
        throw new Error(
          `Playlists over ${MAX_MUSIC_QUEUE.toLocaleString('en')} tracks can’t be played.`,
        );
      const skipped = entries.length - playable.length;
      setNotice(
        `${shuffle ? 'Shuffle playing' : 'Playing'} ${playable.length} tracks.${skipped ? ` Skipped ${skipped} unavailable.` : ''}`,
      );
    } catch (e) {
      if (token === generation.current && !commands.current.signal.aborted) report(e);
    } finally {
      if (token === generation.current && !commands.current.signal.aborted) setBusy(false);
    }
  }
  function move(entry: Entry, delta: number) {
    if (!view) return;
    const i = view.entries.items.indexOf(entry);
    const before =
      delta < 0 ? view.entries.items[i - 1]?.id : view.entries.items[i + 2]?.id || null;
    void mutate({ action: 'move', entry_id: entry.id, before });
  }
  if (!collection)
    return (
      <section className="empty">
        <h2>Choose a collection</h2>
        <p>Lists belong to a collection. Choose one in the sidebar.</p>
      </section>
    );
  return (
    <section className="collection-lists" aria-label="Collection lists">
      {error && (
        <p role="alert" className="notice error">
          {error}
          <button
            onClick={() => {
              setError('');
              request.current = undefined;
              setReload((v) => v + 1);
            }}
          >
            Reload list
          </button>
        </p>
      )}
      {notice && (
        <p role="status" className="notice">
          {notice}
        </p>
      )}
      {loading && <p role="status">Loading lists…</p>}
      {!listId ? (
        <>
          {canEdit && (
            <form
              className="list-create"
              onSubmit={(e) => {
                e.preventDefault();
                void mutate();
              }}
            >
              <label>
                New list name
                <input
                  value={name}
                  maxLength={256}
                  onChange={(e) => setName(e.target.value)}
                  required
                />
              </label>
              <button className="primary" disabled={busy || !name.trim()}>
                Create list
              </button>
            </form>
          )}
          {!lists.length && !loading && !error && <p>No lists yet.</p>}
          {lists.map((list) => (
            <button className="collection-row" key={list.id} onClick={() => onSelect(list.id)}>
              <span className="row-text">
                <strong>{list.name}</strong>
                <small>
                  {list.entry_count}{' '}
                  {list.kind === 'music_tracks' ? 'tracks · Playlist' : 'entries'}
                </small>
              </span>
            </button>
          ))}
          {cursor && (
            <button disabled={loading} onClick={() => void more()}>
              More lists
            </button>
          )}
        </>
      ) : (
        <>
          <button onClick={() => onSelect('')}>Back to lists</button>
          {view && (
            <>
              <header className="list-title">
                <h2 ref={heading} tabIndex={-1}>
                  {view.list.name}
                </h2>
                <p>
                  {view.list.entry_count} {view.list.kind === 'music_tracks' ? 'tracks' : 'entries'}
                </p>
              </header>
              <div className="list-action-bar">
                {view.list.kind === 'music_tracks' && (
                  <>
                    <button
                      className="primary"
                      disabled={busy || !view.list.entry_count}
                      onClick={() => void play()}
                    >
                      Play playlist
                    </button>
                    <button
                      disabled={busy || !view.list.entry_count}
                      onClick={() => void play(true)}
                    >
                      Shuffle play
                    </button>
                  </>
                )}
                {canEdit && view.list.can_edit && (
                  <details>
                    <summary>List settings</summary>
                    <form
                      onSubmit={(e) => {
                        e.preventDefault();
                        void mutate({ action: 'rename', name: rename });
                      }}
                    >
                      <label>
                        Rename list
                        <input
                          value={rename}
                          placeholder={view.list.name}
                          maxLength={256}
                          onChange={(e) => setRename(e.target.value)}
                        />
                      </label>
                      <button disabled={busy || !rename.trim()}>Save name</button>
                    </form>
                    {deleting ? (
                      <>
                        <p>Delete “{view.list.name}”? The entries themselves are kept.</p>
                        <button disabled={busy} onClick={() => void mutate({ action: 'delete' })}>
                          Confirm delete list
                        </button>
                        <button onClick={() => setDeleting(false)}>Keep list</button>
                      </>
                    ) : (
                      <button onClick={() => setDeleting(true)}>Delete list</button>
                    )}
                  </details>
                )}
              </div>
              {!view.list.entry_count && <p>This list is empty.</p>}
              <ol className="saved-list-entries">
                {view.entries.items.map((entry, index) => (
                  <li key={entry.id} data-list-entry-id={entry.id} value={entry.position}>
                    {entry.artwork && (
                      <img
                        loading="lazy"
                        src={`/api/v1/collections/${collection}/assets/${entry.artwork}/thumbnail`}
                        alt=""
                      />
                    )}
                    <div className="row-text">
                      <strong>{entry.title}</strong>
                      {entry.album && (
                        <span>
                          {entry.album}
                          {entry.disc_position ? ` · Disc ${entry.disc_position}` : ''}
                          {entry.track_position ? ` · Track ${entry.track_position}` : ''}
                        </span>
                      )}
                      <small>{status(entry)}</small>
                      <div className="profile-actions">
                        {(entry.availability.status === 'available' ||
                          entry.audio?.can_stream_original) && (
                          <button disabled={busy} onClick={() => void play(false, entry)}>
                            Play track
                          </button>
                        )}
                        {entry.item_id && (
                          <button onClick={() => onEntry(entry.item_id!)}>Open entry</button>
                        )}
                        {canEdit &&
                          entry.item_id &&
                          ['needs_preparation', 'preparing'].includes(
                            entry.availability.status,
                          ) && (
                            <button onClick={() => onPrepare(entry.item_id!)}>
                              Make an extra format
                            </button>
                          )}
                      </div>
                    </div>
                    {canEdit && view.list.can_edit && (
                      <div className="list-entry-actions">
                        <button
                          aria-label={`Move ${entry.title} up`}
                          disabled={busy || index === 0}
                          onClick={() => move(entry, -1)}
                        >
                          ↑
                        </button>
                        <button
                          aria-label={`Move ${entry.title} down`}
                          disabled={
                            busy ||
                            entry.position === view.list.entry_count ||
                            (index + 2 >= view.entries.items.length && !!view.entries.next_cursor)
                          }
                          onClick={() => move(entry, 1)}
                        >
                          ↓
                        </button>
                        <button
                          disabled={busy}
                          onClick={() =>
                            void mutate({ action: 'move', entry_id: entry.id, before: null })
                          }
                        >
                          Move to end
                        </button>
                        <button
                          aria-label={`Remove ${entry.title} from list`}
                          disabled={busy}
                          onClick={() => void mutate({ action: 'remove', entry_id: entry.id })}
                        >
                          Remove
                        </button>
                      </div>
                    )}
                  </li>
                ))}
              </ol>
              {view.entries.next_cursor && (
                <button disabled={loading || busy} onClick={() => setPages((v) => v + 1)}>
                  More entries
                </button>
              )}
            </>
          )}
        </>
      )}
    </section>
  );
}
