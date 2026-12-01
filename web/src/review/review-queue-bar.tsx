import React, {
  useEffect,
  useRef,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
} from '../shared/runtime';
import type { components } from '../generated/api';
import { needsCountsPath, needsEntryCount } from './review-list';
import {
  decodeQueue,
  encodeQueue,
  look,
  previous,
  queueFilters,
  queueListName,
  queuePosition,
  type Look,
  type Page,
  type QueueState,
} from './review-queue';

// The queue bar on an entry page opened in queue mode from Review: where
// this entry is in the list, Previous, "Done, next" and Leave queue. "Done,
// next" only moves on; the list, read again, says whether an entry left it.
// It sits in the page's top row, in the flow of the page, so it never covers
// the problem strip or the player.
export type ReviewQueueBarProps = {
  itemId: string;
  queue: string;
  // Changes whenever the entry changes, so the bar reads the list again.
  revision: string;
  // Opens `item` with `queue` as the next step of the queue.
  onStep: (item: string, queue: string) => void;
  // Back to Review as it was when the queue started.
  onReturn: () => void;
  // Stays on this entry without the queue.
  onLeave: () => void;
  onSessionExpired: () => void;
};

type Counts = components['schemas']['ReviewCounts'];

export default function ReviewQueueBar({
  itemId,
  queue,
  revision,
  onStep,
  onReturn,
  onLeave,
  onSessionExpired,
}: ReviewQueueBarProps): React.ReactNode {
  const state = decodeQueue(queue);
  const [shown, setShown] = useState<{ look: Look; total: number }>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const reads = useRef<AbortController | null>(null);
  // The queue as last read: when the server refused the address's cursor and
  // the place was found again, later reads start from what was found, not
  // from the start of the list again.
  const kept = useRef<{ queue: string; state: QueueState } | undefined>(undefined);
  const current = () => (kept.current?.queue === queue ? kept.current.state : state);
  function reader(signal: AbortSignal) {
    return (path: string) => api<Page>(path, { signal });
  }
  function fail(e: unknown) {
    if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
    else setError(requestErrorMessage(e));
  }
  async function read(signal: AbortSignal) {
    const from = current();
    if (!from) return undefined;
    const [where, counts] = await Promise.all([
      look(from, itemId, reader(signal)),
      api<Counts>(needsCountsPath(queueFilters(from)), { signal }),
    ]);
    if (!signal.aborted) kept.current = { queue, state: where.state };
    return { look: where, total: needsEntryCount(counts, from.list === 'polish') };
  }
  // Read when the entry or the queue changes, then every few seconds, since
  // the list follows a fix a moment after it is made.
  useEffect(() => {
    if (!state) return;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    async function load(first: boolean) {
      try {
        const value = await read(controller.signal);
        if (controller.signal.aborted || !value) return;
        setShown(value);
        setError('');
      } catch (e) {
        if (controller.signal.aborted) return;
        if (first || (isApiRequestError(e) && e.code === 'unauthenticated')) fail(e);
      }
      if (!controller.signal.aborted) timer = setTimeout(() => void load(false), 5000);
    }
    void load(true);
    return () => {
      controller.abort();
      if (timer) clearTimeout(timer);
    };
  }, [itemId, queue, revision]);
  useEffect(() => () => reads.current?.abort(), []);
  if (!state) return null;
  // Each step reads the list afresh, so it acts on what is true now.
  async function step(direction: 'next' | 'previous') {
    if (!state) return;
    reads.current?.abort();
    const controller = new AbortController();
    reads.current = controller;
    setBusy(true);
    setError('');
    try {
      if (direction === 'previous') {
        const target = await previous(current()!, reader(controller.signal));
        if (controller.signal.aborted) return;
        if (target) onStep(target.id, encodeQueue(target.queue));
        else setError('There is no entry before this one now.');
        return;
      }
      const value = await read(controller.signal);
      if (controller.signal.aborted || !value) return;
      if (value.look.next) onStep(value.look.next.id, encodeQueue(value.look.next.queue));
      else setShown(value);
    } catch (e) {
      if (!controller.signal.aborted) fail(e);
    } finally {
      if (!controller.signal.aborted) setBusy(false);
    }
  }
  const name = queueListName(state);
  const ended = !!shown && !shown.look.next;
  return (
    <div className="review-queue" role="group" aria-label="Review queue" aria-busy={busy || !shown}>
      {/* The place in the list is announced when it is known and whenever it changes. */}
      <p className="review-queue-position" aria-live="polite" aria-atomic="true">
        {shown ? queuePosition(shown.look.state, shown.look.place, shown.total) : ''}
      </p>
      <div className="review-queue-actions">
        <button
          type="button"
          disabled={busy || state.at <= 1}
          onClick={() => void step('previous')}
        >
          ‹ Previous
        </button>
        {ended ? (
          <button type="button" className="primary" onClick={onReturn}>
            Back to Review
          </button>
        ) : (
          <button
            type="button"
            className="primary"
            disabled={busy || !shown}
            onClick={() => void step('next')}
          >
            Done, next ›
          </button>
        )}
        <button type="button" onClick={onLeave}>
          Leave queue
        </button>
      </div>
      {ended && shown.total > 0 && (
        <p className="review-queue-end" role="status">
          {shown.look.place === 'here'
            ? `This is the last entry in ${name}.`
            : `There are no more entries after this one in ${name}.`}
        </p>
      )}
      {error && (
        <p role="alert" className="notice error">
          {error}
        </p>
      )}
    </div>
  );
}
