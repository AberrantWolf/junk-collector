import {
  knownSorts,
  knownFilters,
  type LibrarySort,
  type LibraryFilter,
} from '../shared/collection-types';
import { preparationPreset, type PreparationPreset } from '../shared/preparation-presets';

// Turns the address bar into the app's view state and back. Kept apart from
// the navigation hook (browse-navigation.ts) so the rules can be checked
// without a browser.
//
// browse-navigation.ts and this file are the only owners of the app's addresses. Every page reads where it is from a
// BrowseLocation and moves with `navigate`; no other file builds an address
// or reads location.pathname for routing.
//
// Pages: 'metadata' is Review, 'imports' is Add, 'preparation' is Extra
// formats. 'entry' is one entry's page (/entry/<id>/<tab>; the id is kept in
// `item`, and `from` is 'review' when Review opened it, and `queue` is the Review queue
// it is a step of, if any; see review-queue.ts). 'settings' is the
// Settings page (/settings/<section>; a type's own sections are
// /settings/<type key>/<section>).
export type BrowseLocation = {
  page:
    | 'lists'
    | 'library'
    | 'metadata'
    | 'imports'
    | 'preparation'
    | 'activity'
    | 'entry'
    | 'settings';
  list: string;
  group: string;
  batch: string;
  reason: string;
  attention: boolean;
  preparationPreset: PreparationPreset;
  collection: string;
  search: string;
  sort: LibrarySort;
  filter: LibraryFilter;
  view: '' | 'credits';
  role: string;
  person: string;
  item: string;
  tab: string;
  intake: string;
  ingest: string;
  system: string;
  attach: string;
  section: string;
  from: string;
  queue: string;
};
export type Place = 'library' | 'lists' | 'imports' | 'metadata' | 'settings';

// The sidebar place a page belongs to. An entry opened from Review stays
// under Review; Extra formats and Activity are reached from Settings.
export function placeOf(route: Pick<BrowseLocation, 'page' | 'from'>): Place {
  if (route.page === 'entry') return route.from === 'review' ? 'metadata' : 'library';
  return route.page === 'activity' || route.page === 'preparation' ? 'settings' : route.page;
}

// Everything that belongs to one page. Moving to another page starts these
// fresh (or from what that page last had), so a Library search does not
// follow you into Review or Add.
export const pageFields: Partial<BrowseLocation> = {
  list: '',
  group: '',
  batch: '',
  reason: '',
  attention: true,
  search: '',
  sort: 'title',
  filter: 'all',
  view: '',
  role: '',
  person: '',
  item: '',
  tab: '',
  intake: '',
  ingest: '',
  system: '',
  attach: '',
  section: '',
  from: '',
  queue: '',
};
const fixedPaths: Record<string, BrowseLocation['page']> = {
  '/lists': 'lists',
  '/review': 'metadata',
  '/library-care/metadata': 'metadata',
  '/imports': 'imports',
  '/library-care/music-preparation': 'preparation',
  '/activity': 'activity',
};
const pagePaths: Record<Exclude<BrowseLocation['page'], 'entry' | 'settings'>, string> = {
  lists: '/lists',
  library: '/',
  metadata: '/review',
  imports: '/imports',
  preparation: '/library-care/music-preparation',
  activity: '/activity',
};

// One path segment as text. A malformed escape (such as "%E0%A4%A") is kept
// as written, so it names no entry or section and the page says so instead
// of the app failing to start.
function decodeSegment(segment: string): string {
  try {
    return decodeURIComponent(segment);
  } catch {
    return segment;
  }
}

