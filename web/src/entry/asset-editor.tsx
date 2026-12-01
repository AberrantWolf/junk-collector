import React, {
  useEffect,
  useRef,
  useState,
  useId,
  api,
  isApiRequestError,
  requestErrorMessage,
} from '@collector/runtime';
import { useDialogDismiss } from '../shared/dialog';
import { useAttachmentUploads, type AttachmentUploads } from './asset-upload';
import {
  ATTACHMENT_ACCEPT,
  MAX_ATTACHMENT_BYTES,
  attachmentGroups,
  canSend,
  deleteRequest,
  sharedWithOtherEntries,
  sizeText,
  subjectChoices,
  type UploadRow,
} from './attachments-model';
import {
  AttachmentFacts,
  DocumentActions,
  DocumentIcon,
  PictureThumbnail,
  attachmentName,
} from './document-attachments';
import type { components } from '../generated/api';

// The curator's Attachments tab: add photos, scans and documents, give each
// a name and say who can see it, and delete them. Loaded with curation.js.
// Owned by chunk E5.
type Item = components['schemas']['PresentedItem'];
type Asset = components['schemas']['PresentedAsset'];
type Visibility = components['schemas']['Visibility'];
type Props = {
  item: Item;
  saved: (item: Item, text?: string) => void;
  fail: (error: unknown) => void;
  onSessionExpired: () => void;
};

const visibilityChoices = (
  <>
    <option value="shared">Everyone with access</option>
    <option value="curators">Curators only</option>
  </>
);

// Shows a change at once from what the server answered (`local`), then
// reloads the entry, since a change can reach beyond the attachment (a
// deleted picture that was the cover).
async function reloadAfter(
  item: Item,
  local: (item: Item) => Item,
  done: string,
  saved: Props['saved'],
  fail: Props['fail'],
) {
  saved(local(item), done || undefined);
  try {
    saved(await api<Item>(`/items/${encodeURIComponent(item.id)}`));
  } catch (error) {
    fail(
      new Error(
        `${done ? done + ' ' : ''}Reloading the entry failed: ${requestErrorMessage(error)}`,
      ),
    );
  }
}
function changedElsewhere(error: unknown) {
  return isApiRequestError(error) && [404, 409].includes(error.status);
}

function SelectedPreview({ row }: { row: UploadRow }) {
  const [url, setUrl] = useState('');
  useEffect(() => {
    if (row.fileKind !== 'image' || row.problem) return;
    const value = URL.createObjectURL(row.file);
    setUrl(value);
    return () => URL.revokeObjectURL(value);
  }, [row.file]);
  return url ? (
    <img className="upload-preview" src={url} alt="" />
  ) : (
    <span className="document-icon" aria-hidden="true">
      {row.fileKind === 'image'
        ? 'IMG'
        : row.fileKind === 'document'
          ? row.file.name.toLowerCase().endsWith('.pdf')
            ? 'PDF'
            : 'TXT'
          : '?'}
    </span>
  );
}

