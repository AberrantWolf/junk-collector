import React, {
  useEffect,
  useState,
  api,
  isApiRequestError,
  retainUnchanged,
} from '@collector/runtime';
import type { components } from '../generated/api';
import {
  compareWithFiles,
  fileLengths,
  fileSources,
  formatLength,
  type DiscComparison,
  type FileLengths,
  type FileSource,
} from './identity-model';

// A match set beside the entry's own files: track counts, the disc's own ID
// and track lengths, disc by disc. Shown only for matches that list their
// discs and tracks. Owned by chunk E2.

type Item = components['schemas']['PresentedItem'];
type Layout = components['schemas']['MetadataMusicLayout'];
export type FileFacts = { sources: FileSource[]; lengths: FileLengths };

// What the comparison needs from the entry's files, read once per entry
// version. `wanted` is false when no match lists discs, so nothing is read.
export function useFileFacts(
  item: Item,
  wanted: boolean,
  onSessionExpired: () => void,
): { facts?: FileFacts; failed: boolean } {
  const [state, setState] = useState<{ key: string; facts?: FileFacts; failed: boolean }>({
    key: '',
    failed: false,
  });
  const key = `${item.id}/${item.revision}`;
  useEffect(() => {
    if (!wanted) return;
    const controller = new AbortController();
    Promise.all([
      api<components['schemas']['MusicAlbumCoverage']>(`/items/${item.id}/music-disc-coverage`, {
        signal: controller.signal,
      }),
      api<components['schemas']['MusicTrackAvailability'][]>(`/items/${item.id}/music-tracks`, {
        signal: controller.signal,
      }),
    ])
      .then(([coverage, tracks]) => {
        if (!controller.signal.aborted)
          setState((current) =>
            retainUnchanged(current, {
              key,
              facts: { sources: fileSources(coverage), lengths: fileLengths(tracks) },
              failed: false,
            }),
          );
      })
      .catch((error) => {
        if (controller.signal.aborted) return;
        if (isApiRequestError(error) && error.code === 'unauthenticated') onSessionExpired();
        else setState({ key, failed: true });
      });
    return () => controller.abort();
  }, [key, wanted]);
  return state.key === key ? state : { failed: false };
}

function discIdLine(disc: DiscComparison): string {
  const id = disc.file?.discId ? ` (${disc.file.discId})` : '';
  switch (disc.discId) {
    case 'same':
      return `Disc ID: the same${id}`;
    case 'not_listed':
      return `Disc ID: yours isn’t listed for this release${id}`;
    case 'none_listed':
      return `Disc ID: the release lists none${id}`;
    case 'none_recorded':
      return 'Disc ID: none recorded for your files';
    default:
      return '';
  }
}

// The verdict line and, behind a disclosure, the side-by-side tables.
// `open` starts the disclosure open, as it is for the chosen match.
export function MatchFit({
  layout,
  facts,
  failed,
  open = false,
}: {
  layout: Layout;
  facts?: FileFacts;
  failed: boolean;
  open?: boolean;
}) {
  if (failed)
    return <p className="muted">Your files couldn't be read for a comparison just now.</p>;
  if (!facts)
    return (
      <p className="muted" role="status">
        Comparing with your files…
      </p>
    );
  const fit = compareWithFiles(layout, facts.sources, facts.lengths);
  const several = layout.discs.length > 1;
  return (
    <div className="match-fit">
      <p
        className={`match-fit-summary ${fit.nothingToCompare ? '' : fit.agrees ? 'agrees' : 'differs'}`}
      >
        {fit.summary}
      </p>
      <details open={open}>
        <summary>Compare with your files</summary>
        {fit.discs.map((disc) => (
          <section
            key={disc.position}
            className="match-fit-disc"
            aria-label={several ? `Disc ${disc.position}` : 'Tracks'}
          >
            {several && <h5>Disc {disc.position}</h5>}
            <p className="match-fit-facts">
              <span>
                This release: {disc.matchTracks} {disc.matchTracks === 1 ? 'track' : 'tracks'}
              </span>
              <span>
                {disc.file
                  ? `Your files${facts.sources.length > 1 ? ` (${disc.file.label})` : ''}: ${disc.file.trackCount ?? 'unknown number of'} ${disc.file.trackCount === 1 ? 'track' : 'tracks'}`
                  : fit.nothingToCompare
                    ? 'Your files: none yet'
                    : 'Your files: no import lines up with this disc'}
              </span>
              {disc.file && <span>{discIdLine(disc)}</span>}
              {disc.otherImports > 0 && (
                <span>
                  {disc.otherImports === 1 ? '1 more import' : `${disc.otherImports} more imports`}{' '}
                  of this disc not shown
                </span>
              )}
            </p>
            {disc.tracks.length > 0 && (
              <div className="match-fit-scroll">
                <table>
                  <thead>
                    <tr>
                      <th scope="col">#</th>
                      <th scope="col">Title on this release</th>
                      <th scope="col">Its length</th>
                      <th scope="col">Your file</th>
                    </tr>
                  </thead>
                  <tbody>
                    {disc.tracks.map((track) => (
                      <tr key={track.position} className={track.differs ? 'differs' : undefined}>
                        <td>{track.position}</td>
                        <td>{track.title}</td>
                        <td>{formatLength(track.matchMs)}</td>
                        <td>
                          {formatLength(track.fileMs)}
                          {track.differs && (
                            <strong>
                              {' '}
                              · off by {formatLength(Math.abs(track.matchMs! - track.fileMs!))}
                            </strong>
                          )}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
            {disc.tracks.some((track) => track.matchMs === null) && (
              <p className="muted">
                This release doesn't list every length. Choose “Refresh release and tracks” to read
                them again.
              </p>
            )}
          </section>
        ))}
        {fit.unplaced.length > 0 && (
          <p className="notice">
            Not on this release: {fit.unplaced.map((source) => source.label).join(', ')}.
          </p>
        )}
      </details>
    </div>
  );
}
