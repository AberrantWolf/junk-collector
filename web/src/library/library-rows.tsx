import React, {
  useEffect,
  useRef,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
  collectionType,
  addMusicTracks,
  playNextMusicTracks,
  startMusicTracks,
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
import { Artwork, ImportProgress } from '../entry/entry-parts';
import { headerPlayback } from '../player/album-playback';
import {
  albumQueueTracks,
  discTitle,
  groupDiscs,
  playableTrack,
  queueTrack,
  trackKey,
  type QueueSource,
} from '../entry/music-tracks';

// One Library row. A row whose type plays expands in place to list its
// tracks, each with Play, Play next and Add to queue; the row itself offers
// the whole entry's Play and Add to queue, and Open leads to the entry page,
// where everything else happens. A healthy row shows no status; one that
// needs a person shows a single mark (NeedsYouMark).
//
// Browsing reads only the row summaries. An entry's tracks are read when its
// row is expanded, from the same viewer-safe track summaries the entry page
// uses, never from the files themselves.

type LibraryRow = components['schemas']['LibraryEntry'];
type CollectionType = components['schemas']['ModuleDescriptor'];
type Availability = components['schemas']['MusicTrackAvailability'];
type Coverage = components['schemas']['MusicAlbumCoverage'];
// What a row says after an action. A refusal or error stays until the next
// action. "Playing …" stays only while the queue's current track belongs to
// this row, so only the row that is actually playing says so. Other notes
// ("Added … to your queue") fade after a few seconds.
type Message = { error: boolean; text: string; playing?: boolean };
const NOTE_SECONDS = 6;

// Tracks read for recently expanded rows, so expanding one again (or coming
// back from its entry page) shows them at once while they are checked.
// Bounded, and forgotten on sign-out with the rest of the Library cache.
type Tracks = { revision: string; rows: Availability[]; coverage?: Coverage };
const trackCache = new Map<string, Tracks>();
const TRACK_CACHE_ENTRIES = 40;
export function resetRowTrackCache() {
  trackCache.clear();
}
function remember(id: string, value: Tracks) {
  trackCache.delete(id);
  trackCache.set(id, value);
  while (trackCache.size > TRACK_CACHE_ENTRIES) trackCache.delete(trackCache.keys().next().value!);
}

// What the queue needs to know about a row's entry.
function queueSource(row: LibraryRow): QueueSource {
  return {
    id: row.id,
    collection_id: row.collection_id,
    title: row.title,
    subtitle: row.subtitle,
    primary_artwork: row.artwork?.id,
  };
}
function minutes(row: Availability) {
  const seconds = Math.round(row.frame_count / (row.audio_format?.sample_rate || 44100));
  return seconds > 0 ? `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}` : '';
}

// Whether a row expands to its tracks: the server says the entry has an
// album to play (it does so only for types whose entries are albums, and
// only when the files hold audio). A removed entry's files cannot play until
// it is restored. Other rows, such as games, open their entry page, where a
// game's soundtrack plays.
function rowExpands(row: Pick<LibraryRow, 'deleted' | 'album_playback'>) {
  return !row.deleted && !!row.album_playback;
}

type RowProps = {
  row: LibraryRow;
  collectionTypes: CollectionType[];
  expanded: boolean;
  // Offered to curators: the row's tick for acting on several entries.
  tick?: { checked: boolean; onChange: (checked: boolean) => void };
  onToggle: () => void;
  onOpen: () => void;
  // Offered to curators: adds one track to a list.
  onAddTrackToList?: (source: string, track: number) => void;
  onSessionExpired: () => void;
};

export function LibraryRowView({
  row,
  collectionTypes,
  expanded,
  tick,
  onToggle,
  onOpen,
  onAddTrackToList,
  onSessionExpired,
}: RowProps) {
  const descriptor = collectionTypes.find((value) => value.id === row.module);
  const type = collectionType(row.module);
  const expands = rowExpands(row);
  const regionId = `row-tracks-${row.id}`;
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<Message>();
  const request = useRef<AbortController | null>(null);
  useEffect(() => () => request.current?.abort(), []);
  useEffect(() => {
    if (!expanded) setMessage(undefined);
  }, [expanded]);
  // The whole album plays from the row. One that cannot play as a whole
  // refuses with the server's sentence and opens its track list instead.
  async function playWhole(kind: 'play' | 'queue') {
    request.current?.abort();
    const controller = new AbortController();
    request.current = controller;
    setMessage(undefined);
    const refusal = headerPlayback(
      { deleted: row.deleted, supports_listening: true, album_playback: row.album_playback },
      1,
    ).refusal;
    if (refusal) {
      setMessage({ error: true, text: refusal });
      if (!expanded) onToggle();
      return;
    }
    setBusy(true);
    try {
      const tracks = await albumQueueTracks(queueSource(row), controller.signal);
      if (!tracks.length) {
        setMessage({ error: false, text: 'Nothing here can be played yet.' });
        return;
      }
      if (kind === 'play') {
        if (!startMusicTracks(tracks)) throw new Error(queueTooLong);
        setMessage({
          error: false,
          playing: true,
          text: `Playing ${tracks.length === 1 ? 'one track' : tracks.length + ' tracks'}.`,
        });
      } else setMessage(queuedMessage(tracks.length, addMusicTracks(tracks)));
    } catch (e) {
      if (controller.signal.aborted) return;
      if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
      else setMessage({ error: true, text: requestErrorMessage(e) });
    } finally {
      if (request.current === controller) {
        request.current = null;
        setBusy(false);
      }
    }
  }
  const noun = type.nouns.entry.one;
  const text = (
    <>
      <Artwork item={row} />
      <span className="row-text">
        <strong>{row.title}</strong>
        <span>{type.rowFacts(row).join(' · ') || 'No edition details'}</span>
        <small>
          {descriptor?.collection_type_label || 'Unavailable collection type'}
          {row.wishlist ? ' · Wishlist' : ''}
        </small>
        {row.import_in_progress && <ImportProgress />}
      </span>
    </>
  );
  return (
    <div
      className={`collection-entry ${expanded ? 'expanded' : ''} ${tick?.checked ? 'ticked' : ''}`}
      onKeyDown={(event) => {
        if (
          event.key === 'Escape' &&
          expanded &&
          !event.defaultPrevented &&
          (event.target as HTMLElement).closest('.row-tracks') &&
          !document.querySelector(':popover-open')
        ) {
          event.preventDefault();
          onToggle();
          event.currentTarget.querySelector<HTMLElement>('.collection-row')?.focus();
        }
      }}
    >
      <div className={`collection-entry-main ${tick ? 'has-tick' : ''}`}>
        {tick && (
          <label className="row-tick">
            <input
              type="checkbox"
              checked={tick.checked}
              aria-label={`Select ${row.title}`}
              onChange={(event) => tick.onChange(event.target.checked)}
            />
          </label>
        )}
        {expands ? (
          <button
            type="button"
            className="collection-row"
            aria-expanded={expanded}
            aria-controls={expanded ? regionId : undefined}
            onClick={onToggle}
          >
            <span className="row-chevron" aria-hidden="true" />
            {text}
          </button>
        ) : (
          <div className="collection-row" onClick={onOpen}>
            <span className="row-chevron none" aria-hidden="true" />
            {text}
          </div>
        )}
        {row.needs_you && !row.import_in_progress && (
          <NeedsYouMark row={row} needsYou={row.needs_you} onOpen={onOpen} />
        )}
        <div className="row-actions">
          {expands && (
            <>
              <button
                type="button"
                className="primary"
                disabled={busy}
                title="Replaces your queue"
                aria-label={`Play ${noun}: ${row.title}`}
                onClick={() => void playWhole('play')}
              >
                Play {noun}
              </button>
              <button
                type="button"
                disabled={busy}
                aria-label={`Add ${noun} to queue: ${row.title}`}
                onClick={() => void playWhole('queue')}
              >
                <span className="wide-label">Add {noun} to queue</span>
                <span className="narrow-label" aria-hidden="true">
                  Queue
                </span>
              </button>
            </>
          )}
          <button
            type="button"
            data-item-id={row.id}
            aria-label={`Open ${row.title}`}
            onClick={onOpen}
          >
            Open
          </button>
        </div>
      </div>
      {message && (
        <RowMessage
          key={message.text + message.playing}
          row={row.id}
          message={message}
          onGone={() => setMessage(undefined)}
        />
      )}
      {expanded && expands && (
        <RowTracks
          id={regionId}
          row={row}
          onMessage={setMessage}
          onOpen={onOpen}
          onAddTrackToList={onAddTrackToList}
          onSessionExpired={onSessionExpired}
        />
      )}
    </div>
  );
}

// The one mark a row carries, only when Review lists the entry under Needs
// you (the server says so for curators). Its name says what is wrong, in
// Review's words; it opens the entry, whose problem strip offers the fix.
function NeedsYouMark({
  row,
  needsYou,
  onOpen,
}: {
  row: LibraryRow;
  needsYou: NonNullable<LibraryRow['needs_you']>;
  onOpen: () => void;
}) {
  const more = needsYou.others
    ? ` ${needsYou.others === 1 ? 'One more thing' : `${needsYou.others} more things`} too.`
    : '';
  return (
    <button
      type="button"
      className="row-mark"
      title={needsYou.sentence + more}
      aria-label={`Needs you: ${needsYou.sentence}${more} Open ${row.title} to fix it.`}
      onClick={onOpen}
    >
      <span className="row-mark-icon" aria-hidden="true">
        !
      </span>
      <span className="wide-label" aria-hidden="true">
        {needsYou.label}
      </span>
    </button>
  );
}

function RowMessage({
  row,
  message,
  onGone,
}: {
  row: string;
  message: Message;
  onGone: () => void;
}) {
  useEffect(() => {
    if (message.error || message.playing) return;
    const timer = setTimeout(onGone, NOTE_SECONDS * 1000);
    return () => clearTimeout(timer);
  }, [message]);
  return (
    <>
      {message.playing && <PlayingWatch row={row} onGone={onGone} />}
      <p
        role={message.error ? 'alert' : 'status'}
        className={`row-message ${message.error ? 'error' : ''}`}
      >
        {message.text}
      </p>
    </>
  );
}
// Clears "Playing …" once the queue's current track is no longer this row's,
// or once playback stops/pauses after starting.
// Only a row showing that message watches the queue and playback state.
function PlayingWatch({ row, onGone }: { row: string; onGone: () => void }) {
  const queue = useMusicQueue();
  const playback = useMusicPlayback();
  const sawPlaying = useRef(false);
  const current = queue.tracks.find((track) => track.id === queue.current);
  useEffect(() => {
    if (playback.status === 'playing' && current?.itemId === row) {
      sawPlaying.current = true;
      return;
    }
    if (current?.itemId !== row || (sawPlaying.current && playback.status !== 'playing')) {
      onGone();
    }
  }, [current?.itemId, playback.status, row]);
  return null;
}

// The expanded part of a row: the entry's tracks, disc by disc.
// What it says after a track action appears with the row's own message.
function RowTracks({
  id,
  row,
  onMessage: setMessage,
  onOpen,
  onAddTrackToList,
  onSessionExpired,
}: {
  id: string;
  row: LibraryRow;
  onMessage: (message: Message | undefined) => void;
  onOpen: () => void;
  onAddTrackToList?: (source: string, track: number) => void;
  onSessionExpired: () => void;
}) {
  const [tracks, setTracks] = useState<Tracks | undefined>(() => trackCache.get(row.id));
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const [retry, setRetry] = useState(0);
  useEffect(() => {
    const controller = new AbortController();
    const signal = controller.signal;
    let timer: ReturnType<typeof setTimeout>;
    setLoading(true);
    setError('');
    async function load() {
      try {
        const summary = await api<components['schemas']['TrackSummary']>(
          `/items/${row.id}/client-tracks/summary`,
          { signal },
        );
        if (signal.aborted) return;
        if (summary.pending) {
          timer = setTimeout(() => void load(), 1500);
          return;
        }
        const cached = trackCache.get(row.id);
        let rows = cached?.revision === summary.tracks_revision ? cached.rows : undefined;
        if (!rows) {
          rows = [];
          let cursor: number | undefined;
          do {
            const query = new URLSearchParams({ revision: summary.tracks_revision });
            if (cursor !== undefined) query.set('cursor', String(cursor));
            const page = await api<components['schemas']['TrackPage']>(
              `/items/${row.id}/client-tracks?${query}`,
              { signal },
            );
            if (signal.aborted) return;
            if (page.summary.pending || page.summary.tracks_revision !== summary.tracks_revision) {
              timer = setTimeout(() => void load(), 1500);
              return;
            }
            rows.push(...page.items);
            cursor = page.next_cursor ?? undefined;
          } while (cursor !== undefined);
        }
        const coverage = rows.length
          ? await api<Coverage>(`/items/${row.id}/music-disc-coverage`, { signal })
          : undefined;
        if (signal.aborted) return;
        const value = { revision: summary.tracks_revision, rows, coverage };
        remember(row.id, value);
        setTracks(value);
        setLoading(false);
      } catch (e) {
        if (signal.aborted) return;
        setLoading(false);
        if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
        else
          setError(
            requestErrorMessage(
              e,
              'You no longer have access to these tracks.',
              'You no longer have access to these tracks.',
            ),
          );
      }
    }
    void load();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [row.id, retry]);

  // Files the album leaves out (an MP3 copy beside lossless files) are not
  // listed here; the entry page shows them.
  const discs = React.useMemo(
    () =>
      tracks
        ? groupDiscs(
            tracks.rows.filter((value) => value.album_selection !== 'excluded'),
            tracks.coverage,
          )
        : [],
    [tracks],
  );
  const left = tracks?.rows.some((value) => value.album_selection === 'excluded');
  const choose = tracks?.rows.some((value) => value.album_selection === 'needs_review');
  const queue = useMusicQueue();
  const playback = useMusicPlayback();
  const currentTrack = playback.trackId
    ? queue.tracks.find((track) => track.id === playback.trackId)
    : undefined;
  const source = queueSource(row);
  function act(kind: 'play' | 'next' | 'queue', group: Availability[]) {
    const playable = playableTrack(group);
    if (!playable) return;
    const track = queueTrack(source, playable);
    if (kind === 'play')
      setMessage(
        startMusicTracks([track])
          ? { error: false, playing: true, text: `Playing “${track.title}”.` }
          : { error: true, text: 'This track could not be played.' },
      );
    else {
      const added = kind === 'next' ? playNextMusicTracks([track]) : addMusicTracks([track]);
      setMessage(
        added && kind === 'next'
          ? { error: false, text: `“${track.title}” plays next.` }
          : queuedMessage(1, added, track.title),
      );
    }
  }
  return (
    <section
      id={id}
      className="row-tracks"
      aria-label={`Tracks of ${row.title}`}
      aria-busy={loading}
    >
      {loading && !tracks && (
        <p role="status" className="muted">
          Checking tracks…
        </p>
      )}
      {error && (
        <p role="alert" className="error">
          {error}{' '}
          <button type="button" onClick={() => setRetry((value) => value + 1)}>
            Retry
          </button>
        </p>
      )}
      {tracks && !discs.length && !error && (
        <p className="muted">
          {row.digital_audio
            ? 'The purchased files are not ready to play yet.'
            : 'No tracks to play yet.'}{' '}
          <button type="button" onClick={onOpen}>
            Open
          </button>
        </p>
      )}
      {choose && (
        <p className="muted">
          Some tracks have more than one version. Open the entry to choose which one plays.
        </p>
      )}
      {discs.map((disc, index) => {
        const [key, groups] = disc;
        const title = discs.length > 1 ? discTitle(tracks?.coverage, disc, index) : undefined;
        return (
          <div className="row-disc" key={key} role="group" aria-label={title}>
            {title && <h3>{title}</h3>}
            <ol>
              {groups.map((group) => {
                const first = group[0];
                const playable = playableTrack(group);
                const number = first.display_position ?? first.track_position;
                const name = `${number}. ${first.title}`;
                const length = minutes(first);
                const variants =
                  currentTrack && currentTrack.sourceId === undefined
                    ? group.flatMap((variant) =>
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
                const isCurrent = matchesQueuedTrack(currentTrack, {
                  itemId: row.id,
                  sourceId: first.source_representation_id,
                  sourcePosition: first.track_position,
                  variants,
                });
                const isPlaying = isCurrent && playback.status === 'playing';
                const isPaused = isCurrent && playback.status === 'paused';
                return (
                  <li
                    className={`row-track${isCurrent ? ' current' : ''}${isPlaying ? ' playing' : ''}`}
                    key={trackKey(first)}
                    aria-current={isCurrent ? 'true' : undefined}
                  >
                    <button
                      type="button"
                      className={`row-track-play${isPlaying ? ' playing' : ''}`}
                      disabled={!playable && !isPlaying}
                      aria-label={isPlaying ? `Pause ${name}` : `Play ${name}`}
                      title={
                        isPlaying
                          ? 'Pause'
                          : isPaused
                            ? 'Resume'
                            : playable
                              ? 'Play now (replaces your queue)'
                              : 'Can’t play in this browser. Open the entry to download it.'
                      }
                      onClick={() => {
                        if (isPlaying) {
                          pauseMusicPlayback();
                          setMessage(undefined);
                        } else if (isPaused && resumeMusicPlayback()) {
                          return;
                        } else {
                          act('play', group);
                        }
                      }}
                    >
                      <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                        <path d={isPlaying ? 'M7 5h4v14H7z M14 5h4v14h-4z' : 'M8 5v14l12-7z'} />
                      </svg>
                    </button>
                    <span className="row-track-title">
                      <span className="row-track-number">{number}</span> {first.title}
                    </span>
                    {length && <span className="row-track-length">{length}</span>}
                    <button
                      type="button"
                      className="row-track-action"
                      disabled={!playable}
                      aria-label={`Play next: ${name}`}
                      onClick={() => act('next', group)}
                    >
                      <span className="wide-label">Play next</span>
                      <span className="narrow-label" aria-hidden="true">
                        Next
                      </span>
                    </button>
                    <button
                      type="button"
                      className="row-track-action"
                      disabled={!playable}
                      aria-label={`Add to queue: ${name}`}
                      onClick={() => act('queue', group)}
                    >
                      <span className="wide-label">Add to queue</span>
                      <span className="narrow-label" aria-hidden="true">
                        Queue
                      </span>
                    </button>
                    {onAddTrackToList && (
                      <ActionMenu label={`More for ${name}`}>
                        <button
                          type="button"
                          onClick={() =>
                            onAddTrackToList(first.source_representation_id, first.track_position)
                          }
                        >
                          Add track to list
                        </button>
                      </ActionMenu>
                    )}
                  </li>
                );
              })}
            </ol>
          </div>
        );
      })}
      {left && (
        <p className="muted">
          Other files saved with this entry are not part of the album. Open the entry to see them.
        </p>
      )}
    </section>
  );
}
