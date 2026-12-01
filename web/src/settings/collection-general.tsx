import React, { useState } from '@collector/runtime';
import type { components } from '../generated/api';
import { useRenameCollection } from './collection-rename';

// Settings → This collection → General: renaming the collection, for its
// Owners. Ships in collection-access.js. Owned by chunk S2.

type Collection = components['schemas']['PresentedCollection'];

export function RenameCollection({
  collection,
  onChanged,
  onSessionExpired,
}: {
  collection: Collection;
  onChanged: () => void;
  onSessionExpired: () => void;
}) {
  const [draft, setDraft] = useState(collection.name);
  const [notice, setNotice] = useState('');
  const { rename, busy, error, clearError } = useRenameCollection({
    id: collection.id,
    revision: collection.revision,
    onStale: onChanged,
    onSessionExpired,
  });
  const changed = draft.trim() !== collection.name;
  async function save() {
    if (!changed || !draft.trim()) return;
    setNotice('');
    const renamed = await rename(draft);
    if (renamed) {
      setDraft(renamed.name);
      setNotice(`Renamed to “${renamed.name}”.`);
      onChanged();
    }
  }
  return (
    <form
      className="settings-collection-rename"
      data-unsaved={changed}
      aria-busy={busy}
      onSubmit={(event) => {
        event.preventDefault();
        void save();
      }}
    >
      <label>
        Name
        <input
          value={draft}
          maxLength={256}
          disabled={busy}
          autoComplete="off"
          onChange={(event) => {
            setDraft(event.target.value);
            setNotice('');
          }}
        />
      </label>
      {error && (
        <p role="alert" className="notice error">
          {error}
        </p>
      )}
      {notice && <p role="status">{notice}</p>}
      <div className="button-row">
        <button className="primary" disabled={busy || !changed || !draft.trim()}>
          {busy ? 'Saving…' : 'Save name'}
        </button>
        {changed && (
          <button
            type="button"
            disabled={busy}
            onClick={() => {
              setDraft(collection.name);
              clearError();
            }}
          >
            Undo
          </button>
        )}
      </div>
    </form>
  );
}
