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

type CreditItem = components['schemas']['MusicTrackCredit'];

function groupCredits(credits: CreditItem[] | undefined) {
  const groups = new Map<string, CreditItem[]>();
  for (const credit of credits ?? []) {
    const label = credit.role_label;
    const list = groups.get(label) ?? [];
    if (
      !list.some((existing) => existing.name === credit.name && existing.detail === credit.detail)
    ) {
      list.push(credit);
    }
    groups.set(label, list);
  }
  return [...groups.entries()];
}

function externalLinkLabel(kind: string): string {
  if (kind === 'discogs') return 'View on Discogs';
  if (kind === 'bandcamp') return 'View on Bandcamp';
  if (kind === 'allmusic') return 'View on AllMusic';
  if (kind === 'wikidata') return 'View on Wikidata';
  if (kind === 'official homepage') return 'Official homepage';
  return kind;
}

// What the module says about the entry, plus music release details and accepted purchases.
export function EntryFacts({
  item,
  heading,
  onOpenCredit,
}: {
  item: Item;
  heading: string;
  onOpenCredit?: (role: string, personKey: string) => void;
}) {
  const presentation = item.presentation;
  const music = item.music_details;
  const releaseYear = music?.release_date?.trim().match(/^(\d{4})/)?.[1];
  const origYear = music?.original_release_date?.trim().match(/^(\d{4})/)?.[1];
  const showOriginal = !!music?.original_release_date && origYear !== releaseYear;
  const labels = (music?.labels ?? [])
    .map((label) => [label.name, label.catalog_number].filter(Boolean).join(' · '))
    .filter(Boolean);
  const albumCredits = groupCredits(music?.credits);
  const showStatus = !!music?.status && music.status.toLowerCase() !== 'official';
  const hiddenPresentationLabels = new Set<string>();
  if (music?.release_date) hiddenPresentationLabels.add('Release year');
  if (labels.length > 0) hiddenPresentationLabels.add('Label');
  const presentationFields = (presentation?.available ? presentation.fields : []).filter(
    (field) => !hiddenPresentationLabels.has(field.label),
  );
  const showSection = !!presentation || !!music;
  return (
    <>
      {showSection && (
        <section aria-label="Additional details">
          <h3>{heading}</h3>
          {music?.release_date && (
            <p>
              <strong>Release date:</strong> {music.release_date}
            </p>
          )}
          {showOriginal && (
            <p>
              <strong>Original release:</strong> {music!.original_release_date}
            </p>
          )}
          {labels.length > 0 && (
            <p>
              <strong>{labels.length === 1 ? 'Label' : 'Labels'}:</strong>{' '}
              {(music?.labels ?? [])
                .filter((label) => label.name || label.catalog_number)
                .map((label, index) => (
                  <React.Fragment key={`${label.name}:${label.catalog_number ?? ''}`}>
                    {index > 0 && '; '}
                    {label.name && onOpenCredit && label.person_key ? (
                      <button
                        type="button"
                        className="link-button"
                        onClick={() => onOpenCredit('label', label.person_key!)}
                      >
                        {label.name}
                      </button>
                    ) : (
                      label.name
                    )}
                    {label.catalog_number ? ` · ${label.catalog_number}` : ''}
                  </React.Fragment>
                ))}
            </p>
          )}
          {music?.country && (
            <p>
              <strong>Country:</strong> {music.country}
            </p>
          )}
          {music?.barcode && (
            <p>
              <strong>Barcode:</strong> {music.barcode}
            </p>
          )}
          {showStatus && (
            <p>
              <strong>Release status:</strong> {music!.status}
            </p>
          )}
          {albumCredits.map(([roleLabel, credits]) => (
            <p key={roleLabel}>
              <strong>{roleLabel}:</strong>{' '}
              {credits.map((credit, index) => (
                <React.Fragment key={`${credit.name}:${credit.detail ?? ''}`}>
                  {index > 0 && ', '}
                  {onOpenCredit && credit.person_key ? (
                    <button
                      type="button"
                      className="link-button"
                      onClick={() => onOpenCredit(credit.role, credit.person_key!)}
                    >
                      {credit.name}
                    </button>
                  ) : (
                    credit.name
                  )}
                  {credit.detail ? ` (${credit.detail})` : ''}
                </React.Fragment>
              ))}
            </p>
          ))}
          {presentationFields.map((field) => (
            <p key={field.label}>
              <strong>{field.label}:</strong> {field.value}
            </p>
          ))}
          {(music?.musicbrainz_release_id || (music?.external_urls?.length ?? 0) > 0) && (
            <p className="entry-external-links">
              {music?.musicbrainz_release_id && (
                <a
                  href={`https://musicbrainz.org/release/${music.musicbrainz_release_id}`}
                  target="_blank"
                  rel="noopener noreferrer"
                >
                  View on MusicBrainz ↗
                </a>
              )}
              {(music?.external_urls ?? []).map((link, index) => (
                <React.Fragment key={link.url}>
                  {(music?.musicbrainz_release_id || index > 0) && ' · '}
                  <a href={link.url} target="_blank" rel="noopener noreferrer">
                    {externalLinkLabel(link.kind)} ↗
                  </a>
                </React.Fragment>
              ))}
            </p>
          )}
          {music?.discogs_fetched && (
            <p className="muted">Credits include supplemental data from Discogs.</p>
          )}
          {presentation?.badges.map((badge) => (
            <span className={`identity ${badge.tone}`} key={badge.label}>
              {badge.label}
            </span>
          ))}
          {presentation?.limitations.map((value) => (
            <p className="muted" key={value}>
              {value}
            </p>
          ))}
          {presentation && !presentation.available && (
            <details>
              <summary>Technical details</summary>
              {presentation.fields.map((field) => (
                <p key={field.label}>
                  {field.label}: {field.value}
                </p>
              ))}
            </details>
          )}
          {presentation &&
            !presentation.available &&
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
