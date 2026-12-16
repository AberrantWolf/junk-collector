import React, {
  collectionTypeOf,
  typeLabel,
  type CollectionSettingsProps,
} from '../shared/runtime';
import type { components } from '../generated/api';
import { LazyManagement } from '@collector/runtime';
import { ActivityLink, type Section, type SectionContext } from './settings-sections';

// Settings → This collection: the collection chosen in the sidebar, plus
// the sections its type adds (type-settings-parts.tsx). The forms load from
// collection-access.js, which only curators are served. Owned by chunk S2.

type Collection = components['schemas']['PresentedCollection'];

// The settings page passes its own `onSection` to every section.
function General({
  collection,
  canAdminister,
  onChanged,
  onSessionExpired,
  onSection,
}: SectionContext & { onSection?: (section: string) => void }) {
  const owner = collection!.effective_permissions.can_manage_access;
  return (
    <div className="settings-general">
      {owner ? (
        <LazyManagement
          key={collection!.id}
          name="collection-access"
          part="RenameCollection"
          props={{ collection, onChanged, onSessionExpired }}
        />
      ) : (
        <dl className="settings-facts">
          <dt>Name</dt>
          <dd>{collection!.name}</dd>
        </dl>
      )}
      <dl className="settings-facts">
        <dt>Type</dt>
        <dd>{typeLabel(collection!)}</dd>
      </dl>
      {(owner || canAdminister) && onSection && (
        <p>
          To delete this collection, go to{' '}
          <button type="button" className="link-button" onClick={() => onSection('collections')}>
            Collections
          </button>
          .
        </p>
      )}
    </div>
  );
}
function People({ collection, onChanged, onSessionExpired }: SectionContext) {
  return (
    <LazyManagement
      key={collection!.id}
      name="collection-access"
      props={{ collection, onChanged, onSessionExpired }}
    />
  );
}
// The mail connection. The receipts it finds wait on Add → Email receipts.
function EmailReceipts({ userId, collection, canAdminister, onSessionExpired }: SectionContext) {
  return (
    <>
      <LazyManagement
        key={collection!.id}
        name="collection-access"
        part="MailConnection"
        props={{ userId, collection: collection!.id, canAdminister, onSessionExpired }}
      />
      <p className="muted">The receipts it finds wait on Add, under Email receipts.</p>
    </>
  );
}
function Maintenance({ collection, onSessionExpired }: SectionContext) {
  return (
    <LazyManagement
      key={collection!.id}
      name="collection-access"
      part="CollectionMaintenance"
      props={{ collection, onSessionExpired }}
    />
  );
}
function Storage({ collection, onPage, onSessionExpired }: SectionContext) {
  return (
    <LazyManagement
      key={collection!.id}
      name="collection-access"
      part="CollectionStorage"
      props={{ collection, onPage, onSessionExpired }}
    />
  );
}
// A section a collection type adds, given the collection. Cached per component
// so parent re-renders (such as background status polls) keep the same React
// component identity and never unmount an active section.
const wrappedTypeSections = new WeakMap<
  React.ComponentType<CollectionSettingsProps>,
  React.ComponentType<SectionContext>
>();
function typeSection(Component: React.ComponentType<CollectionSettingsProps>) {
  let Wrapped = wrappedTypeSections.get(Component);
  if (!Wrapped) {
    Wrapped = ({ collection, onChanged, onSessionExpired }: SectionContext) => (
      <Component
        key={collection!.id}
        collection={collection!}
        onChanged={onChanged}
        onSessionExpired={onSessionExpired}
      />
    );
    wrappedTypeSections.set(Component, Wrapped);
  }
  return Wrapped;
}

// The sections of one collection, before checking the person's role. With
// no collection chosen, the built-in ones are still listed so an address
// naming one can ask which collection is meant.
export function collectionSections(collection?: Collection): Section[] {
  const type = collection ? collectionTypeOf(collection) : undefined;
  return [
    { id: 'general', label: 'General', requires: 'curate', Component: General },
    { id: 'people', label: 'People', requires: 'manage', Component: People },
    ...(type?.components.settings || []).map((value) => ({
      id: `${type!.key}/${value.id}`,
      label: value.label,
      requires: value.requires,
      Component: typeSection(value.Component),
    })),
    { id: 'email', label: 'Email receipts', requires: 'curate', Component: EmailReceipts },
    { id: 'maintenance', label: 'Maintenance', requires: 'curate', Component: Maintenance },
    { id: 'storage', label: 'Storage', requires: 'curate', Component: Storage },
    { id: 'activity', label: 'Activity', requires: 'curate', Component: ActivityLink },
  ];
}
