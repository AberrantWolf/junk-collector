import React, {
  useRef,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
} from '@collector/runtime';
import type { components } from '../generated/api';

// The name and details form for one entry, shared by the entry page's
// Identity tab (curation.js) and the Add page's "No files, just record it"
// (library-imports.js). It imports only the shared runtime.

type CollectionType = components['schemas']['ModuleDescriptor'];
type Collection = components['schemas']['PresentedCollection'];
type DomainField = components['schemas']['DomainFieldDescriptor'];
type Item = components['schemas']['PresentedItem'];
type SaveItemEditCommand = components['schemas']['SaveItemEditCommand'];
export type Feedback = { kind: 'success' | 'error'; text: string };

function scalarValues(item?: Item): Record<string, string> {
  const payload = item?.domain.payload;
  if (!payload || typeof payload !== 'object' || Array.isArray(payload)) return {};
  return Object.fromEntries(
    Object.entries(payload)
      .filter(([, value]) => typeof value === 'string' || typeof value === 'number')
      .map(([key, value]) => [key, String(value)]),
  );
}
function inventoryTitle(item?: Item): string {
  return item?.inventory_title ?? item?.title ?? '';
}
function inventorySubtitle(item?: Item): string {
  return item?.inventory_subtitle ?? item?.subtitle ?? '';
}
export function failure(
  error: unknown,
  onSessionExpired: () => void,
  set: (feedback: Feedback) => void,
) {
  if (isApiRequestError(error) && error.code === 'unauthenticated') {
    onSessionExpired();
    return;
  }
  set({
    kind: 'error',
    text: requestErrorMessage(error, 'You need Curator access to make this change.'),
  });
}
export function FeedbackNotice({ feedback }: { feedback?: Feedback }) {
  return feedback ? (
    <p
      role={feedback.kind === 'error' ? 'alert' : 'status'}
      className={`notice ${feedback.kind === 'error' ? 'error' : ''}`}
    >
      {feedback.text}
    </p>
  ) : null;
}

