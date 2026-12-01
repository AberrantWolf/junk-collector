import { useState } from '@collector/runtime';
import type { components } from '../generated/api';
import { api, isApiRequestError, requestErrorMessage } from '@collector/runtime';
import { useDialogDismiss } from '../shared/dialog';
import { bytes } from '../shared/work-progress';
import {
  copyRecordChoice,
  initialRemovalChoice,
  originalBytes,
  removalButtonLabel,
  removalChoiceDisabled,
  removalFailureMessage,
  removalSteps,
  withConflictRetry,
  type RemovalChoice,
} from './entry-removal';

type Item = components['schemas']['PresentedItem'];
type Purge = components['schemas']['ItemPurgeResult'];
type Choice = RemovalChoice;

// What hiding does, in the same words for one entry and for several.
const hideDetail = 'The entry is hidden and its running work stops. You can restore it later.';
const hideSeveralDetail =
  'They are hidden and their running work stops. You can restore them later from Removed entries. Deleting for good is on each entry’s own page, under Remove or delete.';
const combinedNote =
  'This album was combined from other entries. After this, that combine can no longer be undone.';

const isConflict = (failure: unknown) => isApiRequestError(failure) && failure.status === 409;
const withRetry = <T,>(request: () => Promise<T>, refresh: () => Promise<void>) =>
  withConflictRetry(request, refresh, { isConflict });

// Removing an entry hides it and can be undone. The other choices delete for
// good: only its files (the entry and its copy records stay, for example after
// giving a copy away), or everything. An already removed entry can only be
// deleted entirely.
export function RemoveEntryDialog({
  item,
  onClose,
  onDone,
  onSessionExpired,
}: {
  item: Item;
  onClose: () => void;
  onDone: (result: { removed?: Item; kept?: boolean; freed?: number; later?: boolean }) => void;
  onSessionExpired: () => void;
}) {
  const already = item.deleted;
  const [choice, setChoice] = useState<Choice>(initialRemovalChoice(item));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  // Set when this dialog removed the entry but the deletion after it failed:
  // the dialog stays open with the error, a retry skips the removal, and
  // closing reports the removal.
  const [removedHere, setRemovedHere] = useState<Item>();
  const dialog = useDialogDismiss(() => {
    if (busy) return;
    if (removedHere) onDone({ removed: removedHere });
    else onClose();
  });
  const size = originalBytes(item);
  async function confirm() {
    setBusy(true);
    setError('');
    let removed: Item | undefined;
    try {
      const steps = removalSteps(choice, { alreadyRemoved: already, removedHere: !!removedHere });
      if (steps.includes('purge-files')) {
        let current = item;
        const result = await withRetry(
          () =>
            api<Purge>(`/items/${item.id}/files/purge`, {
              method: 'POST',
              body: JSON.stringify({
                expected_revision: current.revision,
                captures: current.captures.map((capture) => capture.id),
                remove_copies: false,
              }),
            }),
          async () => {
            current = await api<Item>(`/items/${item.id}`);
          },
        );
        onDone({ kept: true, freed: result.freed_bytes, later: result.cleanup_pending });
        return;
      }
      removed = steps.includes('remove')
        ? await api<Item>(`/items/${item.id}/remove`, {
            method: 'POST',
            body: JSON.stringify({ expected_revision: item.revision }),
          })
        : already
          ? item
          : removedHere;
      if (!steps.includes('purge')) {
        onDone({ removed });
        return;
      }
      if (!already) setRemovedHere(removed);
      let current = removed!;
      const result = await withRetry(
        () =>
          api<Purge>(`/items/${item.id}/purge`, {
            method: 'POST',
            body: JSON.stringify({ expected_revision: current.revision }),
          }),
        async () => {
          current = await api<Item>(`/items/${item.id}`);
        },
      );
      onDone({ removed, freed: result.freed_bytes, later: result.cleanup_pending });
    } catch (failure) {
      if (isApiRequestError(failure) && failure.code === 'unauthenticated') {
        onSessionExpired();
        return;
      }
      const message = requestErrorMessage(failure);
      setError(removalFailureMessage(message, !!removed && !already));
    } finally {
      setBusy(false);
    }
  }
  const option = (value: Choice, title: string, detail: string, disabled = false) => (
    <label
      className={`remove-entry-option ${choice === value ? 'checked' : ''} ${value === 'hide' ? '' : 'permanent'}`}
    >
      <input
        type="radio"
        name="remove-entry-choice"
        value={value}
        checked={choice === value}
        disabled={busy || disabled}
        onChange={() => setChoice(value)}
      />
      <span>
        <strong>{title}</strong>
        <small>{detail}</small>
      </span>
    </label>
  );
  return (
    <div className="modal-backdrop">
      <section
        ref={dialog.ref}
        className="modal remove-entry"
        role="dialog"
        aria-modal="true"
        aria-labelledby="remove-entry-title"
        aria-busy={busy}
      >
        <button className="close" aria-label="Close" disabled={busy} onClick={dialog.dismiss}>
          ×
        </button>
        <h2 id="remove-entry-title">
          {already ? `Delete “${item.title}” permanently?` : `Remove “${item.title}”?`}
        </h2>
        {already ? (
          <p>
            The entry, its files{size ? ` (${bytes(size)})` : ''}, extra formats, covers, copy
            records, names and details, and import history are deleted for good. Works, editions and
            lists it appeared in are kept.
          </p>
        ) : (
          <div className="remove-entry-choices" role="radiogroup" aria-label="What to remove">
            {option('hide', 'Hide it', hideDetail)}
            {option(
              'files',
              'Delete its files, keep the entry',
              `Its original files${size ? ` (${bytes(size)})` : ''}, extra formats and check results are deleted for good. The entry and its physical copy records stay, for example after giving a copy away.`,
              removalChoiceDisabled(item, 'files', !!removedHere),
            )}
            {option(
              'everything',
              'Delete everything',
              `The entry, its files${size ? ` (${bytes(size)})` : ''}, extra formats, covers, copy records, names and details, and import history are deleted for good. Use this for an entry imported by mistake. Works, editions and lists it appeared in are kept.`,
            )}
          </div>
        )}
        {choice !== 'hide' && (
          <p className="notice">
            This can’t be undone.{item.merge_group ? ` ${combinedNote}` : ''}
          </p>
        )}
        {error && (
          <p role="alert" className="notice error">
            {error}
          </p>
        )}
        <div className="button-row">
          <button disabled={busy} onClick={dialog.dismiss}>
            Cancel
          </button>
          <button
            className={choice === 'hide' ? 'primary' : 'danger'}
            disabled={busy}
            onClick={() => void confirm()}
          >
            {removalButtonLabel(choice, already, busy)}
          </button>
        </div>
      </section>
    </div>
  );
}

