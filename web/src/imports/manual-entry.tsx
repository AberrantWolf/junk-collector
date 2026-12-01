import React, {
  useEffect,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
} from '@collector/runtime';
import type { components } from '../generated/api';
import DetailsForm from '../entry/details-form';

type Collection = components['schemas']['PresentedCollection'];
type CollectionType = components['schemas']['ModuleDescriptor'];
type Item = components['schemas']['PresentedItem'];

// The Add page's "No files, just record it" choice. It ships inside
// library-imports.js (the Add page's lazily loaded bundle, owned by the Add
// chunk). Saving opens the new entry's page.
export default function ManualEntry({
  collection,
  onSessionExpired,
}: {
  collection: Collection;
  onSessionExpired: () => void;
}) {
  const [types, setTypes] = useState<CollectionType[]>();
  const [error, setError] = useState('');
  useEffect(() => {
    const controller = new AbortController();
    api<CollectionType[]>('/collection-types', { signal: controller.signal })
      .then((value) => {
        if (!controller.signal.aborted) setTypes(value);
      })
      .catch((e) => {
        if (controller.signal.aborted) return;
        if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
        else setError(requestErrorMessage(e));
      });
    return () => controller.abort();
  }, []);
  if (error)
    return (
      <p role="alert" className="notice error">
        {error}
      </p>
    );
  if (!types) return <p role="status">Loading…</p>;
  // With no collection types the server cannot store a new entry; say so
  // instead of showing a form that cannot be saved.
  if (!types.length)
    return (
      <p className="notice" role="note">
        This server offers no collection types, so an entry cannot be recorded here. The server
        operator needs to check the server's module setup.
      </p>
    );
  if (!collection.content_permissions.can_edit)
    return (
      <p className="notice" role="note">
        {collection.content_permissions.message || 'You cannot add entries to this collection.'}
      </p>
    );
  // The form marks itself saved before calling onSaved, so leaving Add does not ask.
  return (
    <section className="embedded-panel" aria-label="Record an entry without files">
      <DetailsForm
        collection={collection}
        collectionTypes={types}
        onSessionExpired={onSessionExpired}
        onSaved={(item: Item) =>
          window.dispatchEvent(
            new CustomEvent('collector-open-entry', {
              detail: { item: item.id, collection: item.collection_id },
            }),
          )
        }
      />
    </section>
  );
}
