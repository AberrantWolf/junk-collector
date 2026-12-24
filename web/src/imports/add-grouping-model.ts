import {
  digitalPackage,
  folderKey,
  type CheckSummary,
  type Package,
  type Plan,
  type S,
} from './add-model';

// Grouping, skipping and shared purchase details on the Add page's check
// step, as plain functions over the list of folders. Owned by chunk A2.
//
// Rules that keep a person's files safe:
// - A folder's place in the list never changes during a check. Skipping only
//   marks it, so the server's suggestions (which point at places) and every
//   `plans[pos]` lookup stay right.
// - A skipped folder is never sent, so none of its files are uploaded or
//   imported. Nothing is deleted from where it came from, and it can be
//   brought back until the import starts.
// - A group always holds at least two folders. When one leaves (taken out,
//   or skipped) and only one is left, that one leaves too.
// - Leaving a group puts a folder back where it was before it was grouped
//   (a new entry, or the existing entry it was added to).

export type Unit =
  | { kind: 'folder'; pos: number }
  | { kind: 'group'; key: string; positions: number[] };
export type Suggestion = S['AlbumGroupSuggestion'];

export const groupKeyOf = (entry: Package) =>
  entry.destination.destination === 'album_group' ? entry.destination.key : undefined;
export const unitKey = (unit: Unit, packages: readonly Package[]) =>
  unit.kind === 'group' ? `group:${unit.key}` : folderKey(packages[unit.pos]);
export const unitPositions = (unit: Unit) => (unit.kind === 'group' ? unit.positions : [unit.pos]);

// The folders of each group still in this check, in list order.
export function groupMembers(packages: readonly Package[]) {
  const groups = new Map<string, number[]>();
  packages.forEach((entry, pos) => {
    const key = groupKeyOf(entry);
    if (key && !entry.skipped) groups.set(key, [...(groups.get(key) ?? []), pos]);
  });
  return groups;
}

// Rows on screen. A group is one row, placed by its most pressing folder:
// any folder that needs (or needed) a decision puts the group with those.
export function checkUnits(
  packages: readonly Package[],
  summary: CheckSummary,
  raised: ReadonlySet<string>,
) {
  const groups = groupMembers(packages);
  const decide = new Set(summary.decide),
    noted = new Set(summary.noted);
  const result = { decide: [] as Unit[], noted: [] as Unit[], ready: [] as Unit[] };
  const placed = new Set<string>();
  packages.forEach((entry, pos) => {
    if (entry.skipped) return;
    const key = groupKeyOf(entry);
    const unit: Unit = key
      ? { kind: 'group', key, positions: groups.get(key)! }
      : { kind: 'folder', pos };
    if (key) {
      if (placed.has(key)) return;
      placed.add(key);
    }
    const positions = unitPositions(unit);
    if (positions.some((p) => decide.has(p) || raised.has(folderKey(packages[p]))))
      result.decide.push(unit);
    else if (positions.some((p) => noted.has(p))) result.noted.push(unit);
    else result.ready.push(unit);
  });
  return result;
}

type Before = NonNullable<Package['beforeGroup']>;
const restore = (entry: Package): Package => {
  const before: Before = entry.beforeGroup ?? { destination: { destination: 'separate' } };
  const { beforeGroup: _, destinationItem: __, ...rest } = entry;
  return {
    ...rest,
    destination: before.destination,
    ...(before.destinationItem ? { destinationItem: before.destinationItem } : {}),
  };
};
// Groups left with one folder are undone.
function dissolveSingles(packages: Package[]) {
  const groups = groupMembers(packages);
  const single = new Set(
    [...groups].filter(([, positions]) => positions.length < 2).map(([key]) => key),
  );
  return single.size
    ? packages.map((entry) => {
        const key = groupKeyOf(entry);
        return key && single.has(key) && !entry.skipped ? restore(entry) : entry;
      })
    : packages;
}

