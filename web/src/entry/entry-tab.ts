import type React from 'react';
import type { components } from '../generated/api';
import type { CollectionTypeParts, EntryPartProps } from '../shared/runtime';

// What the entry page gives each tab (entry-overview.tsx, entry-identity.tsx,
// entry-copies.tsx, entry-files.tsx, entry-attachments.tsx). Owned by the
// entry page shell; tabs only read it.

type Item = components['schemas']['PresentedItem'];
export type EntryTab = 'overview' | 'identity' | 'copies' | 'files' | 'attachments';

export type EntryTabProps = {
  entry: Item;
  type: CollectionTypeParts;
  partProps: EntryPartProps;
  userId: string;
  canEdit: boolean;
  refresh: number;
  // Mounts one editing section of curation.js (see curation.tsx).
  editor: (section: string) => React.ReactNode;
  onTab: (tab: EntryTab) => void;
  onChanged: (item: Item) => void;
  onSessionExpired: () => void;
  // Opens another entry's page (an entry suggested as the same album).
  onOpenEntry: (item: string) => void;
  // Opens the Library Credits view focused on a credited person or label.
  onOpenCredit?: (role: string, personKey: string) => void;
};
