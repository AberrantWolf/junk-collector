import React, { useEffect, useState, api } from '../shared/runtime';
import type { components } from '../generated/api';
import { LazyManagement } from '@collector/runtime';
import type { Section, SectionContext } from './settings-sections';

// Settings → Server → Collections: who gets the section, and the section
// itself, which loads from curation.js (settings-collections-page.tsx) so
// app.js, served to every viewer, does not carry it. Owned by chunk S1.

type ManagedList = components['schemas']['ManagedCollections'];

// Who gets this section. Server administrators always do. At an address
// where collections can be changed, an Owner does, to rename or delete their
// own collections; so does someone with a collection of theirs still being
// deleted (the server lists those to the people who were its Owners); and
// the section stays while it is open, so deleting your last collection does
// not move you away from the result. The server decides per collection.
export function collectionsSectionShown({
  canAdminister,
  curation,
  manageAnywhere,
  removing = false,
  open = false,
}: {
  canAdminister: boolean;
  curation: boolean;
  manageAnywhere: boolean;
  removing?: boolean;
  open?: boolean;
}) {
  return canAdminister || (curation && (manageAnywhere || removing || open));
}

// The same, for the Settings page. `section` is the open section's id. Only
// someone who would otherwise not get the section asks the server whether
// anything of theirs is still being deleted; `checking` is true until it
// answers, so an address naming the section is not corrected meanwhile.
export function useCollectionsSectionShown({
  canAdminister,
  curation,
  manageAnywhere,
  section,
}: {
  canAdminister: boolean;
  curation: boolean;
  manageAnywhere: boolean;
  section: string;
}) {
  const [removing, setRemoving] = useState<boolean>();
  const [held, setHeld] = useState(false);
  const base = collectionsSectionShown({
    canAdminister,
    curation,
    manageAnywhere,
    removing: !!removing,
  });
  const isOpen = section === collectionsSection.id;
  useEffect(() => {
    if (!isOpen) setHeld(false);
    else if (base) setHeld(true);
  }, [isOpen, base]);
  const ask = curation && !canAdminister && !manageAnywhere;
  useEffect(() => {
    if (!ask) {
      setRemoving(false);
      return;
    }
    setRemoving(undefined);
    const controller = new AbortController();
    api<ManagedList>('/managed-collections', {
      signal: controller.signal,
      operation: 'Check collections being deleted',
    })
      .then((list) => {
        if (!controller.signal.aborted) setRemoving(list.being_removed.length > 0);
      })
      .catch(() => {
        if (!controller.signal.aborted)
          setRemoving(false); /* The section is only offered; nothing to report. */
      });
    return () => controller.abort();
  }, [ask]);
  return {
    shown: collectionsSectionShown({
      canAdminister,
      curation,
      manageAnywhere,
      removing: !!removing,
      open: held && isOpen,
    }),
    checking: ask && removing === undefined,
  };
}

function Collections({
  canAdminister,
  collectionTypes,
  onChanged,
  onCollectionCreated,
  onSessionExpired,
}: SectionContext) {
  return (
    <LazyManagement
      name="curation"
      part="CollectionsSettings"
      props={{ canAdminister, collectionTypes, onChanged, onCollectionCreated, onSessionExpired }}
    />
  );
}

export const collectionsSection: Section = {
  id: 'collections',
  label: 'Collections',
  Component: Collections,
};
