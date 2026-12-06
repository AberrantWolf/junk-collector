import React, {
  useEffect,
  useState,
  api,
  registerTypeComponents,
  type EntryPartProps,
} from '../shared/runtime';
import type { components } from '../generated/api';

// The Files tab's parts each collection type supplies: lines under each
// import, and the part after the imports (extra formats). Owned by chunk
// E4. Only app.js loads this file.

type Item = components['schemas']['PresentedItem'];
type Capture = components['schemas']['PresentedCapture'];
type Coverage = components['schemas']['MusicAlbumCoverage'];
type DiscSource = components['schemas']['MusicDiscSourceCoverage'];

// Which album disc each CD import is. Read once per version of the entry,
// however many imports ask.
const coverageReads = new Map<string, Promise<Coverage>>();
function useCoverage(item: Item) {
  const key = `${item.id}:${item.revision}:${item.captures.map((capture) => `${capture.id}:${capture.revision}`).join(',')}`;
  const [coverage, setCoverage] = useState<{ key: string; value?: Coverage; failed?: boolean }>();
  useEffect(() => {
    let current = true;
    let read = coverageReads.get(key);
    if (!read) {
      for (const old of coverageReads.keys())
        if (old.startsWith(`${item.id}:`)) coverageReads.delete(old);
      read = api<Coverage>(`/items/${item.id}/music-disc-coverage`);
      coverageReads.set(key, read);
      read.catch(() => coverageReads.delete(key));
    }
    read
      .then((value) => {
        if (current) setCoverage({ key, value });
      })
      .catch(() => {
        if (current) setCoverage({ key, failed: true });
      });
    return () => {
      current = false;
    };
  }, [key]);
  return coverage?.key === key ? coverage : undefined;
}

function discStatus(source: DiscSource): string {
  switch (source.match_state) {
    case 'disc_id_matched':
      return `Album disc ${source.medium_position}: the disc ID matches.`;
    case 'curator_assigned':
      return `Album disc ${source.medium_position}, chosen by hand.`;
    case 'single_medium':
      return 'The album’s only disc.';
    case 'no_release':
      return 'No album release is chosen yet, so it isn’t matched to a disc. Choose one on the Identity tab.';
    case 'no_layout':
      return 'The CD track layout isn’t recorded. Expert checks can inspect it.';
    case 'needs_assignment':
      return 'Not matched to an album disc yet. Choose one with Edit tracks on the Overview tab.';
    case 'disc_id_not_listed':
      return 'This disc ID isn’t listed for the chosen release. Check the release on the Identity tab, or choose its disc with Edit tracks on the Overview tab.';
    case 'ambiguous_disc_id':
      return 'This disc ID matches more than one album disc. Choose one with Edit tracks on the Overview tab.';
    case 'assignment_conflicts_with_disc_id':
      return 'The chosen album disc doesn’t match the disc ID, so track names aren’t applied. Check it with Edit tracks on the Overview tab.';
    case 'track_layout_mismatch':
      return 'The tracks don’t match that album disc, so track names aren’t applied.';
  }
}

function MusicImportNotes({ item, capture }: { item: Item; capture: Capture }) {
  const coverage = useCoverage(item);
  if (!item.supports_listening || !coverage?.value) return null;
  // Only a CD rip is an album disc; digital files have no disc to match.
  // The server lists every CD rip's original files under `accuraterip`
  // (digital files never get that check), so that is its answer.
  const cd = (item.accuraterip || []).some((check) =>
    capture.representations.some((value) => value.id === check.source_id),
  );
  const sources = coverage.value.sources.filter(
    (source) => source.capture_id === capture.id && (cd || !!source.recorded_disc_id),
  );
  return (
    <>
      {sources.map((source) => {
        const issue = !['disc_id_matched', 'curator_assigned', 'single_medium'].includes(
          source.match_state,
        );
        return (
          <p
            key={source.source_representation_id}
            className={issue ? 'disc-status issue' : 'disc-status'}
          >
            {discStatus(source)}
          </p>
        );
      })}
    </>
  );
}

// Album discs the chosen release lists that no import holds.
function MissingDiscs({ item }: { item: Item }) {
  const coverage = useCoverage(item)?.value;
  if (
    !coverage ||
    !coverage.media.length ||
    item.digital_audio ||
    !coverage.sources.some((source) => source.recorded_disc_id) ||
    coverage.sources.some((source) => source.medium_position == null && !!source.recorded_disc_id)
  )
    return null;
  const missing = coverage.media
    .filter(
      (medium) => !coverage.sources.some((source) => source.medium_position === medium.position),
    )
    .map((medium) => medium.position)
    .sort((a, b) => a - b);
  if (!missing.length) return null;
  return (
    <p className="notice" role="note">
      {missing.length === 1 ? `Album disc ${missing[0]}` : `Album discs ${missing.join(', ')}`} of{' '}
      {coverage.media.length} {missing.length === 1 ? 'has' : 'have'} no import yet. Use Add files
      to bring {missing.length === 1 ? 'it' : 'them'} in.
    </p>
  );
}

function MusicFiles({ item, canEdit, editor }: EntryPartProps) {
  return (
    <>
      <MissingDiscs item={item} />
      {canEdit && item.supports_listening && (
        <section aria-labelledby="entry-extra-formats">
          <h3 id="entry-extra-formats">Extra formats</h3>
          {editor('extra-formats')}
        </section>
      )}
    </>
  );
}
registerTypeComponents('org.junk.music', {
  FilesExtras: MusicFiles,
  ImportNotes: MusicImportNotes,
});

function GameFiles({ item, canEdit, editor }: EntryPartProps) {
  return canEdit && item.supports_listening ? (
    <section aria-labelledby="entry-extra-formats">
      <h3 id="entry-extra-formats">Extra formats for the soundtrack</h3>
      {editor('extra-formats')}
    </section>
  ) : null;
}
registerTypeComponents('org.junk.games', { FilesExtras: GameFiles });
