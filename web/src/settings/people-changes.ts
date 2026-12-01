// Rules for changing who has access to a collection (Settings → This
// collection → People), kept apart from the form so they can be tested.
// Whether someone is the only Owner comes from the server (`only_owner`).
// Owned by chunk S2.
import { roles, roleRank, type Role } from '../shared/roles';

// What changing your own access takes away, said before it is saved.
// `next` null means removing your access. Undefined when nothing is lost.
export function ownAccessLoss(current: Role, next: Role | null): string | undefined {
  if (next === null)
    return 'You will no longer see this collection unless an Owner gives you access again.';
  if (roleRank(next) >= roleRank(current)) return undefined;
  const lost = roles.slice(roleRank(next) + 1, roleRank(current) + 1).map((value) => value.adds);
  return `You will no longer be able to ${lost.join(', or ')}. Only an Owner can give that back.`;
}

// After changing your own access, whether you may still use People. When
// not, the list must not be read again (the server would refuse) and the
// page moves on once the collection's permissions are read again.
export function stillManages(next: Role | null): boolean {
  return next === 'owner';
}
