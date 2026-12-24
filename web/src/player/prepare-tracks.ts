import type { components } from '../generated/api';
import type { QueuedTrack } from './music-queue';
import type { PlaybackFormat } from './playback-preference';

export type PrepareTracksRequest = components['schemas']['PrepareTracksRequest'];
export type PrepareTrackTarget = components['schemas']['PrepareTrackTarget'];

export const MAX_CLIENT_PREPARE_LOOKAHEAD = 20;

function playsDirectly(track: QueuedTrack, format: PlaybackFormat): boolean {
  if (track.liveOnly) return false;
  if (format === 'original') return true;
  if (format === 'high_bandwidth') {
    return track.mediaType === 'audio/flac' || track.mediaType === 'audio/mpeg';
  }
  return false;
}

function toPrepareTarget(track: QueuedTrack): PrepareTrackTarget {
  if (track.sourceId && track.sourcePosition) {
    return {
      item_id: track.itemId,
      source_id: track.sourceId,
      track: track.sourcePosition,
    };
  }
  return {
    item_id: track.itemId,
    source_id: track.representationId,
    file: track.fileIndex,
  };
}

function targetKey(target: PrepareTrackTarget): string {
  return `${target.item_id}:${target.source_id}:${target.track ?? ''}:${target.file ?? ''}`;
}

/**
 * Select upcoming queue tracks that will need server-side conversion in the
 * active playback mode so the server can pre-convert them into the conversion
 * cache at low priority behind foreground playback.
 *
 * The server enforces its configured `tracks_ahead` policy cap; the client
 * sends up to `maxLookahead` upcoming convertible targets in queue order.
 */
export function selectTracksToPrepare(
  tracks: readonly QueuedTrack[],
  currentId: string | null,
  format: PlaybackFormat,
  bitrate: number,
  maxLookahead = MAX_CLIENT_PREPARE_LOOKAHEAD,
): PrepareTracksRequest | null {
  if (format === 'original' || !currentId || maxLookahead <= 0) return null;
  const currentIndex = tracks.findIndex((track) => track.id === currentId);
  if (currentIndex < 0) return null;

  const targets: PrepareTrackTarget[] = [];
  const seen = new Set<string>();
  for (let i = currentIndex + 1; i < tracks.length && targets.length < maxLookahead; i++) {
    const track = tracks[i];
    if (playsDirectly(track, format)) continue;
    const target = toPrepareTarget(track);
    const key = targetKey(target);
    if (seen.has(key)) continue;
    seen.add(key);
    targets.push(target);
  }
  if (!targets.length) return null;
  return format === 'low_bandwidth'
    ? { mode: 'low_bandwidth', bitrate, tracks: targets }
    : { mode: 'high_bandwidth', tracks: targets };
}

export function prepareRequestSignature(request: PrepareTracksRequest | null): string {
  return request ? JSON.stringify(request) : '';
}

export async function requestPrepareTracks(
  post: (path: string, init?: RequestInit) => Promise<unknown>,
  request: PrepareTracksRequest,
  signal?: AbortSignal,
): Promise<boolean> {
  if (signal?.aborted) return false;
  try {
    await post('/music/prepare', {
      method: 'POST',
      body: JSON.stringify(request),
      signal,
    });
    return !signal?.aborted;
  } catch {
    /* Pre-conversion is opportunistic; never interrupt active playback. */
    return false;
  }
}
