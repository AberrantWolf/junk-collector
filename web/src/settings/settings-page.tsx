import { SearchInput } from '../shared/search-input';
import React, {
  useEffect,
  useRef,
  useState,
  api,
  isApiRequestError,
  requestErrorMessage,
  knownCollectionTypes,
} from '../shared/runtime';
import type { components } from '../generated/api';
import { allowed, type Group, type Section, type SectionContext } from './settings-sections';
import { youSections } from './settings-you';
import { collectionSections } from './settings-collection';
import { serverSections } from './settings-server';
import { collectionsSection, useCollectionsSectionShown } from './settings-collections';

// The Settings page: the list of sections and the chosen one beside it (on
// a phone, one or the other). The sections themselves, and the role each
// needs, are in one file per group: settings-you.tsx, settings-collection.tsx
// and settings-server.tsx. Owned by the navigation shell.

type Collection = components['schemas']['PresentedCollection'];

export type Props = SectionContext & {
  curation: boolean;
  // False while the selected collection or the server's features are still loading.
  ready: boolean;
  // The sidebar's collection could not be read (removed, or access lost).
  collectionUnavailable: boolean;
  // Whether the person curates or owns any collection (else no collection
  // section is ever offered).
  curateAnywhere: boolean;
  // Whether the person owns any collection: an Owner who is not a server
  // administrator still gets Server → Collections, to rename or delete theirs.
  manageAnywhere: boolean;
  // True when the person can see no collection at all.
  noCollections: boolean;
  section: string;
  onSection: (section: string) => void;
  onChooseCollection: (collection: string) => void;
};

export default function SettingsPage(props: Props) {
  const { collection, curation, canAdminister, section, onSection } = props;
  const collectionsAccess = useCollectionsSectionShown({
    canAdminister,
    curation,
    manageAnywhere: props.manageAnywhere,
    section,
  });
  const ready = props.ready && !collectionsAccess.checking;
  const access = { curation, canAdminister, collection };
  const groups: Group[] = [{ id: 'you', label: 'You', sections: youSections }];
  const ownSections = collectionSections(collection).filter(
    (value) => !(canAdminister && value.id === 'activity'),
  );
  if (collection)
    groups.push({
      id: 'collection',
      label: 'This collection',
      sections: ownSections.filter((value) => allowed(value, access)),
    });
  const server = canAdminister
    ? serverSections
    : collectionsAccess.shown
      ? [collectionsSection]
      : [];
  if (server.length) groups.push({ id: 'server', label: 'Server', sections: server });
  const shown = groups.filter((group) => group.sections.length);
  const all = shown.flatMap((group) => group.sections);
  const chosen = all.find((value) => value.id === section);
  // An address naming a collection section with no collection chosen (an old
  // link, say) asks which collection is meant instead of dropping it.
  const needsCollection =
    !collection && ready && !chosen && curation && props.curateAnywhere
      ? sectionWithoutCollection(section)
      : undefined;
  // With no section chosen, a wide screen shows the first one beside the
  // list; a phone shows only the list until one is chosen.
  const current = chosen || all[0];
  const waiting = !ready && !!section && !chosen;
  const heading = useRef<HTMLHeadingElement>(null);
  const picked = useRef(false);
  // An address naming a section this person cannot see is corrected.
  useEffect(() => {
    if (ready && section && !chosen && !needsCollection) onSection('');
  }, [ready, section, !chosen, !needsCollection]);
  useEffect(() => {
    if (picked.current) heading.current?.focus({ preventScroll: false });
    picked.current = false;
  }, [current.id]);
  const shownSection: Section | undefined = waiting || needsCollection ? undefined : current;
  const title = waiting ? 'Settings' : needsCollection ? needsCollection.label : current.label;
  return (
    <div
      className={`settings-page ${chosen || waiting || needsCollection ? 'settings-chosen' : ''}`}
    >
      <nav className="settings-sections" aria-label="Settings sections">
        {shown.map((group) => (
          <section key={group.id} aria-labelledby={`settings-group-${group.id}`}>
            <h2 id={`settings-group-${group.id}`}>{group.label}</h2>
            {group.id === 'collection' && collection && <p className="muted">{collection.name}</p>}
            <ul>
              {group.sections.map((value) => (
                <li key={value.id}>
                  <button
                    type="button"
                    aria-current={value.id === current.id && !needsCollection ? 'page' : undefined}
                    onClick={() => {
                      picked.current = true;
                      onSection(value.id);
                    }}
                  >
                    {value.label}
                  </button>
                </li>
              ))}
            </ul>
          </section>
        ))}
        {!needsCollection && <CollectionNote {...props} />}
      </nav>
      <section className="settings-content" aria-labelledby="settings-section-title">
        <button type="button" className="settings-back" onClick={() => onSection('')}>
          ‹ Settings
        </button>
        <h2 id="settings-section-title" ref={heading} tabIndex={-1}>
          {title}
        </h2>
        {waiting ? (
          <p role="status">Loading…</p>
        ) : needsCollection ? (
          <ChooseCollection
            section={section}
            curation={curation}
            canAdminister={canAdminister}
            onChoose={props.onChooseCollection}
            onSessionExpired={props.onSessionExpired}
          />
        ) : (
          shownSection && <shownSection.Component {...props} />
        )}
      </section>
    </div>
  );
}

