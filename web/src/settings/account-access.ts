// Settings → Server → Accounts → Collection access: one person's role in
// every collection, and what each change does before it is confirmed. The
// server applies a confirmed change to every named collection or to none,
// with the same only-Owner rule as This collection → People. These rules
// only explain that before anyone presses a button. Owned by chunk S4.
import { roleRank, roleLabel, roleAllows, type Role } from '../shared/roles';
export type AccessRow = {
  collection_id: string;
  name: string;
  role: Role;
  revision: number;
  only_owner: boolean;
};
export type AccessIntent =
  | { kind: 'role'; collection: string; role: Role }
  | { kind: 'remove'; collection: string }
  | { kind: 'remove-all' };
export type AccessChange = { collection_id: string; expected_revision: number; role: Role | null };
export type AccessPlan = {
  title: string;
  // What happens, one sentence per line.
  effects: string[];
  // Why it cannot be done now; when set, there is nothing to confirm.
  blocked?: string;
  confirm: string;
  // Changes that take something away get the warning colour.
  danger: boolean;
  // The request body's changes; empty when blocked.
  changes: AccessChange[];
};

// “A”, “B” and “C”.
export function namesList(names: string[]) {
  const quoted = names.map((name) => `“${name}”`);
  return quoted.length <= 1
    ? quoted.join('')
    : `${quoted.slice(0, -1).join(', ')} and ${quoted[quoted.length - 1]}`;
}

function onlyOwnerBlock(who: string, row: AccessRow) {
  return `${who} is the only Owner of “${row.name}”. Give it another Owner first, under This collection → People.`;
}

// What confirming `intent` does for `who` (a display name). `self` is true
// when the account is the person using the page.
export function planAccess(
  intent: AccessIntent,
  rows: AccessRow[],
  who: string,
  self: boolean,
): AccessPlan {
  const change = (row: AccessRow, role: Role | null): AccessChange => ({
    collection_id: row.collection_id,
    expected_revision: row.revision,
    role,
  });
  if (intent.kind === 'remove-all') {
    const removed = rows.filter((row) => !row.only_owner);
    const kept = rows.filter((row) => row.only_owner);
    const title = `Remove ${who} from all collections`;
    if (!rows.length)
      return {
        title,
        effects: [],
        blocked: `${who} has no collection access.`,
        confirm: 'Remove access',
        danger: true,
        changes: [],
      };
    if (!removed.length)
      return {
        title,
        effects: [],
        blocked: `${who} is the only Owner of ${namesList(kept.map((row) => row.name))}. Give ${kept.length === 1 ? 'it' : 'each'} another Owner first, under This collection → People.`,
        confirm: 'Remove access',
        danger: true,
        changes: [],
      };
    return {
      title,
      danger: true,
      confirm:
        removed.length === 1 ? 'Remove access' : `Remove access to ${removed.length} collections`,
      changes: removed.map((row) => change(row, null)),
      effects: [
        `${self ? 'You' : who} can no longer see ${namesList(removed.map((row) => row.name))}.`,
        ...(kept.length
          ? [
              `${self ? 'You stay' : `${who} stays`} Owner of ${namesList(kept.map((row) => row.name))}, because ${kept.length === 1 ? 'it has' : 'they have'} no other Owner.`,
            ]
          : []),
        'Only an Owner of a collection can give access to it again.',
      ],
    };
  }
  const row = rows.find((value) => value.collection_id === intent.collection);
  if (!row)
    return {
      title: 'Change access',
      effects: [],
      blocked: 'That collection is no longer in the list.',
      confirm: 'Change access',
      danger: false,
      changes: [],
    };
  if (intent.kind === 'remove') {
    const title = self ? `Remove your access to “${row.name}”` : `Remove ${who} from “${row.name}”`;
    if (row.only_owner)
      return {
        title,
        effects: [],
        blocked: onlyOwnerBlock(who, row),
        confirm: 'Remove access',
        danger: true,
        changes: [],
      };
    return {
      title,
      danger: true,
      confirm: 'Remove access',
      changes: [change(row, null)],
      effects: [
        `${self ? 'You' : who} can no longer see “${row.name}” or its entries.`,
        'Only an Owner of the collection can give access to it again.',
      ],
    };
  }
  const title = self
    ? `Make yourself ${roleLabel(intent.role)} of “${row.name}”`
    : `Make ${who} ${roleLabel(intent.role)} of “${row.name}”`;
  if (intent.role === row.role)
    return {
      title,
      effects: [],
      blocked: `${who} is already ${roleLabel(row.role)} of “${row.name}”.`,
      confirm: 'Change role',
      danger: false,
      changes: [],
    };
  if (row.only_owner)
    return {
      title,
      effects: [],
      blocked: onlyOwnerBlock(who, row),
      confirm: 'Change role',
      danger: true,
      changes: [],
    };
  const lower = roleRank(intent.role) < roleRank(row.role);
  return {
    title,
    danger: lower,
    confirm: 'Change role',
    changes: [change(row, intent.role)],
    effects: [
      `${self ? 'You become' : `${who} becomes`} ${roleLabel(intent.role)} instead of ${roleLabel(row.role)}: ${self ? 'you' : 'they'} can ${roleAllows(intent.role)}.`,
    ],
  };
}

// The sentence shown once a change is saved.
export function doneMessage(plan: AccessPlan, rows: AccessRow[], who: string) {
  const name = (id: string) => rows.find((row) => row.collection_id === id)?.name ?? 'a collection';
  const removed = plan.changes
    .filter((value) => value.role === null)
    .map((value) => name(value.collection_id));
  if (removed.length) return `${who} no longer has access to ${namesList(removed)}.`;
  const [first] = plan.changes;
  return first?.role
    ? `${who} is now ${roleLabel(first.role)} of “${name(first.collection_id)}”.`
    : 'Saved.';
}
