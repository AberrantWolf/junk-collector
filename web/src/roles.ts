// The three roles a person can have in a collection, their names and what
// each adds to the one below it. Every screen that names or explains a role
// uses these: This collection → People, and Accounts → Collection access.

export type Role = 'viewer' | 'curator' | 'owner';

export const roles: { value: Role; label: string; adds: string }[] = [
  { value: 'viewer', label: 'Viewer', adds: 'browse and play' },
  { value: 'curator', label: 'Curator', adds: 'add and edit entries' },
  {
    value: 'owner',
    label: 'Owner',
    adds: 'manage the collection: who has access, its import defaults, its name and deleting it',
  },
];

export const roleRank = (role: Role) => roles.findIndex((value) => value.value === role);
export const roleLabel = (role: Role) => roles[roleRank(role)].label;

// "Curator can also add and edit entries": one line of the role list.
export function roleHelp(role: Role) {
  const rank = roleRank(role);
  return `${roles[rank].label} can ${rank ? 'also ' : ''}${roles[rank].adds}.`;
}

// Everything a role allows, lowest first: "browse and play, and add and
// edit entries".
export function roleAllows(role: Role) {
  const parts = roles.slice(0, roleRank(role) + 1).map((value) => value.adds);
  return parts.length <= 1
    ? parts.join('')
    : `${parts.slice(0, -1).join(', ')}, and ${parts[parts.length - 1]}`;
}
