import { useSyncExternalStore } from 'react';
import { setPlaybackPreferenceUser, type PlaybackFormat } from './playback-preference';

// Personal browser activity: immutable coordinates, never paths or media bytes.
export type QueuedTrack = {
  id: string;
  itemId: string;
  collectionId: string;
  album: string;
  artist?: string;
  title: string;
  position: number;
  representationId: string;
  fileIndex: number;
  mediaType: string;
  artwork?: string;
  original?: boolean;
  sourceId?: string;
  sourcePosition?: number;
  seconds?: number;
  liveOnly?: boolean;
};
export const MAX_MUSIC_QUEUE = 5000;
// What every Play, Add to queue and Play next says about the limit, worded
// from MAX_MUSIC_QUEUE so the sentences never drift from it.
const queueLimit = `${MAX_MUSIC_QUEUE.toLocaleString('en')} tracks`;
export const queueTooLong = `The queue holds up to ${queueLimit}. Play a smaller selection.`;
// What adding `count` tracks says when `added` of them fit. `title` names a
// single track or file. Nothing added is an error, not a success.
export function queuedMessage(
  count: number,
  added: number,
  title?: string,
): { error: boolean; text: string } {
  if (!added)
    return { error: true, text: `Your queue is full (${queueLimit}). Remove tracks to add more.` };
  if (added < count)
    return {
      error: false,
      text: `Added ${added} of ${count} tracks. The queue is full (${queueLimit}).`,
    };
  return {
    error: false,
    text:
      title && count === 1
        ? `Added “${title}” to your queue.`
        : `Added ${added} ${added === 1 ? 'track' : 'tracks'} to your queue.`,
  };
}
type Queue = { tracks: QueuedTrack[]; current: string | null; playRequest?: string };
export type PlaybackStatus = 'idle' | 'playing' | 'paused';
export type MusicPlaybackState = { trackId: string | null; status: PlaybackStatus };
type PlaybackController = { pause: () => void; resume: () => void };
const empty: Queue = { tracks: [], current: null };
const idlePlayback: MusicPlaybackState = { trackId: null, status: 'idle' };
let owner: string | undefined;
let state: Queue = empty;
let playbackState: MusicPlaybackState = idlePlayback;
let playbackController: PlaybackController | null = null;
const listeners = new Set<() => void>();
const playbackListeners = new Set<() => void>();
const storageKey = () => `collector.music-queue.v1.${owner}`;
const uuid = (v: unknown): v is string => typeof v === 'string' && /^[0-9a-f-]{36}$/i.test(v);
function valid(v: QueuedTrack) {
  return (
    v &&
    uuid(v.id) &&
    uuid(v.itemId) &&
    uuid(v.collectionId) &&
    uuid(v.representationId) &&
    Number.isInteger(v.fileIndex) &&
    v.fileIndex >= 0 &&
    Number.isInteger(v.position) &&
    v.position >= 0 &&
    typeof v.album === 'string' &&
    v.album.length <= 4096 &&
    typeof v.title === 'string' &&
    v.title.length <= 4096 &&
    (v.artist === undefined || (typeof v.artist === 'string' && v.artist.length <= 4096)) &&
    typeof v.mediaType === 'string' &&
    v.mediaType.length < 100 &&
    (!v.artwork || uuid(v.artwork)) &&
    (v.original === undefined || typeof v.original === 'boolean') &&
    (v.liveOnly === undefined || typeof v.liveOnly === 'boolean') &&
    (v.seconds === undefined || (Number.isFinite(v.seconds) && v.seconds > 0)) &&
    ((v.sourceId === undefined && v.sourcePosition === undefined) ||
      (uuid(v.sourceId) &&
        Number.isInteger(v.sourcePosition) &&
        v.sourcePosition! > 0 &&
        v.sourcePosition! <= 65535))
  );
}
// Normalize legacy persisted queue entries (e.g. saved derivatives migrated to
// the conversion cache) so they stream from their original source instead of
// requesting a removed derivative representation URL.
function normalizeTrack(raw: unknown): QueuedTrack | null {
  if (!raw || typeof raw !== 'object') return null;
  const { opusBitrate: _retired, ...rest } = raw as Record<string, unknown>;
  const track = rest as QueuedTrack;
  if (track.original === false) {
    track.liveOnly = true;
    if (uuid(track.sourceId) && Number.isInteger(track.sourcePosition)) {
      track.representationId = track.sourceId;
      track.fileIndex = 0;
    }
  }
  return valid(track) ? track : null;
}
function publish(next: Queue, persist = true) {
  state = next;
  if (owner && persist)
    try {
      localStorage.setItem(storageKey(), JSON.stringify(next));
    } catch {
      /* Disabled/full local storage must not prevent playback. */
    }
  for (const listener of listeners) listener();
}
function notifyPlayback() {
  for (const listener of playbackListeners) listener();
}
export function setMusicPlaybackState(next: MusicPlaybackState) {
  if (playbackState.trackId === next.trackId && playbackState.status === next.status) return;
  playbackState = next;
  notifyPlayback();
}
export function useMusicPlayback() {
  return useSyncExternalStore(
    (listener) => {
      playbackListeners.add(listener);
      return () => {
        playbackListeners.delete(listener);
      };
    },
    () => playbackState,
  );
}
export function registerMusicPlaybackController(controller: PlaybackController | null) {
  playbackController = controller;
}
export function pauseMusicPlayback() {
  if (!playbackController) return false;
  playbackController.pause();
  return true;
}
export function resumeMusicPlayback() {
  if (!playbackController) return false;
  playbackController.resume();
  return true;
}
export function matchesQueuedTrack(
  track: QueuedTrack | undefined,
  target: {
    itemId: string;
    sourceId: string;
    sourcePosition: number;
    variants?: ReadonlyArray<{ representationId: string; fileIndex: number }>;
  },
): boolean {
  if (!track || track.itemId !== target.itemId) return false;
  if (track.sourceId !== undefined && track.sourcePosition !== undefined) {
    return track.sourceId === target.sourceId && track.sourcePosition === target.sourcePosition;
  }
  return (
    target.variants?.some(
      (v) => v.representationId === track.representationId && v.fileIndex === track.fileIndex,
    ) ?? false
  );
}
export function setMusicQueueUser(user?: string) {
  setPlaybackPreferenceUser(user);
  if (owner === user) return;
  owner = user;
  setMusicPlaybackState(idlePlayback);
  let next = empty;
  if (user)
    try {
      const text = localStorage.getItem(storageKey());
      if (text && text.length < 8_000_000) {
        const value = JSON.parse(text);
        if (Array.isArray(value.tracks) && value.tracks.length <= MAX_MUSIC_QUEUE) {
          const normalized = value.tracks.map(normalizeTrack);
          if (
            normalized.every((v: QueuedTrack | null): v is QueuedTrack => v !== null) &&
            new Set(normalized.map((v: QueuedTrack) => v.id)).size === normalized.length
          )
            next = {
              tracks: normalized,
              current: normalized.some((v: QueuedTrack) => v.id === value.current)
                ? value.current
                : normalized[0]?.id || null,
            };
        }
      }
    } catch {
      /* Malformed local state starts empty. */
    }
  publish(next, false);
}
export function useMusicQueue() {
  return useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    () => state,
  );
}
export function addMusicTracks(tracks: Omit<QueuedTrack, 'id'>[]) {
  if (!owner) return 0;
  const additions = tracks
    .slice(0, MAX_MUSIC_QUEUE - state.tracks.length)
    .map((track) => ({ ...track, id: crypto.randomUUID() }));
  publish({
    tracks: [...state.tracks, ...additions],
    current: state.current || additions[0]?.id || null,
  });
  return additions.length;
}
// Puts tracks straight after the current one, so they play next without
// replacing the queue. An empty queue just receives them, like adding.
// Several picks made while the same track plays keep the order they were
// picked in: each goes after the previous pick, not in front of it.
let nextRun: { current: string; last: string } | undefined;
export function playNextMusicTracks(tracks: Omit<QueuedTrack, 'id'>[]) {
  if (!owner) return 0;
  const additions = tracks
    .slice(0, MAX_MUSIC_QUEUE - state.tracks.length)
    .map((track) => ({ ...track, id: crypto.randomUUID() }));
  if (!additions.length) return 0;
  const current = state.tracks.findIndex((t) => t.id === state.current);
  const previous =
    nextRun && nextRun.current === state.current
      ? state.tracks.findIndex((t) => t.id === nextRun!.last)
      : -1;
  const at = current < 0 ? state.tracks.length : previous > current ? previous + 1 : current + 1;
  const selected = state.current || additions[0].id;
  publish({
    tracks: [...state.tracks.slice(0, at), ...additions, ...state.tracks.slice(at)],
    current: selected,
  });
  nextRun = { current: selected, last: additions.at(-1)!.id };
  return additions.length;
}
export function selectMusicTrack(id: string) {
  if (state.tracks.some((t) => t.id === id)) publish({ ...state, current: id });
}
export function removeMusicTrack(id: string) {
  const index = state.tracks.findIndex((t) => t.id === id);
  const tracks = state.tracks.filter((t) => t.id !== id);
  publish({
    tracks,
    current:
      state.current === id ? tracks[index]?.id || tracks[index - 1]?.id || null : state.current,
  });
}
export function reorderMusicTrack(id: string, delta: number) {
  const tracks = [...state.tracks];
  const index = tracks.findIndex((t) => t.id === id);
  const next = index + delta;
  if (index < 0 || next < 0 || next >= tracks.length) return;
  [tracks[index], tracks[next]] = [tracks[next], tracks[index]];
  publish({ ...state, tracks });
}
export function clearMusicQueue() {
  setMusicPlaybackState(idlePlayback);
  publish(empty);
}
export function musicTrackUrl(track: QueuedTrack) {
  return `/api/v1/items/${track.itemId}/representations/${track.representationId}/${track.fileIndex}`;
}

