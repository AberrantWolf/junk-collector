import React from '../shared/runtime';
import type { EntryTabProps } from './entry-tab';
import { attachmentGroups } from './attachments-model';
import {
  AttachmentFacts,
  DocumentActions,
  DocumentIcon,
  PictureThumbnail,
  attachmentName,
} from './document-attachments';

// The entry page's Attachments tab: photos, scans and documents that go with
// the entry. A curator adds, describes and deletes them (asset-editor.tsx,
// loaded with curation.js); everyone else sees what is shared with them.
// Covers are chosen on the Identity tab. Owned by chunk E5.
export default function EntryAttachments({
  entry,
  canEdit,
  editor,
  onSessionExpired,
}: EntryTabProps) {
  if (canEdit) return <>{editor('attachments')}</>;
  const { pictures, documents } = attachmentGroups(entry);
  return (
    <div className="attachments">
      <section aria-labelledby="attachment-pictures-heading">
        <h3 id="attachment-pictures-heading">Photos and scans</h3>
        {pictures.length ? (
          <ul className="picture-grid">
            {pictures.map((asset) => (
              <li key={asset.id} className="picture-card">
                <PictureThumbnail collection={entry.collection_id} asset={asset} />
                <div className="attachment-copy">
                  <strong>{attachmentName(asset)}</strong>
                  <AttachmentFacts item={entry} asset={asset} />
                </div>
              </li>
            ))}
          </ul>
        ) : (
          <p className="muted">No photos or scans to show.</p>
        )}
      </section>
      <section aria-labelledby="attachment-documents-heading">
        <h3 id="attachment-documents-heading">Documents</h3>
        {documents.length ? (
          <ul className="attachment-list">
            {documents.map((asset) => (
              <li key={asset.id} className="attachment-row">
                <DocumentIcon asset={asset} />
                <div className="attachment-copy">
                  <strong>{attachmentName(asset)}</strong>
                  <AttachmentFacts item={entry} asset={asset} />
                </div>
                <DocumentActions
                  collection={entry.collection_id}
                  asset={asset}
                  onSessionExpired={onSessionExpired}
                />
              </li>
            ))}
          </ul>
        ) : (
          <p className="muted">No documents to show.</p>
        )}
      </section>
    </div>
  );
}
