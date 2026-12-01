import React, {
  useEffect,
  useId,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
} from '@collector/runtime';
import type { components } from '../generated/api';
import CoverUpload from './asset-upload';
import { deleteRequest, sizeText } from './attachments-model';
import { useDialogDismiss } from '../shared/dialog';
import { coverChoices, deleteBlocked } from './identity-model';

// The Identity tab's cover: the cover in use, the saved covers to choose
// from, uploading one (used at once), and deleting unwanted covers for good,
// including covers hidden with the older archive action. Finding covers
// online stays with the match it belongs to (`children`). Owned by chunk E2.

type Item = components['schemas']['PresentedItem'];
type Asset = components['schemas']['PresentedAsset'];
type Hidden = components['schemas']['HiddenAttachment'];
type Props = {
  item: Item;
  chosen: string | null;
  canUpdate: boolean;
  busy: boolean;
  setBusy: (value: boolean) => void;
  // Sets or clears the entry's cover choice and says `text` once saved.
  onChoose: (asset: string | null, text: string) => Promise<unknown>;
  onChanged: (item: Item) => void;
  onError: (error: unknown) => void;
  onNotice: (text: string) => void;
  onSessionExpired: () => void;
  children?: React.ReactNode;
};

function Thumbnail({ item, asset, label }: { item: Item; asset: Asset; label: string }) {
  const [failed, setFailed] = useState(false);
  return failed ? (
    <span
      className="artwork-preview-missing"
      role="img"
      aria-label={`Preview unavailable: ${label}`}
    >
      Preview unavailable
    </span>
  ) : (
    <img
      src={`/api/v1/collections/${item.collection_id}/assets/${asset.id}/thumbnail?revision=${asset.revision}`}
      alt={label}
      loading="lazy"
      onError={() => setFailed(true)}
    />
  );
}
const coverLabel = (asset: Asset, index: number) =>
  asset.alt_text ||
  (asset.kind === 'cover'
    ? `Cover ${index + 1}`
    : `${asset.kind[0].toUpperCase()}${asset.kind.slice(1)} ${index + 1}`);

