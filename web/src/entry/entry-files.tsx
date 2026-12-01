import React, { useState } from '../shared/runtime';
import type { EntryTabProps } from './entry-tab';
import EntryStoredFiles from './entry-stored-files';

// The entry page's Files tab: what is stored for the entry. Each import with
// its files and actions, then the type's part (extra formats for music and
// game soundtracks), import history, and Expert checks, closed at the
// bottom. The editing parts load from curation.js. Owned by chunk E4.
//
// Someone who can't edit the entry gets the read-only list instead
// (entry-stored-files.tsx, in the main bundle): the saved files to download
// and the recorded checks.
export default function EntryFiles({
  entry,
  type,
  partProps,
  canEdit,
  editor,
  onSessionExpired,
}: EntryTabProps) {
  if (!canEdit) return <EntryStoredFiles item={entry} onSessionExpired={onSessionExpired} />;
  return <CuratorFiles type={type} partProps={partProps} editor={editor} />;
}

function CuratorFiles({
  type,
  partProps,
  editor,
}: Pick<EntryTabProps, 'type' | 'partProps' | 'editor'>) {
  const { FilesExtras } = type.components;
  // Expert checks load only once opened, so the tab reads nothing it doesn't
  // show.
  const [expert, setExpert] = useState(false);
  return (
    <>
      <section aria-labelledby="entry-imports">
        <h3 id="entry-imports">Imports</h3>
        {editor('imports')}
      </section>
      {FilesExtras && <FilesExtras {...partProps} />}
      <section aria-labelledby="entry-import-history">
        <h3 id="entry-import-history">Import history</h3>
        {editor('history')}
      </section>
      <details
        className="entry-expert"
        open={expert}
        onToggle={(event) => setExpert(event.currentTarget.open)}
      >
        <summary>Expert checks</summary>
        {expert && editor('expert')}
      </details>
    </>
  );
}
