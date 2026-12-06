import React, {
  useEffect,
  useRef,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
  retainUnchanged,
} from '@collector/runtime';
import type { components } from '../generated/api';

type Coverage = components['schemas']['MusicAlbumCoverage'];
type Props = {
  itemId: string;
  releaseId: string;
  refreshKey: string;
  suspended: boolean;
  onSessionExpired: () => void;
};

// The application coverage response owns TOC eligibility and registration checks.
// Scope results to the selected release and revision so obsolete requests cannot
// leave an actionable link beside a different selection.
export default function MusicBrainzDiscSubmission({
  itemId,
  releaseId,
  refreshKey,
  suspended,
  onSessionExpired,
}: Props) {
  const [retry, setRetry] = useState(0);
  const scope = JSON.stringify([itemId, releaseId, refreshKey, suspended, retry]);
  const [result, setResult] = useState<{ scope: string; coverage?: Coverage; error?: string }>();
  const expired = useRef(onSessionExpired);
  expired.current = onSessionExpired;
  useEffect(() => {
    if (suspended) return;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    async function load() {
      try {
        const coverage = await api<Coverage>(`/items/${itemId}/music-disc-coverage`, {
          signal: controller.signal,
        });
        if (controller.signal.aborted) return;
        setResult((current) => retainUnchanged(current, { scope, coverage }));
        timer = setTimeout(load, 5000);
      } catch (error) {
        if (controller.signal.aborted) return;
        setResult({
          scope,
          error: requestErrorMessage(error, 'Disc ID submission is unavailable.'),
        });
        if (isApiRequestError(error) && error.code === 'unauthenticated') {
          expired.current();
          return;
        }
        if (
          !isApiRequestError(error) ||
          (!['forbidden', 'unauthenticated'].includes(error.code) && error.status !== 404)
        )
          timer = setTimeout(load, 5000);
      }
    }
    void load();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [scope, itemId, suspended]);
  if (suspended || result?.scope !== scope) return null;
  if (result.error)
    return (
      <div className="metadata-disc-submissions">
        <p role="alert">{result.error}</p>
        <button onClick={() => setRetry((value) => value + 1)}>Retry</button>
      </div>
    );
  const seen = new Set<string>();
  const coverage = result.coverage;
  const sources =
    coverage?.release_id === releaseId
      ? coverage.sources.filter((source) => {
          const toc = source.musicbrainz_submission_toc;
          if (!toc || seen.has(toc)) return false;
          seen.add(toc);
          return true;
        })
      : [];
  if (!sources.length || !coverage) return null;
  const coveredPositions = new Set(
    coverage.sources
      .map((source) => source.medium_position)
      .filter((position): position is number => position != null),
  );
  const labelFor = (source: Coverage['sources'][number], index: number): string => {
    const position = source.medium_position ?? source.assigned_medium_position;
    const tracks =
      source.track_count != null
        ? `${source.track_count} ${source.track_count === 1 ? 'track' : 'tracks'}`
        : undefined;
    let lead: string;
    if (position != null) {
      lead = tracks ? `Disc ${position} · ${tracks}` : `Disc ${position}`;
    } else if (coverage.media.length === 1) {
      lead = tracks ? `Disc 1 · ${tracks}` : 'Disc 1';
    } else {
      const matchingUncovered =
        source.track_count != null
          ? coverage.media.filter(
              (medium) =>
                medium.track_count === source.track_count && !coveredPositions.has(medium.position),
            )
          : [];
      if (matchingUncovered.length === 1) {
        lead = `Unassigned CD · ${tracks} (same count as Disc ${matchingUncovered[0].position})`;
      } else {
        lead = tracks ? `Unassigned CD · ${tracks}` : `Import ${index + 1}`;
      }
    }
    const parts = [lead];
    if (source.file_label) parts.push(source.file_label);
    if (source.recorded_disc_id) parts.push(`Disc ID: ${source.recorded_disc_id}`);
    return parts.join(' · ');
  };
  return (
    <div className="metadata-disc-submissions">
      {sources.map((source, index) => (
        <div key={source.source_representation_id}>
          <small>{labelFor(source, index)}</small>
          <a
            className="musicbrainz-submit"
            href={`https://musicbrainz.org/cdtoc/attach?${new URLSearchParams({ toc: source.musicbrainz_submission_toc!, 'filter-release.query': releaseId })}`}
            target="_blank"
            rel="noopener noreferrer"
          >
            Submit Disc ID to MusicBrainz
          </a>
        </div>
      ))}
      <small>
        {coverage.media.length > 1
          ? 'On MusicBrainz, pick the matching disc of this release, then refresh this release.'
          : 'Confirm on MusicBrainz, then refresh this release.'}
      </small>
    </div>
  );
}