function DeleteCover({
  item,
  asset,
  label,
  shown,
  frees,
  onClose,
  onDeleted,
  onSessionExpired,
}: {
  item: Item;
  asset: Asset;
  label: string;
  shown: boolean;
  frees?: number;
  onClose: () => void;
  onDeleted: (freed: number, later: boolean) => void;
  onSessionExpired: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const dialog = useDialogDismiss(() => {
    if (!busy) onClose();
  });
  const heading = useId();
  async function remove() {
    setBusy(true);
    setError('');
    try {
      const request = deleteRequest(item.collection_id, asset);
      const result = await api<components['schemas']['AssetPurgeResult']>(request.path, {
        method: 'POST',
        body: request.body,
      });
      onDeleted(result.freed_bytes, result.cleanup_pending);
    } catch (failure) {
      setBusy(false);
      if (isApiRequestError(failure) && failure.code === 'unauthenticated') {
        onSessionExpired();
        return;
      }
      // 404: already gone, perhaps by an earlier try whose answer was lost.
      // 409: changed since this opened, so nothing was deleted.
      setError(
        isApiRequestError(failure) && failure.status === 404
          ? 'It is already deleted.'
          : isApiRequestError(failure) && failure.status === 409
            ? 'This cover was changed somewhere else since you opened this, so nothing was deleted.'
            : requestErrorMessage(failure),
      );
    }
  }
  return (
    <div className="modal-backdrop">
      <section
        ref={dialog.ref}
        className="modal attachment-delete"
        role="dialog"
        aria-modal="true"
        aria-labelledby={heading}
        aria-busy={busy}
      >
        <button className="close" aria-label="Close" disabled={busy} onClick={dialog.dismiss}>
          ×
        </button>
        <h2 id={heading}>Delete “{label}”?</h2>
        <div className="cover-delete-subject">
          <Thumbnail item={item} asset={asset} label={`Preview: ${label}`} />
        </div>
        <p>
          <strong>You can't undo this.</strong> Its stored file is deleted too, which frees{' '}
          {frees !== undefined ? sizeText(frees) : 'its space'}; backups you made keep their own
          copy. To have it here again, upload it again.
        </p>
        {shown && (
          <p className="notice">
            It is the cover shown now. Afterwards the entry shows its next cover, or none.
          </p>
        )}
        {(asset.subject.kind === 'work' || asset.subject.kind === 'edition') && (
          <p className="notice">
            It belongs to the release this entry is linked to, so it also goes from the other
            entries linked to that release.
          </p>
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
          <button type="button" className="danger" disabled={busy} onClick={() => void remove()}>
            {busy ? 'Deleting…' : 'Delete'}
          </button>
        </div>
      </section>
    </div>
  );
}

export default function IdentityCover({
  item,
  chosen,
  canUpdate,
  busy,
  setBusy,
  onChoose,
  onChanged,
  onError,
  onNotice,
  onSessionExpired,
  children,
}: Props) {
  const shown = item.primary_artwork ?? null;
  const choices = coverChoices(item.assets, chosen, shown);
  const [hidden, setHidden] = useState<Hidden[]>([]);
  const [reload, setReload] = useState(0);
  const [deleting, setDeleting] = useState<{ asset: Asset; label: string; frees?: number }>();
  useEffect(() => {
    if (!canUpdate) return;
    const controller = new AbortController();
    api<Hidden[]>(`/items/${encodeURIComponent(item.id)}/hidden-covers`, {
      signal: controller.signal,
    })
      .then(setHidden)
      .catch((error) => {
        if (!controller.signal.aborted) onError(error);
      });
    return () => controller.abort();
  }, [item.id, canUpdate, reload]);
  async function refresh() {
    try {
      onChanged(await api<Item>(`/items/${encodeURIComponent(item.id)}`));
    } catch (error) {
      onError(error);
    }
  }
  const choose = (asset: string | null, text: string) => void onChoose(asset, text);
  const editable = canUpdate && item.content_permissions.can_edit;
  return (
    <section className="identity-cover" id="fix-cover" aria-labelledby="identity-cover-heading">
      <h4 id="identity-cover-heading" tabIndex={-1}>
        Cover
      </h4>
      <p className="muted">
        {chosen
          ? 'You chose this entry’s cover.'
          : shown
            ? 'The cover is picked automatically: the match’s cover, or else the newest one uploaded.'
            : 'This entry has no cover yet.'}
      </p>
      {choices.length > 0 && (
        <ul className="cover-choices" aria-label="Saved covers">
          {choices.map((asset, index) => {
            const label = coverLabel(asset, index);
            const inUse = asset.id === shown;
            const blocked = deleteBlocked(asset, chosen);
            return (
              <li key={asset.id} className={inUse ? 'in-use' : undefined}>
                <Thumbnail item={item} asset={asset} label={label} />
                <span className="cover-label">{label}</span>
                {inUse && (
                  <strong className="cover-badge">
                    {asset.id === chosen ? 'In use · chosen by you' : 'In use'}
                  </strong>
                )}
                {editable && (
                  <div className="row-actions">
                    {!inUse ? (
                      <button
                        type="button"
                        disabled={busy}
                        aria-label={`Use ${label}`}
                        onClick={() => choose(asset.id, `Now using “${label}” as the cover.`)}
                      >
                        Use this cover
                      </button>
                    ) : null}
                    <button
                      type="button"
                      disabled={busy || !!blocked}
                      title={blocked}
                      aria-label={`Delete ${label}`}
                      onClick={() => setDeleting({ asset, label })}
                    >
                      Delete…
                    </button>
                  </div>
                )}
                {editable && blocked && <small className="muted">{blocked}</small>}
              </li>
            );
          })}
        </ul>
      )}
      {editable && chosen && (
        <div className="button-row">
          <button
            type="button"
            disabled={busy}
            onClick={() => choose(null, 'The cover is picked automatically again.')}
          >
            Use the automatic cover
          </button>
        </div>
      )}
      {editable && (
        <CoverUpload
          key={`cover:${item.id}`}
          item={item}
          busy={busy}
          setBusy={setBusy}
          onSaved={(next, asset) => {
            onChanged(next);
            choose(asset.id, 'Cover uploaded and in use.');
          }}
          onError={onError}
        />
      )}
      {children}
      {editable && hidden.length > 0 && (
        <details className="hidden-covers">
          <summary>Hidden earlier ({hidden.length})</summary>
          <p className="muted">
            These covers were hidden with an older version of the app. They still take space until
            you delete them.
          </p>
          <ul className="cover-choices">
            {hidden.map((entry, index) => {
              const label = entry.asset.alt_text || `Hidden cover ${index + 1}`;
              const blocked = deleteBlocked(entry.asset, chosen);
              return (
                <li key={entry.asset.id}>
                  <Thumbnail item={item} asset={entry.asset} label={label} />
                  <span className="cover-label">{label}</span>
                  <small className="muted">Still using {sizeText(entry.frees_bytes)}</small>
                  <div className="row-actions">
                    <button
                      type="button"
                      disabled={busy || !!blocked}
                      title={blocked}
                      aria-label={`Delete ${label}`}
                      onClick={() =>
                        setDeleting({ asset: entry.asset, label, frees: entry.frees_bytes })
                      }
                    >
                      Delete…
                    </button>
                  </div>
                  {blocked && <small className="muted">{blocked}</small>}
                </li>
              );
            })}
          </ul>
        </details>
      )}
      {deleting && (
        <DeleteCover
          key={deleting.asset.id}
          item={item}
          asset={deleting.asset}
          label={deleting.label}
          shown={deleting.asset.id === shown}
          frees={deleting.frees}
          onSessionExpired={onSessionExpired}
          onClose={() => setDeleting(undefined)}
          onDeleted={(freed, later) => {
            const label = deleting.label;
            setDeleting(undefined);
            setReload((value) => value + 1);
            onNotice(
              later
                ? `Deleted “${label}”. Some of its files couldn't be removed yet; the server removes them, and frees their space, at its next start.`
                : `Deleted “${label}”${freed > 0 ? `, freeing ${sizeText(freed)}` : ''}.`,
            );
            void refresh();
            document.getElementById('identity-cover-heading')?.focus();
          }}
        />
      )}
    </section>
  );
}
