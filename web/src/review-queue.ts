import { needsEntriesPath, type NeedsFilters } from './review-list';

// Queue mode: working through Review's Needs you list one entry at a time on
// the entry page. The queue is kept in the entry's address (`queue=`), so a
// reload, Back and Forward keep it, and any other page drops it.
//
// It never loads the list to count it. The total comes from Review's counts;
// the place in the list is kept as a step number (`at`, counted from 1) and
// the server's own page cursor for the rows before the current entry
// (`after`; empty for the first). The cursor resumes after a sort key, so it
// still works after the library changes. Moving on reads one or two rows
// after it, so a list of thousands costs the same as a list of ten.
//
// "Done, next" only moves on. Whether the entry is still in the list is what
// the list itself says when it is read again.
//
// An entry can move within the list without leaving it (a fixed reason, a
// new name or match changes where it sorts). The queue remembers such an
// entry once it has been passed (`passed`), so it does not come round again.

export type QueueList = 'needs' | 'polish';
export type QueueState = Omit<NeedsFilters, 'polish'> & {
  list: QueueList;
  at: number;
  after: string;
  passed: string[];
};
type Row = { id: string };
export type Page = { items: Row[]; next_cursor: string | null };
// Reads one page of the list; it throws what the request threw.
export type Read = (path: string) => Promise<Page>;

const keys = {
  list: 'l',
  collection: 'c',
  search: 's',
  reason: 'r',
  system: 'y',
  intake: 'i',
  at: 'n',
  after: 'k',
  passed: 'p',
} as const;
// Only moved entries are remembered, which is rare; the address stays short.
const passedKept = 50;

export function encodeQueue(state: QueueState): string {
  const q = new URLSearchParams();
  q.set(keys.list, state.list);
  q.set(keys.at, String(state.at));
  for (const field of ['collection', 'search', 'reason', 'system', 'intake', 'after'] as const)
    if (state[field]) q.set(keys[field], state[field]);
  if (state.passed.length) q.set(keys.passed, state.passed.join(','));
  return q.toString();
}

// The queue an address names, or undefined when it names none (or something
// this version does not understand, which then simply shows no queue).
export function decodeQueue(value: string): QueueState | undefined {
  if (!value) return undefined;
  const q = new URLSearchParams(value);
  const list = q.get(keys.list);
  const at = Number(q.get(keys.at));
  if ((list !== 'needs' && list !== 'polish') || !Number.isSafeInteger(at) || at < 1)
    return undefined;
  const text = (field: keyof typeof keys) => q.get(keys[field]) || '';
  return {
    list,
    at,
    collection: text('collection'),
    search: text('search'),
    reason: text('reason'),
    system: text('system'),
    intake: text('intake'),
    after: text('after'),
    passed: text('passed').split(',').filter(Boolean).slice(-passedKept),
  };
}

// A queue that starts at the first entry of a list as Review shows it now.
export function startQueue(filters: Omit<NeedsFilters, 'polish'>, list: QueueList): string {
  return encodeQueue({ ...filters, list, at: 1, after: '', passed: [] });
}

// The list a queue walks: Review's Needs you, with or without nice-to-haves.
export function queueFilters(state: QueueState): NeedsFilters {
  return {
    collection: state.collection,
    search: state.search,
    reason: state.reason,
    system: state.system,
    intake: state.intake,
    polish: state.list === 'polish',
  };
}
export function queueListName(state: QueueState) {
  return state.list === 'polish' ? 'Needs you and nice-to-haves' : 'Needs you';
}

// Review as it was when the queue started, for "‹ Review" and the end of
// the list.
export function queueReturn(state: QueueState) {
  return {
    page: 'metadata' as const,
    collection: state.collection,
    search: state.search,
    tab: state.list,
    reason: state.reason,
    system: state.system,
    intake: state.intake,
    item: '',
    ingest: '',
    group: '',
    batch: '',
  };
}

const rows = (state: QueueState, cursor: string | null, limit: number) =>
  needsEntriesPath(queueFilters(state), cursor || null, limit);
// The list narrowed to one entry: whether it is in the list at all.
const only = (state: QueueState, item: string) =>
  needsEntriesPath(queueFilters(state), null, 1, item);

// A cursor the server no longer accepts (the person's language changed, or
// it came from another account) is a refusal of the request, not of the
// list; the queue then finds its place again by counting.
const refused = (error: unknown) => {
  const status = (error as { status?: unknown })?.status;
  return status === 400 || status === 409;
};

// The cursor for the rows before step `at`: the list is read from the start
// in pages of up to 200 rows (the server's largest page), at-1 rows in all.
// Undefined when the list is now shorter than that.
async function cursorBefore(
  state: QueueState,
  at: number,
  read: Read,
): Promise<string | undefined> {
  let skip = at - 1;
  let cursor: string | null = null;
  while (skip > 0) {
    const limit = Math.min(200, skip);
    const page: Page = await read(rows(state, cursor, limit));
    if (page.items.length < limit || !page.next_cursor) return undefined;
    skip -= limit;
    cursor = page.next_cursor;
  }
  return cursor ?? '';
}

