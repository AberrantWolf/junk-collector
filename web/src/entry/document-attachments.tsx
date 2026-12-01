import React, {
  useEffect,
  useState,
  useId,
  api,
  isApiRequestError,
  requestErrorMessage,
} from '@collector/runtime';
import { useDialogDismiss } from '../shared/dialog';
import type { components } from '../generated/api';
import { attachmentGroups, downloadName, subjectLabel } from './attachments-model';

// Showing attachments without changing them: the Overview's documents, a
// viewer's Attachments tab, and the pieces the curator's editor reuses
// (asset-editor.tsx). Owned by chunk E5.
type Asset = components['schemas']['PresentedAsset'];
type Item = components['schemas']['PresentedItem'];

const originalUrl = (collection: string, asset: Pick<Asset, 'id'>) =>
  `/api/v1/collections/${encodeURIComponent(collection)}/assets/${encodeURIComponent(asset.id)}/original`;
const thumbnailUrl = (collection: string, asset: Pick<Asset, 'id' | 'revision'>) =>
  `/api/v1/collections/${encodeURIComponent(collection)}/assets/${encodeURIComponent(asset.id)}/thumbnail?revision=${asset.revision}`;
const kindLabel = (asset: Asset) =>
  asset.kind === 'scan'
    ? 'Scan'
    : asset.kind === 'photo'
      ? 'Photo'
      : asset.kind === 'document'
        ? asset.media_type === 'application/pdf'
          ? 'PDF'
          : 'Text'
        : 'Picture';
export const attachmentName = (asset: Asset) =>
  asset.alt_text.trim() || (asset.kind === 'document' ? 'Untitled document' : 'Untitled picture');

// One line of facts: the kind, what it belongs to when that is not simply
// the entry, and who can see it when only curators can.
export function AttachmentFacts({ item, asset }: { item: Item; asset: Asset }) {
  const belongs = subjectLabel(item, asset.subject);
  return (
    <small className="attachment-facts">
      {[
        kindLabel(asset),
        belongs === 'This entry' ? '' : belongs,
        asset.visibility === 'curators' ? 'Curators only' : '',
      ]
        .filter(Boolean)
        .join(' · ')}
    </small>
  );
}

function TextPreview({
  collection,
  asset,
  onClose,
  onSessionExpired,
}: {
  collection: string;
  asset: Asset;
  onClose: () => void;
  onSessionExpired: () => void;
}) {
  const headingId = useId();
  const [preview, setPreview] = useState<{ text: string; truncated: boolean }>(),
    [error, setError] = useState('');
  const dialog = useDialogDismiss(onClose);
  useEffect(() => {
    const controller = new AbortController();
    void api<{ text: string; truncated: boolean }>(
      `/collections/${encodeURIComponent(collection)}/assets/${encodeURIComponent(asset.id)}/text-preview`,
      { signal: controller.signal },
    )
      .then((value) => {
        if (!controller.signal.aborted) setPreview(value);
      })
      .catch((error) => {
        if (controller.signal.aborted) return;
        if (isApiRequestError(error) && error.status === 401) onSessionExpired();
        else setError(requestErrorMessage(error));
      });
    return () => controller.abort();
  }, [collection, asset.id, asset.revision]);
  return (
    <div className="modal-backdrop">
      <section
        ref={dialog.ref}
        className="modal document-preview"
        role="dialog"
        aria-modal="true"
        aria-labelledby={headingId}
      >
        <button className="close" aria-label="Close document preview" onClick={dialog.dismiss}>
          ×
        </button>
        <h2 id={headingId}>{attachmentName(asset)}</h2>
        {error ? (
          <p className="error" role="alert">
            {error}
          </p>
        ) : preview ? (
          <>
            {preview.truncated && (
              <p className="notice">This shows only the start. Download it to read the rest.</p>
            )}
            <pre>{preview.text}</pre>
          </>
        ) : (
          <p role="status">Loading text…</p>
        )}
        <a
          href={originalUrl(collection, asset)}
          download={downloadName(attachmentName(asset), asset.media_type)}
        >
          Download
        </a>
      </section>
    </div>
  );
}