// Name, edition, the type's own fields and the wishlist mark. With no item it
// records a new entry in `collection`; with an item it edits that entry.
//
// On the Identity tab (`nameShown`) the name is set in the Name section above,
// so the title and second line typed when the entry was added are kept as
// they are and not offered again. A type field that repeats the second line
// (music's Artist) is left out there while it is empty, so an album that
// shows an artist is not offered an empty Artist box; once it holds a value
// it stays visible. Structured fields, such as music's track list, are
// edited on their own tab and left out there too.
export default function DetailsForm({
  item,
  collection,
  collectionTypes,
  nameShown = false,
  onSaved,
  onSessionExpired,
}: {
  item?: Item;
  collection?: Collection;
  collectionTypes: CollectionType[];
  nameShown?: boolean;
  onSaved: (item: Item) => void;
  onSessionExpired: () => void;
}) {
  const [title, setTitle] = useState(inventoryTitle(item));
  const [subtitle, setSubtitle] = useState(inventorySubtitle(item));
  const [fieldValues, setFieldValues] = useState<Record<string, string>>(() => scalarValues(item));
  const [domainPatch, setDomainPatch] = useState<Record<string, unknown>>({});
  const [wishlist, setWishlist] = useState(item?.wishlist || false);
  const [feedback, setFeedback] = useState<Feedback>();
  const [busy, setBusy] = useState(false);
  const form = useRef<HTMLFormElement>(null);
  const collectionId = item?.collection_id || collection?.id || '';
  const module =
    item?.domain.module ||
    (collection?.binding.state === 'assigned' ? collection.binding.module : '');
  const descriptor = collectionTypes.find((value) => value.id === module);
  const canEdit = item
    ? item.content_permissions.can_edit
    : !!collection?.content_permissions.can_edit;
  // Structured fields (music's track list) are edited on their own tab.
  // On Identity (nameShown), game System is edited in MetadataReview's System section.
  const repeatsName = (field: DomainField) =>
    (nameShown && field.kind.type === 'structured') ||
    (nameShown && module === 'org.junk.games' && field.key === 'platform') ||
    (nameShown &&
      !scalarValues(item)[field.key] &&
      !!descriptor &&
      descriptor.metadata_terms.subtitle
        .toLocaleLowerCase()
        .split(/[^a-z]+/)
        .includes(field.label.toLocaleLowerCase()));
  const unsaved =
    title !== inventoryTitle(item) ||
    subtitle !== inventorySubtitle(item) ||
    wishlist !== (item?.wishlist || false) ||
    Object.keys(domainPatch).some((key) => fieldValues[key] !== (scalarValues(item)[key] || ''));
  async function save() {
    setBusy(true);
    setFeedback(undefined);
    try {
      if (!canEdit) throw new Error('This entry cannot be edited.');
      for (const field of descriptor?.fields || []) {
        if (
          field.kind.type === 'integer' &&
          domainPatch[field.key] !== undefined &&
          domainPatch[field.key] !== null &&
          !Number.isSafeInteger(domainPatch[field.key])
        )
          throw new Error(`${field.label} must be a safely representable whole number.`);
      }
      if (!descriptor)
        throw new Error('This collection type is not supported here. Saved content is read-only.');
      const edit: SaveItemEditCommand = {
        collection_id: collectionId,
        title,
        subtitle,
        domain_edit: { module: descriptor.id, fields: domainPatch as never },
        identity: item?.identity || 'unidentified',
        translations: item?.translations || [],
        identifiers: item?.identifiers || [],
        wishlist,
      };
      const saved = await api<Item>(`/items/${item?.id || crypto.randomUUID()}`, {
        method: 'PUT',
        body: JSON.stringify({ edit, expected_revision: item?.revision || 0 }),
      });
      // The draft is now stored. Say so on the form before anything navigates,
      // so leaving the page does not ask about it.
      if (form.current) form.current.dataset.unsaved = 'false';
      if (!item) {
        setTitle('');
        setSubtitle('');
        setFieldValues({});
        setDomainPatch({});
        setWishlist(false);
      }
      onSaved(saved);
    } catch (error) {
      failure(error, onSessionExpired, setFeedback);
    } finally {
      setBusy(false);
    }
  }
  function changeField(field: DomainField, value: string) {
    setFieldValues((current) => ({ ...current, [field.key]: value }));
    setDomainPatch((current) => ({
      ...current,
      [field.key]: value === '' ? null : field.kind.type === 'integer' ? Number(value) : value,
    }));
  }
  return (
    <form
      ref={form}
      data-unsaved={unsaved}
      aria-busy={busy}
      onSubmit={(event) => {
        event.preventDefault();
        void save();
      }}
    >
      <FeedbackNotice feedback={feedback} />
      {!nameShown && (
        <>
          <label>
            Title
            <input
              required
              disabled={busy || !descriptor || !canEdit}
              value={title}
              onChange={(event) => setTitle(event.target.value)}
            />
          </label>
          <label>
            Edition / variant details
            <input
              disabled={busy || !descriptor || !canEdit}
              value={subtitle}
              onChange={(event) => setSubtitle(event.target.value)}
            />
          </label>
        </>
      )}
      {descriptor?.fields
        .filter((field) => !repeatsName(field))
        .map((field) => (
          <DomainFieldInput
            key={field.key}
            field={field}
            value={fieldValues[field.key] || ''}
            busy={busy || !canEdit}
            onChange={(value) => changeField(field, value)}
          />
        ))}
      <div className="checks">
        <label>
          <input
            type="checkbox"
            disabled={busy || !descriptor || !canEdit}
            checked={wishlist}
            onChange={(event) => setWishlist(event.target.checked)}
          />{' '}
          Wishlist
        </label>
      </div>
      <button className="primary" disabled={busy || !collectionId || !descriptor || !canEdit}>
        {item ? 'Save details' : 'Add entry'}
      </button>
    </form>
  );
}

function DomainFieldInput({
  field,
  value,
  busy,
  onChange,
}: {
  field: DomainField;
  value: string;
  busy: boolean;
  onChange: (value: string) => void;
}) {
  if (field.kind.type === 'choice')
    return (
      <label>
        {field.label}
        <select
          aria-label={field.label}
          disabled={busy}
          required={field.required}
          value={value}
          onChange={(event) => onChange(event.target.value)}
        >
          <option value="">Automatic / unspecified</option>
          {value && !field.kind.values.includes(value) && (
            <option value={value}>{value} (historical)</option>
          )}
          {field.kind.values.map((choice) => (
            <option key={choice} value={choice}>
              {choice}
            </option>
          ))}
        </select>
      </label>
    );
  if (field.kind.type === 'structured')
    return (
      <div className="read-only-field">
        <strong>{field.label}</strong>
        <span>Not editable here.</span>
      </div>
    );
  if (!field.editable)
    return (
      <div className="read-only-field">
        <strong>{field.label}</strong>
        <span>Not editable here.</span>
      </div>
    );
  return (
    <label>
      {field.label}
      <input
        disabled={busy}
        required={field.required}
        type={field.kind.type === 'integer' ? 'number' : 'text'}
        min={field.kind.type === 'integer' ? field.kind.minimum : undefined}
        max={field.kind.type === 'integer' ? field.kind.maximum : undefined}
        maxLength={field.kind.type === 'text' ? field.kind.maximum_bytes : undefined}
        value={value}
        onChange={(event) => onChange(event.target.value)}
      />
    </label>
  );
}
