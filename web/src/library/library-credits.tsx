import React, {
  useEffect,
  useRef,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
  startMusicTracks,
  playNextMusicTracks,
  addMusicTracks,
  useMusicQueue,
  useMusicPlayback,
  pauseMusicPlayback,
  resumeMusicPlayback,
  matchesQueuedTrack,
  queuedMessage,
  queueTooLong,
} from '../shared/runtime';
import type { components } from '../generated/api';
import ActionMenu from '../shared/action-menu';
import MoreButton from '../shared/more-button';
import { playableTrack, queueTrack, type QueueSource } from '../entry/music-tracks';
import type { BrowseLocation } from '../shell/browse-navigation';

type Person = components['schemas']['MusicCreditPerson'];
type PersonPage = components['schemas']['Page_MusicCreditPerson'];
type CreditEntry = components['schemas']['MusicCreditEntry'];
type CreditEntryPage = components['schemas']['Page_MusicCreditEntry'];

const ROLES: { id: string; label: string }[] = [
  { id: 'producer', label: 'Producers' },
  { id: 'composer', label: 'Composers' },
  { id: 'lyricist', label: 'Lyricists' },
  { id: 'writer', label: 'Writers' },
  { id: 'artist', label: 'Artists' },
  { id: 'mixer', label: 'Mixers' },
  { id: 'mastering', label: 'Mastering' },
  { id: 'engineer', label: 'Engineers' },
  { id: 'arranger', label: 'Arrangers' },
  { id: 'remixer', label: 'Remixers' },
  { id: 'performer', label: 'Performers' },
  { id: 'label', label: 'Labels' },
  { id: 'other', label: 'Other' },
  { id: 'all', label: 'All roles' },
];

function entryQueueSource(entry: CreditEntry): QueueSource {
  return {
    id: entry.item_id,
    collection_id: entry.collection_id,
    title: entry.album_title,
    subtitle: entry.album_artist,
    primary_artwork: entry.artwork,
  };
}

function countsLabel(person: Person): string {
  const parts: string[] = [];
  parts.push(`${person.album_count} ${person.album_count === 1 ? 'album' : 'albums'}`);
  if (person.track_count > 0) {
    parts.push(`${person.track_count} ${person.track_count === 1 ? 'track' : 'tracks'}`);
  }
  return parts.join(' · ');
}

