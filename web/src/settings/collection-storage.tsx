import React, {
  useEffect,
  useRef,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
} from '@collector/runtime';
import type { components } from '../generated/api';
import { profileLabel } from '../shared/audio-profiles';
import { bytes } from '../shared/work-progress';

// Settings → This collection → Storage: where space goes besides the
// originals, and what can be cleared. Extra formats (FLAC or Opus copies kept
// beside the originals), server folder files left after their import, and
// removed entries. Reads lists only, never files. Ships in
// collection-access.js. Owned by chunk S2.

type S = components['schemas'];
type Collection = S['PresentedCollection'];
type Import = S['IngestSummary'];
type ImportPage = S['Page_IngestSummary'];
type StoragePage = 'preparation' | 'library-removed';

export default function CollectionStorage({
  collection,
  onPage,
  onSessionExpired,
}: {
  collection: Collection;
  onPage: (page: StoragePage) => void;
  onSessionExpired: () => void;
}) {
  return (
    <div className="collection-storage">
      {collection.supports_listening && (
        <ExtraFormats
          collection={collection.id}
          onOpen={() => onPage('preparation')}
          onSessionExpired={onSessionExpired}
        />
      )}
      <InboxFiles collection={collection.id} onSessionExpired={onSessionExpired} />
      <section aria-labelledby="storage-removed">
        <h3 id="storage-removed">Removed entries</h3>
        <p>
          Removed entries are hidden from the Library but keep their files until you delete them for
          good.
        </p>
        <button type="button" onClick={() => onPage('library-removed')}>
          Show removed entries
        </button>
      </section>
    </div>
  );
}

// Space used by each extra format, across the whole collection.
function ExtraFormats({
  collection,
  onOpen,
  onSessionExpired,
}: {
  collection: string;
  onOpen: () => void;
  onSessionExpired: () => void;
}) {
  const [totals, setTotals] = useState<S['SavedFormatTotal'][]>();
  const [error, setError] = useState('');
  useEffect(() => {
    const controller = new AbortController();
    setTotals(undefined);
    setError('');
    api<S['SavedFormatsPage']>(`/saved-formats?collection_id=${collection}&limit=1`, {
      signal: controller.signal,
      operation: 'Read extra formats',
    })
      .then((page) => {
        if (!controller.signal.aborted)
          setTotals([...page.totals].sort((a, b) => b.bytes - a.bytes));
      })
      .catch((e) => {
        if (controller.signal.aborted) return;
        if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
        else setError(requestErrorMessage(e));
      });
    return () => controller.abort();
  }, [collection]);
  const sum = totals?.reduce((all, total) => all + total.bytes, 0) ?? 0;
  return (
    <section aria-labelledby="storage-formats">
      <h3 id="storage-formats">Extra formats</h3>
      <p>
        FLAC or Opus copies kept beside the originals, made when someone asked for them. Removing
        one frees its space; the originals stay and still play.
      </p>
      {!totals && !error && <p role="status">Loading…</p>}
      {error && (
        <p role="alert" className="notice error">
          {error}
        </p>
      )}
      {totals &&
        (totals.length ? (
          <>
            <ul className="storage-totals">
              {totals.map((total) => (
                <li key={profileLabel(total.profile)}>
                  <strong>{profileLabel(total.profile)}</strong>
                  <span>{bytes(total.bytes)}</span>
                  <small>
                    {total.albums} {total.albums === 1 ? 'album' : 'albums'}
                  </small>
                </li>
              ))}
            </ul>
            {totals.length > 1 && <p>{bytes(sum)} in all.</p>}
          </>
        ) : (
          <p className="muted">No extra formats. Every album plays from its originals.</p>
        ))}
      <button type="button" onClick={onOpen}>
        Open extra formats
      </button>
    </section>
  );
}