// The first row after `cursor` that is not an entry already passed, with
// the cursor just before it. `skipped` counts the passed entries stepped
// over: they still stand in the list, so the step number counts them too
// (the step is the row's place in the list, which Previous and a refused
// cursor find again by counting rows).
async function head(
  state: QueueState,
  cursor: string,
  read: Read,
  skip: ReadonlySet<string>,
): Promise<{ row?: Row; before: string; next: string | null; skipped: number }> {
  let page = await read(rows(state, cursor, 1));
  let skipped = 0;
  while (page.items[0] && skip.has(page.items[0].id)) {
    skipped++;
    if (!page.next_cursor) return { before: cursor, next: null, skipped };
    cursor = page.next_cursor;
    page = await read(rows(state, cursor, 1));
  }
  return { row: page.items[0], before: cursor, next: page.next_cursor, skipped };
}

// Where the current entry stands:
// - 'here': the list still holds it at this step;
// - 'moved': it is still in the list, at another place (the queue will not
//   show it again);
// - 'gone': it is no longer in the list.
// `next` is the entry "Done, next" opens, with the queue it carries, or
// undefined at the end of the list. `state` is the queue as it should be
// kept from here (its cursor found again if the server refused it).
export type Place = 'here' | 'moved' | 'gone';
export type Look = { place: Place; next?: { id: string; queue: QueueState }; state: QueueState };
export async function look(
  state: QueueState,
  current: string,
  read: Read,
  found = false,
): Promise<Look> {
  const skip = new Set(state.passed.filter((id) => id !== current));
  let first: Awaited<ReturnType<typeof head>>;
  try {
    first = await head(state, state.after, read, skip);
  } catch (error) {
    // Found once; a second refusal is a real failure.
    if (found || !refused(error) || !state.after) throw error;
    const after = await cursorBefore(state, state.at, read);
    // The list is now shorter than this step: start again from its first
    // row, so what is left can still be worked through.
    if (after === undefined) return look({ ...state, at: 1, after: '' }, current, read, true);
    return look({ ...state, after }, current, read, true);
  }
  // The step of the row found: passed entries stepped over still count.
  const at = state.at + first.skipped;
  if (first.row?.id === current) {
    const here = first.skipped ? { ...state, at, after: first.before } : state;
    if (!first.next) return { place: 'here', state: here };
    const following = await head(state, first.next, read, skip);
    return {
      place: 'here',
      next: following.row && {
        id: following.row.id,
        queue: { ...state, at: at + 1 + following.skipped, after: following.before },
      },
      state: here,
    };
  }
  // Something else is at this step: the current entry has left the list or
  // moved within it. The entry now here comes next, at this step.
  const place = await placeOf(state, current, read);
  const passed =
    place === 'moved'
      ? [...state.passed.filter((id) => id !== current), current].slice(-passedKept)
      : state.passed;
  return {
    place,
    next: first.row && { id: first.row.id, queue: { ...state, at, after: first.before, passed } },
    state,
  };
}

async function placeOf(state: QueueState, current: string, read: Read): Promise<Place> {
  return (await read(only(state, current))).items.some((row) => row.id === current)
    ? 'moved'
    : 'gone';
}

// The entry one step back, with its queue, or undefined on the first step
// or when the list has become shorter than that. A passed entry (one that
// moved further down after it was shown) is stepped over, as "Done, next"
// steps over it, so Previous opens the entry shown before this one.
export async function previous(
  state: QueueState,
  read: Read,
): Promise<{ id: string; queue: QueueState } | undefined> {
  const skip = new Set(state.passed);
  for (let at = state.at - 1; at >= 1; at--) {
    const after = await cursorBefore(state, at, read);
    if (after === undefined) return undefined;
    const page = await read(rows(state, after, 1));
    const row = page.items[0];
    if (!row) return undefined;
    if (!skip.has(row.id)) return { id: row.id, queue: { ...state, at, after } };
  }
  return undefined;
}

// The line the bar shows (and a screen reader announces) for the current
// step. `total` is the count of entries the list holds now; undefined until
// it is known.
export function queuePosition(state: QueueState, place: Place, total: number | undefined): string {
  const name = queueListName(state);
  if (total === undefined) return name;
  if (place === 'here') return `${Math.min(state.at, Math.max(total, 1))} of ${total} in ${name}`;
  if (place === 'moved')
    return `This entry is still in ${name}, at another place · ${total} in all`;
  if (total === 0) return `Nothing is left in ${name}`;
  return `This entry is no longer in ${name} · ${total} left`;
}
