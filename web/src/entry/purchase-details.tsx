import React, { useState, api, requestErrorMessage, isApiRequestError } from '@collector/runtime';
import type { components } from '../generated/api';
import PurchaseFields from './purchase-fields';
import { importOrigin, importTitles } from '../shared/import-origin';
import { formatDay, formatPrice, purchaseRecorded } from './copies-model';
type Item = components['schemas']['PresentedItem'];
type Capture = components['schemas']['PresentedCapture'];
type Purchase = components['schemas']['DigitalPurchase'];

// An import is named the same way as on the Files tab: by when and where
// its files came from.
function importName(item: Item, capture: Capture): string {
  return importTitles(item.captures).get(capture.id) ?? importOrigin(capture);
}

// Purchase details of one import: where and when its files were bought.
// The form remembers the import's revision when it opens and sends that, so
// a change saved elsewhere since is reported, never overwritten; the person
// then keeps what they typed or discards it.
type Edit = { draft: Purchase | null; initial: string; revision: number };
export default function PurchaseDetails({
  item,
  capture,
  onSaved,
  onSessionExpired,
}: {
  item: Item;
  capture: Capture;
  onSaved: (item: Item, text: string) => void;
  onSessionExpired: () => void;
}) {
  const [edit, setEdit] = useState<Edit>(),
    [busy, setBusy] = useState(false),
    [error, setError] = useState(''),
    [clash, setClash] = useState<Item>();
  const purchase = capture.purchase;
  const name = importName(item, capture);
  const dirty = !!edit && JSON.stringify(edit.draft) !== edit.initial;
  async function save(next: Purchase | null) {
    if (!edit) return;
    if (
      next === null &&
      !window.confirm(
        `Remove the purchase details of the files ${name.replace(/^Imported/, 'imported')}?`,
      )
    )
      return;
    setBusy(true);
    setError('');
    setClash(undefined);
    try {
      await api(`/items/${item.id}/captures/${capture.id}/purchase`, {
        method: 'PUT',
        body: JSON.stringify({ expected_revision: edit.revision, purchase: next }),
      });
      const saved = await api<Item>(`/items/${item.id}`);
      setEdit(undefined);
      onSaved(saved, next ? 'Purchase details saved.' : 'Purchase details removed.');
    } catch (e) {
      if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
      else if (isApiRequestError(e) && e.code === 'revision_conflict') {
        try {
          setClash(await api<Item>(`/items/${item.id}`));
        } catch (refresh) {
          setError(
            `${requestErrorMessage(e)} Loading the newer version also failed: ${requestErrorMessage(refresh)}`,
          );
        }
      } else setError(requestErrorMessage(e));
    } finally {
      setBusy(false);
    }
  }
  function keep() {
    if (!clash || !edit) return;
    const latest = clash.captures.find((value) => value.id === capture.id);
    onSaved(clash, '');
    if (latest) setEdit({ ...edit, revision: latest.revision });
    setClash(undefined);
  }
  function discard() {
    if (clash) onSaved(clash, '');
    setClash(undefined);
    setEdit(undefined);
  }
  const facts = [
    purchase?.store,
    purchase?.date && formatDay(purchase.date),
    purchase?.cost && formatPrice(purchase.cost),
  ].filter(Boolean);
  return (
    <li className="import-purchase" data-unsaved={dirty || undefined}>
      <div className="import-purchase-row">
        <div>
          <strong>{name}</strong>
          <small>
            {purchaseRecorded(purchase)
              ? facts.join(' · ') || 'Purchase details recorded'
              : 'No purchase details'}
          </small>
          {purchase?.order_reference && <small>Order {purchase.order_reference}</small>}
          {purchase?.source_url && (
            <small className="import-purchase-url">{purchase.source_url}</small>
          )}
        </div>
        {!edit && (
          <div className="row-actions">
            <button
              type="button"
              onClick={() => {
                setError('');
                setEdit({
                  draft: capture.purchase || null,
                  initial: JSON.stringify(capture.purchase || null),
                  revision: capture.revision,
                });
              }}
            >
              {purchaseRecorded(purchase) ? 'Edit' : 'Add purchase details'}
            </button>
          </div>
        )}
      </div>
      {error && (
        <p role="alert" className="notice error">
          {error}
        </p>
      )}
      {clash && (
        <div className="notice conflict" role="alert">
          <strong>These purchase details changed somewhere else</strong>
          <p>
            They were saved in another tab or by someone else while you were typing, so nothing was
            saved here. What you typed is still in the form; saving it replaces the other change.
          </p>
          <div className="button-row">
            <button type="button" onClick={discard}>
              Discard what I typed
            </button>
            <button type="button" className="primary" onClick={keep}>
              Keep what I typed
            </button>
          </div>
        </div>
      )}
      {edit && (
        <form
          aria-label={`Purchase details of ${name}`}
          className="ledger-form inset"
          onSubmit={(e) => {
            e.preventDefault();
            void save(edit.draft);
          }}
        >
          <PurchaseFields
            value={edit.draft}
            disabled={busy}
            onChange={(draft) => setEdit({ ...edit, draft })}
          />
          <div className="button-row">
            {purchaseRecorded(purchase) && (
              <button type="button" disabled={busy} onClick={() => void save(null)}>
                Remove purchase details
              </button>
            )}
            <button
              type="button"
              disabled={busy}
              onClick={() => {
                setEdit(undefined);
                setClash(undefined);
              }}
            >
              Cancel
            </button>
            <button className="primary" disabled={busy}>
              Save purchase details
            </button>
          </div>
        </form>
      )}
    </li>
  );
}
