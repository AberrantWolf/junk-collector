import { profileLabel } from '../shared/audio-profiles';
import { LazyManagement } from '@collector/runtime';
import ActionMenu from '../shared/action-menu';
import InfoHelp from '../shared/info-help';
import { importOrigin } from '../shared/import-origin';
import React, {
  useEffect,
  useRef,
  useState,
  api,
  collectionType,
  isApiRequestError,
  requestErrorMessage,
  addMusicTracks,
  startMusicTracks,
  retainUnchanged,
  queuedMessage,
  queueTooLong,
} from '@collector/runtime';
import type { components } from '../generated/api';

type Availability = components['schemas']['MusicTrackAvailability'];
type Coverage = components['schemas']['MusicAlbumCoverage'];
type Item = components['schemas']['PresentedItem'];
// The track list of an album or a game's soundtrack, for listening: each
// disc and track with Play and its formats to download. Extra formats are
// made and removed on the Files tab (extra-formats.tsx), not here.
type Props = {
  item: Item;
  onSessionExpired: () => void;
  // Called with the fresh entry when its saved files change.
  onPrepared?: (item: Item) => void;
  onOpenFiles?: () => void;
  onAddToList?: (source?: string, track?: number) => void;
  onOpenCredit?: (role: string, personKey: string) => void;
  // False where the page header already offers Play and Add to queue for the whole album.
  albumPlayback?: boolean;
  // Offers the "Edit tracks" switch: track titles, disc numbers and which
  // version plays. Its form loads from curation.js.
  canEditTracks?: boolean;
};

function stateLabel(row: Availability): string {
  if (row.state.status === 'available') return `${(row.state.length / 1048576).toFixed(1)} MiB`;
  return row.state.status === 'preparing' ? 'Being made…' : row.state.reason;
}
function mediaUrl(itemId: string, row: Availability): string | null {
  return row.state.status === 'available'
    ? `/api/v1/items/${itemId}/representations/${row.state.representation_id}/${row.state.file_index}`
    : null;
}
function canDecode(row: Availability): boolean {
  return (
    row.state.status === 'available' &&
    document.createElement('audio').canPlayType(row.state.media_type) !== ''
  );
}
function preferredAvailable(group: Availability[]): Availability | undefined {
  const available = group.filter((row) => row.state.status === 'available' && canDecode(row));
  return (
    available.find((row) => !row.profile) ||
    available.find((row) => row.profile?.codec === 'flac') ||
    available[0]
  );
}
export function playableTrack(group: Availability[]): Availability | undefined {
  return (
    preferredAvailable(group) ||
    group.find((row) => row.state.status === 'available') ||
    group.find((row) => row.can_stream_original)
  );
}
// What a queued track needs to know about its entry; a Library row has it too.
export type QueueSource = Pick<
  Item,
  'id' | 'collection_id' | 'title' | 'subtitle' | 'primary_artwork'
