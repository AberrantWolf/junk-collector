// The rules behind ticking Library rows (library-selection.tsx): which rows
// can be ticked, what the ticked set allows, and what is kept when the list
// changes (a new sort keeps every tick, even for rows not loaded again
// yet). Kept free of React and the type registry so they can be tested
// alone; the caller passes what each row's type offers.

// The most entries one action takes. The server's list change refuses more
// (MAX_APPENDED_ENTRIES in collection_lists.rs).
export const maxSelected = 200;
// The server combines at most this many entries into one album at a time
// (the same limit Review uses).
export const maxGrouped = 32;

export type SelectableRow = {
  id: string;
  collection_id: string;
  module: string;
  title: string;
  can_edit: boolean;
  deleted: boolean;
};
export type TypeFacts = { albumGroups: boolean; noun: { one: string; many: string } };

// Every action here changes the collection (lists, grouping, removing), so
// a row can be ticked only where curation is allowed (not on the browsing
// listener), by someone who may edit it, and while it isn't removed.
export function tickable(
  row: Pick<SelectableRow, 'can_edit' | 'deleted'>,
  curation: boolean,
): boolean {
  return curation && row.can_edit && !row.deleted;
}

// The ticks: each ticked entry by id, with the row as it was when it was
// last seen. A ticked row that isn't loaded right now (after a new sort
// starts again at the first page, say) keeps its tick from that copy.
export type Ticks<T extends SelectableRow = SelectableRow> = ReadonlyMap<string, T>;

// The ticked rows: those loaded, in the order the list shows them, then
// ticked rows not loaded right now, in the order they were ticked. A loaded
// row is used as it is now, so one that can no longer be ticked drops out.
export function selectedRows<T extends SelectableRow>(
  rows: readonly T[],
  ticks: Ticks<T>,
  curation: boolean,
): T[] {
  const loaded = new Set(rows.map((row) => row.id));
  return [
    ...rows.filter((row) => ticks.has(row.id)),
    ...[...ticks.values()].filter((row) => !loaded.has(row.id)),
  ].filter((row) => tickable(row, curation));
}

// Drops ticks that no longer hold: a loaded row that can't be ticked any
// more, and, only when the whole list is loaded (`complete`), a row that
// isn't in it, since then it has left the list (removed elsewhere, say). A
// partly loaded list can't tell a row that left from one on a later page,
// so those keep their tick. Loaded rows refresh their copy. Returns the same
// map when nothing changed, so React does not re-render.
export function prune<T extends SelectableRow>(
  ticks: Ticks<T>,
  rows: readonly T[],
  curation: boolean,
  complete: boolean,
): Ticks<T> {
  if (!ticks.size) return ticks;
  const loaded = new Map(rows.map((row) => [row.id, row]));
  const next = new Map<string, T>();
  let changed = false;
  for (const [id, row] of ticks) {
    const current = loaded.get(id);
    if (current ? !tickable(current, curation) : complete || !tickable(row, curation)) {
      changed = true;
      continue;
    }
    if (current && current !== row) changed = true;
    next.set(id, current ?? row);
  }
  return changed ? next : ticks;
}

// Ticks one row on or off. Ticking past the limit is refused (returns the
// same map).
export function toggle<T extends SelectableRow>(ticks: Ticks<T>, row: T, on: boolean): Ticks<T> {
  if (on === ticks.has(row.id)) return ticks;
  if (on && ticks.size >= maxSelected) return ticks;
  const next = new Map(ticks);
  if (on) next.set(row.id, row);
  else next.delete(row.id);
  return next;
}

// Ticks every tickable row shown, up to the limit, keeping existing ticks.
export function tickAll<T extends SelectableRow>(
  ticks: Ticks<T>,
  rows: readonly T[],
  curation: boolean,
): Ticks<T> {
  const next = new Map(ticks);
  for (const row of rows) {
    if (next.size >= maxSelected) break;
    if (tickable(row, curation) && !next.has(row.id)) next.set(row.id, row);
  }
  return next;
}

// Whether "Select all shown" would tick anything more.
export function moreToTick(
  ticks: Ticks,
  rows: readonly SelectableRow[],
  curation: boolean,
): boolean {
  return (
    ticks.size < maxSelected && rows.some((row) => tickable(row, curation) && !ticks.has(row.id))
  );
}

export type SelectionActions = {
  count: number;
  // The word for what is ticked: the type's own when every row shares one.
  noun: { one: string; many: string };
  // Lists and grouping work within one collection.
  oneCollection: boolean;
  // Group as one album is offered only when every ticked row's type
  // combines entries; `groupReason` says why it can't be used right now.
  groupOffered: boolean;
  groupReason: string;
};

export function selectionActions(
  rows: readonly SelectableRow[],
  typeOf: (module: string) => TypeFacts,
): SelectionActions {
  const count = rows.length;
  const types = [...new Set(rows.map((row) => row.module))].map(typeOf);
  const shared = types.length === 1 ? types[0] : undefined;
  const noun = shared?.noun ?? { one: 'entry', many: 'entries' };
  const oneCollection = new Set(rows.map((row) => row.collection_id)).size === 1;
  const groupOffered = count > 0 && types.every((type) => type.albumGroups);
  const groupReason = !groupOffered
    ? ''
    : !oneCollection
      ? `Tick ${noun.many} from one collection to group them.`
      : count < 2
        ? `Tick at least two ${noun.many} to group them.`
        : count > maxGrouped
          ? `Group up to ${maxGrouped} ${noun.many} at a time.`
          : '';
  return { count, noun, oneCollection, groupOffered, groupReason };
}

// "3 albums", "1 album".
export function counted(count: number, noun: { one: string; many: string }) {
  return `${count} ${count === 1 ? noun.one : noun.many}`;
}
