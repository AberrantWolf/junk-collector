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
import { useDialogDismiss } from '../shared/dialog';
import { useRenameCollection } from './collection-rename';

// Settings → Server → Collections, the page itself: every collection the
// person has a role in (every collection, for a server administrator), with
// rename and permanent delete for the ones they may manage, and the create
// form for administrators. It ships in curation.js, which the server serves
// only where collections can be changed; settings-collections.tsx mounts it.
// Owned by chunk S1.
//
// Deleting is the most dangerous thing in the app, so it happens only in a
// dialog that names the collection, lists what goes, says it can't be
// undone, refuses while work is unfinished (and lets that work be cancelled
// one piece at a time), and needs the collection's name typed out.

type Managed = components['schemas']['ManagedCollection'];
type ManagedList = components['schemas']['ManagedCollections'];
type Removing = components['schemas']['CollectionBeingRemoved'];
type Preview = components['schemas']['CollectionDeletionPreview'];
type Blocker = components['schemas']['CollectionBlocker'];
type Deleted = components['schemas']['CollectionDeletionResult'];
type Collection = components['schemas']['PresentedCollection'];
type CollectionType = components['schemas']['ModuleDescriptor'];

// The typed name is compared the way the server compares it: one accent
// encoding, surrounding spaces trimmed, then zero-width and text-direction
// characters dropped. The server makes the final check.
const invisible = /[\u061C\u200B-\u200F\u202A-\u202E\u2060\u2066-\u2069\uFEFF]/g;
export function sameName(typed: string, name: string) {
  const comparable = (value: string) =>
    value
      .normalize('NFC')
      .replace(/^\p{White_Space}+|\p{White_Space}+$/gu, '')
      .replace(invisible, '');
  return comparable(typed) !== '' && comparable(typed) === comparable(name);
}

function count(value: number, one: string, many: string) {
  return `${value.toLocaleString()} ${value === 1 ? one : many}`;
}

// What deleting removes, one line per kind, from the server's counts. The
// entries line is always there, so an empty collection still says so.
export function deletionLosses(preview: Preview): string[] {
  const lines = [
    `${count(preview.entry_count, 'entry', 'entries')} in the library, with their original files and physical copies`,
  ];
  if (preview.removed_entry_count)
    lines.push(
      `${count(preview.removed_entry_count, 'removed entry', 'removed entries')}, with their original files`,
    );
  if (preview.import_count)
    lines.push(
      `${count(preview.import_count, 'import', 'imports')}, with their stored files and history`,
    );
  if (preview.extra_format_count)
    lines.push(
      `${count(preview.extra_format_count, 'extra format', 'extra formats')} (saved FLAC or Opus copies)`,
    );
  if (preview.attachment_count)
    lines.push(
      `${count(preview.attachment_count, 'attachment', 'attachments')} (covers, photos, scans and documents)`,
    );
  if (preview.list_count) lines.push(count(preview.list_count, 'list', 'lists'));
  if (preview.member_count)
    lines.push(`Access to it for ${count(preview.member_count, 'account', 'accounts')}`);
  return lines;
}

function rowFacts(row: Managed) {
  const role = row.your_role
    ? `You: ${row.your_role[0].toUpperCase()}${row.your_role.slice(1)}`
    : 'You have no role in it';
  return [
    row.type_label || 'No type',
    count(row.entry_count, 'entry', 'entries'),
    row.removed_entry_count ? `${row.removed_entry_count.toLocaleString()} removed` : '',
    row.list_count ? count(row.list_count, 'list', 'lists') : '',
    row.member_count != null
      ? count(row.member_count, 'account with access', 'accounts with access')
      : '',
    role,
  ]
    .filter(Boolean)
    .join(' · ');
}

const when = (value: string) => new Date(value).toLocaleString();
// Some server descriptions leave off the full stop.
const sentence = (text: string) => (/[.!?…)]$/.test(text.trim()) ? text : `${text.trim()}.`);

