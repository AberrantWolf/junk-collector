import React, {
  useEffect,
  useRef,
  useState,
  api,
  getApiIdentity,
  requestErrorMessage,
  retainUnchanged,
} from '@collector/runtime';
import { presentationLabel } from '../shared/presentation-labels';
import type { components } from '../generated/api';
type S = components['schemas'];
const terminal = new Set(['completed', 'failed', 'cancelled']);

// One CD import's AccurateRip result as a line, with "Check now". The check
// reads the saved audio in a background job the person can stop; this only
// asks for it and follows it. `status` is the result already recorded for
// the import (null: never checked), shown until a check here finishes.
export default function AccurateRipCheck({
  itemId,
  sourceId,
  status,
  onComplete,
}: {
  itemId: string;
  sourceId: string;
  status?: S['AudioVerificationStatus'] | null;
  onComplete?: () => void;
}) {
  const [view, setView] = useState<S['AccurateRipCheckView']>(),
    [error, setError] = useState(''),
    [busy, setBusy] = useState(false),
    [tick, setTick] = useState(0);
  const lifecycle = useRef(new AbortController()),
    callback = useRef(onComplete),
    completed = useRef('');
  callback.current = onComplete;
  const key = `collector:accuraterip:${getApiIdentity()?.user_id}:${itemId}:${sourceId}`;
  useEffect(() => {
    const controller = new AbortController();
    lifecycle.current = controller;
    let timer: ReturnType<typeof setTimeout>;
    async function load() {
      try {
        const rows = await api<S['AccurateRipCheckView'][]>(`/items/${itemId}/accuraterip-checks`, {
          signal: controller.signal,
        });
        if (controller.signal.aborted) return;
        const found = rows.find((v) => v.sources.includes(sourceId));
        setView((current) => retainUnchanged(current, found));
        if (found && terminal.has(found.job.state) && completed.current !== found.job.id) {
          completed.current = found.job.id;
          callback.current?.();
        }
        if (found && !terminal.has(found.job.state)) timer = setTimeout(load, 1200);
      } catch (e) {
        if (!controller.signal.aborted) setError(requestErrorMessage(e));
      }
    }
    void load();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [itemId, sourceId, tick]);
  async function start() {
    if (busy) return;
    setBusy(true);
    setError('');
    const signal = lifecycle.current.signal;
    try {
      let receipt = sessionStorage.getItem(key);
      if (!receipt) {
        receipt = crypto.randomUUID();
        sessionStorage.setItem(key, receipt);
      }
      await api(`/items/${itemId}/accuraterip-check`, {
        signal,
        method: 'POST',
        headers: { 'Idempotency-Key': receipt },
        body: JSON.stringify({ representation_id: sourceId }),
      });
      signal.throwIfAborted();
      sessionStorage.removeItem(key);
      setTick((v) => v + 1);
      window.dispatchEvent(new Event('collector-jobs-updated'));
    } catch (e) {
      if (!signal.aborted) setError(requestErrorMessage(e));
    } finally {
      if (!signal.aborted) setBusy(false);
    }
  }
  async function cancel() {
    if (!view) return;
    const signal = lifecycle.current.signal;
    setBusy(true);
    try {
      await api(`/jobs/${view.job.id}/cancel`, { signal, method: 'POST' });
      if (!signal.aborted) setTick((v) => v + 1);
    } catch (e) {
      if (!signal.aborted) setError(requestErrorMessage(e));
    } finally {
      if (!signal.aborted) setBusy(false);
    }
  }
  const active = view && !terminal.has(view.job.state);
  const result =
    view?.job.state === 'completed'
      ? view.result?.discs.find((d) => d.source_id === sourceId)?.status
      : undefined;
  const shown = result ?? status;
  return (
    <section className="accuraterip-check" aria-label="AccurateRip">
      <p className="entry-check-line">
        <strong>AccurateRip</strong>{' '}
        <span role="status">
          {active
            ? `Checking… ${presentationLabel(view.job.phase, '')}`.trim()
            : shown
              ? presentationLabel(shown)
              : 'Not checked yet'}
        </span>
        {!active && (
          <button type="button" disabled={busy} onClick={() => void start()}>
            {busy ? 'Starting…' : 'Check now'}
          </button>
        )}
        {active && view.job.cancellable && (
          <button type="button" disabled={busy} onClick={() => void cancel()}>
            Stop check
          </button>
        )}
      </p>
      {view?.job.provider_status && (
        <p role="status" className="muted">
          {presentationLabel(view.job.provider_status)}
        </p>
      )}
      {view?.job.state === 'failed' && (
        <p role="alert" className="notice error">
          The check failed: {view.job.error}
        </p>
      )}
      {view?.job.state === 'cancelled' && (
        <p role="status" className="muted">
          The check was stopped.
        </p>
      )}
      {error && (
        <p role="alert" className="notice error">
          {error}{' '}
          <button type="button" onClick={() => setTick((v) => v + 1)}>
            Refresh
          </button>
        </p>
      )}
    </section>
  );
}
