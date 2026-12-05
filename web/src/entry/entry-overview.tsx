import React from '../shared/runtime';
import type { EntryTabProps } from './entry-tab';
import DocumentAttachments from './document-attachments';
import { EntryFacts } from './entry-parts';

// The entry page's Overview tab: what the entry is and whether it plays. The
// type's own part comes first (an album's track list, a game's system and
// soundtrack); then documents to read, listed only when there are some
// (adding one is on the Attachments tab); then the details the server
// supplies, when it has any beyond the collection's type, which every entry
// here shares (the Library leaves it out of its rows the same way). Owned by
// chunk E1.
export default function EntryOverview({
  entry,
  type,
  partProps,
  canEdit,
  onTab,
  onOpenCredit,
  onSessionExpired,
}: EntryTabProps) {
  const { Overview } = type.components;
  const noun = type.nouns.entry.one;
  const documents = entry.assets.some((asset) => asset.kind === 'document');
  const presentation = entry.presentation && {
    ...entry.presentation,
    fields: entry.presentation.fields.filter((field) => field.label !== 'Collection type'),
  };
  const details =
    !!presentation &&
    (presentation.fields.length > 0 ||
      presentation.badges.length > 0 ||
      presentation.limitations.length > 0 ||
      (!presentation.available && presentation.values.length > 0));
  // EntryFacts shows accepted purchases on their own when there are no
  // details to show; it leaves the details out when they are absent.
  const shown = {
    ...entry,
    presentation: (details ? presentation : null) as unknown as typeof entry.presentation,
  };
  return (
    <>
      {Overview && !entry.deleted && <Overview {...partProps} />}
      {!entry.deleted && documents && (
        <DocumentAttachments
          item={entry}
          onEdit={canEdit ? () => onTab('attachments') : undefined}
          onSessionExpired={onSessionExpired}
        />
      )}
      {(details || !!entry.music_details || !!entry.purchase_orders?.length) && (
        <EntryFacts
          item={shown}
          heading={`${noun[0].toUpperCase()}${noun.slice(1)} details`}
          onOpenCredit={onOpenCredit}
        />
      )}
    </>
  );
}
