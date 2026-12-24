import React, {
  useEffect,
  useState,
  useRef,
  api,
  requestErrorMessage,
  isApiRequestError,
} from '@collector/runtime';
import type { components } from '../generated/api';
import BulkReview from '../review/bulk-library-review';
type S = components['schemas'];
// One music collection's import defaults: Settings → This collection →
// Import defaults. Loaded from curation.js.
export function CdSettings({
  collection,
  onSessionExpired,
}: {
  collection: string;
  onSessionExpired: () => void;
}) {
  const [value, setValue] = useState<S['CdLibrarySettings']>(),
    [automatic, setAutomatic] = useState(true),
    [offset, setOffset] = useState(2939),
    [busy, setBusy] = useState(false),
    [notice, setNotice] = useState(''),
    [error, setError] = useState(''),
    [tick, setTick] = useState(0),
    [batch, setBatch] = useState('');
  const lifecycle = useRef(new AbortController()),
    receipt = useRef<{ body: string; key: string } | undefined>(undefined),
    batchReceipt = useRef(crypto.randomUUID());
  function fail(e: unknown) {
    setError(requestErrorMessage(e));
    if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
  }
  useEffect(() => {
    const controller = new AbortController();
    lifecycle.current = controller;
    void api<S['CdLibrarySettings']>(`/collections/${collection}/cd-settings`, {
      signal: controller.signal,
    })
      .then((v) => {
        if (!controller.signal.aborted) {
          setValue(v);
          setAutomatic(v.check_accuraterip_on_ingest);
          setOffset(v.maximum_offset);
        }
      })
      .catch((e) => {
        if (!controller.signal.aborted) fail(e);
      });
    return () => controller.abort();
  }, [collection, tick]);
  useEffect(() => {
    const controller = new AbortController();
    void api<{ items: S['BulkLibrarySummary'][] }>(
      `/bulk-library?collection_id=${collection}&limit=50`,
      { signal: controller.signal },
    )
      .then((v) => {
        if (!controller.signal.aborted)
          setBatch(v.items.find((b) => b.kind === 'accurate_rip')?.id || '');
      })
      .catch((e) => {
        if (!controller.signal.aborted) fail(e);
      });
    return () => controller.abort();
  }, [collection]);
  async function save() {
    if (!value) return;
    const signal = lifecycle.current.signal;
    setBusy(true);
    setError('');
    setNotice('');
    const body = JSON.stringify({
      expected_revision: value.revision,
      check_accuraterip_on_ingest: automatic,
      maximum_offset: offset,
    });
    if (receipt.current?.body !== body) receipt.current = { body, key: crypto.randomUUID() };
    try {
      const v = await api<S['CdLibrarySettings']>(`/collections/${collection}/cd-settings`, {
        signal,
        method: 'PUT',
        headers: { 'Idempotency-Key': receipt.current.key },
        body,
      });
      if (!signal.aborted) {
        setValue(v);
        receipt.current = undefined;
        setNotice('Import defaults saved. They apply to imports started from now on.');
      }
    } catch (e) {
      if (!signal.aborted) fail(e);
    } finally {
      if (!signal.aborted) setBusy(false);
    }
  }
  async function checkAll() {
    const signal = lifecycle.current.signal;
    setBusy(true);
    setError('');
    try {
      const summary = await api<S['BulkLibrarySummary']>('/bulk-library/preview', {
        signal,
        method: 'POST',
        headers: { 'Idempotency-Key': batchReceipt.current },
        body: JSON.stringify({
          kind: 'accurate_rip',
          selection: {
            selection: 'all_matching',
            query: {
              collection_id: collection,
              search: '',
              reason: null,
              needs_attention: false,
              cursor: null,
              limit: 200,
            },
            exclusions: [],
          },
        }),
      });
      signal.throwIfAborted();
      setBatch(summary.id);
      if (summary.can_start)
        await api(`/bulk-library/${summary.id}/start`, { signal, method: 'POST' });
      signal.throwIfAborted();
      batchReceipt.current = crypto.randomUUID();
      window.dispatchEvent(new Event('collector-jobs-updated'));
    } catch (e) {
      if (!signal.aborted) fail(e);
    } finally {
      if (!signal.aborted) setBusy(false);
    }
  }
  return (
    <section aria-label="Import defaults">
      <p>What happens to every new album imported into this collection.</p>
      <h3>CD rips</h3>
      <form
        data-unsaved={
          !!value &&
          (automatic !== value.check_accuraterip_on_ingest || offset !== value.maximum_offset)
        }
        onSubmit={(e) => {
          e.preventDefault();
          void save();
        }}
      >
        <fieldset disabled={!value || busy}>
          <label className="inline-check">
            <input
              type="checkbox"
              checked={automatic}
              onChange={(e) => setAutomatic(e.target.checked)}
            />{' '}
            Check CD rips with AccurateRip on import
          </label>
          <label>
            Maximum offset (stereo sample frames)
            <input
              type="number"
              required
              min="0"
              max="2939"
              value={offset}
              onChange={(e) => setOffset(Number(e.target.value))}
            />
          </label>
          <button className="primary">Save import defaults</button>
        </fieldset>
      </form>
      {notice && <p role="status">{notice}</p>}
      <h3>CD rips already imported</h3>
      <p>
        Check every CD rip in this collection that AccurateRip has not confirmed yet. Progress is in
        Activity.
      </p>
      <button disabled={busy || !value} onClick={() => void checkAll()}>
        Check unconfirmed rips
      </button>
      {error && (
        <p role="alert" className="notice error">
          {error} <button onClick={() => setTick((v) => v + 1)}>Reload import defaults</button>
        </p>
      )}
      {batch && (
        <BulkReview
          key={batch}
          id={batch}
          onOpen={(item, collection) =>
            window.dispatchEvent(
              new CustomEvent('collector-open-entry', { detail: { item, collection } }),
            )
          }
          onSessionExpired={onSessionExpired}
        />
      )}
    </section>
  );
}