// Deletes one original (a disc or a purchase) from an entry that stays. The
// physical copy it came from keeps its record unless the box is ticked, and
// only when no other original of that copy remains.
export function DeleteFilesDialog({
  item,
  captureId,
  title,
  onClose,
  onDone,
  onSessionExpired,
}: {
  item: Item;
  captureId: string;
  title: string;
  onClose: () => void;
  onDone: (result: { freed: number; later: boolean }) => void;
  onSessionExpired: () => void;
}) {
  const [removeCopy, setRemoveCopy] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const dialog = useDialogDismiss(() => {
    if (!busy) onClose();
  });
  const { copy, shared } = copyRecordChoice(item, captureId);
  const size = originalBytes(item, [captureId]);
  async function confirm() {
    setBusy(true);
    setError('');
    try {
      let current = item;
      const result = await withRetry(
        () =>
          api<Purge>(`/items/${item.id}/files/purge`, {
            method: 'POST',
            body: JSON.stringify({
              expected_revision: current.revision,
              captures: [captureId],
              remove_copies: removeCopy,
            }),
          }),
        async () => {
          current = await api<Item>(`/items/${item.id}`);
        },
      );
      onDone({ freed: result.freed_bytes, later: result.cleanup_pending });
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
    <div className="modal-backdrop">
      <section
        ref={dialog.ref}
        className="modal remove-entry"
        role="dialog"
        aria-modal="true"
        aria-labelledby="delete-files-title"
        aria-busy={busy}
      >
        <button className="close" aria-label="Close" disabled={busy} onClick={dialog.dismiss}>
          ×
        </button>
        <h2 id="delete-files-title">Delete {title}?</h2>
        <p>
          Its original files{size ? ` (${bytes(size)})` : ''}, extra formats and check results are
          deleted for good. The rest of “{item.title}” stays.
        </p>
        {copy && !shared && (
          <label className={`remove-entry-option permanent ${removeCopy ? 'checked' : ''}`}>
            <input
              type="checkbox"
              checked={removeCopy}
              disabled={busy}
              onChange={(event) => setRemoveCopy(event.target.checked)}
            />
            <span>
              <strong>Also delete the copy record “{copy.label}”</strong>
              <small>
                Leave this clear if you gave the copy away or still own it, so your inventory keeps
                it. Tick it if this was the same disc imported twice.
              </small>
            </span>
          </label>
        )}
        {copy && shared && (
          <p className="muted">
            The copy record “{copy.label}” stays, because its other discs are still here.
          </p>
        )}
        <p className="notice">This can’t be undone.{item.merge_group ? ` ${combinedNote}` : ''}</p>
        {error && (
          <p role="alert" className="notice error">
            {error}
          </p>
        )}
        <div className="button-row">
          <button disabled={busy} onClick={dialog.dismiss}>
            Cancel
          </button>
          <button className="danger" disabled={busy} onClick={() => void confirm()}>
            {busy ? 'Deleting…' : 'Delete files permanently'}
          </button>
        </div>
      </section>
    </div>
  );
}

// Removes (hides) several entries ticked in the Library. It never deletes:
// deleting for good is on each entry's page. Each entry is removed on its
// own, so one that fails (changed elsewhere, say) leaves the others removed
// and restorable, and the dialog says which.
type Entry = { id: string; title: string };
// `already`: ticked entries someone else had removed before this ran; they
// are not this action's to undo.
export type RemovedEntries = {
  removed: Item[];
  already: Entry[];
  failed: { entry: Entry; message: string }[];
};
export function RemoveEntriesDialog({
  entries,
  noun,
  onClose,
  onDone,
  onSessionExpired,
}: {
  entries: Entry[];
  noun: { one: string; many: string };
  onClose: () => void;
  onDone: (result: RemovedEntries) => void;
  onSessionExpired: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState(0);
  const [result, setResult] = useState<RemovedEntries>();
  const finish = () => {
    if (result) onDone(result);
    else onClose();
  };
  const dialog = useDialogDismiss(() => {
    if (!busy) finish();
  });
  const count = entries.length;
  const name = count === 1 ? `“${entries[0].title}”` : `${count} ${noun.many}`;
  async function confirm() {
    setBusy(true);
    const removed: Item[] = [];
    const already: Entry[] = [];
    const failed: RemovedEntries['failed'] = [];
    for (const entry of entries) {
      try {
        const current = await api<Item>(`/items/${encodeURIComponent(entry.id)}`);
        if (current.deleted) already.push(entry);
        else
          removed.push(
            await api<Item>(`/items/${encodeURIComponent(entry.id)}/remove`, {
              method: 'POST',
              body: JSON.stringify({ expected_revision: current.revision }),
            }),
          );
      } catch (failure) {
        if (isApiRequestError(failure) && failure.code === 'unauthenticated') {
          setBusy(false);
          if (removed.length) onDone({ removed, already, failed });
          onSessionExpired();
          return;
        }
        failed.push({ entry, message: requestErrorMessage(failure) });
      }
      setDone((value) => value + 1);
    }
    setBusy(false);
    if (!failed.length) {
      onDone({ removed, already, failed });
      return;
    }
    setResult({ removed, already, failed });
  }
  return (
    <div className="modal-backdrop">
      <section
        ref={dialog.ref}
        className="modal remove-entry"
        role="dialog"
        aria-modal="true"
        aria-labelledby="remove-entries-title"
        aria-busy={busy}
      >
        <button className="close" aria-label="Close" disabled={busy} onClick={dialog.dismiss}>
          ×
        </button>
        <h2 id="remove-entries-title">Remove {name}?</h2>
        {count > 1 && (
          <ul className="remove-entries-list">
            {entries.slice(0, 8).map((entry) => (
              <li key={entry.id}>{entry.title}</li>
            ))}
            {count > 8 && <li>and {count - 8} more</li>}
          </ul>
        )}
        <p>{count === 1 ? hideDetail : hideSeveralDetail}</p>
        {busy && (
          <p role="status">
            Removing {Math.min(done + 1, count)} of {count}…
          </p>
        )}
        {result && (
          <div role="alert" className="notice error">
            <p>
              Removed {result.removed.length} of {count}.{' '}
              {result.failed.length === 1 ? 'This one was' : 'These were'} not removed:
            </p>
            <ul>
              {result.failed.map(({ entry, message }) => (
                <li key={entry.id}>
                  <strong>{entry.title}</strong>: {message}
                </li>
              ))}
            </ul>
          </div>
        )}
        <div className="button-row">
          {result ? (
            <button className="primary" onClick={finish}>
              Close
            </button>
          ) : (
            <>
              <button disabled={busy} onClick={dialog.dismiss}>
                Cancel
              </button>
              <button className="primary" disabled={busy} onClick={() => void confirm()}>
                {busy ? 'Removing…' : count === 1 ? 'Remove entry' : `Remove ${count} ${noun.many}`}
              </button>
            </>
          )}
        </div>
      </section>
    </div>
  );
}
