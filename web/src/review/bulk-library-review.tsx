import { presentationLabel } from '../shared/presentation-labels';
import React, {
  useEffect,
  useRef,
  useState,
  api,
  requestErrorMessage,
  isApiRequestError,
  retainUnchanged,
} from '@collector/runtime';
import type { components } from '../generated/api';
type S = components['schemas'];
export type Summary = S['BulkLibrarySummary'];
export default function BulkReview({
  id,
  onOpen,
  onChanged,
  onCompleted,
  onSessionExpired,
}: {
  id: string;
  onOpen: (item: string, collection: string, kind: S['BulkLibraryKind']) => void;
  onChanged?: () => void;
  onCompleted?: () => void;
  onSessionExpired: () => void;
}) {
  const [summary, setSummary] = useState<Summary>(),
    [members, setMembers] = useState<S['BulkLibraryMemberView'][]>();
  const [cursor, setCursor] = useState<string | null>(null),
    [error, setError] = useState(''),
    [loadError, setLoadError] = useState(''),
    [busy, setBusy] = useState(false),
    [tick, setTick] = useState(0);
  const [pages, setPages] = useState(1);
  const lastState = useRef<Summary['state'] | undefined>(undefined);
  const completedCallback = useRef(onCompleted);
  completedCallback.current = onCompleted;
  function fail(e: unknown, report = setError) {
    if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
    else report(requestErrorMessage(e));
  }
  useEffect(() => {
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    async function load() {
      try {
        const summary = await api<Summary>(`/bulk-library/${id}`, { signal: controller.signal });
        const rows: S['BulkLibraryMemberView'][] = [];
        let next: string | null = null;
        for (let i = 0; i < pages; i++) {
          const page: { items: S['BulkLibraryMemberView'][]; next_cursor: string | null } =
            await api(`/bulk-library/${id}/members?limit=50${next ? '&cursor=' + next : ''}`, {
              signal: controller.signal,
            });
          rows.push(...page.items);
          next = page.next_cursor;
          if (!next) break;
        }
        if (controller.signal.aborted) return;
        setSummary((current) => retainUnchanged(current, summary));
        const previous = lastState.current;
        lastState.current = summary.state;
        const terminal = summary.state === 'completed' || summary.state === 'cancelled';
        const wasTerminal = previous === 'completed' || previous === 'cancelled';
        if (previous !== undefined && terminal && !wasTerminal) {
          completedCallback.current?.();
        }
        setMembers((current) => retainUnchanged(current, rows));
        setCursor(next);
        setLoadError('');
      } catch (e) {
        if (!controller.signal.aborted) fail(e, setLoadError);
      }
      if (!controller.signal.aborted) timer = setTimeout(load, 2000);
    }
    void load();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [id, pages, tick]);
  async function act(action: 'start' | 'cancel' | 'retry') {
    setBusy(true);
    setError('');
    try {
      setSummary(await api<Summary>(`/bulk-library/${id}/${action}`, { method: 'POST' }));
      setTick((v) => v + 1);
      onChanged?.();
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  }
  return (
    <section className="care-review bulk-review" aria-label="Work on several albums" tabIndex={-1}>
      {(error || loadError) && (
        <p role="alert" className="notice error">
          {error || loadError}
        </p>
      )}
      {summary ? (
        <>
          <h2>
            {summary.kind === 'metadata'
              ? summary.metadata_mode === 'refresh_adopted'
                ? 'MusicBrainz metadata refresh'
                : summary.metadata_mode === 'discogs_credits'
                  ? 'Discogs credits'
                  : 'Metadata lookup'
              : 'AccurateRip checks'}{' '}
            · {presentationLabel(summary.state)}
          </h2>
          <p>
            {summary.selected} selected albums · {summary.excluded} excluded · {summary.succeeded}{' '}
            successful · {summary.failed} need you · {summary.pending} pending
          </p>
          {summary.admission_error && (
            <p className="notice error" role="alert">
              Some of the work could not start: {summary.admission_error}.
            </p>
          )}
          <div className="care-actions">
            {summary.can_start && (
              <button className="primary" disabled={busy} onClick={() => void act('start')}>
                Start {summary.kind === 'metadata' ? 'metadata lookup' : 'AccurateRip checks'}
              </button>
            )}
            {summary.can_cancel && (
              <button disabled={busy} onClick={() => void act('cancel')}>
                Cancel remaining work
              </button>
            )}
            {summary.can_retry && (
              <button disabled={busy} onClick={() => void act('retry')}>
                Retry unfinished work
              </button>
            )}
          </div>
          <div className="care-rows">
            {members?.map((m) => (
              <div className="care-row" key={m.position}>
                {m.artwork_asset_id ? (
                  <img
                    loading="lazy"
                    src={`/api/v1/collections/${m.collection_id}/assets/${m.artwork_asset_id}/thumbnail`}
                    alt={`${m.title} cover`}
                  />
                ) : (
                  <span className="care-cover-empty">◇</span>
                )}
                <div className="row-text">
                  <strong>{m.title}</strong>
                  <small>
                    {presentationLabel(m.state)}
                    {m.tracks ? ` · ${m.tracks} tracks · ${m.already_ready} already ready` : ''}
                  </small>
                  {m.reason && <p className="notice">{m.reason}</p>}
                </div>
                <button onClick={() => onOpen(m.item_id, m.collection_id, summary.kind)}>
                  Open {summary.kind === 'metadata' ? 'metadata' : 'disc results'}
                </button>
              </div>
            ))}
          </div>
          {cursor && (
            <button disabled={busy} onClick={() => setPages((v) => v + 1)}>
              More album results
            </button>
          )}
          {!members && <p role="status">Loading album results…</p>}
        </>
      ) : (
        <p role="status">Loading…</p>
      )}
    </section>
  );
}
