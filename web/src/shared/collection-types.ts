import type React from 'react';
import type { components, operations } from '../generated/api';

// The collection type registry. Each type (music, games, later video) fills
// the same slots in the shell: its words, Library sorts and filters, entry
// page parts, part kinds for physical copies, what Add asks, which
// Review reasons apply and which collection settings it adds. Shell files
// (SHELL_FILES in scripts/check_architecture.py) ask the registry and never
// test a type id; a type the registry does not know gets `fallback`.
//
// There is exactly one registry. This file is bundled into app.js and
// re-exported by runtime.ts; lazily loaded files must import it from
// '@collector/runtime' (build.mjs fails the build if one imports this file
// directly, since that would give it a second, empty copy). Page components
// are attached by the type-*-parts.tsx files, which only app.js loads.
// See docs/architecture.md, "Collection type registry".

type S = components['schemas'];
type Item = S['PresentedItem'];
type LibraryRow = S['LibraryEntry'];
type Collection = S['PresentedCollection'];
type BrowseQuery = NonNullable<operations['browse']['parameters']['query']>;
export type LibrarySort = NonNullable<BrowseQuery['sort']>;
export type LibraryFilter = NonNullable<BrowseQuery['filter']>;
export type Choice<Id extends string = string> = { id: Id; label: string; description?: string };
// A word in its two forms, such as album / albums.
export type Noun = { one: string; many: string };

export type EntryPartProps = {
  item: Item;
  canEdit: boolean;
  onAddToList?: (source?: string, track?: number) => void;
  onOpenCredit?: (role: string, personKey: string) => void;
  onOpenFiles: () => void;
  onOpenActivity: () => void;
  // For a Review way out the server sends (such as a refused Play's): what
  // opens the place on this page where it is made, the same as the problem
  // strip's button. Undefined when this page has no such place, or when the
  // way out is one the strip itself performs (accept, retry and so on).
  openWayOut: (action: S['ReviewAction']) => (() => void) | undefined;
  onChanged: (item: Item) => void;
  onSessionExpired: () => void;
  // Mounts one editing part of curation.js (see curation.tsx `Section`).
  editor: (section: 'extra-formats') => React.ReactNode;
};
export type CollectionSettingsProps = {
  collection: Collection;
  onChanged: () => void;
  onSessionExpired: () => void;
};
// The role a section needs, matching what its server routes require:
// curate (curator or owner), manage (owner) or administer (server admin).
export type SettingsRequirement = 'curate' | 'manage' | 'administer';
// `fixes`: Review ways out this section is the place to fix (the entry
// page's problem strip opens it for them).
export type CollectionSettingsSection = {
  id: string;
  label: string;
  requires?: SettingsRequirement;
  fixes?: S['ReviewAction'][];
  Component: React.ComponentType<CollectionSettingsProps>;
};

export type CollectionTypeParts = {
  // Path-safe name. Type settings live under /settings/<key>/<section>, so a
  // type can never shadow a built-in section.
  key: string;
  // `entry` is one album, game or film; `parts` are its levels, outermost
  // first (music: disc, track; games: cartridge or disc, soundtrack
  // track; video: disc, title, chapter). Lists name an added part by these.
  nouns: { entry: Noun; parts: Noun[] };
  // Second line of a Library row.
  rowFacts: (row: LibraryRow) => string[];
  // Library sorts and "Show" filters beyond the ones every type has. The
  // Show filter is about what you own and what plays; what needs fixing is
  // Review's.
  sorts: Choice<LibrarySort>[];
  filters: Choice<LibraryFilter>[];
  // What Library search matches besides the title, such as artist.
  searchFields: string[];
  // Heading over an entry's playable tracks ("Tracks", or "Soundtrack" for a game).
  trackList: string;
  // What a list holds when a whole entry is added, and when one of its parts is.
  lists: { whole: S['CollectionListKind']; parts: S['CollectionListKind'] };
  // Physical copy part kinds this type offers, in order.
  partKinds: Choice<S['ComponentKind']>[];
  // One sentence on how entries of this type are identified (Identity tab).
  identifiedBy: string;
  // A Review row's second line when the entry has no subtitle: what is
  // missing, in the type's words.
  noDetails: string;
  // What Add asks for this type (for the Add page).
  add: { asksFolderLayout: boolean };
  // Whether several entries of this type can be combined into one (an
  // album from its disc entries). Absent means they can't.
  albumGroups?: boolean;
  // Whether this type offers a Credits browse view (Producers, Composers, Labels, etc.).
  creditViews?: boolean;
  // Whether a purchase receipt can create a new entry of this type.
  purchasesCreateEntries: boolean;
  // Filled in by the type-*-parts.tsx files.
  components: {
    // Facts line under the entry title.
    facts?: (item: Item) => string[];
    // Actions in the entry header, such as Play. Absent means none.
    HeaderActions?: React.ComponentType<EntryPartProps>;
    // Overview tab body.
    Overview?: React.ComponentType<EntryPartProps>;
    // Shown on the Files tab after the imports (extra formats, for example).
    FilesExtras?: React.ComponentType<EntryPartProps>;
    // Lines under one import on the Files tab, such as which album disc it is.
    ImportNotes?: React.ComponentType<{ item: Item; capture: S['PresentedCapture'] }>;
    // Sections this type adds to Settings → This collection.
    settings?: CollectionSettingsSection[];
  };
};

