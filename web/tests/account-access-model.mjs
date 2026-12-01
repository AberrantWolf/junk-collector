// Model tests for Settings → Server → Accounts → Collection access: what
// each change of one person's roles sends, and which are refused before
// asking because the person is a collection's only Owner.
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import assert from 'node:assert/strict';
const source = fileURLToPath(new URL('../src/', import.meta.url));
const result = await build({
  stdin: {
    contents: `export * from './settings/account-access';`,
    resolveDir: source,
    loader: 'ts',
  },
  bundle: true,
  write: false,
  format: 'esm',
  platform: 'neutral',
});
const { planAccess, doneMessage, namesList } = await import(
  'data:text/javascript;base64,' + Buffer.from(result.outputFiles[0].text).toString('base64')
);

const rows = [
  { collection_id: 'a', name: 'Alpha', role: 'owner', revision: 4, only_owner: false },
  { collection_id: 'b', name: 'Beta', role: 'curator', revision: 2, only_owner: false },
  { collection_id: 'd', name: 'Delta', role: 'owner', revision: 7, only_owner: true },
];

// Changing a role sends that one collection with the revision shown, so a
// change made meanwhile is refused instead of overwritten.
const lower = planAccess({ kind: 'role', collection: 'a', role: 'viewer' }, rows, 'Alex', false);
assert.deepEqual(lower.changes, [{ collection_id: 'a', expected_revision: 4, role: 'viewer' }]);
assert.equal(lower.blocked, undefined);
assert.equal(lower.danger, true, 'lowering a role takes something away');
assert.ok(
  lower.title.includes('Alex') && lower.title.includes('Alpha'),
  'the question names the person and the collection',
);
const raise = planAccess({ kind: 'role', collection: 'b', role: 'owner' }, rows, 'Alex', false);
assert.equal(raise.danger, false);
assert.deepEqual(raise.changes, [{ collection_id: 'b', expected_revision: 2, role: 'owner' }]);
// Choosing the role they already have changes nothing.
assert.ok(
  planAccess({ kind: 'role', collection: 'b', role: 'curator' }, rows, 'Alex', false).blocked,
);

// The only Owner can be neither lowered nor removed: nothing to confirm.
for (const intent of [
  { kind: 'role', collection: 'd', role: 'curator' },
  { kind: 'remove', collection: 'd' },
]) {
  const plan = planAccess(intent, rows, 'Alex', false);
  assert.ok(plan.blocked?.includes('Delta'), 'says which collection needs another Owner');
  assert.deepEqual(plan.changes, []);
}
// Removing one collection.
const remove = planAccess({ kind: 'remove', collection: 'b' }, rows, 'Alex', false);
assert.deepEqual(remove.changes, [{ collection_id: 'b', expected_revision: 2, role: null }]);
assert.ok(remove.effects.join(' ').includes('Beta'));

// Removing from all collections removes every one it can, in one request,
// names them, and says which are kept because nobody else owns them.
const all = planAccess({ kind: 'remove-all' }, rows, 'Alex', false);
assert.deepEqual(
  all.changes.map((change) => [change.collection_id, change.role]),
  [
    ['a', null],
    ['b', null],
  ],
);
assert.ok(all.effects[0].includes('“Alpha” and “Beta”'));
assert.ok(all.effects.some((line) => line.includes('Delta') && !line.includes('Alpha')));
assert.ok(all.confirm.includes('2'));
// Only-Owner everywhere, or no access at all: nothing to confirm.
assert.ok(planAccess({ kind: 'remove-all' }, [rows[2]], 'Alex', false).blocked?.includes('Delta'));
assert.ok(planAccess({ kind: 'remove-all' }, [], 'Alex', false).blocked);
// A row that vanished from the list.
assert.ok(planAccess({ kind: 'remove', collection: 'gone' }, rows, 'Alex', false).blocked);

// Your own account reads as "you".
assert.ok(
  planAccess({ kind: 'remove', collection: 'b' }, rows, 'Alex', true).effects[0].startsWith('You'),
);

// The sentence after saving names what changed.
assert.ok(doneMessage(all, rows, 'alex').includes('“Alpha” and “Beta”'));
assert.ok(doneMessage(raise, rows, 'alex').includes('Owner'));
assert.equal(namesList(['A', 'B', 'C']), '“A”, “B” and “C”');
console.log(
  'Account access model passed: role changes, removals, only-Owner refusals and remove-from-all.',
);
