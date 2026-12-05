import { preparationPreset, profileLabel, type PreparationPreset } from '../shared/audio-profiles';
import { presentationLabel } from '../shared/presentation-labels';
import React, {
  useEffect,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
  retainUnchanged,
} from '@collector/runtime';
import type { components } from '../generated/api';
import BulkReview from '../review/bulk-library-review';
import WorkHistory from './work-history';
import { useReadAlerts } from '../shared/read-alerts';
type S = components['schemas'];
export type Props = {
  collection: string;
  itemId: string;
  batchId: string;
  collections: S['PresentedCollection'][];
  onQuery: (v: { item?: string; batch?: string }) => void;
  onTask: (
    page: 'metadata' | 'preparation' | 'imports' | 'review',
    item: string,
    collection: string,
    preset?: PreparationPreset,
  ) => void;
  onChanged: () => void;
  onSessionExpired: () => void;
};
export default function Activity({
  collection,
  itemId,
  batchId,
  collections,
  onQuery,
  onTask,
  onChanged,
  onSessionExpired,
}: Props) {
  const [batches, setBatches] = useState<S['BulkLibrarySummary'][]>([]),
    [cursor, setCursor] = useState<string | null>(null),
    [pageCount, setPageCount] = useState(1);
  // The list reads itself again every two seconds; a failed read's alert
  // goes away once a later read succeeds.
  const reads = useReadAlerts();
  function fail(e: unknown) {
    if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
    else reads.failed('batches', requestErrorMessage(e));
  }
  useEffect(() => setPageCount(1), [collection]);
  useEffect(() => {
    if (batchId) return;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      try {
        let next: string | null = null;
        const loaded: S['BulkLibrarySummary'][] = [];
        for (let n = 0; n < pageCount; n++) {
          const b: { items: S['BulkLibrarySummary'][]; next_cursor: string | null } = await api(
            `/bulk-library?limit=50${next ? '&cursor=' + next : ''}${collection ? '&collection_id=' + collection : ''}`,
            { signal: controller.signal },
          );
          loaded.push(...b.items);
          next = b.next_cursor;
          if (!next) break;
        }
        if (!controller.signal.aborted) {
          setBatches((current) => retainUnchanged(current, loaded));
          setCursor(next);
          reads.succeeded('batches');
        }
      } catch (e) {
        if (!controller.signal.aborted) fail(e);
      }
      if (!controller.signal.aborted) timer = setTimeout(poll, 2000);
    }
    void poll();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [collection, pageCount, batchId]);
  return (
    <section aria-label="Activity">
      {reads.alert && (
        <p role="alert" className="notice error">
          {reads.alert}
        </p>
      )}
      {batchId ? (
        <>
          <button onClick={() => onQuery({ batch: '' })}>Back to activity</button>
          <BulkReview
            key={batchId}
            id={batchId}
            onOpen={(item, collection, kind, profile) =>
              onTask(
                kind === 'metadata' ? 'metadata' : 'preparation',
                item,
                collection,
                kind === 'music_preparation'
                  ? preparationPreset(
                      profile?.codec === 'opus' ? String(profile.bitrate_kbps) : null,
                    )
                  : undefined,
              )
            }
            onChanged={onChanged}
            onSessionExpired={onSessionExpired}
          />
        </>
      ) : (
        <>
          {batches.length > 0 && <h2>Work on several albums</h2>}
          {batches.map((b) => (
            <button
              className="collection-row"
              key={b.id}
              onClick={() => onQuery({ batch: b.id, item: '' })}
            >
              <span className="row-text">
                <strong>
                  {b.kind === 'metadata'
                    ? b.metadata_mode === 'refresh_adopted'
                      ? 'MusicBrainz metadata refresh'
                      : b.metadata_mode === 'discogs_credits'
                        ? 'Discogs credits'
                        : 'Name and cover lookup'
                    : b.kind === 'accurate_rip'
                      ? 'AccurateRip checks'
                      : profileLabel(b.profile) + ' extra formats'}{' '}
                  · {b.selected} {b.kind === 'metadata' ? 'entries' : 'albums'}
                </strong>
                <small>
                  {presentationLabel(b.state)} · {b.succeeded} succeeded · {b.failed} need you ·{' '}
                  {b.pending} pending · {new Date(b.created_at).toLocaleString()}
                </small>
              </span>
            </button>
          ))}
          {cursor && <button onClick={() => setPageCount((v) => v + 1)}>Show more</button>}
          <p className="muted">
            Imports and what they still need are in Review.{' '}
            <button onClick={() => onTask('review', '', collection)}>Open Review</button>
          </p>
          <WorkHistory
            key={`${collection}/${itemId}`}
            collections={collections}
            initialCollectionId={collection || undefined}
            initialItemId={itemId || undefined}
            onSessionExpired={onSessionExpired}
            onSaved={onChanged}
          />
        </>
      )}
    </section>
  );
}
