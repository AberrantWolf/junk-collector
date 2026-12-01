import React, { type CollectionTypeParts } from '@collector/runtime';
import type { components } from '../generated/api';
import { LazyManagement } from '@collector/runtime';

// What an entry is called and how we know: the type's line on how its
// entries are identified, then name, match, search and cover, then album
// grouping for types whose entries combine into one (`albumGroups`). The
// entry page's Identity tab and Review's fix panel both show this, so a part
// added here shows in both. The parts load from curation.js. Owned by E2.
type Item = components['schemas']['PresentedItem'];
export type Props = {
  type: CollectionTypeParts;
  userId: string;
  item: Item;
  onChanged: (item: Item) => void;
  onOpenEntry: (item: string) => void;
  onSessionExpired: () => void;
};

export default function IdentityParts({
  type,
  userId,
  item,
  onChanged,
  onOpenEntry,
  onSessionExpired,
}: Props) {
  return (
    <>
      <p className="muted">{type.identifiedBy}</p>
      <LazyManagement
        key={item.id}
        name="curation"
        part="IdentityReview"
        props={{ userId, item, onChanged, onSessionExpired }}
      />
      {type.albumGroups && (
        <LazyManagement
          key={`${item.id}/grouping`}
          name="curation"
          part="EntryGrouping"
          props={{ userId, item, onChanged, onOpenEntry, onSessionExpired }}
        />
      )}
    </>
  );
}