export function streamTrackUrl(
  track: QueuedTrack,
  mode: PlaybackFormat,
  bitrate: number,
  start = 0,
) {
  const query = new URLSearchParams({ mode });
  if (mode === 'low_bandwidth') query.set('bitrate', String(bitrate));
  if (track.sourceId && track.sourcePosition) query.set('track', String(track.sourcePosition));
  else query.set('file', String(track.fileIndex));
  if (start > 0) query.set('start_ms', String(Math.floor(start * 1000)));
  return `/api/v1/items/${track.itemId}/music-stream/${track.sourceId || track.representationId}?${query}`;
}

export function audioMediaType(name: string): string | undefined {
  return (
    {
      flac: 'audio/flac',
      mp3: 'audio/mpeg',
      wav: 'audio/wav',
      opus: 'audio/ogg; codecs=opus',
      ogg: 'audio/ogg',
    } as Record<string, string>
  )[name.split('.').pop()?.toLowerCase() || ''];
}

// Explicit user playback replaces the queue atomically; reload never restores autoplay.
export function startMusicTracks(tracks: Omit<QueuedTrack, 'id'>[], shuffle = false) {
  if (!owner || !tracks.length || tracks.length > MAX_MUSIC_QUEUE) return false;
  const next = tracks.map((track) => ({ ...track, id: crypto.randomUUID() }));
  if (shuffle)
    for (let i = next.length - 1; i > 0; i--) {
      const j = Math.floor(Math.random() * (i + 1));
      [next[i], next[j]] = [next[j], next[i]];
    }
  publish({ tracks: next, current: next[0].id, playRequest: next[0].id });
  return true;
}
