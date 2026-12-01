import React, { useState } from '@collector/runtime';
import { FeedbackNotice, failure, type Feedback } from './details-form';
import type { components } from '../generated/api';
import { identitySections } from './curation-identity';
import { copiesSections } from './curation-copies';
import { filesSections } from './curation-files';
import { attachmentsSections } from './curation-attachments';

// curation.js: the entry page's editing parts, served only where curation is
// allowed, so viewers never download them. Each tab's parts live in its own
// file (curation-identity.tsx to curation-attachments.tsx), owned by that
// tab's chunk; a tab adds a section or a named part there. This file mounts
// a section with its feedback line, and names the parts other files load
// with LazyManagement. Owned by chunk E6.
export { TrackEditor } from './curation-overview';
export { IdentityReview } from './curation-identity';
export { RemoveEntryDialog, RemoveEntriesDialog } from './remove-entry';
export { default as AlbumGrouping, EntryGrouping } from '../review/album-grouping';
export { CdSettings } from '../settings/library-settings';
export { CollectionsSettings } from '../settings/settings-collections-page';

type CollectionType = components['schemas']['ModuleDescriptor'];
type Item = components['schemas']['PresentedItem'];
const sections = {
  ...identitySections,
  ...copiesSections,
  ...filesSections,
  ...attachmentsSections,
};
export type Props = {
  section: string;
  item: Item;
  collectionTypes: CollectionType[];
  onSaved: (item: Item) => void;
  onSessionExpired: () => void;
};

export default function EntryEditor({
  section,
  item,
  collectionTypes,
  onSaved,
  onSessionExpired,
}: Props) {
  const [feedback, setFeedback] = useState<Feedback>();
  const [busy, setBusy] = useState(false);
  const fail = (error: unknown) => failure(error, onSessionExpired, setFeedback);
  function saved(next: Item, text?: string) {
    onSaved(next);
    if (text) setFeedback({ kind: 'success', text });
  }
  const open = (name: string, detail?: unknown) =>
    window.dispatchEvent(new CustomEvent(name, { detail }));
  if (!item.content_permissions.can_edit)
    return (
      <p className="notice" role="note">
        {item.content_permissions.message || 'This entry cannot be edited.'}
      </p>
    );
  const Section = sections[section as keyof typeof sections];
  return (
    <div className="embedded-panel" aria-busy={busy}>
      <FeedbackNotice feedback={feedback} />
      {Section ? (
        <Section
          item={item}
          collectionTypes={collectionTypes}
          busy={busy}
          setBusy={setBusy}
          saved={saved}
          fail={fail}
          open={open}
          onSessionExpired={onSessionExpired}
        />
      ) : (
        <p role="alert" className="notice error">
          This part of the page is not available.
        </p>
      )}
    </div>
  );
}