// Finished imports from a server folder whose files are still in that
// folder. Only the person who started an import may remove its files, so
// these are your own imports.
function InboxFiles({
  collection,
  onSessionExpired,
}: {
  collection: string;
  onSessionExpired: () => void;
}) {
  const [rows, setRows] = useState<Import[]>();
  const [cursor, setCursor] = useState<string | null>(null);
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');
  const [idle, setIdle] = useState(false);
  const [busy, setBusy] = useState('');
  const [version, setVersion] = useState(0);
  // One key per import, so a request sent again after a lost answer is not
  // queued twice.
  const keys = useRef(new Map<string, string>());
  const query = (after?: string | null) =>
    `/ingests?collection_id=${collection}&status=inbox_files&limit=50${after ? `&cursor=${encodeURIComponent(after)}` : ''}`;
  function fail(e: unknown) {
    if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
    else setError(requestErrorMessage(e));
  }
  useEffect(() => {
    const controller = new AbortController();
    setError('');
    api<ImportPage>(query(), { signal: controller.signal, operation: 'Read server folder files' })
      .then((page) => {
        if (controller.signal.aborted) return;
        setRows(page.items);
        setCursor(page.next_cursor ?? null);
      })
      .catch((e) => {
        if (!controller.signal.aborted) fail(e);
      });
    return () => controller.abort();
  }, [collection, version]);
  async function more() {
    if (!cursor) return;
    try {
      const page = await api<ImportPage>(query(cursor));
      setRows((current) => [
        ...(current ?? []),
        ...page.items.filter((row) => !current?.some((value) => value.import_id === row.import_id)),
      ]);
      setCursor(page.next_cursor ?? null);
    } catch (e) {
      fail(e);
    }
  }
  async function remove(row: Import) {
    if (!idle) return;
    const key = keys.current.get(row.import_id) ?? crypto.randomUUID();
    keys.current.set(row.import_id, key);
    setBusy(row.import_id);
    setError('');
    setNotice('');
    try {
      await api(`/ingests/${row.import_id}/inbox-cleanup`, {
        method: 'POST',
        headers: { 'Idempotency-Key': key },
        body: JSON.stringify({ source_is_idle: true }),
        operation: 'Remove server folder files',
      });
      keys.current.delete(row.import_id);
      setNotice(
        `Removing the files of “${row.package_name}” from the server folder. Each file is checked against its saved original first. Activity shows it as “Remove server folder files”.`,
      );
      window.dispatchEvent(new Event('collector-jobs-updated'));
      setVersion((value) => value + 1);
    } catch (e) {
      if (isApiRequestError(e) && e.code === 'unauthenticated') {
        onSessionExpired();
        return;
      }
      // Files someone already removed by hand drop off the list when it is
      // read again: nothing was left to remove, so that is not an error.
      try {
        const page = await api<ImportPage>(query());
        if (!page.items.some((value) => value.import_id === row.import_id)) {
          keys.current.delete(row.import_id);
          setRows(page.items);
          setCursor(page.next_cursor ?? null);
          setNotice(
            `“${row.package_name}” is no longer in the server folder, so there was nothing to remove.`,
          );
          return;
        }
      } catch {
        /* The first failure is the one to report. */
      }
      fail(e);
    } finally {
      setBusy('');
    }
  }
  const total = rows?.reduce((all, row) => all + row.total_bytes, 0) ?? 0;
  return (
    <section aria-labelledby="storage-inbox" className="storage-inbox">
      <h3 id="storage-inbox">Server folder files</h3>
      <p>
        After an import, its files stay in the server folder until you remove them. The saved
        originals are not touched. These are imports you started.
      </p>
      {!rows && !error && <p role="status">Loading…</p>}
      {error && (
        <p role="alert" className="notice error">
          {error}
        </p>
      )}
      {notice && (
        <p role="status" className="notice">
          {notice}
        </p>
      )}
      {rows && !rows.length && <p className="muted">Nothing left in server folders.</p>}
      {rows && rows.length > 0 && (
        <>
          <p>
            {rows.length}
            {cursor ? '+' : ''} {rows.length === 1 ? 'import' : 'imports'} · {bytes(total)}
            {cursor ? ' so far' : ''}
          </p>
          <label className="inline-check">
            <input
              type="checkbox"
              checked={idle}
              onChange={(event) => setIdle(event.target.checked)}
            />{' '}
            Nothing is still copying into or editing these folders
          </label>
          <ul className="storage-inbox-list">
            {rows.map((row) => (
              <li key={row.import_id}>
                <span>
                  <strong>{row.package_name}</strong>
                  <small>
                    {row.file_count} {row.file_count === 1 ? 'file' : 'files'} ·{' '}
                    {bytes(row.total_bytes)}
                  </small>
                </span>
                <button
                  type="button"
                  disabled={!idle || !!busy || !row.permissions.can_clean_inbox}
                  title={
                    row.permissions.can_clean_inbox
                      ? undefined
                      : 'Work on this import is still running.'
                  }
                  onClick={() => void remove(row)}
                >
                  {busy === row.import_id ? 'Removing…' : 'Remove server folder files'}
                </button>
              </li>
            ))}
          </ul>
          {cursor && (
            <button type="button" onClick={() => void more()}>
              Show more
            </button>
          )}
        </>
      )}
    </section>
  );
}