export default function LibraryCredits({
  collection,
  search,
  role,
  person,
  onNavigate,
  onOpenEntry,
  onSessionExpired,
}: {
  collection: string;
  search: string;
  role: string;
  person: string;
  onNavigate: (change: Partial<BrowseLocation>, replace?: boolean) => void;
  onOpenEntry: (item: string, collection: string) => void;
  onSessionExpired: () => void;
}) {
  const activeRole = ROLES.some((r) => r.id === role) ? role : 'producer';
  const [people, setPeople] = useState<Person[]>([]);
  const [nextOffset, setNextOffset] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState('');
  const [entries, setEntries] = useState<CreditEntry[]>();
  const [entriesNext, setEntriesNext] = useState<string | null>(null);
  const [entriesLoading, setEntriesLoading] = useState(false);
  const [entriesLoadingMore, setEntriesLoadingMore] = useState(false);
  const [entriesError, setEntriesError] = useState('');
  const [includeSameName, setIncludeSameName] = useState(true);
  const [expandedRowKey, setExpandedRowKey] = useState('');
  const [note, setNote] = useState<{ error: boolean; text: string }>();
  const queue = useMusicQueue();
  const playback = useMusicPlayback();
  const currentTrack = playback.trackId
    ? queue.tracks.find((track) => track.id === playback.trackId)
    : undefined;
  const loadMoreController = useRef<AbortController | null>(null);
  const entriesMoreController = useRef<AbortController | null>(null);

  useEffect(() => {
    loadMoreController.current?.abort();
    loadMoreController.current = null;
    setLoadingMore(false);
    const controller = new AbortController();
    setLoading(true);
    setError('');
    const params = new URLSearchParams({ role: activeRole, limit: '50' });
    if (search.trim()) params.set('search', search.trim());
    api<PersonPage>(`/collections/${collection}/music-credits?${params}`, {
      signal: controller.signal,
      operation: 'Read music credits',
    })
      .then((page) => {
        if (controller.signal.aborted) return;
        setPeople(page.items);
        setNextOffset(page.next_cursor ?? null);
      })
      .catch((e) => {
        if (controller.signal.aborted) return;
        if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
        else setError(requestErrorMessage(e));
      })
      .finally(() => {
        if (!controller.signal.aborted) setLoading(false);
      });
    return () => {
      controller.abort();
      loadMoreController.current?.abort();
    };
  }, [collection, activeRole, search]);

  useEffect(() => {
    entriesMoreController.current?.abort();
    entriesMoreController.current = null;
    setEntriesLoadingMore(false);
    if (!person) {
      setEntries(undefined);
      setEntriesNext(null);
      setEntriesError('');
      return;
    }
    const controller = new AbortController();
    setEntriesLoading(true);
    setEntriesError('');
    setNote(undefined);
    const params = new URLSearchParams({
      person_key: person,
      role: activeRole,
      include_same_name: String(includeSameName),
      limit: '50',
    });
    api<CreditEntryPage>(`/collections/${collection}/music-credits/entries?${params}`, {
      signal: controller.signal,
      operation: 'Read credited albums and tracks',
    })
      .then((page) => {
        if (controller.signal.aborted) return;
        setEntries(page.items);
        setEntriesNext(page.next_cursor ?? null);
      })
      .catch((e) => {
        if (controller.signal.aborted) return;
        if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
        else setEntriesError(requestErrorMessage(e));
      })
      .finally(() => {
        if (!controller.signal.aborted) setEntriesLoading(false);
      });
    return () => {
      controller.abort();
      entriesMoreController.current?.abort();
    };
  }, [collection, activeRole, person, includeSameName]);

  async function loadMore() {
    if (!nextOffset || loadingMore) return;
    loadMoreController.current?.abort();
    const controller = new AbortController();
    loadMoreController.current = controller;
    setLoadingMore(true);
    try {
      const params = new URLSearchParams({
        role: activeRole,
        limit: '50',
        offset: nextOffset,
      });
      if (search.trim()) params.set('search', search.trim());
      const page = await api<PersonPage>(`/collections/${collection}/music-credits?${params}`, {
        signal: controller.signal,
      });
      if (controller.signal.aborted) return;
      setPeople((current) => [...current, ...page.items]);
      setNextOffset(page.next_cursor ?? null);
    } catch (e) {
      if (controller.signal.aborted) return;
      if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
      else setError(requestErrorMessage(e));
    } finally {
      if (loadMoreController.current === controller) {
        loadMoreController.current = null;
        setLoadingMore(false);
      }
    }
  }

  async function loadMoreEntries() {
    if (!entriesNext || entriesLoadingMore || !person) return;
    entriesMoreController.current?.abort();
    const controller = new AbortController();
    entriesMoreController.current = controller;
    setEntriesLoadingMore(true);
    try {
      const params = new URLSearchParams({
        person_key: person,
        role: activeRole,
        include_same_name: String(includeSameName),
        limit: '50',
        offset: entriesNext,
      });
      const page = await api<CreditEntryPage>(
        `/collections/${collection}/music-credits/entries?${params}`,
        { signal: controller.signal },
      );
      if (controller.signal.aborted) return;
      setEntries((current) => [...(current ?? []), ...page.items]);
      setEntriesNext(page.next_cursor ?? null);
    } catch (e) {
      if (controller.signal.aborted) return;
      if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
      else setEntriesError(requestErrorMessage(e));
    } finally {
      if (entriesMoreController.current === controller) {
        entriesMoreController.current = null;
        setEntriesLoadingMore(false);
      }
    }
  }

  function playTrack(
    entry: CreditEntry,
    hit: CreditEntry['tracks'][number],
    mode: 'play' | 'next' | 'queue',
  ) {
    const playable = playableTrack(hit.sources);
    if (!playable) {
      setNote({ error: true, text: 'This track can’t be played in this browser.' });
      return;
    }
    const queued = queueTrack(entryQueueSource(entry), playable);
    if (mode === 'play') {
      if (!startMusicTracks([queued])) setNote({ error: true, text: queueTooLong });
      else setNote({ error: false, text: `Playing “${hit.title}”.` });
    } else if (mode === 'next') {
      const added = playNextMusicTracks([queued]);
      setNote(queuedMessage(1, added));
    } else {
      const added = addMusicTracks([queued]);
      setNote(queuedMessage(1, added));
    }
  }

  function renderExpanded() {
    return (
      <div className="credit-entries">
        {note && (
          <p role={note.error ? 'alert' : 'status'} className={note.error ? 'error' : 'muted'}>
            {note.text}
          </p>
        )}
        {entriesLoading && <p role="status">Loading credited albums and tracks…</p>}
        {entriesError && (
          <p role="alert" className="notice error">
            {entriesError}
          </p>
        )}
        {!entriesLoading && entries && entries.length === 0 && (
          <p className="muted">No matching albums or tracks found.</p>
        )}
        {entries?.map((entry) => (
          <article className="credit-album" key={entry.item_id}>
            <header className="credit-album-header">
              <div>
                <strong>{entry.album_title}</strong>
                {entry.album_artist && <span className="muted"> · {entry.album_artist}</span>}
                {entry.album_credit && (
                  <small className="muted">
                    {' '}
                    · Album credit{entry.album_detail ? ` (${entry.album_detail})` : ''}
                  </small>
                )}
                {entry.name_match_only && (
                  <small className="muted"> · Same name (another source)</small>
                )}
              </div>
              <button type="button" onClick={() => onOpenEntry(entry.item_id, entry.collection_id)}>
                Open
              </button>
            </header>
            {entry.tracks.length > 0 && (
              <ul className="credit-track-list striped-rows">
                {entry.tracks.map((hit) => {
                  const first = hit.sources[0];
                  const playable = playableTrack(hit.sources);
                  const variants =
                    currentTrack && currentTrack.sourceId === undefined
                      ? hit.sources.flatMap((variant) =>
                          variant.state.status === 'available'
                            ? [
                                {
                                  representationId: variant.state.representation_id,
                                  fileIndex: variant.state.file_index,
                                },
                              ]
                            : [],
                        )
                      : undefined;
                  const isCurrent =
                    !!first &&
                    matchesQueuedTrack(currentTrack, {
                      itemId: entry.item_id,
                      sourceId: first.source_representation_id,
                      sourcePosition: first.track_position,
                      variants,
                    });
                  const isPlaying = isCurrent && playback.status === 'playing';
                  const isPaused = isCurrent && playback.status === 'paused';
                  return (
                    <li
                      key={`${hit.disc_position}:${hit.track_position}`}
                      className={isCurrent ? 'current' : undefined}
                      aria-current={isCurrent ? 'true' : undefined}
                    >
                      <button
                        type="button"
                        className={`track-play${isPlaying ? ' playing' : ''}`}
                        disabled={!playable && !isPlaying}
                        onClick={() => {
                          if (isPlaying) {
                            pauseMusicPlayback();
                            setNote(undefined);
                          } else if (isPaused && resumeMusicPlayback()) {
                            setNote(undefined);
                          } else {
                            playTrack(entry, hit, 'play');
                          }
                        }}
                        aria-label={isPlaying ? `Pause ${hit.title}` : `Play ${hit.title}`}
                      >
                        {isPlaying ? 'Pause' : 'Play'}
                      </button>
                      <span className="credit-track-title">
                        {hit.disc_position > 1 ? `${hit.disc_position}.` : ''}
                        {hit.track_position}. {hit.title}
                        {hit.detail ? <small className="muted"> ({hit.detail})</small> : null}
                      </span>
                      <ActionMenu label={`Track ${hit.track_position} actions`}>
                        <button
                          type="button"
                          disabled={!playable}
                          onClick={() => playTrack(entry, hit, 'next')}
                        >
                          Play next
                        </button>
                        <button
                          type="button"
                          disabled={!playable}
                          onClick={() => playTrack(entry, hit, 'queue')}
                        >
                          Add to queue
                        </button>
                      </ActionMenu>
                    </li>
                  );
                })}
              </ul>
            )}
          </article>
        ))}
        {entriesNext && (
          <MoreButton
            loading={entriesLoadingMore}
            loadingText="Loading more albums…"
            onClick={() => void loadMoreEntries()}
          >
            Show more albums
          </MoreButton>
        )}
      </div>
    );
  }

  return (
    <section className="library-credits" aria-label="Music credits">
      <div className="credits-toolbar">
        <label>
          Role
          <select
            aria-label="Credit role"
            value={activeRole}
            onChange={(e) => onNavigate({ role: e.target.value, person: '' }, true)}
          >
            {ROLES.map((item) => (
              <option key={item.id} value={item.id}>
                {item.label}
              </option>
            ))}
          </select>
        </label>
        {person && (
          <button type="button" onClick={() => onNavigate({ person: '' }, true)}>
            Show all {ROLES.find((r) => r.id === activeRole)?.label.toLowerCase() ?? 'credits'}
          </button>
        )}
      </div>
      {error && (
        <p role="alert" className="notice error">
          {error}
        </p>
      )}
      {loading ? (
        <p role="status">Loading…</p>
      ) : people.length === 0 && !person ? (
        <div className="empty">
          <h2>
            {search.trim()
              ? `No credits match “${search.trim()}”`
              : `No ${ROLES.find((r) => r.id === activeRole)?.label.toLowerCase() ?? 'credits'} yet`}
          </h2>
          <p>
            {search.trim()
              ? 'Clear or adjust the search box to see other credits.'
              : 'Refresh MusicBrainz metadata on your matched albums to pull producer, composer, and label credits.'}
          </p>
        </div>
      ) : (
        <div className="credit-people-list striped-rows">
          {person && (!includeSameName || entries?.some((e) => e.name_match_only)) && (
            <label className="inline-check" style={{ padding: '6px 12px' }}>
              <input
                type="checkbox"
                checked={includeSameName}
                onChange={(e) => setIncludeSameName(e.target.checked)}
              />
              Include same-name matches from other sources
            </label>
          )}
          {person && !people.some((p) => p.person_key === person) && (
            <div className="credit-person-row expanded">{renderExpanded()}</div>
          )}
          {people.map((row, idx) => {
            const key = `${row.person_key}:${row.role}:${row.display_name}`;
            const firstMatchIndex = people.findIndex((p) => p.person_key === person);
            const expanded =
              person === row.person_key &&
              (expandedRowKey === key || (!expandedRowKey && idx === firstMatchIndex));
            return (
              <div className={`credit-person-row${expanded ? ' expanded' : ''}`} key={key}>
                <button
                  type="button"
                  className="credit-person-toggle"
                  aria-expanded={expanded}
                  onClick={() => {
                    setExpandedRowKey(expanded ? '' : key);
                    onNavigate({ person: expanded ? '' : row.person_key }, true);
                  }}
                >
                  <strong>{row.display_name}</strong>
                  {activeRole === 'all' && <small className="muted">{row.role_label}</small>}
                  <small className="muted">{countsLabel(row)}</small>
                </button>
                {expanded && renderExpanded()}
              </div>
            );
          })}
        </div>
      )}
      {nextOffset && (
        <MoreButton
          loading={loadingMore}
          loadingText="Loading more…"
          onClick={() => void loadMore()}
        >
          Show more
        </MoreButton>
      )}
    </section>
  );
}
