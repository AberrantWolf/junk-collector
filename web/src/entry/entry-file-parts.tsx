import React, {
  useEffect,
  useId,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
  addMusicTracks,
  audioMediaType,
  queuedMessage,
} from '@collector/runtime';
import type { components } from '../generated/api';
import { presentationLabel } from '../shared/presentation-labels';

// Pieces the Files tab shows both to readers (entry-stored-files.tsx, in
// app.js) and to curators (curation-files.tsx, in curation.js), written
// once so the two never drift apart. Owned by chunk E4.

type S = components['schemas'];
type Item = S['PresentedItem'];
type Representation = S['PresentedRepresentation'];
type Evidence = S['PresentedEvidence'];

// The checks recorded for the entry as a whole (such as the file integrity
// check when files are saved), each with its outcome, so nothing claims
// more than was checked. Another entry, or a new revision of this one,
// reads them again, and the old list is not shown meanwhile. Reading them
// reads no file bytes.
export function RecordedChecks({
  item,
  onSessionExpired,
}: {
  item: Item;
  onSessionExpired: () => void;
}) {
  const heading = useId();
  const [evidence, setEvidence] = useState<Evidence[]>();
  const [error, setError] = useState('');
  const [retry, setRetry] = useState(0);
  useEffect(() => {
    const controller = new AbortController();
    setError('');
    setEvidence(undefined);
    api<Evidence[]>(`/items/${item.id}/evidence`, { signal: controller.signal })
      .then((value) => {
        if (!controller.signal.aborted) setEvidence(value);
      })
      .catch((e) => {
        if (controller.signal.aborted) return;
        if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
        else setError(requestErrorMessage(e));
      });
    return () => controller.abort();
  }, [item.id, item.revision, retry]);
  return (
    <section className="recorded-checks" aria-labelledby={heading}>
      <h3 id={heading}>Recorded checks on this entry</h3>
      {error ? (
        <div role="alert" className="error">
          Checks could not be loaded. {error}{' '}
          <button type="button" onClick={() => setRetry((v) => v + 1)}>
            Retry checks
          </button>
        </div>
      ) : !evidence ? (
        <p role="status">Loading checks…</p>
      ) : !evidence.length ? (
        <p className="muted">No checks recorded.</p>
      ) : (
        <ul className="stored-check-list">
          {evidence.map((e) => (
            <li className="evidence" key={e.id}>
              <span>{presentationLabel(e.kind, 'Check')}</span>{' '}
              <strong>
                {presentationLabel(e.outcome, e.outcome[0].toUpperCase() + e.outcome.slice(1))}
              </strong>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

// "Add file to queue" for one original audio file. Offered only for a file
// the browser can play and an entry that isn't removed. `onResult` gets
// what to say, so the list can show it once for all its files.
export function AddFileToQueue({
  item,
  representation,
  file,
  onResult,
}: {
  item: Item;
  representation: Representation;
  file: Representation['files'][number];
  onResult: (message: { error: boolean; text: string }) => void;
}) {
  const mediaType = audioMediaType(file.name);
  if (item.deleted || !mediaType) return null;
  function add() {
    const added = addMusicTracks([
      {
        itemId: item.id,
        collectionId: item.collection_id,
        album: item.title,
        artist: item.subtitle || undefined,
        title: file.name,
        position: file.index + 1,
        representationId: representation.id,
        fileIndex: file.index,
        mediaType: mediaType!,
        artwork: item.primary_artwork || undefined,
        original: true,
      },
    ]);
    onResult(queuedMessage(1, added, file.name));
  }
  return (
    <button type="button" aria-label={`Add file to queue: ${file.name}`} onClick={add}>
      Add file to queue
    </button>
  );
}

// What the last Add file to queue said, under the list it belongs to.
export function QueueNotice({ message }: { message?: { error: boolean; text: string } }) {
  return message ? (
    <p role={message.error ? 'alert' : 'status'} className={message.error ? 'error' : undefined}>
      {message.text}
    </p>
  ) : null;
}