const allParts: Choice<S['ComponentKind']>[] = [
  { id: 'cartridge', label: 'Cartridge' },
  { id: 'optical_disc', label: 'Disc' },
  { id: 'tape', label: 'Tape' },
  { id: 'memory_card', label: 'Memory card' },
  { id: 'case', label: 'Case' },
  { id: 'booklet', label: 'Manual or booklet' },
  { id: 'insert', label: 'Insert' },
  { id: 'other_data', label: 'Other data' },
  { id: 'other_physical', label: 'Other physical part' },
];
const parts = (...ids: S['ComponentKind'][]) =>
  ids.map((id) => allParts.find((part) => part.id === id)!);
const plainRowFacts = (row: LibraryRow) => [row.subtitle, row.context].filter(Boolean);

export const fallback: CollectionTypeParts = {
  key: 'other',
  nouns: { entry: { one: 'entry', many: 'entries' }, parts: [{ one: 'part', many: 'parts' }] },
  rowFacts: plainRowFacts,
  sorts: [],
  filters: [],
  searchFields: [],
  trackList: 'Tracks',
  lists: { whole: 'items', parts: 'items' },
  partKinds: allParts,
  identifiedBy: 'Named by hand or by an online match.',
  noDetails: 'No details beyond the title',
  add: { asksFolderLayout: false },
  purchasesCreateEntries: false,
  components: {},
};

const registry = new Map<string, CollectionTypeParts>([
  [
    'org.junk.music',
    {
      key: 'music',
      nouns: {
        entry: { one: 'album', many: 'albums' },
        parts: [
          { one: 'disc', many: 'discs' },
          { one: 'track', many: 'tracks' },
        ],
      },
      rowFacts: plainRowFacts,
      sorts: [{ id: 'artist', label: 'Artist' }],
      filters: [{ id: 'playable', label: 'Playable audio' }],
      searchFields: ['artist', 'producer', 'composer', 'label'],
      trackList: 'Tracks',
      lists: { whole: 'music_tracks', parts: 'music_tracks' },
      partKinds: parts('optical_disc', 'tape', 'case', 'booklet', 'insert', 'other_physical'),
      identifiedBy: 'Identified by an online lookup, the disc ID and the files’ tags.',
      noDetails: 'No artist or edition details',
      add: { asksFolderLayout: true },
      albumGroups: true,
      creditViews: true,
      purchasesCreateEntries: false,
      components: {},
    },
  ],
  [
    'org.junk.games',
    {
      key: 'games',
      nouns: {
        entry: { one: 'game', many: 'games' },
        parts: [
          { one: 'cartridge or disc', many: 'cartridges and discs' },
          { one: 'track', many: 'tracks' },
        ],
      },
      rowFacts: plainRowFacts,
      sorts: [{ id: 'platform', label: 'Platform' }],
      filters: [],
      searchFields: ['platform'],
      trackList: 'Soundtrack',
      lists: { whole: 'items', parts: 'music_tracks' },
      partKinds: allParts,
      identifiedBy: 'Identified by checksums against your game catalogs.',
      noDetails: 'No system or edition details',
      add: { asksFolderLayout: false },
      purchasesCreateEntries: true,
      components: {},
    },
  ],
]);

export function collectionType(id: string | undefined | null): CollectionTypeParts {
  return (id && registry.get(id)) || fallback;
}
export function collectionTypeOf(
  collection: Pick<Collection, 'binding'> | undefined,
): CollectionTypeParts {
  return collectionType(
    collection?.binding.state === 'assigned' ? collection.binding.module : undefined,
  );
}
export function knownCollectionTypes(): CollectionTypeParts[] {
  return [...registry.values()];
}
// The ids of the registered types that pass `test`, for asking the server
// for collections of those types only.
export function typeIdsWhere(test: (type: CollectionTypeParts) => boolean): string[] {
  return [...registry].filter(([, type]) => test(type)).map(([id]) => id);
}
// Parts for types the registry does not know, chosen by what the entry can
// do (for example play audio) rather than by its type.
export function registerFallbackComponents(components: CollectionTypeParts['components']) {
  fallback.components = { ...fallback.components, ...components };
}
export function registerTypeComponents(id: string, components: CollectionTypeParts['components']) {
  const type = registry.get(id);
  if (!type) throw new Error(`Unknown collection type ${id}`);
  type.components = { ...type.components, ...components };
}
// Names come from the server's module descriptors, loaded once by the app.
const labels = new Map<string, string>();
export function setTypeDescriptors(descriptors: S['ModuleDescriptor'][]) {
  labels.clear();
  for (const descriptor of descriptors) labels.set(descriptor.id, descriptor.collection_type_label);
}
// A type's display name from the server ("Music"), or undefined before the
// descriptors load or for a type the server doesn't offer.
export function typeName(id: string): string | undefined {
  return labels.get(id);
}
export function typeLabel(collection: Pick<Collection, 'binding'>): string {
  if (collection.binding.state !== 'assigned') return 'No type';
  return labels.get(collection.binding.module) || 'Unavailable type';
}
// Every sort and filter some registered type offers, for reading addresses.
export function knownSorts(): LibrarySort[] {
  return [
    'title',
    'recently_added',
    ...new Set(knownCollectionTypes().flatMap((type) => type.sorts.map((sort) => sort.id))),
  ];
}
export function knownFilters(): LibraryFilter[] {
  return [
    'all',
    'wishlist',
    'files_attached',
    'removed',
    ...new Set(knownCollectionTypes().flatMap((type) => type.filters.map((filter) => filter.id))),
  ];
}
// The Library search box's hint, from what the given types' search matches
// ("Find a title or artist"). All collections passes every known type.
export function searchPlaceholder(types: CollectionTypeParts[]): string {
  const fields = [...new Set(types.flatMap((type) => type.searchFields))];
  return fields.length
    ? `Find a title${fields.length > 1 ? ', ' + fields.slice(0, -1).join(', ') : ''} or ${fields[fields.length - 1]}`
    : 'Find a title';
}
