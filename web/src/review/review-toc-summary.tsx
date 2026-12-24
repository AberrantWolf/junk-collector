import React, {
  useEffect,
  useState,
  api,
  collectionType,
  requestErrorMessage,
} from '@collector/runtime';
import type { components } from '../generated/api';

type S = components['schemas'];
type Item = S['PresentedItem'];
type Coverage = S['MusicAlbumCoverage'];
type TrackRow = S['MusicTrackAvailability'];

function formatDuration(ms: number | null): string {
  if (ms == null || !Number.isFinite(ms) || ms <= 0) return '—';
  const totalSeconds = Math.round(ms / 1000);
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  return `${minutes}:${String(seconds).padStart(2, '0')}`;
}

function trackLengthMs(row: TrackRow): number | null {
  const rate = row.audio_format?.sample_rate ?? (row.is_disc_track ? 44100 : undefined);
  const frames = Number(row.frame_count);
  return rate && Number.isFinite(frames) && frames > 0 ? Math.round((frames * 1000) / rate) : null;
}

/**
 * Folder / original import provenance for Review's header, so a curator can
 * identify which rip or folder an entry came from while searching MusicBrainz.
 */
export function ReviewImportOrigin({ item }: { item: Item }) {
  const rawTitle = item.inventory_title?.trim();
  const importName =
    rawTitle && rawTitle.toLowerCase() !== item.title.trim().toLowerCase() ? rawTitle : null;
  const folders = [
    ...new Set(
      item.captures
        .map((capture) =>
          capture.origin?.kind === 'server_folder' ? capture.origin.folder?.trim() || '' : '',
        )
        .filter(Boolean),
    ),
  ];
  const parts: string[] = [];
  if (importName) parts.push(`Import: ${importName}`);
  if (folders.length > 0) {
    const folderText = folders.join(', ');
    if (!importName || folderText.toLowerCase() !== importName.toLowerCase()) {
      parts.push(`Folder: ${folderText}`);
    }
  }
  if (parts.length === 0) return null;
  return <p className="review-import-origin">{parts.join(' · ')}</p>;
}

/**
 * Expandable TOC and track-length readout for Review's entry panel. Loads
 * catalog track/coverage metadata lazily when expanded so manually searching
 * MusicBrainz by track count, lengths, or Disc ID doesn't require leaving Review.
 */
export function ReviewTocSummary({ item }: { item: Item }) {
  const [open, setOpen] = useState(false);
  const [state, setState] = useState<{
    key: string;
    coverage?: Coverage;
    tracks?: TrackRow[];
    error?: string;
  }>();
  const key = `${item.id}:${item.revision}`;

  useEffect(() => {
    if (!open || !item.supports_listening || state?.key === key) return;
    const controller = new AbortController();
    Promise.all([
      api<Coverage>(`/items/${encodeURIComponent(item.id)}/music-disc-coverage`, {
        signal: controller.signal,
      }),
      api<TrackRow[]>(`/items/${encodeURIComponent(item.id)}/music-tracks`, {
        signal: controller.signal,
      }),
    ])
      .then(([coverage, tracks]) => {
        if (!controller.signal.aborted) setState({ key, coverage, tracks });
      })
      .catch((error) => {
        if (!controller.signal.aborted) {
          setState({ key, error: requestErrorMessage(error, 'Could not load track list.') });
        }
      });
    return () => controller.abort();
  }, [open, key, item.id, item.supports_listening]);

  if (!item.supports_listening || item.captures.length === 0) return null;

  const loaded = state?.key === key ? state : undefined;
  const tracksBySource = new Map<
    string,
    { position: number; title: string; ms: number | null }[]
  >();
  if (loaded?.tracks) {
    for (const row of loaded.tracks) {
      const list = tracksBySource.get(row.source_representation_id) ?? [];
      if (list.some((existing) => existing.position === row.track_position)) continue;
      list.push({
        position: row.track_position,
        title: row.title || `Track ${row.track_position}`,
        ms: trackLengthMs(row),
      });
      tracksBySource.set(row.source_representation_id, list);
    }
    for (const list of tracksBySource.values()) {
      list.sort((a, b) => a.position - b.position);
    }
  }

  return (
    <details
      className="review-toc-details"
      open={open}
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary>Disc TOC &amp; track lengths</summary>
      {!loaded && <p className="muted">Loading TOC and track lengths…</p>}
      {loaded?.error && (
        <p role="alert" className="notice error">
          {loaded.error}
        </p>
      )}
      {loaded?.coverage && (
        <div className="review-toc-body">
          {loaded.coverage.sources.length === 0 && (
            <p className="muted">No track layout recorded yet.</p>
          )}
          {loaded.coverage.sources.map((source, index) => {
            const tracks = tracksBySource.get(source.source_representation_id) ?? [];
            const knownMs = tracks
              .map((track) => track.ms)
              .filter((ms): ms is number => ms != null);
            const totalMs = knownMs.length > 0 ? knownMs.reduce((sum, ms) => sum + ms, 0) : null;
            const trackCount = source.track_count ?? tracks.length;
            const discLabel = source.medium_position
              ? `Disc ${source.medium_position}`
              : source.assigned_medium_position != null
                ? `Disc ${source.assigned_medium_position} (doesn’t match)`
                : loaded.coverage!.media.length > 1 && source.recorded_disc_id
                  ? 'Unassigned CD'
                  : loaded.coverage!.sources.length > 1
                    ? `Import ${index + 1}`
                    : 'Disc';
            return (
              <div className="review-toc-source" key={source.source_representation_id}>
                <div className="review-toc-header">
                  <strong>
                    {discLabel} · {trackCount} {trackCount === 1 ? 'track' : 'tracks'}
                    {totalMs != null ? ` · ${formatDuration(totalMs)}` : ''}
                  </strong>
                  {source.file_label && <small>{source.file_label}</small>}
                  {source.recorded_disc_id && (
                    <small>
                      Disc ID:{' '}
                      {collectionType(item.domain.module).key === 'music' ? (
                        <a
                          href={`https://musicbrainz.org/cdtoc/${encodeURIComponent(source.recorded_disc_id)}`}
                          target="_blank"
                          rel="noopener noreferrer"
                        >
                          {source.recorded_disc_id}
                        </a>
                      ) : (
                        source.recorded_disc_id
                      )}
                    </small>
                  )}
                </div>
                {tracks.length > 0 && (
                  <ol className="review-toc-tracks">
                    {tracks.map((track) => (
                      <li key={track.position}>
                        <span className="review-toc-track-num">
                          {String(track.position).padStart(2, '0')}.
                        </span>{' '}
                        <span className="review-toc-track-title">{track.title}</span>
                        <span className="review-toc-track-len">{formatDuration(track.ms)}</span>
                      </li>
                    ))}
                  </ol>
                )}
              </div>
            );
          })}
        </div>
      )}
    </details>
  );
}