>;
export function queueTrack(item: QueueSource, row: Availability) {
  const saved = row.state.status === 'available' ? row.state : undefined;
  return {
    itemId: item.id,
    collectionId: item.collection_id,
    album: item.title,
    artist: row.artist || item.subtitle || undefined,
    title: row.title,
    position: row.display_position ?? row.track_position,
    representationId: saved?.representation_id || row.source_representation_id,
    fileIndex: saved?.file_index ?? 0,
    mediaType: saved?.media_type || '',
    artwork: item.primary_artwork || undefined,
    original: saved?.representation_id === row.source_representation_id,
    sourceId: row.source_representation_id,
    sourcePosition: row.track_position,
    seconds: row.frame_count / (row.audio_format?.sample_rate || 44100) || undefined,
    opusBitrate: row.profile?.codec === 'opus' ? row.profile.bitrate_kbps : undefined,
    liveOnly: !saved,
  };
}
// The tracks Play and "Add to queue" use for a whole album: the server's
// album selection, in its order (discs never interleave), each in the best
// version this browser can decode. Throws the server's own sentence when the
// album cannot play as a whole, and when a track cannot play here, so the
// queue never receives part of an album. Every whole-album action calls this.
export async function albumQueueTracks(item: QueueSource, signal: AbortSignal) {
  const [fresh, snapshot] = await Promise.all([
    api<Availability[]>(`/items/${item.id}/music-tracks`, {
      signal,
      operation: 'Check playback tracks',
    }),
    api<components['schemas']['AlbumPlaybackSnapshot']>(`/items/${item.id}/client-playback`, {
      signal,
      operation: 'Load album playback selection',
    }),
  ]);
  if (!snapshot.tracks.length) throw new Error('No playable tracks are ready.');
  return snapshot.tracks.map((target) => {
    const row = playableTrack(
      fresh.filter(
        (row) =>
          row.capture_id === target.capture_id &&
          row.source_representation_id === target.source_representation_id &&
          row.track_position === target.track_position,
      ),
    );
    if (!row)
      throw new Error(
        `Track ${target.track_position} can’t be played in this browser. Your queue is unchanged.`,
      );
    return queueTrack(item, row);
  });
}
function discKey(row: Availability): string {
  return `${row.capture_id}/${row.source_representation_id}`;
}
export function trackKey(row: Availability): string {
  return `${discKey(row)}/${row.track_position}`;
}
function discPosition(coverage: Coverage | undefined, key: string): number {
  return (
    coverage?.sources.find(
      (source) => `${source.capture_id}/${source.source_representation_id}` === key,
    )?.medium_position ?? Number.MAX_SAFE_INTEGER
  );
}
// One disc of the list: the tracks of one import, each with every version
// of that track (the original and any extra formats).
export type DiscGroup = readonly [key: string, tracks: Availability[][]];
// Groups tracks by import, in album disc order, each disc in track order.
export function groupDiscs(source: Availability[], coverage: Coverage | undefined): DiscGroup[] {
  const grouped = new Map<string, Map<number, Availability[]>>();
  for (const row of source) {
    const key = discKey(row);
    const tracks = grouped.get(key) || new Map<number, Availability[]>();
    const variants = tracks.get(row.track_position) || [];
    variants.push(row);
    tracks.set(row.track_position, variants);
    grouped.set(key, tracks);
  }
  return [...grouped.entries()]
    .map(
      ([key, tracks]) =>
        [
          key,
          [...tracks.entries()]
            .sort(
              ([, a], [, b]) =>
                (a[0].disc_position ?? 1) - (b[0].disc_position ?? 1) ||
                (a[0].display_position ?? a[0].track_position) -
                  (b[0].display_position ?? b[0].track_position),
            )
            .map(([, variants]) => variants),
        ] as const,
    )
    .sort(
      ([a], [b]) => discPosition(coverage, a) - discPosition(coverage, b) || a.localeCompare(b),
    );
}
// The one disc number every track of a disc has, if they agree on one.
function sharedDisc(tracks: Availability[][]): number | undefined {
  const discs = new Set(tracks.map((group) => group[0].disc_position ?? undefined));
  return discs.size === 1 ? [...discs][0] : undefined;
}
// A disc's heading: the album disc it is, the disc number its files say, or
// what kind of files it holds.
export function discTitle(
  coverage: Coverage | undefined,
  [key, tracks]: DiscGroup,
  index: number,
): string {
  const source = coverage?.sources.find(
    (value) => `${value.capture_id}/${value.source_representation_id}` === key,
  );
  const medium = source?.medium_position;
  const files = tracks[0].some((row) => !row.profile);
  const disc = files ? sharedDisc(tracks) : undefined;
  if (medium) return `Album disc ${medium}`;
  if (disc) return `Disc ${disc}`;
  if (files) return 'Digital files';
  if (
    source &&
    coverage?.release_id &&
    coverage.media.length > 1 &&
    source.match_state !== 'no_release' &&
    source.match_state !== 'single_medium'
  ) {
    if (source.assigned_medium_position != null) {
      return `Disc ${source.assigned_medium_position} (doesn’t match)`;
    }
    const count = source.track_count ?? tracks.length;
    return `Unassigned CD (${count} ${count === 1 ? 'track' : 'tracks'})`;
  }
  return `Disc ${index + 1}`;
}
// Where a disc's files came from, in words: when and from where they were
// imported, and how many files, never a piece of an internal id.
export function importNote(item: Item, row: Availability): string {
  const capture = item.captures.find((value) => value.id === row.capture_id);
  const files =
    capture?.representations.find((value) => value.id === row.source_representation_id)?.files
      .length ?? 0;
  const what = files === 1 ? '1 file' : files ? `${files} files` : 'Saved files';
  return capture ? `${importOrigin(capture)}${files ? ` · ${what}` : ''}` : what;
}
// Asks the track list of this entry, if one is on screen and offers editing,
// to turn on Edit tracks. Returns false when none took the request.
const editRequests = new EventTarget();
export function requestTrackEditing(itemId: string): boolean {
  const event = new CustomEvent('edit', { detail: itemId, cancelable: true });
  editRequests.dispatchEvent(event);
  return event.defaultPrevented;
}