// Where the current address (or `url`) points. Trailing slashes are
// ignored, and sorts and filters no registered type offers fall back to the
// defaults.
export function readLocation(url: { pathname: string; search: string } = location): BrowseLocation {
  const q = new URLSearchParams(url.search);
  const path = url.pathname.split('/').filter(Boolean).map(decodeSegment);
  const bare = '/' + url.pathname.split('/').filter(Boolean).join('/');
  // An entry address without an id opens the Library.
  const page: BrowseLocation['page'] =
    path[0] === 'entry' && path[1]
      ? 'entry'
      : path[0] === 'settings'
        ? 'settings'
        : fixedPaths[bare] || 'library';
  const sort = q.get('sort') || '';
  const filter = q.get('filter') || '';
  return {
    list: q.get('list') || '',
    page,
    group: q.get('group') || '',
    batch: q.get('batch') || '',
    reason: q.get('reason') || '',
    attention: q.get('attention') !== 'all',
    preparationPreset: preparationPreset(q.get('opus_bitrate_kbps')),
    collection: q.get('collection') || '',
    search: q.get('search') || '',
    sort: (knownSorts() as string[]).includes(sort) ? (sort as LibrarySort) : 'title',
    filter: (knownFilters() as string[]).includes(filter) ? (filter as LibraryFilter) : 'all',
    view: page === 'library' && q.get('view') === 'credits' ? 'credits' : '',
    role: page === 'library' ? q.get('role') || '' : '',
    person: page === 'library' ? q.get('person') || '' : '',
    item: (page === 'entry' ? path[1] : q.get('item')) || '',
    tab:
      page === 'entry'
        ? path[2] || ''
        : q.get('tab') ||
          (bare !== '/library-care/music-preparation' && q.get('attention') === 'all' ? 'all' : ''),
    intake: q.get('intake') || '',
    ingest: q.get('ingest') || '',
    system: q.get('system') || '',
    attach: q.get('attach') || '',
    section: page === 'settings' ? path.slice(1).join('/') : '',
    from: q.get('from') || '',
    queue: page === 'entry' ? q.get('queue') || '' : '',
  };
}

// The address of a location: its path, then the query fields that page uses.
export function browseUrl(value: BrowseLocation): string {
  const q = new URLSearchParams();
  if (value.page === 'entry') {
    if (value.from) q.set('from', value.from);
    if (value.queue) q.set('queue', value.queue);
    if (value.collection) q.set('collection', value.collection);
    return (
      `/entry/${encodeURIComponent(value.item)}${value.tab && value.tab !== 'overview' ? '/' + encodeURIComponent(value.tab) : ''}` +
      (q.size ? '?' + q : '')
    );
  }
  if (value.page === 'settings') {
    if (value.collection) q.set('collection', value.collection);
    return (
      '/settings' +
      (value.section ? '/' + value.section.split('/').map(encodeURIComponent).join('/') : '') +
      (q.size ? '?' + q : '')
    );
  }
  if (value.page === 'lists' && value.list) q.set('list', value.list);
  if (value.collection) q.set('collection', value.collection);
  if (value.search) q.set('search', value.search);
  if (value.page === 'library' && value.sort !== 'title') q.set('sort', value.sort);
  if (value.page === 'library' && value.filter !== 'all') q.set('filter', value.filter);
  if (value.page === 'library' && value.view === 'credits') {
    q.set('view', 'credits');
    if (value.role) q.set('role', value.role);
    if (value.person) q.set('person', value.person);
  }
  if (value.item) q.set('item', value.item);
  if (value.batch) q.set('batch', value.batch);
  if (value.group) q.set('group', value.group);
  if (value.page === 'preparation' && value.preparationPreset !== 'flac')
    q.set('opus_bitrate_kbps', value.preparationPreset);
  if (value.page === 'metadata' && value.reason) q.set('reason', value.reason);
  if (value.page === 'metadata' && value.system) q.set('system', value.system);
  if (value.page === 'imports' && value.attach) q.set('attach', value.attach);
  if ((value.page === 'metadata' || value.page === 'imports') && value.tab) q.set('tab', value.tab);
  if (value.page === 'metadata' && value.intake) q.set('intake', value.intake);
  if (value.page === 'metadata' && value.ingest) q.set('ingest', value.ingest);
  if ((value.page === 'metadata' || value.page === 'preparation') && !value.attention)
    q.set('attention', 'all');
  return pagePaths[value.page] + (q.size ? '?' + q : '');
}