type Props = {
  canAdminister: boolean;
  collectionTypes: CollectionType[];
  onChanged: () => void;
  onCollectionCreated: (collection: Collection) => void;
  onSessionExpired: () => void;
};
export function CollectionsSettings({
  canAdminister,
  collectionTypes,
  onChanged,
  onCollectionCreated,
  onSessionExpired,
}: Props) {
  const [list, setList] = useState<ManagedList>();
  const [error, setError] = useState('');
  const [reload, setReload] = useState(0);
  const [status, setStatus] = useState('');
  const [renaming, setRenaming] = useState('');
  const [deleting, setDeleting] = useState<Managed>();
  const refresh = () => setReload((value) => value + 1);
  useEffect(() => {
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    api<ManagedList>('/managed-collections', {
      signal: controller.signal,
      operation: 'Load managed collections',
    })
      .then((next) => {
        if (controller.signal.aborted) return;
        setList((current) => (current ? retainUnchanged(current, next) : next));
        setError('');
        // Collections whose files are still going are checked again until
        // they're gone; less often when every one is stuck on a problem.
        if (next.being_removed.length)
          timer = setTimeout(
            refresh,
            next.being_removed.every((item) => item.problem) ? 30000 : 5000,
          );
      })
      .catch((failure) => {
        if (controller.signal.aborted) return;
        if (isApiRequestError(failure) && failure.code === 'unauthenticated') {
          onSessionExpired();
          return;
        }
        setError(requestErrorMessage(failure));
      });
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [reload]);
  function renamed(row: Managed) {
    setRenaming('');
    setStatus(`Renamed to “${row.name}”.`);
    setList(
      (current) =>
        current && {
          ...current,
          collections: current.collections.map((value) => (value.id === row.id ? row : value)),
        },
    );
    refresh();
    onChanged();
  }
  function deleted(result: Deleted) {
    setDeleting(undefined);
    setStatus(
      `“${result.name}” is deleted permanently.${result.files_pending ? ' Its files are being removed in the background; it is listed under Being deleted until that finishes.' : ''}`,
    );
    setList(
      (current) =>
        current && {
          ...current,
          collections: current.collections.filter((value) => value.id !== result.collection_id),
        },
    );
    refresh();
    onChanged();
  }
  return (
    <div className="settings-collections">
      {status && (
        <p role="status" className="notice">
          {status}
        </p>
      )}
      {error && (
        <p role="alert" className="notice error">
          {error}{' '}
          <button type="button" onClick={refresh}>
            Try again
          </button>
        </p>
      )}
      {!list && !error && <p role="status">Loading collections…</p>}
      {list &&
        (list.collections.length ? (
          <ul className="settings-collection-list" aria-label="Your collections">
            {list.collections.map((row) => (
              <li key={row.id} className="settings-collection">
                {renaming === row.id ? (
                  <RenameForm
                    row={row}
                    onDone={renamed}
                    onCancel={() => setRenaming('')}
                    onStale={refresh}
                    onSessionExpired={onSessionExpired}
                  />
                ) : (
                  <>
                    <div className="settings-collection-text">
                      <strong>{row.name}</strong>
                      <small>{rowFacts(row)}</small>
                    </div>
                    {row.can_manage && (
                      <div className="row-actions">
                        <button
                          type="button"
                          aria-label={`Rename “${row.name}”`}
                          disabled={!row.can_rename || !!renaming}
                          onClick={() => {
                            setStatus('');
                            setRenaming(row.id);
                          }}
                        >
                          Rename
                        </button>
                        <button
                          type="button"
                          className="settings-collection-delete"
                          aria-label={`Delete “${row.name}”…`}
                          disabled={!!renaming}
                          onClick={() => {
                            setStatus('');
                            setDeleting(row);
                          }}
                        >
                          Delete…
                        </button>
                      </div>
                    )}
                  </>
                )}
                {renaming !== row.id &&
                  !row.can_rename &&
                  row.rename_unavailable &&
                  row.rename_unavailable !== row.delete_unavailable && (
                    <small className="settings-collection-note">{row.rename_unavailable}</small>
                  )}
                {renaming !== row.id && row.delete_unavailable && (
                  <small className="settings-collection-note">{row.delete_unavailable}</small>
                )}
              </li>
            ))}
          </ul>
        ) : (
          <p className="muted">
            {list.being_removed.length
              ? 'You have no other collections.'
              : 'There are no collections yet.'}
          </p>
        ))}
      {list?.truncated && (
        <p className="muted">Only the first 500 collections, by name, are listed.</p>
      )}
      {list && list.being_removed.length > 0 && <BeingRemoved items={list.being_removed} />}
      {canAdminister && (
        <CreateCollection
          collectionTypes={collectionTypes}
          onCreated={onCollectionCreated}
          onSessionExpired={onSessionExpired}
        />
      )}
      {deleting && (
        <DeleteCollectionDialog
          row={deleting}
          onClose={() => {
            setDeleting(undefined);
            refresh();
          }}
          onDeleted={deleted}
          onSessionExpired={onSessionExpired}
        />
      )}
    </div>
  );
}

// Deleted collections whose files the server is still removing.
function BeingRemoved({ items }: { items: Removing[] }) {
  return (
    <section className="settings-collections-removing" aria-labelledby="collections-being-deleted">
      <h3 id="collections-being-deleted">Being deleted</h3>
      <ul>
        {items.map((item) => (
          <li key={item.collection_id}>
            <strong>{item.name}</strong>
            <small>
              Deleted {when(item.deleted_at)}. Its files are being removed; nothing in it can be
              used or brought back.
            </small>
            {item.problem && (
              <p className="notice error">
                {item.problem}
                {item.problem_since && <> Since {when(item.problem_since)}.</>} The server keeps
                trying{item.last_tried_at ? `; last tried ${when(item.last_tried_at)}` : ''}.
              </p>
            )}
            {item.problem_details && (
              <details>
                <summary>Error details</summary>
                <pre>{item.problem_details}</pre>
              </details>
            )}
          </li>
        ))}
      </ul>
    </section>
  );
}

function RenameForm({
  row,
  onDone,
  onCancel,
  onStale,
  onSessionExpired,
}: {
  row: Managed;
  onDone: (row: Managed) => void;
  onCancel: () => void;
  onStale: () => void;
  onSessionExpired: () => void;
}) {
  const [draft, setDraft] = useState(row.name);
  const { rename, busy, error } = useRenameCollection({
    id: row.id,
    revision: row.revision,
    onStale,
    onSessionExpired,
  });
  async function save() {
    if (draft.trim() === row.name) {
      onCancel();
      return;
    }
    const renamed = await rename(draft);
    if (renamed) onDone(renamed);
  }
  return (
    <form
      className="settings-collection-rename"
      data-unsaved={draft.trim() !== row.name}
      aria-busy={busy}
      onSubmit={(event) => {
        event.preventDefault();
        void save();
      }}
      onKeyDown={(event) => {
        if (event.key === 'Escape' && !busy) {
          event.preventDefault();
          onCancel();
        }
      }}
    >
      <label>
        New name for “{row.name}”
        <input
          autoFocus
          value={draft}
          disabled={busy}
          autoComplete="off"
          onChange={(event) => setDraft(event.target.value)}
        />
      </label>
      {error && (
        <p role="alert" className="notice error">
          {error}
        </p>
      )}
      <div className="button-row">
        <button type="button" disabled={busy} onClick={onCancel}>
          Cancel
        </button>
        <button className="primary" disabled={busy || !draft.trim()}>
          {busy ? 'Saving…' : 'Save name'}
        </button>
      </div>
    </form>
  );
}

function DeleteCollectionDialog({
  row,
  onClose,
  onDeleted,
  onSessionExpired,
}: {
  row: Managed;
  onClose: () => void;
  onDeleted: (result: Deleted) => void;
  onSessionExpired: () => void;
}) {
  const [preview, setPreview] = useState<Preview>();
  const [loadError, setLoadError] = useState('');
  const [gone, setGone] = useState(false);
  const [check, setCheck] = useState(0);
  const [typed, setTyped] = useState('');
  const [busy, setBusy] = useState(false);
  const [cancelling, setCancelling] = useState('');
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');
  const dialog = useDialogDismiss(() => {
    if (!busy) onClose();
  });
  const blocked = !!preview?.blockers.length;
  // Read what deleting would remove; while work is unfinished, read it again
  // every few seconds so the list empties as that work stops or finishes.
  useEffect(() => {
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    api<Preview>(`/collections/${row.id}/deletion`, {
      signal: controller.signal,
      operation: 'Load collection deletion preview',
    })
      .then((next) => {
        if (controller.signal.aborted) return;
        setPreview((current) => (current ? retainUnchanged(current, next) : next));
        setLoadError('');
        if (next.blockers.length) timer = setTimeout(() => setCheck((value) => value + 1), 4000);
      })
      .catch((failure) => {
        if (controller.signal.aborted) return;
        if (isApiRequestError(failure) && failure.code === 'unauthenticated') {
          onSessionExpired();
          return;
        }
        if (isApiRequestError(failure) && ['forbidden', 'not_found'].includes(failure.code))
          setGone(true);
        else setLoadError(requestErrorMessage(failure));
      });
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [row.id, check]);
  function failed(failure: unknown) {
    if (isApiRequestError(failure) && failure.code === 'unauthenticated') {
      onSessionExpired();
      return true;
    }
    if (isApiRequestError(failure) && ['forbidden', 'not_found'].includes(failure.code)) {
      setGone(true);
      return true;
    }
    return false;
  }
  async function cancelWork(blocker: Blocker) {
    setCancelling(blocker.id);
    setError('');
    setNotice('');
    try {
      const next = await api<Preview>(`/collections/${row.id}/work/cancel`, {
        method: 'POST',
        body: JSON.stringify({ kind: blocker.kind, id: blocker.id }),
        operation: 'Cancel collection work',
      });
      setPreview(next);
      if (next.notice) setNotice(next.notice);
    } catch (failure) {
      if (!failed(failure)) {
        setError(requestErrorMessage(failure));
        setCheck((value) => value + 1);
      }
    } finally {
      setCancelling('');
    }
  }
  async function remove() {
    if (!preview || blocked || !sameName(typed, preview.name)) return;
    setBusy(true);
    setError('');
    setNotice('');
    try {
      onDeleted(
        await api<Deleted>(`/collections/${row.id}/delete`, {
          method: 'POST',
          body: JSON.stringify({ confirm_name: typed, confirm_entry_count: preview.entry_count }),
          operation: 'Delete collection',
        }),
      );
    } catch (failure) {
      if (failed(failure)) return;
      if (isApiRequestError(failure) && failure.code === 'revision_conflict')
        setError(
          'The number of entries changed while this was open. Nothing was deleted. Check what will be deleted again.',
        );
      else if (failure instanceof DOMException && failure.name === 'AbortError')
        setError('Nothing was deleted: signing in again was cancelled.');
      else setError(`${requestErrorMessage(failure)} Nothing was deleted.`);
      setCheck((value) => value + 1);
    } finally {
      setBusy(false);
    }
  }
  const name = preview?.name ?? row.name;
  return (
    <div className="modal-backdrop">
      <section
        ref={dialog.ref}
        className="modal delete-collection"
        role="dialog"
        aria-modal="true"
        aria-labelledby="delete-collection-title"
        aria-describedby="delete-collection-warning"
        aria-busy={busy}
      >
        <button className="close" aria-label="Close" disabled={busy} onClick={dialog.dismiss}>
          ×
        </button>
        <h2 id="delete-collection-title">Delete “{name}” permanently?</h2>
        <p className="muted">
          {[row.type_label, `created ${new Date(row.created_at).toLocaleDateString()}`]
            .filter(Boolean)
            .join(' · ')}
        </p>
        <p id="delete-collection-warning" className="delete-collection-warning">
          <strong>This can’t be undone.</strong> The whole collection and everything in it is
          deleted for good. There is no way to bring it back.
        </p>
        {gone ? (
          <>
            <p role="alert" className="notice error">
              This collection isn’t available any more. It may have been deleted already, or you no
              longer manage it.
            </p>
            <div className="button-row">
              <button type="button" onClick={onClose}>
                Close
              </button>
            </div>
          </>
        ) : !preview ? (
          loadError ? (
            <p role="alert" className="notice error">
              {loadError}{' '}
              <button type="button" onClick={() => setCheck((value) => value + 1)}>
                Try again
              </button>
            </p>
          ) : (
            <p role="status">Counting what would be deleted…</p>
          )
        ) : (
          <>
            <h3>What is deleted</h3>
            <ul className="delete-collection-losses">
              {deletionLosses(preview).map((line) => (
                <li key={line}>{line}</li>
              ))}
            </ul>
            {blocked && (
              <section
                className="delete-collection-blockers"
                aria-labelledby="delete-collection-blockers"
              >
                <h3 id="delete-collection-blockers">Finish or cancel this work first</h3>
                <p className="muted">
                  The collection can’t be deleted while work on it is unfinished. This list updates
                  by itself.
                </p>
                <ul>
                  {preview.blockers.map((blocker) => (
                    <li key={`${blocker.kind}:${blocker.id}`}>
                      <span>
                        {blocker.title && <strong>{blocker.title}</strong>}
                        {sentence(blocker.description)}
                        <small>
                          {[
                            blocker.started_by && `Started by ${blocker.started_by}`,
                            when(blocker.started_at),
                          ]
                            .filter(Boolean)
                            .join(' · ')}
                        </small>
                        {!blocker.can_cancel && blocker.cancel_unavailable && (
                          <small>{sentence(blocker.cancel_unavailable)}</small>
                        )}
                      </span>
                      {blocker.can_cancel && (
                        <button
                          type="button"
                          disabled={!!cancelling || busy}
                          onClick={() => void cancelWork(blocker)}
                        >
                          {cancelling === blocker.id ? 'Cancelling…' : 'Cancel this work'}
                        </button>
                      )}
                    </li>
                  ))}
                </ul>
              </section>
            )}
            {notice && (
              <p role="status" className="notice">
                {notice}
              </p>
            )}
            <form
              onSubmit={(event) => {
                event.preventDefault();
                void remove();
              }}
            >
              <label>
                <span>
                  Type the name <strong className="delete-collection-name">{preview.name}</strong>{' '}
                  to confirm
                </span>
                <input
                  value={typed}
                  disabled={busy || blocked}
                  autoComplete="off"
                  autoCapitalize="off"
                  autoCorrect="off"
                  spellCheck={false}
                  onChange={(event) => setTyped(event.target.value)}
                />
              </label>
              {error && (
                <p role="alert" className="notice error">
                  {error}
                </p>
              )}
              <div className="button-row">
                <button type="button" disabled={busy} onClick={dialog.dismiss}>
                  Keep the collection
                </button>
                <button
                  className="danger"
                  disabled={busy || blocked || !sameName(typed, preview.name)}
                >
                  {busy ? 'Deleting…' : 'Delete permanently'}
                </button>
              </div>
            </form>
          </>
        )}
      </section>
    </div>
  );
}

// Creating a collection is for server administrators. The new collection
// opens in the Library.
function CreateCollection({
  collectionTypes,
  onCreated,
  onSessionExpired,
}: {
  collectionTypes: CollectionType[];
  onCreated: (collection: Collection) => void;
  onSessionExpired: () => void;
}) {
  const [name, setName] = useState('');
  const [module, setModule] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const form = useRef<HTMLFormElement>(null);
  const request = useRef<{ body: string; key: string } | undefined>(undefined);
  async function create() {
    const body = JSON.stringify({ name, module });
    if (request.current?.body !== body) request.current = { body, key: crypto.randomUUID() };
    setBusy(true);
    setError('');
    try {
      const created = await api<Collection>('/admin/collections', {
        method: 'POST',
        headers: { 'Idempotency-Key': request.current.key },
        body,
        operation: 'Create collection',
      });
      // The form is done with; say so before the shell opens the new
      // collection, so leaving Settings does not ask about a draft.
      if (form.current) form.current.dataset.unsaved = 'false';
      onCreated(created);
    } catch (failure) {
      if (isApiRequestError(failure) && failure.code === 'unauthenticated') {
        onSessionExpired();
        return;
      }
      setError(requestErrorMessage(failure));
    } finally {
      setBusy(false);
    }
  }
  return (
    <section className="settings-collections-create" aria-labelledby="create-collection-title">
      <h3 id="create-collection-title">Create a collection</h3>
      <form
        ref={form}
        data-unsaved={!!name || !!module}
        aria-busy={busy}
        onSubmit={(event) => {
          event.preventDefault();
          void create();
        }}
      >
        <label>
          Collection name
          <input
            required
            disabled={busy}
            value={name}
            onChange={(event) => setName(event.target.value)}
            placeholder="Games on the shelf"
          />
        </label>
        <label>
          Collection type
          <select
            aria-label="Collection type"
            required
            disabled={busy || !collectionTypes.length}
            value={module}
            onChange={(event) => setModule(event.target.value)}
          >
            <option value="">Choose a collection type</option>
            {collectionTypes.map((value) => (
              <option key={value.id} value={value.id}>
                {value.collection_type_label}
              </option>
            ))}
          </select>
        </label>
        {error && (
          <p role="alert" className="notice error">
            {error}
          </p>
        )}
        <button className="primary" disabled={busy || !module}>
          {busy ? 'Creating…' : 'Create collection'}
        </button>
      </form>
    </section>
  );
}