// A collection section named without a collection: its label, and the type
// it belongs to when a collection type adds it.
function sectionWithoutCollection(
  section: string,
): { label: string; typeKey?: string } | undefined {
  const builtIn = collectionSections().find((value) => value.id === section);
  if (builtIn) return { label: builtIn.label };
  const [key, id] = section.split('/');
  const type = knownCollectionTypes().find((value) => value.key === key);
  const own = type?.components.settings?.find((value) => value.id === id);
  return own && { label: own.label, typeKey: key };
}

// Under the section list: why there is no "This collection" group.
function CollectionNote({
  collection,
  curation,
  curateAnywhere,
  canAdminister,
  collectionUnavailable,
  noCollections,
  onSection,
}: Props) {
  if (collection || !curation || (!curateAnywhere && !canAdminister)) return null;
  if (collectionUnavailable)
    return (
      <p className="notice" role="note">
        The collection chosen in the sidebar is unavailable or you no longer have access. Choose
        another collection to see its settings.
      </p>
    );
  if (noCollections)
    return (
      <p className="muted">
        There are no collections yet.
        {canAdminister && (
          <>
            {' '}
            <button type="button" onClick={() => onSection('collections')}>
              Create collection
            </button>
          </>
        )}
      </p>
    );
  return <p className="muted">Choose a collection in the sidebar to see its settings.</p>;
}

// "Which collection?" for a section named without one: every collection
// where this person may use that section, by name, found by search and
// read page by page so none is out of reach.
function ChooseCollection({
  section,
  curation,
  canAdminister,
  onChoose,
  onSessionExpired,
}: {
  section: string;
  curation: boolean;
  canAdminister: boolean;
  onChoose: (id: string) => void;
  onSessionExpired: () => void;
}) {
  const [search, setSearch] = useState('');
  const [page, setPage] = useState<{ items: Collection[]; cursor: string | null }>();
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const [more, setMore] = useState(0);
  useEffect(() => {
    const controller = new AbortController();
    const cursor = more && page?.cursor;
    const query = new URLSearchParams({ limit: '50', search });
    if (cursor) query.set('cursor', cursor);
    setLoading(true);
    setError('');
    const timer = setTimeout(
      () => {
        api<{ items: Collection[]; next_cursor: string | null }>(`/collection-search?${query}`, {
          signal: controller.signal,
        })
          .then((next) => {
            if (!controller.signal.aborted)
              setPage((current) => ({
                items: cursor && current ? [...current.items, ...next.items] : next.items,
                cursor: next.next_cursor,
              }));
          })
          .catch((e) => {
            if (controller.signal.aborted) return;
            if (isApiRequestError(e) && e.code === 'unauthenticated') onSessionExpired();
            else setError(requestErrorMessage(e));
          })
          .finally(() => {
            if (!controller.signal.aborted) setLoading(false);
          });
      },
      search ? 200 : 0,
    );
    return () => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [search, more]);
  const usable = (page?.items ?? [])
    .filter((value) => {
      const own = collectionSections(value).find((candidate) => candidate.id === section);
      return !!own && allowed(own, { curation, canAdminister, collection: value });
    })
    .sort((a, b) => a.name.localeCompare(b.name));
  return (
    <>
      <label>
        Which collection?
        <SearchInput
          value={search}
          maxLength={256}
          placeholder="Find a collection"
          onChange={(event) => {
            setSearch(event.target.value);
            setMore(0);
            setPage(undefined);
          }}
          onClear={() => {
            setSearch('');
            setMore(0);
            setPage(undefined);
          }}
        />
      </label>
      {usable.length > 0 && (
        <ul className="settings-choose-collection">
          {usable.map((value) => (
            <li key={value.id}>
              <button type="button" onClick={() => onChoose(value.id)}>
                {value.name}
              </button>
            </li>
          ))}
        </ul>
      )}
      {page && !usable.length && (
        <p>
          {page.cursor
            ? 'None of the collections listed so far allow this. More collections looks further.'
            : search
              ? 'No matching collection where you can use this.'
              : 'There is no collection where you can use this.'}
        </p>
      )}
      {page?.cursor && (
        <button type="button" disabled={loading} onClick={() => setMore((value) => value + 1)}>
          More collections
        </button>
      )}
      {loading && <p role="status">Loading collections…</p>}
      {error && (
        <p role="alert" className="notice error">
          {error}
        </p>
      )}
    </>
  );
}
