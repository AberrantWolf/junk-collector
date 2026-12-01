import React from '@collector/runtime';
import DetailsForm from './details-form';
import type { CuratorSections } from './curation-part';

// Curator parts for the Identity tab, loaded from curation.js. Owned by chunk E2.
export { default as IdentityReview } from './metadata-review';
export const identitySections: CuratorSections = {
  details: ({ item, collectionTypes, saved, onSessionExpired }) => (
    <DetailsForm
      key={item.id}
      item={item}
      collectionTypes={collectionTypes}
      nameShown
      onSaved={(next) => saved(next, 'Details saved.')}
      onSessionExpired={onSessionExpired}
    />
  ),
};