function UploadRowView({
  row,
  item,
  uploads,
}: {
  row: UploadRow;
  item: Item;
  uploads: AttachmentUploads;
}) {
  const choices = subjectChoices(item);
  const fixed = row.locked || row.status === 'waiting' || row.status === 'uploading';
  const label = row.file.name;
  const status = row.problem ? (
    <p className="error">{row.problem}</p>
  ) : row.status === 'waiting' ? (
    <p role="status">Waiting to send…</p>
  ) : row.status === 'uploading' ? (
    <p role="status">Sending…</p>
  ) : row.status === 'failed' ? (
    <p className="error" role="alert">
      {row.error}
      {row.locked && ' Try again: if the first try did arrive, it is not added twice.'}
    </p>
  ) : null;
  return (
    <li className="upload-row" data-status={row.problem ? 'invalid' : row.status}>
      <SelectedPreview row={row} />
      <div className="upload-fields">
        {!row.problem && (
          <div className="form-grid">
            <label>
              {row.fileKind === 'image' ? 'Description' : 'Name'}
              <input
                value={row.name}
                maxLength={4096}
                disabled={fixed}
                onChange={(event) => uploads.update(row.id, { name: event.target.value })}
              />
            </label>
            {row.fileKind === 'image' && (
              <label>
                Kind
                <select
                  aria-label="Kind"
                  value={row.kind}
                  disabled={fixed}
                  onChange={(event) =>
                    uploads.update(row.id, { kind: event.target.value as 'photo' | 'scan' })
                  }
                >
                  <option value="photo">Photo</option>
                  <option value="scan">Scan</option>
                </select>
              </label>
            )}
            <label>
              Who can see it
              <select
                aria-label="Who can see it"
                value={row.visibility}
                disabled={fixed}
                onChange={(event) =>
                  uploads.update(row.id, { visibility: event.target.value as Visibility })
                }
              >
                {visibilityChoices}
              </select>
            </label>
            {choices.length > 1 && (
              <label>
                Belongs to
                <select
                  aria-label="Belongs to"
                  value={row.subject}
                  disabled={fixed}
                  onChange={(event) => uploads.update(row.id, { subject: event.target.value })}
                >
                  {choices.map((choice) => (
                    <option key={choice.value} value={choice.value}>
                      {choice.label}
                    </option>
                  ))}
                </select>
              </label>
            )}
          </div>
        )}
        <small className="upload-file">
          {row.file.name} · {sizeText(row.file.size)}
        </small>
        {status}
      </div>
      <div className="row-actions">
        {row.status === 'failed' && !row.problem && (
          <button type="button" onClick={() => uploads.send(row.id)}>
            Try again
          </button>
        )}
        {row.status !== 'uploading' && (
          <button
            type="button"
            aria-label={`Don't add ${label}`}
            onClick={() => uploads.discard(row.id)}
          >
            Don't add
          </button>
        )}
      </div>
    </li>
  );
}

// Choose or drop files; each gets a row to name it before it is sent.
function AddFiles({ item, uploads }: { item: Item; uploads: AttachmentUploads }) {
  const input = useRef<HTMLInputElement>(null);
  const [over, setOver] = useState(false);
  const hintId = useId();
  const ready = uploads.rows.filter((row) => row.status === 'ready' && canSend(row));
  function choose(files: FileList | null | undefined) {
    if (files?.length) {
      uploads.clearAdded();
      uploads.add([...files]);
    }
  }
  return (
    <section
      className="attachment-add"
      aria-label="Add attachments"
      data-dragging={over}
      onDragOver={(event) => {
        if (!event.dataTransfer.types.includes('Files')) return;
        event.preventDefault();
        setOver(true);
      }}
      onDragLeave={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setOver(false);
      }}
      onDrop={(event) => {
        if (!event.dataTransfer.files.length) return;
        event.preventDefault();
        setOver(false);
        choose(event.dataTransfer.files);
      }}
    >
      <div className="attachment-drop">
        <button type="button" onClick={() => input.current?.click()} aria-describedby={hintId}>
          Choose files…
        </button>
        <span id={hintId} className="muted">
          or drop them here. Photos and scans: PNG, JPEG or WebP. Documents: PDF or plain text. Up
          to {sizeText(MAX_ATTACHMENT_BYTES)} each; the original file is kept as it is.
        </span>
        <input
          ref={input}
          type="file"
          multiple
          hidden
          accept={ATTACHMENT_ACCEPT}
          aria-label="Files to attach"
          onChange={(event) => {
            choose(event.target.files);
            event.target.value = '';
          }}
        />
      </div>
      {uploads.added.length > 0 && (
        <p className="notice success" role="status">
          {uploads.added.length === 1
            ? `Added “${uploads.added[0]}”.`
            : `Added ${uploads.added.length} files.`}
        </p>
      )}
      {uploads.rows.length > 0 && (
        <>
          <ul className="upload-list">
            {uploads.rows.map((row) => (
              <UploadRowView key={row.id} row={row} item={item} uploads={uploads} />
            ))}
          </ul>
          {ready.length > 0 && (
            <div className="button-row">
              <button type="button" className="primary" onClick={() => uploads.send()}>
                {ready.length === 1 ? 'Add 1 file' : `Add ${ready.length} files`}
              </button>
            </div>
          )}
        </>
      )}
    </section>
  );
}

