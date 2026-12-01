import React from '@collector/runtime';
import AttachmentsEditor from './asset-editor';
import type { CuratorSections } from './curation-part';

// Curator parts for the Attachments tab, loaded from curation.js. Owned by chunk E5.
export const attachmentsSections: CuratorSections = {
  attachments: ({ item, saved, fail, onSessionExpired }) => (
    <AttachmentsEditor
      key={item.id}
      item={item}
      saved={saved}
      fail={fail}
      onSessionExpired={onSessionExpired}
    />
  ),
};