export default function MusicTracks({
  item,
  albumPlayback = true,
  onSessionExpired,
  onPrepared,
  onOpenFiles,
  onAddToList,
  onOpenCredit,
  canEditTracks = false,
}: Props) {
  const [rows, setRows] = useState<Availability[]>([]);
  const trackCache = useRef<{ revision: string; rows: Availability[] } | undefined>(undefined);
  const [coverage, setCoverage] = useState<Coverage>();
  // "Edit tracks": the switch, and whether its form holds unsaved changes.
  const [editing, setEditing] = useState(false);
  const [showCredits, setShowCredits] = useState(false);
  const editingDirty = useRef(false);
  const hasCredits = rows.some((row) => (row.credits?.length ?? 0) > 0);
  const toolbar = useRef<HTMLDivElement>(null);
  const editSwitch = useRef<HTMLButtonElement>(null);
  // Closing the form keeps the keyboard where it was: on the switch.
  const closeEditing = () => {
    editingDirty.current = false;
    setEditing(false);
    requestAnimationFrame(() => editSwitch.current?.focus({ preventScroll: true }));
  };
  const editingAllowed = canEditTracks && !item.deleted;
  useEffect(() => {
    setEditing(false);
    editingDirty.current = false;
  }, [item.id]);
  useEffect(() => {
    if (!editingAllowed) {
      setEditing(false);
      return;
    }
    const listen = (event: Event) => {
      if ((event as CustomEvent<string>).detail !== item.id) return;
      event.preventDefault();
      setEditing(true);
      toolbar.current?.scrollIntoView({ block: 'start', behavior: 'smooth' });
    };
    editRequests.addEventListener('edit', listen);
    return () => editRequests.removeEventListener('edit', listen);
  }, [item.id, editingAllowed]);
  function switchEditing() {
    if (editing && editingDirty.current && !window.confirm('Discard your track changes?')) return;
    editingDirty.current = false;
    setEditing((value) => !value);
  }
  // Captures are independent records; publication need not revise the Item.
  const captureRevisions = item.captures
    .map((capture) => `${capture.id}:${capture.revision}`)
    .join(',');
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const [queueNotice, setQueueNotice] = useState('');
  const [playBusy, setPlayBusy] = useState(false);
  const playback = useRef<AbortController | null>(null);
  const [availabilityRefresh, setAvailabilityRefresh] = useState(0);
  const callbacks = useRef({ onSessionExpired, onPrepared });
  callbacks.current = { onSessionExpired, onPrepared };
  const requests = useRef(new AbortController());
  const notifiedOutputs = useRef<string | undefined>(undefined);
  function report(value: unknown) {
    if (isApiRequestError(value) && value.code === 'unauthenticated')
      callbacks.current.onSessionExpired();
    else {
      setQueueNotice('');
      setError(
        requestErrorMessage(
          value,
          'You no longer have access to this music.',
          'You no longer have access to this music.',
        ),
      );
    }
  }
  useEffect(() => {
    requests.current = new AbortController();
    notifiedOutputs.current = undefined;
    trackCache.current = undefined;
    setRows([]);
    setCoverage(undefined);
    setError('');
    setQueueNotice('');
    setPlayBusy(false);
    return () => {
      requests.current.abort();
      playback.current?.abort();
    };
  }, [item.id]);

  // Availability is viewer-safe and resumes even when another user owns the Job.
  useEffect(() => {
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    setLoading(true);
    async function load() {
      try {
        const summary = await api<components['schemas']['TrackSummary']>(
          `/items/${item.id}/client-tracks/summary`,
          { signal: controller.signal },
        );
        if (controller.signal.aborted) return;
        if (summary.pending) {
          timer = setTimeout(load, 1500);
          return;
        }
        let next =
          trackCache.current?.revision === summary.tracks_revision
            ? trackCache.current.rows
            : undefined;
        if (!next) {
          next = [];
          let cursor: number | undefined;
          do {
            const query = new URLSearchParams({ revision: summary.tracks_revision });
            if (cursor !== undefined) query.set('cursor', String(cursor));
            const page = await api<components['schemas']['TrackPage']>(
              `/items/${item.id}/client-tracks?${query}`,
              { signal: controller.signal },
            );
            if (controller.signal.aborted) return;
            if (page.summary.pending || page.summary.tracks_revision !== summary.tracks_revision)
              throw new Error('Album tracks changed; retrying');
            next.push(...page.items);
            cursor = page.next_cursor ?? undefined;
          } while (cursor !== undefined);
          trackCache.current = { revision: summary.tracks_revision, rows: next };
        }
        const nextCoverage = item.supports_listening
          ? await api<Coverage>(`/items/${item.id}/music-disc-coverage`, {
              signal: controller.signal,
            })
          : undefined;
        if (controller.signal.aborted) return;
        setRows(next);
        setCoverage((current) => retainUnchanged(current, nextCoverage));
        setLoading(false);
        const outputs = JSON.stringify(
          next
            .flatMap((row) =>
              row.state.status === 'available' ? [row.state.representation_id] : [],
            )
            .sort(),
        );
        if (
          callbacks.current.onPrepared &&
          outputs !== notifiedOutputs.current &&
          outputs !== '[]'
        ) {
          const saved = await api<Item>(`/items/${item.id}`, { signal: controller.signal });
          if (controller.signal.aborted) return;
          notifiedOutputs.current = outputs;
          callbacks.current.onPrepared(saved);
        }
        timer = setTimeout(
          load,
          next.some((row) => row.state.status === 'preparing') ? 1500 : 5000,
        );
      } catch (value) {
        if (!controller.signal.aborted) {
          setLoading(false);
          if (
            isApiRequestError(value) &&
            (value.code === 'forbidden' || value.code === 'unauthenticated' || value.status === 404)
          ) {
            setRows([]);
          }
          report(value);
          if (
            !isApiRequestError(value) ||
            (!['forbidden', 'unauthenticated'].includes(value.code) && value.status !== 404)
          )
            timer = setTimeout(load, 5000);
        }
      }
    }
    void load();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [
    item.id,
    item.revision,
    captureRevisions,
    availabilityRefresh,
    item.music_details?.musicbrainz_release_id,
    item.music_details?.details_fetched,
    item.music_details?.discogs_release_id,
    item.music_details?.discogs_fetched,
  ]);

  // Excluded rows are files the album does not use, such as the MP3 copy of a
  // purchase that also has WAV files. List them apart so tracks are not doubled.
  const discs = React.useMemo(
    () =>
      groupDiscs(
        rows.filter((row) => row.album_selection !== 'excluded'),
        coverage,
      ),
    [rows, coverage],
  );
  const otherDiscs = React.useMemo(
    () =>
      groupDiscs(
        rows.filter((row) => row.album_selection === 'excluded'),
        coverage,
      ),
    [rows, coverage],
  );
  const otherCount = otherDiscs.reduce((count, [, tracks]) => count + tracks.length, 0);
  const playableRow = playableTrack;
  const queuedTrack = (row: Availability) => queueTrack(item, row);
  async function play(source?: string, track?: number) {
    playback.current?.abort();
    const controller = new AbortController();
    playback.current = controller;
    const signal = AbortSignal.any([controller.signal, requests.current.signal]);
    setPlayBusy(true);
    setError('');
    setQueueNotice('');
    try {
      const freshPromise = api<Availability[]>(`/items/${item.id}/music-tracks`, {
        signal,
        operation: 'Check playback tracks',
      });
      const snapshotPromise =
        track === undefined
          ? api<components['schemas']['AlbumPlaybackSnapshot']>(
              `/items/${item.id}/client-playback${source ? '?source=' + encodeURIComponent(source) : ''}`,
              { signal, operation: 'Load album playback selection' },
            )
          : Promise.resolve(undefined);
      const [fresh, snapshot] = await Promise.all([freshPromise, snapshotPromise]);
      signal.throwIfAborted();
      const scope =
        snapshot?.tracks ||
        fresh
          .filter((row) => row.source_representation_id === source && row.track_position === track)
          .slice(0, 1);
      if (!scope.length) throw new Error('No playable tracks are ready.');
      const selected = scope.map((target) => {
        const row = playableRow(
          fresh.filter(
            (row) =>
              row.capture_id === target.capture_id &&
              row.source_representation_id === target.source_representation_id &&
              row.track_position === target.track_position,
          ),
        );
        if (!row)
          throw new Error(
            `Track ${target.track_position} can’t be played in this browser. Your queue is unchanged.`,
          );
        return queuedTrack(row);
      });
      if (!startMusicTracks(selected)) throw new Error(queueTooLong);
      setQueueNotice(
        `Playing ${selected.length === 1 ? 'one track' : selected.length + ' tracks'}.`,
      );
    } catch (value) {
      if (!signal.aborted) report(value);
    } finally {
      controller.abort();
      if (playback.current === controller) {
        playback.current = null;
        if (!requests.current.signal.aborted) setPlayBusy(false);
      }
    }
  }
  async function enqueueAlbum() {
    setError('');
    setQueueNotice('');
    try {
      const tracks = await albumQueueTracks(item, requests.current.signal);
      queued(tracks.length, addMusicTracks(tracks));
    } catch (value) {
      if (!requests.current.signal.aborted) report(value);
    }
  }
  function enqueue(groups: Availability[][]) {
    const tracks = groups.flatMap((group) => {
      const row = playableRow(group);
      return row ? [queuedTrack(row)] : [];
    });
    queued(tracks.length, addMusicTracks(tracks));
  }
  // A full queue is an error; anything added is said as a note. Each
  // replaces the other, so an old message never sits beside a new one.
  function queued(count: number, added: number) {
    const message = queuedMessage(count, added);
    if (message.error) {
      setQueueNotice('');
      setError(message.text);
    } else {
      setError('');
      setQueueNotice(message.text);
    }
  }

  const renderDisc = (disc: DiscGroup, discIndex: number, other = false) => {
    const [key, tracks] = disc;
    const title = discTitle(coverage, disc, discIndex);
    const first = tracks[0][0];
    return (
      <article className="music-disc" key={key} data-disc-key={key}>
        <header>
          <strong>{title}</strong>
          {!other && (
            <button
              disabled={playBusy || !tracks.some(playableRow)}
              title="Replaces your queue"
              aria-label={`Play ${title.toLowerCase()}`}
              onClick={() => void play(first.source_representation_id)}
            >
              Play disc
            </button>
          )}
          {!other && onAddToList && (
            <ActionMenu label={`Disc ${discIndex + 1} actions`}>
              <button onClick={() => onAddToList(first.source_representation_id)}>
                Add disc to list
              </button>
            </ActionMenu>
          )}
        </header>
        <small className="playback-source">{importNote(item, first)}</small>
        {tracks.map((group, index) => {
          const first = group[0];
          const playable = playableRow(group);
          const flac = group.find(
            (row) => row.profile?.codec === 'flac' && row.state.status === 'available',
          );
          return (
            <div
              className="music-track"
              key={trackKey(first)}
              data-track-position={first.track_position}
              data-representation-id={
                playable?.state.status === 'available'
                  ? playable.state.representation_id
                  : undefined
              }
            >
              <div className="track-title">
                <button
                  className="track-play"
                  disabled={playBusy || !playable}
                  aria-label={`Play track ${first.display_position ?? first.track_position}: ${first.title}`}
                  title={
                    playable
                      ? 'Play now (replaces your queue)'
                      : 'Can’t play in this browser. See formats below.'
                  }
                  onClick={() => void play(first.source_representation_id, first.track_position)}
                >
                  Play
                </button>
                <strong title={first.title}>
                  {first.display_position ?? first.track_position}. {first.title}
                </strong>
                {first.artist &&
                  first.artist.trim().toLowerCase() !== item.subtitle.trim().toLowerCase() && (
                    <small className="track-artist">{first.artist}</small>
                  )}
                {!first.profile && first.disc_position && sharedDisc(tracks) === undefined && (
                  <small>Disc {first.disc_position}</small>
                )}
                <ActionMenu label={`Track ${first.track_position} actions`}>
                  {onAddToList && (
                    <button
                      onClick={() =>
                        onAddToList(first.source_representation_id, first.track_position)
                      }
                    >
                      Add track to list
                    </button>
                  )}
                  <button disabled={!playable} onClick={() => enqueue([group])}>
                    Add to queue
                  </button>
                </ActionMenu>
              </div>
              {showCredits && (first.credits?.length ?? 0) > 0 && (
                <small className="track-credits">
                  {(() => {
                    const grouped = new Map<string, NonNullable<Availability['credits']>>();
                    for (const credit of first.credits ?? []) {
                      const list = grouped.get(credit.role_label) ?? [];
                      if (
                        !list.some(
                          (existing) =>
                            existing.name === credit.name && existing.detail === credit.detail,
                        )
                      ) {
                        list.push(credit);
                      }
                      grouped.set(credit.role_label, list);
                    }
                    return [...grouped.entries()].map(([roleLabel, credits], groupIndex) => (
                      <React.Fragment key={roleLabel}>
                        {groupIndex > 0 && ' · '}
                        {roleLabel}:{' '}
                        {credits.map((credit, idx) => (
                          <React.Fragment key={`${credit.name}:${credit.detail ?? ''}`}>
                            {idx > 0 && ', '}
                            {onOpenCredit && credit.person_key ? (
                              <button
                                type="button"
                                className="link-button"
                                onClick={() => onOpenCredit(credit.role, credit.person_key!)}
                              >
                                {credit.name}
                              </button>
                            ) : (
                              credit.name
                            )}
                            {credit.detail ? ` (${credit.detail})` : ''}
                          </React.Fragment>
                        ))}
                      </React.Fragment>
                    ));
                  })()}
                </small>
              )}
              <div className="track-formats" role="group" aria-label="Track formats">
                {group.map((row) => {
                  const label = row.profile
                    ? profileLabel(row.profile)
                    : `${row.audio_format?.codec.toUpperCase() || 'Audio'} original`;
                  const compactLabel = !row.profile
                    ? row.audio_format?.codec.toUpperCase() || 'Original'
                    : row.profile.codec === 'flac'
                      ? 'FLAC'
                      : `${group.find((value) => value.profile?.codec === 'opus') === row ? 'Opus ' : ''}${row.profile.bitrate_kbps}k`;
                  const detail = `${label}: ${stateLabel(row)}`;
                  if (row.state.status === 'available') {
                    const enriched = row.profile?.codec === 'flac' && item.album_downloads;
                    const url = enriched
                      ? `/api/v1/items/${item.id}/music-exports/${row.source_representation_id}/${row.track_position}`
                      : mediaUrl(item.id, row)!;
                    return (
                      <a
                        className="track-format ready"
                        key={label}
                        href={url}
                        download
                        aria-label={
                          enriched
                            ? 'Download FLAC with album details and available cover art'
                            : `Download ${label} · ${stateLabel(row)}`
                        }
                        title={
                          enriched
                            ? 'Download FLAC with album details and available cover art'
                            : `Download ${detail}`
                        }
                      >
                        <span aria-hidden="true">✓</span> {compactLabel}
                      </a>
                    );
                  }
                  if (row.state.status === 'preparing')
                    return (
                      <span
                        className="track-format preparing"
                        key={label}
                        role="img"
                        aria-label={`${label}: Being made…`}
                        title={`${label}: Being made…`}
                      >
                        <span aria-hidden="true">…</span> {compactLabel}
                      </span>
                    );
                  // A missing saved copy isn't a problem: the original plays through live
                  // conversion. Extra formats are made on the Files tab.
                  return null;
                })}
                {flac && !canDecode(flac) && (
                  <InfoHelp label="FLAC playback">
                    This browser can’t play FLAC. Download the file to play it in another app.
                  </InfoHelp>
                )}
              </div>
            </div>
          );
        })}
      </article>
    );
  };
  if (!rows.length && !error && !item.supports_listening) return null;
  return (
    <section className="album-tracks" aria-label="Album tracks">
      {loading && <p role="status">Checking tracks…</p>}
      {!loading && !rows.length && !error && (
        <p className="notice">
          {item.digital_audio
            ? item.content_permissions.can_edit
              ? 'Purchased files are saved but not ready to play yet. Activity shows how far they are.'
              : 'No purchased tracks are ready yet.'
            : item.files_only
              ? `Files only, nothing to play (${item.files_only}).`
              : item.captures.length
                ? item.content_permissions.can_edit
                  ? 'No playable audio tracks found. Check that the full CD was imported.'
                  : 'No playable audio tracks found.'
                : 'No files attached yet.'}
          {!item.captures.length && item.content_permissions.can_edit && onOpenFiles && (
            <>
              {' '}
              <button type="button" onClick={onOpenFiles}>
                Add files
              </button>
            </>
          )}
        </p>
      )}
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      {/* Curators see this once, in the problem strip, with its fix. */}
      {!editingAllowed && rows.some((row) => row.album_selection === 'needs_review') && (
        <p className="notice">
          Some tracks have more than one version, so the album can’t play as a whole yet. A curator
          can choose which one plays.
        </p>
      )}
      {queueNotice && <p role="status">{queueNotice}</p>}
      <div className="album-track-toolbar" ref={toolbar}>
        <h3>{collectionType(item.domain.module).trackList}</h3>
        {!editing && hasCredits && (
          <button
            type="button"
            role="switch"
            aria-checked={showCredits}
            className="edit-switch"
            onClick={() => setShowCredits((value) => !value)}
          >
            <span aria-hidden="true" className="edit-switch-track" />
            Show credits
          </button>
        )}
        {editingAllowed && (editing || rows.length > 0) && (
          <button
            ref={editSwitch}
            type="button"
            role="switch"
            aria-checked={editing}
            className="edit-switch"
            onClick={switchEditing}
          >
            <span aria-hidden="true" className="edit-switch-track" />
            Edit tracks
          </button>
        )}
        {!editing && albumPlayback && discs.length > 0 && (
          <button className="primary" disabled={loading || playBusy} onClick={() => void play()}>
            Play album
          </button>
        )}
        {!editing && albumPlayback && discs.some(([, tracks]) => tracks.some(playableRow)) && (
          <button disabled={playBusy} onClick={() => void enqueueAlbum()}>
            Add album to queue
          </button>
        )}
        {!editing && (
          <ActionMenu label="Album actions">
            {coverage?.album_zip_available && (
              <a href={`/api/v1/items/${item.id}/music-exports/album.zip`} download>
                {coverage.album_export_profiles?.some((p) => p.codec === 'flac')
                  ? 'Download album (FLAC .zip)'
                  : 'Download album (.zip)'}
              </a>
            )}
            {(coverage?.album_export_profiles ?? [])
              .filter((profile) => profile.codec === 'opus')
              .map((profile) => (
                <a
                  key={`opus-${profile.bitrate_kbps}`}
                  href={`/api/v1/items/${item.id}/music-exports/album.zip?opus_bitrate_kbps=${profile.bitrate_kbps}`}
                  download
                >
                  Download album (Opus {profile.bitrate_kbps}k .zip)
                </a>
              ))}
            {onAddToList && discs.length > 0 && (
              <button onClick={() => onAddToList()}>Add album to list</button>
            )}
            <button
              onClick={() => {
                setError('');
                setAvailabilityRefresh((value) => value + 1);
              }}
            >
              Refresh tracks
            </button>
          </ActionMenu>
        )}
      </div>
      {editing ? (
        <LazyManagement
          key={item.id}
          name="curation"
          part="TrackEditor"
          props={{
            item,
            rows,
            coverage,
            onDirty: (dirty: boolean) => {
              editingDirty.current = dirty;
            },
            onCancel: closeEditing,
            onSaved: (saved: Item, text: string) => {
              closeEditing();
              setQueueNotice(text);
              setAvailabilityRefresh((v) => v + 1);
              callbacks.current.onPrepared?.(saved);
            },
            onSessionExpired,
          }}
        />
      ) : (
        <>
          {discs.map((disc, index) => renderDisc(disc, index))}
          {otherCount > 0 && (
            <details className="other-tracks">
              <summary>
                {otherCount} {otherCount === 1 ? 'file' : 'files'} not part of the album
              </summary>
              <p className="muted">
                Other copies saved with this album, such as an MP3 version beside lossless files.
                They stay saved but are left out of album playback and lists.
                {editingAllowed && ' Use Edit tracks to play one in the album.'}
              </p>
              {otherDiscs.map((disc, index) => renderDisc(disc, index, true))}
            </details>
          )}
        </>
      )}
    </section>
  );
}