function EditDetails({
  item,
  asset,
  saved,
  fail,
  onClose,
}: {
  item: Item;
  asset: Asset;
  saved: Props['saved'];
  fail: Props['fail'];
  onClose: () => void;
}) {
  const [name, setName] = useState(asset.alt_text);
  const [visibility, setVisibility] = useState<Visibility>(asset.visibility || 'shared');
  const [busy, setBusy] = useState(false);
  const unsaved = name !== asset.alt_text || visibility !== (asset.visibility || 'shared');
  async function save() {
    setBusy(true);
    try {
      const next = await api<Asset>(
        `/collections/${encodeURIComponent(item.collection_id)}/assets/${encodeURIComponent(asset.id)}/metadata`,
        {
          method: 'PUT',
          body: JSON.stringify({
            expected_revision: asset.revision,
            command: { visibility, alt_text: name.trim() },
          }),
        },
      );
      onClose();
      await reloadAfter(
        item,
        (current) => ({
          ...current,
          assets: current.assets.map((value) => (value.id === next.id ? next : value)),
        }),
        `Saved “${attachmentName(next)}”.`,
        saved,
        fail,
      );
    } catch (error) {
      if (changedElsewhere(error)) {
        fail(
          new Error(
            'This attachment was changed somewhere else since the page loaded. The list now shows it as it is; check it and edit again.',
          ),
        );
        await reloadAfter(item, (current) => current, '', saved, fail);
        onClose();
      } else fail(error);
    } finally {
      setBusy(false);
    }
  }
  return (
    <form
      className="ledger-form attachment-edit"
      aria-label={`Edit ${attachmentName(asset)}`}
      data-unsaved={unsaved}
      onSubmit={(event) => {
        event.preventDefault();
        void save();
      }}
    >
      <div className="form-grid">
        <label>
          {asset.kind === 'document' ? 'Name' : 'Description'}
          <input
            value={name}
            maxLength={4096}
            disabled={busy}
            onChange={(event) => setName(event.target.value)}
          />
        </label>
        <label>
          Who can see it
          <select
            aria-label="Who can see it"
            value={visibility}
            disabled={busy}
            onChange={(event) => setVisibility(event.target.value as Visibility)}
          >
            {visibilityChoices}
          </select>
        </label>
      </div>
      <div className="button-row">
        <button type="button" disabled={busy} onClick={onClose}>
          Cancel
        </button>
        <button className="primary" disabled={busy || !unsaved}>
          Save
        </button>
      </div>
    </form>
  );
}