// Read a document: a PDF opens in the browser's own viewer, text in a
// preview here; either can be downloaded under its name.
export function DocumentActions({
  collection,
  asset,
  onSessionExpired,
}: {
  collection: string;
  asset: Asset;
  onSessionExpired: () => void;
}) {
  const [preview, setPreview] = useState(false);
  const name = attachmentName(asset);
  return (
    <>
      <div className="attachment-links">
        {asset.media_type === 'application/pdf' ? (
          <a
            href={originalUrl(collection, asset)}
            target="_blank"
            rel="noopener noreferrer"
            aria-label={`Open ${name}`}
          >
            Open
          </a>
        ) : asset.media_type.startsWith('text/plain') ? (
          <button type="button" onClick={() => setPreview(true)} aria-label={`Read ${name}`}>
            Read
          </button>
        ) : null}
        <a
          href={originalUrl(collection, asset)}
          download={downloadName(name, asset.media_type)}
          aria-label={`Download ${name}`}
        >
          Download
        </a>
      </div>
      {preview && (
        <TextPreview
          key={`${asset.id}/${asset.revision}`}
          collection={collection}
          asset={asset}
          onClose={() => setPreview(false)}
          onSessionExpired={onSessionExpired}
        />
      )}
    </>
  );
}

// A picture's thumbnail, which opens the full picture in a new tab. A
// thumbnail that fails to load shows the picture's kind instead of a broken
// image.
export function PictureThumbnail({ collection, asset }: { collection: string; asset: Asset }) {
  const [failed, setFailed] = useState(false);
  const name = attachmentName(asset);
  useEffect(() => setFailed(false), [asset.revision]);
  return (
    <a
      className="picture-thumbnail"
      href={originalUrl(collection, asset)}
      target="_blank"
      rel="noopener noreferrer"
      aria-label={`Open ${name} full size`}
    >
      {failed ? (
        <span className="picture-missing" aria-hidden="true">
          {kindLabel(asset)}
        </span>
      ) : (
        <img
          src={thumbnailUrl(collection, asset)}
          alt=""
          loading="lazy"
          onError={() => setFailed(true)}
        />
      )}
    </a>
  );
}

export function DocumentIcon({ asset }: { asset: Asset }) {
  return (
    <span className="document-icon" aria-hidden="true">
      {asset.media_type === 'application/pdf' ? 'PDF' : 'TXT'}
    </span>
  );
}

// Documents to read, on the Overview. Shown only when the entry has some;
// changing them is on the Attachments tab, which `onEdit` opens.
export default function DocumentAttachments({
  item,
  onEdit,
  onSessionExpired,
}: {
  item: Item;
  onEdit?: () => void;
  onSessionExpired: () => void;
}) {
  const { documents } = attachmentGroups(item);
  const headingId = useId();
  if (!documents.length) return null;
  return (
    <section className="document-attachments" aria-labelledby={headingId}>
      <div className="section-heading">
        <h3 id={headingId}>Documents</h3>
        {onEdit && (
          <button type="button" onClick={onEdit}>
            Edit attachments
          </button>
        )}
      </div>
      <ul className="attachment-list">
        {documents.map((asset) => (
          <li className="attachment-row" key={asset.id} data-document-id={asset.id}>
            <DocumentIcon asset={asset} />
            <div className="attachment-copy">
              <strong>{attachmentName(asset)}</strong>
              <AttachmentFacts item={item} asset={asset} />
            </div>
            <DocumentActions
              collection={item.collection_id}
              asset={asset}
              onSessionExpired={onSessionExpired}
            />
          </li>
        ))}
      </ul>
    </section>
  );
}