// A copy holds the discs that were bought together. A download and a CD rip
// are different copies, so each keeps its own label unless the person
// changes it.
export const defaultCopyLabel = (entry: Package, musicCollection = true) =>
  musicCollection && digitalPackage(entry) ? 'Digital purchase' : 'Copy 1';

// Groups the folders at `positions` as one album under `key`. Folders already
// in a group are moved (a title already given is kept); other folders
// remember where they were going, so the group can be undone. When the
// folders include every folder of exactly one group, that group grows and
// keeps its key and title. (The server counts a title as its own suggestion
// only while it matches what the group's folder names suggest, so a grown
// group's suggested title counts as typed; it stays visible and editable in
// the group's Album title field.)
// Callers pass whole groups only (see `tickedPositions`), so ticks never
// split a group.
export function groupFolders(
  packages: readonly Package[],
  positions: readonly number[],
  fallbackKey: string,
  title: string | null = null,
  musicCollection = true,
): Package[] {
  const chosen = new Set(positions.filter((pos) => packages[pos] && !packages[pos].skipped));
  if (chosen.size < 2) return [...packages];
  const touched = new Set(
    [...chosen].map((pos) => groupKeyOf(packages[pos])).filter((k): k is string => !!k),
  );
  const whole = [...touched].filter((k) =>
    (groupMembers(packages).get(k) ?? []).every((pos) => chosen.has(pos)),
  );
  const key = touched.size === 1 && whole.length === 1 ? whole[0] : fallbackKey;
  const kept =
    title ??
    [...chosen]
      .map((pos) => packages[pos].destination)
      .find(
        (d): d is Extract<S['IntakeDestination'], { destination: 'album_group' }> =>
          d.destination === 'album_group' && !!d.title,
      )?.title ??
    null;
  const next = packages.map((entry, pos) => {
    if (!chosen.has(pos)) return entry;
    const grouped = entry.destination.destination === 'album_group';
    const beforeGroup: Before = grouped
      ? (entry.beforeGroup ?? { destination: { destination: 'separate' } })
      : {
          destination: entry.destination,
          ...(entry.destinationItem ? { destinationItem: entry.destinationItem } : {}),
        };
    const copy_key =
      grouped &&
      entry.destination.destination === 'album_group' &&
      entry.destination.copy_key.trim()
        ? entry.destination.copy_key
        : defaultCopyLabel(entry, musicCollection);
    const { destinationItem: _, ...rest } = entry;
    return {
      ...rest,
      beforeGroup,
      destination: { destination: 'album_group' as const, key, title: kept, copy_key },
    };
  });
  return dissolveSingles(next);
}

// The folders "Group as one album" acts on. A group counts only when every one
// of its folders is ticked, so a tick left on one folder of a group can never
// split it.
export function tickedPositions(
  packages: readonly Package[],
  ticked: ReadonlySet<string>,
): number[] {
  const groups = groupMembers(packages);
  return packages
    .map((_, pos) => pos)
    .filter((pos) => {
      const entry = packages[pos];
      if (entry.skipped || !ticked.has(folderKey(entry))) return false;
      const key = groupKeyOf(entry);
      return (
        !key || (groups.get(key) ?? []).every((member) => ticked.has(folderKey(packages[member])))
      );
    });
}

// What Start import sends: every folder except the skipped ones, in order.
export const foldersToSend = <T>(packages: readonly Package[], reviewed: readonly T[]) =>
  reviewed.filter((_, pos) => !packages[pos].skipped);

export function ungroup(packages: readonly Package[], key: string): Package[] {
  return packages.map((entry) => (groupKeyOf(entry) === key ? restore(entry) : entry));
}

export function takeOutOfGroup(packages: readonly Package[], pos: number): Package[] {
  if (!groupKeyOf(packages[pos])) return [...packages];
  return dissolveSingles(packages.map((entry, i) => (i === pos ? restore(entry) : entry)));
}

