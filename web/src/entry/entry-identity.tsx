import React from '../shared/runtime';
import type { EntryTabProps } from './entry-tab';
import IdentityParts from './identity-parts';

// The entry page's Identity tab. Owned by chunk E2. The problem strip above
// the tabs lists what the entry needs, so the body does not repeat it. Name,
// match, cover and album grouping are IdentityParts, which Review's fix panel
// shows too; the details form is the tab's own.
export default function EntryIdentity({
  entry,
  type,
  userId,
  editor,
  onChanged,
  onOpenEntry,
  onSessionExpired,
}: EntryTabProps) {
  return (
    <>
      <IdentityParts
        type={type}
        userId={userId}
        item={entry}
        onChanged={onChanged}
        onOpenEntry={onOpenEntry}
        onSessionExpired={onSessionExpired}
      />
      <section className="identity-details" aria-labelledby="entry-details-heading">
        <h3 id="entry-details-heading">Details</h3>
        {editor('details')}
      </section>
    </>
  );
}