// Deleting asks first, showing the exact attachment, and the request names
// that attachment and the version shown, so nothing else can be deleted.
function DeleteDialog({
  item,
  asset,
  onClose,
  onDeleted,
  saved,
  fail,
}: {
  item: Item;
  asset: Asset;
  onClose: () => void;
  onDeleted: () => void;
  saved: Props['saved'];
  fail: Props['fail'];
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const dialog = useDialogDismiss(() => {
    if (!busy) onClose();
  });
  const headingId = useId();
  const name = attachmentName(asset);
  const isCover = item.primary_artwork === asset.id;
  // A picture chosen as the cover (on the Identity tab) can't be deleted until
  // another cover is chosen; the server refuses it too. The choice is read
  // when the dialog opens.
  const [chosenCover, setChosenCover] = useState(false);
  useEffect(() => {
    if (asset.kind === 'document') return;
    const controller = new AbortController();
    api<components['schemas']['MetadataReviewView']>(
      `/items/${encodeURIComponent(item.id)}/metadata`,
      { signal: controller.signal },
    )
      .then((review) => {
        if (!controller.signal.aborted)
          setChosenCover(review.authority.artwork_choice === asset.id);
      })
      .catch(() => {
        /* The server still refuses a chosen cover. */
      });
    return () => controller.abort();
  }, [item.id, asset.id]);
  async function remove() {
    setBusy(true);
    setError('');
    try {
      const request = deleteRequest(item.collection_id, asset);
      const result = await api<components['schemas']['AssetPurgeResult']>(request.path, {
        method: 'POST',
        body: request.body,
      });
      onDeleted();
      await reloadAfter(
        item,
        (current) => ({
          ...current,
          assets: current.assets.filter((value) => value.id !== asset.id),
        }),
        result.cleanup_pending
          ? `Deleted “${name}”. Some of its files couldn't be removed yet; the server removes them, and frees their space, at its next start.`
          : `Deleted “${name}”${result.freed_bytes > 0 ? `, freeing ${sizeText(result.freed_bytes)}` : ''}.`,
        saved,
        fail,
      );
    } catch (failure) {
      setBusy(false);
      // 404: already deleted, for example by an earlier try whose answer was
      // lost. 409: changed since the dialog opened, so nothing was deleted.
      if (changedElsewhere(failure)) {
        setError(
          isApiRequestError(failure) && failure.status === 404
            ? 'It is already deleted.'
            : 'This attachment was changed somewhere else since you opened this, so nothing was deleted. The list now shows it as it is.',
        );
        await reloadAfter(item, (current) => current, '', saved, fail);
      } else setError(requestErrorMessage(failure));
    }
  }
  return (
    <div className="modal-backdrop">
      <section
        ref={dialog.ref}
        className="modal attachment-delete"
        role="dialog"
        aria-modal="true"
        aria-labelledby={headingId}
        aria-busy={busy}
      >
        <button className="close" aria-label="Close" disabled={busy} onClick={dialog.dismiss}>
          ×
        </button>
        <h2 id={headingId}>Delete “{name}”?</h2>
        <div className="attachment-delete-subject">
          {asset.kind === 'document' ? (
            <DocumentIcon asset={asset} />
          ) : (
            <PictureThumbnail collection={item.collection_id} asset={asset} />
          )}
          <div className="attachment-copy">
            <strong>{name}</strong>
            <AttachmentFacts item={item} asset={asset} />
          </div>
        </div>
        <p>
          <strong>You can't undo this.</strong> Its stored file is deleted too, which frees the
          space; backups you made keep their own copy. To have it here again, add the file again.
        </p>
        {sharedWithOtherEntries(asset.subject) && (
          <p className="notice">
            It belongs to the release this entry is linked to, so it also goes from the other
            entries linked to that release.
          </p>
        )}
        {chosenCover ? (
          <p className="notice" role="note">
            It is the cover you chose for this entry, so it can't be deleted yet. Choose another
            cover on the <a href={`/entry/${encodeURIComponent(item.id)}/identity`}>Identity tab</a>{' '}
            first.
          </p>
        ) : (
          isCover && (
            <p className="notice">
              It is the cover shown now. Afterwards the entry shows its next cover, or none.
            </p>
          )
        )}
        {error && (
          <p className="notice error" role="alert">
            {error}
          </p>
        )}
        <div className="button-row">
          <button type="button" disabled={busy} onClick={dialog.dismiss}>
            Cancel
          </button>
          <button
            type="button"
            className="danger"
            disabled={busy || chosenCover}
            onClick={() => void remove()}
          >
            {busy ? 'Deleting…' : 'Delete'}
          </button>
        </div>
      </section>
    </div>
  );
}

function AttachmentControls({
  item,
  asset,
  saved,
  fail,
  onDelete,
}: {
  item: Item;
  asset: Asset;
  saved: Props['saved'];
  fail: Props['fail'];
  onDelete: () => void;
}) {
  const [editing, setEditing] = useState(false);
  const name = attachmentName(asset);
  return (
    <>
      {editing ? (
        <EditDetails
          key={asset.revision}
          item={item}
          asset={asset}
          saved={saved}
          fail={fail}
          onClose={() => setEditing(false)}
        />
      ) : (
        <div className="row-actions">
          <button type="button" aria-label={`Edit ${name}`} onClick={() => setEditing(true)}>
            Edit
          </button>
          <button type="button" aria-label={`Delete ${name}`} onClick={onDelete}>
            Delete
          </button>
        </div>
      )}
    </>
  );
}

export default function AttachmentsEditor({ item, saved, fail, onSessionExpired }: Props) {
  const uploads = useAttachmentUploads(item, (next) => saved(next), fail);
  const { pictures, documents } = attachmentGroups(item);
  const [deleting, setDeleting] = useState<Asset>();
  const picturesHeading = useRef<HTMLHeadingElement>(null);
  const documentsHeading = useRef<HTMLHeadingElement>(null);
  // The dialog holds the attachment it was opened for, even if the list
  // changes underneath it. After a delete, focus goes to that list's heading.
  const deleted = (asset: Asset) => {
    setDeleting(undefined);
    if (asset.archived)
      setHidden((current) => current.filter((value) => value.asset.id !== asset.id));
    requestAnimationFrame(() =>
      (asset.kind === 'document' || asset.archived
        ? documentsHeading
        : picturesHeading
      ).current?.focus(),
    );
  };
  // Photos, scans and documents an older version hid with "Archive". Their
  // files still take space, so they are listed (closed) to be deleted.
  const [hidden, setHidden] = useState<components['schemas']['HiddenAttachment'][]>([]);
  useEffect(() => {
    const controller = new AbortController();
    api<components['schemas']['HiddenAttachment'][]>(
      `/items/${encodeURIComponent(item.id)}/hidden-attachments`,
      { signal: controller.signal },
    )
      .then(setHidden)
      .catch((error) => {
        if (!controller.signal.aborted) fail(error);
      });
    return () => controller.abort();
  }, [item.id]);
  return (
    <div className="attachments">
      <AddFiles item={item} uploads={uploads} />
      <section aria-labelledby="attachment-pictures-heading">
        <h3 id="attachment-pictures-heading" ref={picturesHeading} tabIndex={-1}>
          Photos and scans
        </h3>
        {pictures.length ? (
          <ul className="picture-grid">
            {pictures.map((asset) => (
              <li key={asset.id} className="picture-card" data-asset-id={asset.id}>
                <PictureThumbnail collection={item.collection_id} asset={asset} />
                <div className="attachment-copy">
                  <strong>{attachmentName(asset)}</strong>
                  <AttachmentFacts item={item} asset={asset} />
                </div>
                <AttachmentControls
                  item={item}
                  asset={asset}
                  saved={saved}
                  fail={fail}
                  onDelete={() => setDeleting(asset)}
                />
              </li>
            ))}
          </ul>
        ) : (
          <p className="muted">No photos or scans yet.</p>
        )}
      </section>
      <section aria-labelledby="attachment-documents-heading">
        <h3 id="attachment-documents-heading" ref={documentsHeading} tabIndex={-1}>
          Documents
        </h3>
        {documents.length ? (
          <ul className="attachment-list">
            {documents.map((asset) => (
              <li key={asset.id} className="attachment-row" data-asset-id={asset.id}>
                <DocumentIcon asset={asset} />
                <div className="attachment-copy">
                  <strong>{attachmentName(asset)}</strong>
                  <AttachmentFacts item={item} asset={asset} />
                  <DocumentActions
                    collection={item.collection_id}
                    asset={asset}
                    onSessionExpired={onSessionExpired}
                  />
                </div>
                <AttachmentControls
                  item={item}
                  asset={asset}
                  saved={saved}
                  fail={fail}
                  onDelete={() => setDeleting(asset)}
                />
              </li>
            ))}
          </ul>
        ) : (
          <p className="muted">No documents yet.</p>
        )}
      </section>
      {hidden.length > 0 && (
        <details className="attachments-hidden">
          <summary>Hidden earlier ({hidden.length})</summary>
          <p className="muted">
            An older version of Junk Collector hid these instead of deleting them. Nobody sees them,
            but their files still take space. Delete the ones you don't need.
          </p>
          <ul className="attachment-list">
            {hidden.map(({ asset, frees_bytes }) => {
              const name = attachmentName(asset);
              return (
                <li key={asset.id} className="attachment-row" data-asset-id={asset.id}>
                  {asset.kind === 'document' ? (
                    <DocumentIcon asset={asset} />
                  ) : (
                    <span className="document-icon" aria-hidden="true">
                      IMG
                    </span>
                  )}
                  <div className="attachment-copy">
                    <strong>{name}</strong>
                    <small className="attachment-facts">
                      Hidden earlier; still using {sizeText(frees_bytes)}
                    </small>
                  </div>
                  <div className="row-actions">
                    <button
                      type="button"
                      aria-label={`Delete ${name}`}
                      onClick={() => setDeleting(asset)}
                    >
                      Delete
                    </button>
                  </div>
                </li>
              );
            })}
          </ul>
        </details>
      )}
      {deleting && (
        <DeleteDialog
          key={deleting.id}
          item={item}
          asset={deleting}
          onClose={() => setDeleting(undefined)}
          onDeleted={() => deleted(deleting)}
          saved={saved}
          fail={fail}
        />
      )}
    </div>
  );
}