// Leaves the folder out of this import. Its files stay where they are.
export function skipFolder(packages: readonly Package[], pos: number): Package[] {
  return takeOutOfGroup(packages, pos).map((entry, i) =>
    i === pos ? { ...entry, skipped: true } : entry,
  );
}
export function bringBack(packages: readonly Package[], pos: number): Package[] {
  return packages.map((entry, i) => {
    if (i !== pos) return entry;
    const { skipped: _, ...rest } = entry;
    return rest;
  });
}

// Suggestions still worth asking about: not turned down, and with at least
// two of their folders still here and not already in a group.
export function openSuggestions(
  suggestions: readonly Suggestion[],
  packages: readonly Package[],
  dismissed: ReadonlySet<string>,
): Suggestion[] {
  return suggestions
    .filter((group) => !dismissed.has(group.key))
    .map((group) => ({
      ...group,
      members: group.members.filter((member) => {
        const entry = packages[member.index];
        return entry && !entry.skipped && !groupKeyOf(entry);
      }),
    }))
    .filter((group) => group.members.length >= 2);
}

// The name a group row shows: the title given, else its first folder's.
export function groupName(
  packages: readonly Package[],
  plans: readonly (Plan | undefined)[],
  positions: readonly number[],
) {
  const first = positions[0];
  const destination = packages[first]?.destination;
  return destination?.destination === 'album_group' && destination.title
    ? destination.title
    : plans[first]?.default_title || packages[first]?.package.source.package_name || '';
}
// The copies a group makes, by label, so a mix of a download and a CD rip is
// said plainly.
export const groupCopies = (packages: readonly Package[], positions: readonly number[]) => [
  ...new Set(
    positions.map((pos) => {
      const d = packages[pos].destination;
      return d.destination === 'album_group' ? d.copy_key.trim() : '';
    }),
  ),
];

// Purchase details go with digital music folders only (the server refuses
// them on anything else).
export const purchaseTargets = (
  packages: readonly Package[],
  plans: readonly (Plan | undefined)[],
) =>
  packages
    .map((_, pos) => pos)
    .filter((pos) => !packages[pos].skipped && !!plans[pos]?.music_layout);
type Purchase = S['DigitalPurchase'];
const emptyPurchase = (value: Purchase | null | undefined) =>
  !value || Object.values(value).every((field) => field == null || field === '');
const samePurchase = (a: Purchase | null | undefined, b: Purchase | null | undefined) =>
  JSON.stringify(emptyPurchase(a) ? null : a) === JSON.stringify(emptyPurchase(b) ? null : b);
// What the shared form starts from, and how many folders already hold other
// details (which the form would replace).
export function sharedPurchase(packages: readonly Package[], plans: readonly (Plan | undefined)[]) {
  const targets = purchaseTargets(packages, plans);
  const values = targets.map((pos) => packages[pos].package.purchase);
  const value = values.find((v) => !emptyPurchase(v)) ?? null;
  return {
    targets: targets.length,
    value,
    differing: values.filter((v) => !emptyPurchase(v) && !samePurchase(v, value)).length,
    any: values.some((v) => !emptyPurchase(v)),
  };
}
export function purchaseForAll(
  packages: readonly Package[],
  plans: readonly (Plan | undefined)[],
  purchase: Purchase | null,
): Package[] {
  const targets = new Set(purchaseTargets(packages, plans));
  const value = emptyPurchase(purchase) ? null : purchase;
  return packages.map((entry, pos) =>
    targets.has(pos) ? { ...entry, package: { ...entry.package, purchase: value } } : entry,
  );
}
// A receipt that turns out not to be for these files ("Not for this
// receipt") takes back the purchase details it filled in. Folders whose
// details the person has changed since keep them; only details still equal
// to the receipt's are cleared. Returns the same list when nothing changes.
export function withoutPurchase(packages: Package[], purchase: Purchase | null): Package[] {
  if (emptyPurchase(purchase)) return packages;
  const filled = (entry: Package) =>
    !emptyPurchase(entry.package.purchase) && samePurchase(entry.package.purchase, purchase);
  return packages.some(filled)
    ? packages.map((entry) =>
        filled(entry) ? { ...entry, package: { ...entry.package, purchase: null } } : entry,
      )
    : packages;
}
