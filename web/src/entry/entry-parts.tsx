import React, { useEffect, useState, collectionType } from '../shared/runtime';
import type { components } from '../generated/api';
import { purchaseStatusLabel } from '../shared/presentation-labels';

// Pieces an entry shows wherever it appears: a Library row and the entry
// page. They are type-neutral; type-specific parts come from the
// collection type registry.

type Item = components['schemas']['PresentedItem'];
type LibraryRow = components['schemas']['LibraryEntry'];

export function Artwork({
  item,
  large = false,
  retryable = false,
}: {
  item: Item | LibraryRow;
  large?: boolean;
  retryable?: boolean;
}) {
  const updating = 'summary_state' in item && item.summary_state !== 'ready';
  const artwork =
    'assets' in item
      ? item.assets.find((asset) => asset.id === item.primary_artwork)
      : item.artwork;
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    setFailed(false);
    setAttempt(0);
  }, [artwork?.id, artwork?.revision]);
  return (
    <div className="artwork-stack">
      <div className={`artwork ${large ? 'large' : ''}`}>
        {updating ? (
          <span role="img" aria-label="Cover updating" className="art-placeholder">
            <b aria-hidden="true">…</b>
            <small>Updating</small>
          </span>
        ) : artwork ? (
          failed ? (
            <span className="preview-failed">
              <small>Preview unavailable</small>
              {(large || retryable) && (
                <button
                  aria-label="Retry cover"
                  onClick={() => {
                    setFailed(false);
                    setAttempt((v) => v + 1);
                  }}
                >
                  {large ? 'Retry cover' : '↻'}
                </button>
              )}
            </span>
          ) : (
            <img
              key={attempt}
              src={`/api/v1/collections/${item.collection_id}/assets/${artwork.id}/thumbnail?revision=${artwork.revision}&retry=${attempt}`}
              loading="lazy"
              alt={artwork.alt_text || `${item.title} cover`}
              onError={() => setFailed(true)}
            />
          )
        ) : (
          <span role="img" aria-label="No cover" className="art-placeholder">
            <b aria-hidden="true">◇</b>
            <small>No cover</small>
          </span>
        )}
      </div>
      {('metadata_tentative' in item
        ? item.metadata_tentative
        : item.effective_metadata.resolution === 'tentative') && (
        <small className="metadata-state">Suggested name</small>
      )}
    </div>
  );
}

export function ImportProgress() {
  return (
    <span className="album-import-status">
      <svg aria-hidden="true" viewBox="0 0 24 24">
        <circle cx="12" cy="12" r="9" />
        <path d="M12 7v5l3 2" />
      </svg>
      <strong>Import in progress</strong>
    </span>
  );
}

// The actions an entry offers in its "⋯" menu on the entry page. Empty for a viewer, so callers show no menu then.
export type EntryMenuHandlers = {
  onAddToList: () => void;
  onExtraFormats: () => void;
  onActivity: () => void;
  onManageAccess: () => void;
  onRestore: () => void;
  onRemove: () => void;
  onOpenEntry: (item: string) => void;
};
// What the shell does for the entry's menu, given the loaded entry. The
// entry page adds the rest itself: Extra formats opens its own Files tab.
export type EntryActions = Omit<EntryMenuHandlers, 'onExtraFormats' | 'onOpenEntry'>;
export function entryMenuItems(
  item: Item,
  curation: boolean,
  handlers: EntryMenuHandlers,
): React.ReactNode[] {
  const type = collectionType(item.domain.module);
  const noun = type.nouns.entry.one;
  const canEdit = curation && item.content_permissions.can_edit;
  const items: React.ReactNode[] = [];
  if (
    curation &&
    item.effective_permissions.can_curate &&
    !item.deleted &&
    type.lists.whole === 'items'
  )
    items.push(
      <button key="list" onClick={handlers.onAddToList}>
        Add to list
      </button>,
    );
  if (canEdit && !item.deleted && item.supports_listening)
    items.push(
      <button key="formats" onClick={handlers.onExtraFormats}>
        Extra formats
      </button>,
    );
  if (canEdit)
    items.push(
      <button key="activity" onClick={handlers.onActivity}>
        Activity for this {noun}
      </button>,
    );
  if (curation && item.effective_permissions.can_manage_access)
    items.push(
      <button key="access" onClick={handlers.onManageAccess}>
        People with access
      </button>,
    );
  if (canEdit) {
    if (item.deleted && item.merged_into)
      items.push(
        <button key="merged" onClick={() => handlers.onOpenEntry(item.merged_into!)}>
          Open the {noun} it was merged into
        </button>,
      );
    else if (item.deleted)
      items.push(
        <button key="restore" onClick={handlers.onRestore}>
          Restore
        </button>,
        <button key="delete" onClick={handlers.onRemove}>
          Delete permanently…
        </button>,
      );
    else
      items.push(
        <button key="remove" onClick={handlers.onRemove}>
          Remove or delete…
        </button>,
      );
  }
  return items;
}

// What the module says about the entry, plus accepted purchases.
export function EntryFacts({ item, heading }: { item: Item; heading: string }) {
  const presentation = item.presentation;
  return (
    <>
      {presentation && (
        <section aria-label="Additional details">
          <h3>{heading}</h3>
          {presentation.available &&
            presentation.fields.map((field) => (
              <p key={field.label}>
                <strong>{field.label}:</strong> {field.value}
              </p>
            ))}
          {presentation.badges.map((badge) => (
            <span className={`identity ${badge.tone}`} key={badge.label}>
              {badge.label}
            </span>
          ))}
          {presentation.limitations.map((value) => (
            <p className="muted" key={value}>
              {value}
            </p>
          ))}
          {!presentation.available && (
            <details>
              <summary>Technical details</summary>
              {presentation.fields.map((field) => (
                <p key={field.label}>
                  {field.label}: {field.value}
                </p>
              ))}
            </details>
          )}
          {!presentation.available &&
            presentation.values.map((value) => (
              <details key={value.label}>
                <summary>Technical details: {value.label}</summary>
                <pre>{JSON.stringify(value.value, null, 2)}</pre>
              </details>
            ))}
        </section>
      )}
      {item.purchase_orders?.length ? (
        <section aria-label="Accepted purchases">
          <h3>Purchases &amp; preorders</h3>
          {item.purchase_orders.map((order) => (
            <p key={order.id}>
              <strong>{order.title}</strong>: {purchaseStatusLabel(order.status)} · {order.retailer}{' '}
              · {order.platform} {order.edition}
              {order.intentional_duplicate ? ' · Intentional duplicate' : ''}
            </p>
          ))}
        </section>
      ) : null}
    </>
  );
}
